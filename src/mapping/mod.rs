mod disk;
mod http;
mod parse;

use anyhow::{Context, Result, anyhow, ensure};
use disk::{DigestBytes, Metadata, Staged};
use http::{Download, Transport};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;
use url::Url;

const RECOVERY: Duration = Duration::from_secs(60);
const REFRESH: Duration = Duration::from_secs(24 * 60 * 60);

type Index = HashMap<i64, i64>;

#[derive(Default)]
pub struct Snapshot {
    mal: Index,
    anilist: Index,
}

impl Snapshot {
    pub fn resolve(&self, mal: Option<i64>, anilist: i64) -> Option<i64> {
        if let Some(id) = mal
            && let Some(&tvdb) = self.mal.get(&id)
        {
            crate::event!("DEBUG", "resolved via MAL", "resolver", "mapping_resolve", "succeeded",
                    "anilist" => anilist, "mal" => id, "tvdb" => tvdb);
            return Some(tvdb);
        }
        self.anilist.get(&anilist).copied().inspect(|tvdb| {
            crate::event!("DEBUG", "resolved via AniList", "resolver", "mapping_resolve", "succeeded",
                "anilist" => anilist, "tvdb" => tvdb);
        })
    }
}

pub fn allowed(url: &str, insecure: bool) -> bool {
    http::source(url, insecure).is_ok()
}

pub struct Mapping {
    inner: Arc<Inner>,
    stop: CancellationToken,
}

struct Inner {
    path: PathBuf,
    url: String,
    insecure: bool,
    transport: OnceLock<Transport>,
    published: RwLock<Option<Published>>,
}

#[derive(Default)]
struct PathState {
    gate: Arc<AsyncMutex<()>>,
    owner: Mutex<Option<String>>,
}

impl PathState {
    fn remember(&self, source: &str) {
        let mut owner = self.owner.lock().unwrap();
        if owner.as_deref() != Some(source) {
            *owner = Some(source.to_owned());
        }
    }
}

// Keep disk ownership even if the sidecar is removed between loads in the
// same process. Requests hold only their instance's immutable snapshot.
static PATH_STATES: LazyLock<Mutex<HashMap<PathBuf, Arc<PathState>>>> =
    LazyLock::new(Mutex::default);

#[derive(Clone)]
struct Published {
    digest: DigestBytes,
    snapshot: Arc<Snapshot>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Disposition {
    Loaded,
    Reused,
    Fallback,
}

struct Selection {
    disposition: Disposition,
    content: Published,
}

impl Mapping {
    pub fn new(path: PathBuf, url: String, insecure: bool, stop: CancellationToken) -> Self {
        Self {
            inner: Arc::new(Inner {
                path,
                url,
                insecure,
                transport: OnceLock::new(),
                published: RwLock::new(None),
            }),
            stop,
        }
    }

    pub fn snapshot(&self) -> Option<Arc<Snapshot>> {
        self.inner
            .published
            .read()
            .unwrap()
            .as_ref()
            .map(|p| Arc::clone(&p.snapshot))
    }

    pub async fn load(&self) -> Result<()> {
        self.load_with_trigger("mapping_load", "startup").await
    }

    pub async fn maintain(&self) {
        loop {
            let delay = self.inner.next_attempt();
            if self
                .stop
                .run_until_cancelled(tokio::time::sleep(delay))
                .await
                .is_none()
            {
                return;
            }
            let trigger = if self.snapshot().is_some() {
                "scheduled"
            } else {
                "recovery"
            };
            let _ = self.load_with_trigger("mapping_refresh", trigger).await;
        }
    }

