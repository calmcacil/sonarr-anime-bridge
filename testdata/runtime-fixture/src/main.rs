//! Runtime acceptance helper, excluded from production image and release inputs.

use std::{
    convert::Infallible,
    fs::{self, OpenOptions},
    future::{self, Future},
    io::{self, Write},
    mem::MaybeUninit,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};

use anyhow::{Result, bail};
use bytes::Bytes;
use chrono::{Datelike, Local};
use http_body_util::{Empty, Full};
use hyper::{
    Method, Request, Response, StatusCode,
    body::Incoming,
    client::conn::http1 as client,
    header::{self, HeaderValue},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use rusqlite::{Connection, params};
use serde_json::json;
use socket2::{Domain, Socket, Type};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::watch,
    task::JoinSet,
    time::timeout,
};

const DATA: &str = "/data";
const MAPPING_PORT: u16 = 18080;
const CONTROL_PORT: u16 = 18081;
const MAPPING: &[u8] = br#"{"mal:16498":{"tvdb_show:12345:s1":{"1":"1"}}}"#;
const YEAR_DATA: &[u8] = br#"[{"id":1,"idMal":16498,"title":{"english":"Rootless fixture"},"format":"TV","season":"SUMMER","duration":24}]"#;
const DB_TIMEOUT: Duration = Duration::from_secs(5);

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let result = match (args.next(), args.next()) {
        (Some(command), None) => run(&command.to_string_lossy()).await,
        _ => Err(anyhow::anyhow!("usage: fixture serve|seed|check|identity")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(command: &str) -> Result<()> {
    match command {
        "serve" => serve().await,
        "disable-mapping" => timeout(Duration::from_secs(3), disable_mapping()).await?,
        "crash" => {
            // The application is PID 1 in the fixture's container namespace.
            if unsafe { libc::kill(1, libc::SIGABRT) } != 0 {
                return Err(io::Error::last_os_error().into());
            }
            Ok(())
        }
        "identity" => identity(),
        "seed" => use_cache(seed),
        "check" => use_cache(check),
        _ => bail!("unknown fixture command {command:?}"),
    }
}

#[derive(Clone)]
enum Routes {
    Mapping(Bytes),
    Control(watch::Sender<()>),
}

async fn serve() -> Result<()> {
    let body = Bytes::from(zstd::bulk::compress(MAPPING, 0)?);
    let mapping = listen(MAPPING_PORT)?;
    let control = listen(CONTROL_PORT)?;
    let (disable, mut disabled) = watch::channel(());
    let mapping = async move {
        let result = serve_on(mapping, Routes::Mapping(body), async {
            let _ = disabled.changed().await;
        })
        .await;
        // Acknowledge only after the mapping socket and all its connections close.
        drop(disabled);
        result
    };
    tokio::try_join!(
        mapping,
        serve_on(control, Routes::Control(disable), future::pending()),
    )?;
    Ok(())
}

fn listen(port: u16) -> io::Result<TcpListener> {
    let (socket, address) = match Socket::new(Domain::IPV6, Type::STREAM, None) {
        Ok(socket) => {
            socket.set_only_v6(false)?;
            (socket, IpAddr::V6(Ipv6Addr::UNSPECIFIED))
        }
        Err(error) if error.raw_os_error() == Some(libc::EAFNOSUPPORT) => (
            Socket::new(Domain::IPV4, Type::STREAM, None)?,
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        ),
        Err(error) => return Err(error),
    };
    socket.set_reuse_address(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&SocketAddr::new(address, port).into())?;
    socket.listen(libc::SOMAXCONN)?;
    TcpListener::from_std(socket.into())
}

async fn serve_on(
    listener: TcpListener,
    routes: Routes,
    stop: impl Future<Output = ()>,
) -> Result<()> {
    let mut connections = JoinSet::new();
    tokio::pin!(stop);
    loop {
        tokio::select! {
            biased;
            _ = &mut stop => break,
            Some(joined) = connections.join_next() => joined?,
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                let routes = routes.clone();
                connections.spawn(async move {
                    let service = service_fn(move |req| respond(req, routes.clone()));
                    let _ = http1::Builder::new()
                        .timer(TokioTimer::new())
                        .header_read_timeout(Duration::from_secs(5))
                        .title_case_headers(true)
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        }
    }
    drop(listener);
    connections.shutdown().await;
    Ok(())
}

async fn respond(
    req: Request<Incoming>,
    routes: Routes,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let mut response = Response::new(Full::default());
    match (routes, req.uri().path()) {
        (Routes::Mapping(body), "/mappings.json.zst") => {
            let headers = response.headers_mut();
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            );
            headers.insert(
                header::ETAG,
                HeaderValue::from_static("\"rootless-fixture-v1\""),
            );
            if req.method() != Method::HEAD {
                *response.body_mut() = Full::new(body);
            }
        }
        (Routes::Mapping(_), "/stall") => return future::pending().await,
        (Routes::Mapping(_), "/outage") => *response.status_mut() = StatusCode::SERVICE_UNAVAILABLE,
        (Routes::Control(disable), "/disable") => {
            disable.send_replace(());
            disable.closed().await;
        }
        _ => {
            *response.status_mut() = StatusCode::NOT_FOUND;
            let headers = response.headers_mut();
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            );
            headers.insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            *response.body_mut() = Full::new(Bytes::from_static(b"404 page not found\n"));
        }
    }
    Ok(response)
}

async fn disable_mapping() -> Result<()> {
    let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, CONTROL_PORT)).await?;
    let (mut sender, connection) = client::handshake(TokioIo::new(stream)).await?;
    tokio::spawn(connection);
    let response = sender
        .send_request(
            Request::get("/disable")
                .header(header::HOST, "127.0.0.1:18081")
                .body(Empty::<Bytes>::new())?,
        )
        .await?;
    if response.status() != StatusCode::OK {
        bail!("disable mapping: HTTP {}", response.status().as_u16());
    }
    Ok(())
}

