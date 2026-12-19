mod mapping;
mod model;
mod surface;
mod years;

use anyhow::{Context, Result, bail};
use mapping::Mapping;
use socket2::{Domain, Socket, Type};
use std::{io::Write, path::Path, process::ExitCode, sync::Arc, time::Duration};
use surface::Config;
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
    time::{Instant, timeout},
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use years::Years;

const VERSION: &str = match option_env!("BRIDGE_VERSION") {
    Some(version) => version,
    None => "dev",
};

fn main() -> ExitCode {
    std::panic::set_hook(Box::new(|info| {
        event!("ERROR", "unexpected panic", "system", "service", "failed",
            "location" => info.location().map(|location| location.to_string()));
    }));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(8)
        .enable_all()
        .build();
    let result = runtime.context("initialize runtime").and_then(|rt| {
        let result = rt.block_on(run());
        rt.shutdown_timeout(Duration::from_secs(1));
        result
    });
    match result {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            event!("ERROR", "bridge stopped with an error", "system", "service", "failed", "error" => format!("{error:#}"));
            ExitCode::FAILURE
        }
    }
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn sync_and_close(file: std::fs::File) -> Result<()> {
    use std::os::fd::IntoRawFd;
    file.sync_all().context("sync temporary file")?;
    // SAFETY: transfer sole ownership. Linux releases the descriptor even on
    // failure, so retrying close could affect another thread's file.
    if unsafe { libc::close(file.into_raw_fd()) } != 0 {
        return Err(std::io::Error::last_os_error()).context("close temporary file");
    }
    Ok(())
}

fn probe(parent: &Path) -> Result<()> {
    for entry in std::fs::read_dir(parent)? {
        entry?;
    }
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(b"probe")?;
    let (file, path) = file.into_parts();
    sync_and_close(file)?;
    path.close()?;
    Ok(())
}

async fn run() -> Result<u8> {
    if let Some(code) = surface::cli(VERSION).await {
        return Ok(code);
    }
    let start = Instant::now();
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    // Linux PID 1 ignores signals with default dispositions, including external ABRT.
    let mut abort = signal(SignalKind::from_raw(libc::SIGABRT))?;
    let stop = CancellationToken::new();
    let signal_stop = stop.clone();
    tokio::spawn(async move {
        tokio::select! {
            _ = interrupt.recv() => (),
            _ = terminate.recv() => (),
            _ = abort.recv() => std::process::abort(),
        }
        signal_stop.cancel();
    });
    let cfg = Arc::new(surface::configure()?);
    event!("INFO", "starting bridge", "system", "startup", "started", "version" => VERSION, "port" => cfg.port, "prewarm_years" => cfg.prewarm_years);
    let cache_dir = parent(&cfg.cache_db_path);
    let mapping_dir = parent(&cfg.mapping_path);
    if cfg.cache_db_path != Path::new(":memory:") && cache_dir != mapping_dir {
        probe(cache_dir).with_context(|| {
            format!(
                "CACHE_DB_PATH directory {} must be readable and writable",
                cache_dir.display()
            )
        })?;
    }
    probe(mapping_dir).with_context(|| {
        format!(
            "MAPPING_PATH directory {} must be readable and writable",
            mapping_dir.display()
        )
    })?;
    let workers = TaskTracker::new();
    let opened = Instant::now();
    event!(
        "INFO",
        "opening year cache",
        "cache",
        "cache_open",
        "started"
    );
    let years = match Years::open(&cfg.cache_db_path, stop.clone(), workers.clone()).await {
        Ok(years) => years,
        Err(error)
            if matches!(
                error.downcast_ref::<years::Interrupted>(),
                Some(years::Interrupted::Canceled)
            ) =>
        {
            event!("INFO", "bridge stopped", "system", "shutdown", "succeeded", "stage" => "cache_open");
            return Ok(0);
        }
        Err(error) => return Err(error.context("open cache")),
    };
    event!("INFO", "year cache opened", "cache", "cache_open", "succeeded", "duration_ms" => opened.elapsed().as_millis());
    let served = serve(cfg, years.clone(), &stop, &workers, start).await;
    stop.cancel();
    workers.close();
    let deadline = Instant::now() + Duration::from_secs(5);
    let drained = tokio::time::timeout_at(deadline, workers.wait())
        .await
        .context("worker shutdown");
    let closed = tokio::time::timeout_at(deadline, years.close())
        .await
        .context("cache close deadline")
        .and_then(|result| result.context("close cache"));
    match &closed {
        Ok(()) => event!(
            "INFO",
            "year cache closed",
            "cache",
            "cache_close",
            "succeeded"
        ),
        Err(error) => {
            event!("ERROR", "year cache close failed", "cache", "cache_close", "failed", "error" => format!("{error:#}"))
        }
    }
    let shutdown = served?;
    drained?;
    closed?;
    event!("INFO", "bridge stopped", "system", "shutdown", "succeeded", "duration_ms" => shutdown.elapsed().as_millis());
    Ok(0)
}

