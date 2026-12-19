use super::disk::{DigestBytes, Metadata, Staged};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{SecondsFormat, Utc};
use md5::Md5;
use reqwest::dns::{Name, Resolve, Resolving};
use reqwest::header::{ETAG, LAST_MODIFIED, LOCATION};
use reqwest::{Client, Method, Response, StatusCode};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::net::lookup_host;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use url::{Host, Url};

const HTTP_DEADLINE: Duration = Duration::from_secs(60);
const MAX_COMPRESSED: u64 = 50 << 20;
const MD5_HEADER: &str = "x-ms-blob-content-md5";

pub(super) fn source(raw: &str, insecure: bool) -> Result<Url> {
    // Check the literal authority too: URL parsing normalizes encoded host
    // labels and noncanonical IPv4 spellings into other host names.
    ensure!(valid_url_text(raw), "invalid mapping URL");
    let (_, rest) = raw.split_once("://").context("invalid mapping URL")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host_port = authority.rsplit('@').next().unwrap_or_default();
    let host = if host_port.starts_with('[') {
        let (host, _) = host_port.split_once(']').context("invalid mapping URL")?;
        &host[1..]
    } else {
        host_port.split(':').next().unwrap_or_default()
    };
    let url = Url::parse(raw).map_err(|_| anyhow!("invalid mapping URL"))?;
    ensure!(
        host_allowed(url.scheme(), host, insecure) && url.host().is_some(),
        "mapping URL is not allowed"
    );
    Ok(url)
}

fn valid_url_text(raw: &str) -> bool {
    fn valid_escapes(s: &str) -> bool {
        let bytes = s.as_bytes();
        bytes.iter().enumerate().all(|(i, &b)| {
            b != b'%'
                || bytes
                    .get(i + 1..i + 3)
                    .is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit))
        })
    }

    let (reference, fragment) = raw.split_once('#').unwrap_or((raw, ""));
    let path = reference
        .split_once('?')
        .map_or(reference, |(path, _)| path);
    !raw.starts_with(' ')
        && !raw.bytes().any(|b| b.is_ascii_control() || b == b'\\')
        && valid_escapes(path)
        && valid_escapes(fragment)
}

fn host_allowed(scheme: &str, host: &str, insecure: bool) -> bool {
    let approved = match scheme {
        "https" => [
            "github.com",
            "objects.githubusercontent.com",
            "release-assets.githubusercontent.com",
        ]
        .as_slice(),
        "http" if insecure => ["localhost", "127.0.0.1", "::1"].as_slice(),
        _ => return false,
    };
    approved
        .iter()
        .any(|valid| host.eq_ignore_ascii_case(valid))
}

fn redirect(base: &Url, location: &str, insecure: bool) -> Result<Url> {
    ensure!(valid_url_text(location), "invalid mapping redirect URL");
    if location.starts_with("//") {
        return source(&format!("{}:{location}", base.scheme()), insecure);
    }
    if location
        .split(['/', '?', '#'])
        .next()
        .is_some_and(|part| part.contains(':'))
    {
        return source(location, insecure);
    }
    let url = base
        .join(location)
        .map_err(|_| anyhow!("invalid mapping redirect URL"))?;
    ensure!(
        url.scheme() == base.scheme() && url.host() == base.host(),
        "mapping redirect changes origin unexpectedly"
    );
    Ok(url)
}

fn address_allowed(address: IpAddr, loopback: bool) -> bool {
    let address = address.to_canonical();
    if loopback {
        return address.is_loopback();
    }
    if address.is_loopback() || address.is_unspecified() {
        return false;
    }
    match address {
        IpAddr::V4(ip) => {
            !ip.is_private() && !ip.is_link_local() && ip.octets()[..3] != [224, 0, 0]
        }
        IpAddr::V6(ip) => {
            !ip.is_unique_local()
                && !ip.is_unicast_link_local()
                && ip.segments()[0] & 0xff0f != 0xff02
        }
    }
}