    async fn load_with_trigger(&self, task: &str, trigger: &str) -> Result<()> {
        let stop = self.stop.child_token();
        let _cancel_on_drop = stop.clone().drop_guard();
        let start = Instant::now();
        crate::event!("INFO", "loading mapping", "resolver", task, "started", "trigger" => trigger);
        let result = self.select_and_publish(&stop).await;
        match result {
            Ok(selection) => {
                let (level, msg, outcome, reason, disposition) = match selection.disposition {
                    Disposition::Loaded => (
                        "INFO",
                        "mapping loaded",
                        "succeeded",
                        "changed_content",
                        "loaded",
                    ),
                    Disposition::Reused => (
                        "INFO",
                        "mapping reused",
                        "succeeded",
                        "unchanged_content",
                        "reused",
                    ),
                    Disposition::Fallback => (
                        "WARN",
                        "serving cached mapping",
                        "degraded",
                        "cached_fallback",
                        "fallback",
                    ),
                };
                let snapshot = &selection.content.snapshot;
                crate::event!(level, msg, "resolver", task, outcome,
                    "trigger" => trigger, "reason" => reason, "disposition" => disposition, "resolver_loaded" => true,
                    "mal_entries" => snapshot.mal.len(), "anilist_entries" => snapshot.anilist.len(),
                    "total_entries" => snapshot.mal.len() + snapshot.anilist.len(), "duration_ms" => millis(start));
                Ok(())
            }
            Err(error) => {
                let loaded = self.snapshot().is_some();
                let (level, outcome, reason) = if stop.is_cancelled() {
                    ("INFO", "canceled", "context_done")
                } else if loaded {
                    ("WARN", "failed", "keeping_current_mapping")
                } else {
                    ("WARN", "degraded", "resolver_unavailable")
                };
                crate::event!(level, "mapping load ended", "resolver", task, outcome,
                    "trigger" => trigger, "reason" => reason, "error" => format!("{error:#}"),
                    "resolver_loaded" => loaded, "retry_in_ms" => self.inner.next_attempt().as_millis() as u64,
                    "duration_ms" => millis(start));
                Err(error)
            }
        }
    }

    async fn select_and_publish(&self, stop: &CancellationToken) -> Result<Selection> {
        let path = disk::clean_path(&self.inner.path)?;
        let url = http::source(&self.inner.url, self.inner.insecure)?;
        let state = Arc::clone(PATH_STATES.lock().unwrap().entry(path.clone()).or_default());
        let serial = stop
            .run_until_cancelled(Arc::clone(&state.gate).lock_owned())
            .await
            .context("mapping load canceled")?;
        let inner = Arc::clone(&self.inner);
        let stop = stop.clone();
        let runtime = Handle::current();
        tokio::task::spawn_blocking(move || {
            // Keep admission until the blocking work exits, even if its caller drops.
            let _serial = serial;
            check_stop(&stop)?;
            let transport = match inner.transport.get() {
                Some(transport) => transport,
                None => {
                    let transport = Transport::new(inner.insecure)?;
                    inner.transport.get_or_init(|| transport)
                },
            };
            let old = inner.published.read().unwrap().clone();
            let mut attempt = Attempt {
                path: &path, original: &inner.url, old: old.as_ref(), transport, runtime, stop: &stop,
                invalid_ids: 0,
            };
            let result = attempt.select(url, &state);
            if attempt.invalid_ids != 0 {
                crate::event!("WARN", "ignored invalid mapping source IDs", "resolver", "mapping_parse", "degraded",
                    "stage" => "parse", "reason" => "invalid_source_ids", "skipped_ids" => attempt.invalid_ids);
            }
            let selected = result?;
            let mut published = inner.published.write().unwrap();
            check_stop(&stop)?;
            state.remember(&inner.url);
            *published = Some(selected.content.clone());
            Ok(selected)
        }).await.context("join mapping worker")?
    }
}

impl Inner {
    fn next_attempt(&self) -> Duration {
        if self.published.read().unwrap().is_some() {
            REFRESH
        } else {
            RECOVERY
        }
    }
}

struct Attempt<'a> {
    path: &'a Path,
    original: &'a str,
    old: Option<&'a Published>,
    transport: &'a Transport,
    runtime: Handle,
    stop: &'a CancellationToken,
    invalid_ids: usize,
}