fn identity() -> Result<()> {
    let status = fs::read_to_string("/proc/self/status")?;
    let uid_map = fs::read_to_string("/proc/self/uid_map")?;
    let gid_map = fs::read_to_string("/proc/self/gid_map")?;
    let data = fs::metadata(DATA)?;
    // These calls return the real IDs of the process, not effective IDs.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    let mut identity = json!({
        "uid": uid,
        "gid": gid,
        "uid_map": uid_map,
        "gid_map": gid_map,
        "data_mode": data.mode() & 0o777,
        "data_uid": data.uid(),
        "data_gid": data.gid(),
    });
    let mut filesystem = MaybeUninit::<libc::statvfs>::uninit();
    // statvfs initializes the output buffer only on success.
    if unsafe { libc::statvfs(c"/".as_ptr(), filesystem.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    if unsafe { filesystem.assume_init() }.f_flag & libc::ST_RDONLY == 0 {
        bail!("container root mount is not read-only");
    }
    for (key, value) in status.lines().filter_map(|line| line.split_once(':')) {
        if matches!(key, "CapEff" | "NoNewPrivs") {
            identity[key] = json!(value.trim());
        }
    }
    if OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open("/root-write-probe")
        .and_then(|mut file| file.write_all(b"unexpected writable root"))
        .is_ok()
    {
        bail!("container root is writable");
    }
    tempfile::Builder::new()
        .prefix(".identity-probe-")
        .tempfile_in(DATA)?
        .close()?;
    let mut stdout = io::stdout().lock();
    serde_json::to_writer(&mut stdout, &identity)?;
    writeln!(stdout)?;
    Ok(())
}

fn use_cache(operation: fn(&Connection, i32, i64) -> Result<()>) -> Result<()> {
    let now = Local::now();
    let deadline = Instant::now() + DB_TIMEOUT;
    let mut db = Connection::open(Path::new(DATA).join("cache.db"))?;
    db.busy_timeout(DB_TIMEOUT)?;
    db.progress_handler(1_000, Some(move || Instant::now() >= deadline))?;
    db.pragma_update(None, "journal_mode", "WAL")?;
    operation(&db, now.year(), now.timestamp())?;
    db.close().map_err(|(_, error)| error)?;
    Ok(())
}

fn seed(db: &Connection, year: i32, now: i64) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS year_cache (
            year INTEGER NOT NULL PRIMARY KEY, data BLOB NOT NULL,
            fetched_at INTEGER NOT NULL, last_hit INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS seen_mappings (
            tvdb_id INTEGER NOT NULL, anilist_id INTEGER NOT NULL, title TEXT NOT NULL,
            season TEXT NOT NULL, year INTEGER NOT NULL, first_seen_at INTEGER NOT NULL,
            starts_at TEXT NOT NULL DEFAULT '', PRIMARY KEY (tvdb_id, season, year)
        )",
    )?;
    db.execute(
        "INSERT INTO year_cache (year, data, fetched_at, last_hit)
            VALUES (?1, ?2, ?3, ?3), (?4, ?5, ?3, ?3)
            ON CONFLICT(year) DO UPDATE SET data = excluded.data, fetched_at = excluded.fetched_at,
            last_hit = CASE WHEN year_cache.last_hit > 0 THEN year_cache.last_hit ELSE year_cache.fetched_at END",
        params![year, YEAR_DATA, now, year - 1, b"[]".as_slice()],
    )?;
    Ok(())
}

fn check(db: &Connection, year: i32, now: i64) -> Result<()> {
    let (has_fixture, fetched_at): (bool, i64) = db.query_row(
        "SELECT instr(data, 'Rootless fixture') > 0, fetched_at FROM year_cache WHERE year = ?",
        [year],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if now.saturating_sub(fetched_at) >= 24 * 60 * 60 || !has_fixture {
        bail!("persisted year is missing or unusable");
    }
    let count: i64 = db.query_row("SELECT COUNT(*) FROM seen_mappings", [], |row| row.get(0))?;
    if count == 0 {
        bail!("application did not persist mapping discovery in SQLite");
    }
    for name in [
        "anibridge_mappings.json.zst",
        "anibridge_mappings.json.zst.meta.json",
    ] {
        if fs::metadata(Path::new(DATA).join(name))?.len() == 0 {
            bail!("persisted {name} is empty");
        }
    }
    Ok(())
}