// A direct connect must use the validated answers rather than resolving a
// second time. System proxies are trusted separately; the origin still passes
// the same local address checks before sending a proxied request.
#[derive(Default)]
struct PinnedDns(RwLock<Option<(String, Arc<[SocketAddr]>)>>);

impl Resolve for PinnedDns {
    fn resolve(&self, name: Name) -> Resolving {
        if let Some((host, addresses)) = self.0.read().unwrap().as_ref()
            && host.eq_ignore_ascii_case(name.as_str())
        {
            let addresses = Arc::clone(addresses);
            return Box::pin(async move {
                Ok(Box::new((0..addresses.len()).map(move |i| addresses[i])) as _)
            });
        }
        Box::pin(async move {
            let addresses: Vec<_> = lookup_host((name.as_str(), 0)).await?.collect();
            Ok(Box::new(addresses.into_iter()) as _)
        })
    }
}

pub(super) struct Transport {
    proxy_capable: Client,
    direct: Option<Client>,
    resolver: Arc<PinnedDns>,
    insecure: bool,
}

pub(super) struct Download {
    pub staged: Option<Staged>,
    pub digest: DigestBytes,
    pub metadata: Metadata,
}

impl Transport {
    pub fn new(insecure: bool) -> Result<Self> {
        let resolver = Arc::<PinnedDns>::default();
        let builder = || -> Result<_> {
            Ok(crate::http_client::builder()?
                .redirect(reqwest::redirect::Policy::none())
                .user_agent("sonarr-anime-bridge/1.0")
                .dns_resolver(Arc::clone(&resolver)))
        };
        let proxy_capable = builder()?
            .build()
            .map_err(|_| anyhow!("create mapping HTTP client"))?;
        let direct = if insecure {
            Some(
                builder()?
                    .no_proxy()
                    .build()
                    .map_err(|_| anyhow!("create local mapping HTTP client"))?,
            )
        } else {
            None
        };
        Ok(Self {
            proxy_capable,
            direct,
            resolver,
            insecure,
        })
    }

    async fn validate_address(&self, url: &Url, loopback: bool) -> Result<()> {
        match url.host().context("mapping URL has no host")? {
            Host::Domain(host) => {
                let addresses: Arc<[SocketAddr]> = lookup_host((host, 0))
                    .await
                    .map_err(|e| anyhow!("resolve mapping host: {e}"))?
                    .collect();
                ensure!(!addresses.is_empty(), "mapping host has no addresses");
                ensure!(
                    addresses
                        .iter()
                        .all(|addr| address_allowed(addr.ip(), loopback)),
                    "mapping host resolved to a disallowed address"
                );
                *self.resolver.0.write().unwrap() = Some((host.to_owned(), addresses));
            }
            Host::Ipv4(ip) => ensure!(
                address_allowed(IpAddr::V4(ip), loopback),
                "mapping address is not allowed"
            ),
            Host::Ipv6(ip) => ensure!(
                address_allowed(IpAddr::V6(ip), loopback),
                "mapping address is not allowed"
            ),
        }
        Ok(())
    }

    async fn request(&self, method: Method, mut url: Url) -> Result<Response> {
        loop {
            let loopback = url.scheme() == "http";
            self.validate_address(&url, loopback).await?;
            let client = if loopback {
                self.direct.as_ref().expect("allowed HTTP needs opt-in")
            } else {
                &self.proxy_capable
            };
            let response = client
                .request(method.clone(), url.clone())
                .send()
                .await
                .map_err(|e| anyhow!("send mapping {method}: {}", e.without_url()))?;
            match response.status() {
                StatusCode::OK => return Ok(response),
                StatusCode::MOVED_PERMANENTLY
                | StatusCode::FOUND
                | StatusCode::SEE_OTHER
                | StatusCode::TEMPORARY_REDIRECT
                | StatusCode::PERMANENT_REDIRECT => {
                    let location = response
                        .headers()
                        .get(LOCATION)
                        .context("mapping redirect lacks Location")?;
                    let location = std::str::from_utf8(location.as_bytes())
                        .context("invalid mapping Location header")?;
                    url = redirect(&url, location, self.insecure)?;
                }
                status => bail!("mapping {method}: HTTP {}", status.as_u16()),
            }
        }
    }