fn listen(port: u16) -> std::io::Result<TcpListener> {
    let (socket, address) = match Socket::new(Domain::IPV6, Type::STREAM, None) {
        Ok(socket) => {
            socket.set_only_v6(false)?;
            (
                socket,
                std::net::IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED),
            )
        }
        Err(e) if e.raw_os_error() == Some(libc::EAFNOSUPPORT) => (
            Socket::new(Domain::IPV4, Type::STREAM, None)?,
            std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED),
        ),
        Err(error) => return Err(error),
    };
    socket.set_reuse_address(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&std::net::SocketAddr::new(address, port).into())?;
    socket.listen(libc::SOMAXCONN)?;
    TcpListener::from_std(socket.into())
}

async fn serve(
    cfg: Arc<Config>,
    years: Arc<Years>,
    stop: &CancellationToken,
    workers: &TaskTracker,
    start: Instant,
) -> Result<Instant> {
    let mapping = Arc::new(Mapping::new(
        cfg.mapping_path.clone(),
        cfg.mapping_url.clone(),
        cfg.insecure,
        stop.clone(),
    ));
    if let Err(error) = mapping.load().await {
        event!("WARN", "initial mapping unavailable", "resolver", "mapping_load", "failed", "error" => error.to_string());
    }
    if stop.is_cancelled() {
        return Ok(Instant::now());
    }
    let listener = listen(cfg.port).with_context(|| format!("listen on :{}", cfg.port))?;
    let loaded = mapping.snapshot().is_some();
    event!("INFO", "HTTP listener ready", "http", "http_listen", "succeeded", "addr" => listener.local_addr()?.to_string(), "duration_ms" => start.elapsed().as_millis(), "resolver_loaded" => loaded);
    event!("INFO", "bridge startup completed", "system", "startup", if loaded { "succeeded" } else { "degraded" }, "duration_ms" => start.elapsed().as_millis(), "resolver_loaded" => loaded);
    let maintenance = years.clone();
    workers.spawn(async move { maintenance.maintain().await });
    let refresh = mapping.clone();
    workers.spawn(async move { refresh.maintain().await });
    let force = CancellationToken::new();
    let mut http = tokio::spawn(surface::serve(
        listener,
        cfg.clone(),
        years.clone(),
        mapping,
        stop.clone(),
        force.clone(),
    ));
    let mut prewarm = tokio::spawn(async move { years.prewarm(&cfg.prewarm_years).await });
    let result = tokio::select! {
        _ = stop.cancelled() => None,
        result = &mut http => { stop.cancel(); Some(result) },
    };
    let shutdown = Instant::now();
    event!("INFO", "stopping bridge", "system", "shutdown", "started");
    let warmed = timeout(Duration::from_secs(5), &mut prewarm).await;
    if warmed.is_err() {
        prewarm.abort();
    }
    match result {
        Some(result) => result??,
        None => match timeout(Duration::from_secs(10), &mut http).await {
            Ok(result) => result??,
            Err(_) => {
                force.cancel();
                http.abort();
                let _ = http.await;
                bail!("HTTP drain timed out");
            }
        },
    }
    warmed.context("prewarm shutdown")??;
    Ok(shutdown)
}