impl Attempt<'_> {
    fn select(&mut self, url: Url, state: &PathState) -> Result<Selection> {
        let start = Instant::now();
        let sidecar = disk::sidecar(self.path);
        let mut previous = disk::read_metadata(&sidecar).unwrap_or_else(|error| {
            crate::event!("WARN", "mapping sidecar unavailable; inspecting disk", "resolver", "mapping_load", "degraded",
                "stage" => "sidecar", "reason" => "metadata_unavailable", "error" => format!("{error:#}"));
            Metadata::default()
        });
        let have_cache = self.path.metadata().is_ok_and(|meta| !meta.is_dir());
        let different_url = previous
            .url
            .as_deref()
            .filter(|u| !u.is_empty())
            .is_some_and(|u| u != self.original)
            || state
                .owner
                .lock()
                .unwrap()
                .as_deref()
                .is_some_and(|u| u != self.original);
        let eligible = have_cache && !different_url;
        if different_url {
            previous = Metadata::default();
            crate::event!("DEBUG", "bypassing cache from another source", "resolver", "mapping_load", "skipped",
                "stage" => "select", "reason" => "url_changed");
        }
        if let Some(etag) = previous
            .etag
            .as_deref()
            .filter(|etag| eligible && !etag.is_empty())
        {
            check_stop(self.stop)?;
            match self
                .runtime
                .block_on(self.transport.head(url.clone(), self.stop))
            {
                Ok(remote) if remote.trim() == etag.trim() => match self.local(Disposition::Loaded)
                {
                    Ok(local) => {
                        crate::event!("DEBUG", "mapping download skipped", "resolver", "mapping_download", "skipped",
                            "stage" => "head", "reason" => "etag_match", "source" => "cache", "duration_ms" => millis(start));
                        return Ok(local);
                    }
                    Err(error) => {
                        check_stop(self.stop)?;
                        crate::event!("WARN", "cached mapping unreadable; continuing with download", "resolver", "mapping_load", "degraded",
                            "stage" => "read_cache", "reason" => "cached_mapping_unavailable", "error" => format!("{error:#}"));
                    }
                },
                Ok(_) => {
                    crate::event!("DEBUG", "mapping ETag changed", "resolver", "mapping_download", "started",
                        "stage" => "head", "reason" => "etag_changed");
                }
                Err(error) => {
                    check_stop(self.stop)?;
                    crate::event!("WARN", "mapping HEAD failed; continuing with download", "resolver", "mapping_download", "degraded",
                        "stage" => "head", "reason" => "freshness_check_unavailable", "error" => format!("{error:#}"));
                }
            }
        }

        check_stop(self.stop)?;
        let staged = Staged::create(self.path);
        let download =
            self.runtime
                .block_on(self.transport.get(url, self.original, staged, self.stop));
        let Download {
            staged,
            digest,
            metadata,
        } = match download {
            Ok(download) => download,
            Err(error) => return self.fallback(eligible, "get", "download_failed", error, start),
        };
        check_stop(self.stop)?;
        let (selected, replacement) = if let Some(old) = self.old.filter(|old| old.digest == digest)
        {
            let disk_matches = disk::open_mapping(self.path)
                .and_then(|file| disk::fingerprint(file, self.stop))
                .is_ok_and(|disk_digest| disk_digest == digest);
            let replacement = if disk_matches {
                None
            } else {
                Some(staged.context("mapping bytes unavailable for required disk repair")?)
            };
            (
                Selection {
                    content: old.clone(),
                    disposition: Disposition::Reused,
                },
                replacement,
            )
        } else if let Some(local) = (eligible
            && previous.md5.as_deref().is_some_and(|md5| !md5.is_empty())
            && previous.md5 == metadata.md5)
            .then(|| self.local(Disposition::Loaded))
            .and_then(Result::ok)
        {
            crate::event!("DEBUG", "mapping cache rewrite skipped", "resolver", "mapping_download", "skipped",
                "stage" => "select", "reason" => "md5_match", "source" => "cache", "duration_ms" => millis(start));
            (local, None)
        } else {
            check_stop(self.stop)?;
            let Some(mut staged) = staged else {
                return self.fallback(
                    eligible,
                    "stage",
                    "download_failed",
                    anyhow!("unable to stage mapping bytes"),
                    start,
                );
            };
            let snapshot = match disk::parse_verified(
                &mut staged.file,
                digest,
                self.stop,
                &mut self.invalid_ids,
            ) {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    return self.fallback(eligible, "parse", "invalid_download", error, start);
                }
            };
            (
                Selection {
                    content: Published {
                        snapshot: Arc::new(snapshot),
                        digest,
                    },
                    disposition: Disposition::Loaded,
                },
                Some(staged),
            )
        };
        let metadata_stop = if let Some(staged) = replacement {
            staged.persist(self.path, self.stop)?;
            // The new bytes are already visible on disk. Record their source
            // even if this attempt is canceled before publishing its snapshot.
            state.remember(self.original);
            None
        } else {
            check_stop(self.stop)?;
            Some(self.stop)
        };
        save_metadata(
            &sidecar,
            previous,
            metadata,
            &selected.content.snapshot,
            metadata_stop,
            start,
        );
        Ok(selected)
    }

    fn local(&mut self, disposition: Disposition) -> Result<Selection> {
        let mut file = disk::open_mapping(self.path)?;
        let digest = disk::fingerprint(&mut file, self.stop)?;
        if let Some(old) = self.old.filter(|old| old.digest == digest) {
            let disposition = if disposition == Disposition::Fallback {
                disposition
            } else {
                Disposition::Reused
            };
            return Ok(Selection {
                content: old.clone(),
                disposition,
            });
        }
        let snapshot = disk::parse_verified(&mut file, digest, self.stop, &mut self.invalid_ids)?;
        Ok(Selection {
            content: Published {
                snapshot: Arc::new(snapshot),
                digest,
            },
            disposition,
        })
    }

    fn fallback(
        &mut self,
        eligible: bool,
        stage: &str,
        reason: &str,
        error: anyhow::Error,
        start: Instant,
    ) -> Result<Selection> {
        check_stop(self.stop)?;
        if !eligible {
            return Err(error.context("no eligible local mapping"));
        }
        let local = self.local(Disposition::Fallback).with_context(|| {
            format!("upstream mapping failed ({error:#}) and cache is unusable")
        })?;
        check_stop(self.stop)?;
        crate::event!("WARN", "mapping refresh failed; using disk cache", "resolver", "mapping_load", "degraded",
            "stage" => stage, "reason" => reason, "error" => format!("{error:#}"), "source" => "cache",
            "duration_ms" => millis(start));
        Ok(local)
    }
}