    pub async fn head(&self, url: Url, stop: &CancellationToken) -> Result<String> {
        bounded(stop, async {
            let response = self.request(Method::HEAD, url).await?;
            if checksum(&response).is_err() {
                crate::event!("WARN", "ignoring invalid mapping HEAD checksum", "resolver", "mapping_download", "degraded",
                    "stage" => "head", "reason" => "head_checksum_unavailable");
            }
            Ok(header(&response, ETAG))
        }).await
    }

    pub async fn get(
        &self,
        url: Url,
        original: &str,
        staged: Option<Staged>,
        stop: &CancellationToken,
    ) -> Result<Download> {
        bounded(stop, async {
            let mut response = self.request(Method::GET, url).await?;
            ensure!(
                response
                    .content_length()
                    .is_none_or(|n| n <= MAX_COMPRESSED),
                "mapping download exceeds 50 MiB"
            );
            let expected = checksum(&response)?;
            let mut metadata = Metadata {
                etag: Some(header(&response, ETAG)),
                last_modified: Some(header(&response, LAST_MODIFIED)).filter(|s| !s.is_empty()),
                fetched_at: Some(Utc::now().to_rfc3339_opts(SecondsFormat::AutoSi, true)),
                url: Some(original.to_owned()),
                ..Metadata::default()
            };
            let mut staged = staged.map(|s| (tokio::fs::File::from_std(s.file), s.named));
            let mut digest = Sha256::new();
            let mut md5 = expected.as_ref().map(|_| Md5::new());
            let mut size = 0;
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|e| anyhow!("read mapping body: {}", e.without_url()))?
            {
                size += chunk.len() as u64;
                ensure!(size <= MAX_COMPRESSED, "mapping download exceeds 50 MiB");
                digest.update(&chunk);
                if let Some(md5) = &mut md5 {
                    md5.update(&chunk);
                }
                if let Some((file, _)) = &mut staged
                    && file.write_all(&chunk).await.is_err()
                {
                    staged = None;
                }
            }
            if let Some((md5, expected)) = md5.zip(expected) {
                let actual = md5.finalize();
                ensure!(actual[..] == expected, "mapping download MD5 mismatch");
                let mut hex = String::with_capacity(actual.len() * 2);
                for byte in actual {
                    let _ = write!(hex, "{byte:02x}");
                }
                metadata.md5 = Some(hex);
            }
            let staged = if let Some((mut file, named)) = staged {
                if file.flush().await.is_ok() {
                    Some(Staged {
                        file: file.into_std().await,
                        named,
                    })
                } else {
                    None
                }
            } else {
                None
            };
            Ok(Download {
                staged,
                digest: digest.finalize().into(),
                metadata,
            })
        })
        .await
    }
}

async fn bounded<T>(stop: &CancellationToken, work: impl Future<Output = Result<T>>) -> Result<T> {
    stop.run_until_cancelled(timeout(HTTP_DEADLINE, work))
        .await
        .context("mapping load canceled")?
        .context("mapping HTTP deadline exceeded")?
}

fn checksum(response: &Response) -> Result<Option<[u8; 16]>> {
    let Some(header) = response.headers().get(MD5_HEADER).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let mut bytes = [0; 18];
    let count = STANDARD
        .decode_slice(header.as_bytes(), &mut bytes)
        .map_err(|_| anyhow!("invalid mapping MD5 header"))?;
    ensure!(count == 16, "invalid mapping MD5 header length");
    Ok(Some(bytes[..16].try_into().expect("16 bytes")))
}

fn header(response: &Response, name: reqwest::header::HeaderName) -> String {
    response
        .headers()
        .get(name)
        .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
        .unwrap_or_default()
}
