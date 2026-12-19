use super::{Snapshot, check_stop, parse};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek, Write};
use std::path::{Component, Path, PathBuf};
use tempfile::{NamedTempFile, TempPath};
use tokio_util::sync::CancellationToken;

pub(super) type DigestBytes = [u8; 32];

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Metadata {
    pub etag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub md5: Option<String>,
    pub fetched_at: Option<String>,
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mal_keys: Option<Vec<i64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anilist_keys: Option<Vec<i64>>,
}

pub(super) fn clean_path(path: &Path) -> Result<PathBuf> {
    let raw = path.as_os_str().as_encoded_bytes();
    ensure!(
        path.is_absolute()
            && !raw.contains(&b'?')
            && !raw.contains(&b'&')
            && !raw.windows(3).any(|s| s == b"://"),
        "mapping path must be a plain absolute path"
    );
    let mut cleaned = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                cleaned.pop();
            }
            Component::CurDir => {}
            other => cleaned.push(other.as_os_str()),
        }
    }
    ensure!(
        cleaned.starts_with("/data") || cleaned.starts_with(std::env::temp_dir()),
        "mapping path is outside the data roots"
    );
    Ok(cleaned)
}

pub(super) fn sidecar(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".meta.json");
    PathBuf::from(name)
}

fn open_file(path: &Path) -> io::Result<File> {
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    File::open(path)
}

pub(super) fn open_mapping(path: &Path) -> Result<File> {
    open_file(path).context("open cached mapping")
}

pub(super) fn read_metadata(path: &Path) -> Result<Metadata> {
    let file = match open_file(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Metadata::default()),
        Err(e) => return Err(e).context("open mapping sidecar"),
    };
    let mut metadata: Metadata = serde_json::from_reader(BufReader::new(file)).map_err(|e| {
        anyhow::anyhow!(
            "decode mapping sidecar at line {} column {}",
            e.line(),
            e.column()
        )
    })?;
    if let Some(fetched_at) = &metadata.fetched_at {
        chrono::DateTime::parse_from_rfc3339(fetched_at)
            .context("invalid mapping sidecar timestamp")?;
    }
    for keys in [&mut metadata.mal_keys, &mut metadata.anilist_keys]
        .into_iter()
        .flatten()
    {
        keys.sort_unstable();
        keys.dedup();
    }
    Ok(metadata)
}

pub(super) fn write_metadata(
    path: &Path,
    metadata: &Metadata,
    stop: Option<&CancellationToken>,
) -> Result<()> {
    if let Some(stop) = stop {
        check_stop(stop)?;
    }
    let mut tmp =
        NamedTempFile::new_in(parent(path)).context("create mapping sidecar temporary file")?;
    let mut writer = io::BufWriter::new(tmp.as_file_mut());
    serde_json::to_writer_pretty(&mut writer, metadata).context("encode mapping sidecar")?;
    writer
        .into_inner()
        .map_err(|e| e.into_error())
        .context("write mapping sidecar")?;
    let (file, named) = tmp.into_parts();
    persist(file, named, path, stop).context("replace mapping sidecar")
}

fn parent(path: &Path) -> &Path {
    path.parent().unwrap_or(Path::new("/"))
}

pub(super) struct Staged {
    pub file: File,
    pub named: Option<TempPath>,
}

impl Staged {
    pub fn create(path: &Path) -> Option<Self> {
        match NamedTempFile::new_in(parent(path)) {
            Ok(tmp) => {
                let (file, named) = tmp.into_parts();
                Some(Self {
                    file,
                    named: Some(named),
                })
            }
            Err(_) => tempfile::tempfile()
                .ok()
                .map(|file| Self { file, named: None }),
        }
    }

    pub fn persist(mut self, path: &Path, stop: &CancellationToken) -> Result<()> {
        check_stop(stop)?;
        if let Some(named) = self.named {
            return persist(self.file, named, path, Some(stop)).context("replace mapping file");
        }
        let mut tmp =
            NamedTempFile::new_in(parent(path)).context("create mapping temporary file")?;
        self.file.rewind().context("rewind staged mapping")?;
        copy(
            CheckedRead {
                inner: self.file,
                stop,
            },
            tmp.as_file_mut(),
        )
        .context("write mapping temporary file")?;
        let (file, named) = tmp.into_parts();
        persist(file, named, path, Some(stop)).context("replace mapping file")
    }
}

fn persist(file: File, tmp: TempPath, path: &Path, stop: Option<&CancellationToken>) -> Result<()> {
    crate::sync_and_close(file)?;
    if let Some(stop) = stop {
        check_stop(stop)?;
    }
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

pub(super) fn fingerprint(reader: impl Read, stop: &CancellationToken) -> Result<DigestBytes> {
    let mut reader = HashRead {
        inner: CheckedRead {
            inner: reader,
            stop,
        },
        hash: Sha256::new(),
    };
    copy(&mut reader, io::sink()).context("fingerprint mapping file")?;
    Ok(reader.hash.finalize().into())
}

pub(super) fn parse_verified(
    file: &mut File,
    expected: DigestBytes,
    stop: &CancellationToken,
    skipped: &mut usize,
) -> Result<Snapshot> {
    file.rewind().context("rewind mapping file")?;
    let mut reader = HashRead {
        inner: CheckedRead { inner: file, stop },
        hash: Sha256::new(),
    };
    let snapshot = parse::parse(&mut reader, stop, skipped).context("parse compressed mapping")?;
    // JSON can end before compressed EOF. Fingerprint unread compressed bytes too.
    copy(&mut reader, io::sink()).context("finish mapping fingerprint")?;
    let actual: DigestBytes = reader.hash.finalize().into();
    ensure!(actual == expected, "mapping changed during inspection");
    Ok(snapshot)
}

fn copy(mut reader: impl Read, mut writer: impl Write) -> io::Result<()> {
    let mut buf = [0; 32 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        writer.write_all(&buf[..n])?;
    }
}

struct CheckedRead<'a, R> {
    inner: R,
    stop: &'a CancellationToken,
}

impl<R: Read> Read for CheckedRead<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.stop.is_cancelled() {
            return Err(io::Error::other("mapping load canceled"));
        }
        self.inner.read(buffer)
    }
}

struct HashRead<R> {
    inner: R,
    hash: Sha256,
}

impl<R: Read> Read for HashRead<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buffer)?;
        self.hash.update(&buffer[..count]);
        Ok(count)
    }
}