fn save_metadata(
    path: &Path,
    previous: Metadata,
    mut next: Metadata,
    snapshot: &Snapshot,
    stop: Option<&CancellationToken>,
    start: Instant,
) {
    fn keys(index: &Index) -> Option<Vec<i64>> {
        if index.is_empty() {
            return None;
        }
        let mut keys: Vec<_> = index.keys().copied().collect();
        keys.sort_unstable();
        Some(keys)
    }
    fn counts(old: &[i64], new: &[i64]) -> (usize, usize) {
        let added = new
            .iter()
            .filter(|id| old.binary_search(id).is_err())
            .count();
        let retained = new.len() - added;
        (added, old.len() - retained)
    }

    next.mal_keys = keys(&snapshot.mal);
    next.anilist_keys = keys(&snapshot.anilist);
    if crate::model::enabled("DEBUG") {
        let (mal_added, mal_removed) = counts(
            previous.mal_keys.as_deref().unwrap_or_default(),
            next.mal_keys.as_deref().unwrap_or_default(),
        );
        let (anilist_added, anilist_removed) = counts(
            previous.anilist_keys.as_deref().unwrap_or_default(),
            next.anilist_keys.as_deref().unwrap_or_default(),
        );
        crate::event!("DEBUG", "mapping key changes", "resolver", "mapping_load", "succeeded",
            "stage" => "keys", "mal_added" => mal_added, "mal_removed" => mal_removed, "anilist_added" => anilist_added,
            "anilist_removed" => anilist_removed, "new" => mal_added + anilist_added, "removals" => mal_removed + anilist_removed,
            "total_entries" => snapshot.mal.len() + snapshot.anilist.len(), "duration_ms" => millis(start));
    }
    if let Err(error) = disk::write_metadata(path, &next, stop)
        && !stop.is_some_and(CancellationToken::is_cancelled)
    {
        crate::event!("WARN", "mapping sidecar persistence failed", "resolver", "mapping_load", "degraded",
                "stage" => "sidecar", "reason" => "next_refresh_may_download_again", "error" => format!("{error:#}"));
    }
}

fn check_stop(stop: &CancellationToken) -> Result<()> {
    ensure!(!stop.is_cancelled(), "mapping load canceled");
    Ok(())
}

fn millis(start: Instant) -> u64 {
    start.elapsed().as_millis() as u64
}
