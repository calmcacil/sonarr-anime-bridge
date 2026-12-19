use std::{convert::Infallible, panic::AssertUnwindSafe, sync::Arc};

use anyhow::{Context, Result, bail};
use bytes::Bytes;
use futures_util::FutureExt;
use http_body_util::Full;
use hyper::{
    Method, Request, Response, StatusCode, Version,
    body::{Body, Incoming},
    header::{self, HeaderValue},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use serde::Serialize;
use serde_json::{Map, Value};
use tokio::{
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::Instant,
};
use tokio_util::sync::CancellationToken;

use super::{
    config::Config,
    list,
    transport::{ConnectionIo, HeaderTimer, READ_TIMEOUT},
    wire,
};
use crate::{
    event,
    mapping::Mapping,
    model::{self, Schedule},
    years::Years,
};

pub(super) struct App {
    pub cfg: Arc<Config>,
    pub years: Arc<Years>,
    pub mapping: Arc<Mapping>,
}

pub async fn serve(
    listener: TcpListener,
    cfg: Arc<Config>,
    years: Arc<Years>,
    mapping: Arc<Mapping>,
    stop: CancellationToken,
    force: CancellationToken,
) -> Result<()> {
    let app = Arc::new(App {
        cfg,
        years,
        mapping,
    });
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            _ = force.cancelled() => {
                connections.shutdown().await;
                bail!("HTTP drain deadline expired");
            }
            _ = stop.cancelled() => break,
            Some(joined) = connections.join_next() => joined.context("HTTP connection task failed")?,
            accepted = listener.accept() => {
                let (stream, _) = accepted.context("accept HTTP connection")?;
                connections.spawn(connection(stream, app.clone(), stop.clone()));
            }
        }
    }
    drop(listener);
    while !connections.is_empty() {
        tokio::select! {
            biased;
            _ = force.cancelled() => {
                connections.shutdown().await;
                bail!("HTTP drain deadline expired");
            }
            Some(joined) = connections.join_next() => joined.context("HTTP connection task failed")?,
        }
    }
    Ok(())
}

async fn connection(stream: TcpStream, app: Arc<App>, stop: CancellationToken) {
    let (io, state) = ConnectionIo::new(stream);
    let header_timer = HeaderTimer(state.clone());
    let service = service_fn(move |request: Request<Incoming>| {
        let app = app.clone();
        let state = state.clone();
        async move {
            let started = Instant::now();
            state
                .lock()
                .expect("HTTP state lock")
                .begin(started, !request.body().is_end_stream());
            let mut guard = InFlight(Some(RequestLog::new(request.method().clone(), started)));
            let log = guard.0.as_mut().expect("in-flight request log");
            let reply = match AssertUnwindSafe(dispatch(&app, &request, log))
                .catch_unwind()
                .await
            {
                Ok(reply) => reply,
                Err(_) => {
                    log.panic();
                    Reply::empty(StatusCode::INTERNAL_SERVER_ERROR)
                }
            };
            log.status = reply.response.status();
            let response = reply.finish(request.method(), request.version());
            state.lock().expect("HTTP state lock").response = guard.0.take();
            Ok::<_, Infallible>(response)
        }
    });
    let conn = http1::Builder::new()
        .timer(header_timer)
        .header_read_timeout(READ_TIMEOUT)
        .title_case_headers(true)
        .serve_connection(TokioIo::new(io), service);
    tokio::pin!(conn);
    let result = tokio::select! {
        biased;
        result = &mut conn => result,
        _ = stop.cancelled() => {
            conn.as_mut().graceful_shutdown();
            conn.await
        }
    };
    if let Err(error) = result {
        event!("DEBUG", "HTTP connection ended", "http", "connection", "failed", "error" => error.to_string());
    }
}

async fn dispatch(app: &App, request: &Request<Incoming>, log: &mut RequestLog) -> Reply {
    let method = request.method();
    let uri = request.uri();
    let path = uri.path();
    if path == "*" {
        if method == Method::OPTIONS {
            return Reply::empty(StatusCode::OK);
        }
        return Reply::empty(StatusCode::BAD_REQUEST);
    }
    if wire::validate_escapes(path.as_bytes()).is_err() {
        return Reply::plain(StatusCode::BAD_REQUEST, "400 Bad Request");
    }
    if method != Method::CONNECT
        && let Some(path) = clean_path(path)
    {
        log.route = Route::parse(&path);
        return redirect(path, uri.query(), method);
    }
    let route = Route::parse(path);
    log.route = route;
    let allow = match route {
        Route::List | Route::Health | Route::Stats
            if !matches!(*method, Method::GET | Method::HEAD) =>
        {
            Some("GET, HEAD")
        }
        Route::Clear if method != Method::POST => Some("POST"),
        _ => None,
    };
    if let Some(allow) = allow {
        let mut reply = Reply::plain(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
        reply
            .response
            .headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static(allow));
        return reply;
    }
    if matches!(route, Route::Stats | Route::Clear) && !authorized(app, request) {
        return Reply::plain(StatusCode::NOT_FOUND, "not found");
    }
    match route {
        Route::List => list::handle(app, uri, log).await,
        Route::Health => health(app, log).await,
        Route::Stats => stats(app, log).await,
        Route::Clear => clear(app, log).await,
        Route::Unknown => Reply::plain(StatusCode::NOT_FOUND, "404 page not found"),
    }
}

#[derive(Clone, Copy)]
enum Route {
    List,
    Health,
    Stats,
    Clear,
    Unknown,
}

impl Route {
    fn parse(path: &str) -> Self {
        let Some(path) = path.strip_prefix('/') else {
            return Self::Unknown;
        };
        if let Some((left, right)) = path.split_once('/') {
            if segment_is(left, b"cache") {
                if segment_is(right, b"stats") {
                    return Self::Stats;
                }
                if segment_is(right, b"clear") {
                    return Self::Clear;
                }
            }
        } else {
            if segment_is(path, b"list") {
                return Self::List;
            }
            if segment_is(path, b"health") {
                return Self::Health;
            }
        }
        Self::Unknown
    }

    fn name(self) -> &'static str {
        match self {
            Self::List => "/list",
            Self::Health => "/health",
            Self::Stats => "/cache/stats",
            Self::Clear => "/cache/clear",
            Self::Unknown => "unknown",
        }
    }
}

fn segment_is(path: &str, segment: &[u8]) -> bool {
    wire::decode(path.as_bytes(), false).is_ok_and(|decoded| decoded.as_ref() == segment)
}

fn clean_path(path: &str) -> Option<String> {
    if path.starts_with('/')
        && !path.contains("//")
        && !path.split('/').any(|p| matches!(p, "." | ".."))
    {
        return None;
    }
    let mut cleaned = String::with_capacity(path.len().max(1));
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if let Some(last) = cleaned.rfind('/') {
                    cleaned.truncate(last);
                }
            }
            part => {
                cleaned.push('/');
                cleaned.push_str(part);
            }
        }
    }
    if cleaned.is_empty() || path.ends_with('/') {
        cleaned.push('/');
    }
    Some(cleaned)
}

fn redirect(mut target: String, query: Option<&str>, method: &Method) -> Reply {
    if let Some(query) = query.filter(|s| !s.is_empty()) {
        target.push('?');
        target.push_str(query);
    }
    let Ok(location) = HeaderValue::from_str(&target) else {
        return Reply::plain(StatusCode::BAD_REQUEST, "400 Bad Request");
    };
    let mut reply = if method == Method::GET {
        let mut body = String::from("<a href=\"");
        for ch in target.chars() {
            match ch {
                '&' => body.push_str("&amp;"),
                '<' => body.push_str("&lt;"),
                '>' => body.push_str("&gt;"),
                '"' => body.push_str("&#34;"),
                '\'' => body.push_str("&#39;"),
                ch => body.push(ch),
            }
        }
        body.push_str("\">Temporary Redirect</a>.\n\n");
        Reply::with_type(
            StatusCode::TEMPORARY_REDIRECT,
            body.into(),
            "text/html; charset=utf-8",
        )
    } else if method == Method::HEAD {
        Reply::with_type(
            StatusCode::TEMPORARY_REDIRECT,
            Bytes::new(),
            "text/html; charset=utf-8",
        )
    } else {
        Reply::empty(StatusCode::TEMPORARY_REDIRECT)
    };
    reply
        .response
        .headers_mut()
        .insert(header::LOCATION, location);
    reply
}

fn authorized(app: &App, request: &Request<Incoming>) -> bool {
    app.cfg.debug_endpoints
        && app.cfg.authorization.as_deref().is_none_or(|expected| {
            request
                .headers()
                .get(header::AUTHORIZATION)
                .is_some_and(|value| value.as_bytes() == expected)
        })
}

#[derive(Serialize)]
struct Check {
    status: &'static str,
}

#[derive(Serialize)]
struct Checks {
    cache: Check,
    resolver: Check,
}

#[derive(Serialize)]
struct Health {
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
    checks: Checks,
}

async fn health(app: &App, log: &mut RequestLog) -> Reply {
    let ready = app.years.ready(&app.cfg.prewarm_years).await;
    let resolver = if app.mapping.snapshot().is_some() {
        "ok"
    } else {
        "degraded"
    };
    let (status, cache, reason, code) = match ready {
        Err(error) => {
            log.stage = Some("cache_read");
            event!("ERROR", "health cache check failed", "http", "health", "failed", "stage" => "cache_read", "error" => error.to_string());
            (
                "unhealthy",
                "unhealthy",
                None,
                StatusCode::SERVICE_UNAVAILABLE,
            )
        }
        Ok(ready) => {
            let cache = if ready { "ok" } else { "warming" };
            if resolver == "ok" {
                ("ok", cache, None, StatusCode::OK)
            } else {
                log.reason = Some("resolver_not_loaded");
                (
                    "degraded",
                    cache,
                    Some("resolver not loaded"),
                    StatusCode::SERVICE_UNAVAILABLE,
                )
            }
        }
    };
    let response = Health {
        status,
        reason,
        checks: Checks {
            cache: Check { status: cache },
            resolver: Check { status: resolver },
        },
    };
    match wire::json(&response) {
        Ok(body) => Reply::json(code, body),
        Err(error) => {
            log.stage = Some("encode");
            event!("ERROR", "health response encoding failed", "http", "health", "failed", "stage" => "encode", "error" => error.to_string());
            Reply::internal_error()
        }
    }
}

async fn stats(app: &App, log: &mut RequestLog) -> Reply {
    let stats = match app.years.stats().await {
        Ok(stats) => stats,
        Err(error) => {
            log.stage = Some("cache_read");
            event!("ERROR", "cache statistics query failed", "http", "cache_stats", "failed", "stage" => "cache_read", "error" => error.to_string());
            return Reply::empty(StatusCode::INTERNAL_SERVER_ERROR);
        }
    };
    match wire::json(&stats) {
        Ok(body) => Reply::json(StatusCode::OK, body),
        Err(error) => {
            log.stage = Some("encode");
            event!("ERROR", "cache statistics encoding failed", "http", "cache_stats", "failed", "stage" => "encode", "error" => error.to_string());
            Reply::empty(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

async fn clear(app: &App, log: &mut RequestLog) -> Reply {
    let start = Instant::now();
    event!("INFO", "clearing year cache", "cache", "cache_clear", "started", "trigger" => "admin");
    if let Err(error) = app.years.clear().await {
        log.stage = Some("cache_clear");
        event!("ERROR", "year cache clear failed", "cache", "cache_clear", "failed", "trigger" => "admin",
            "error" => error.to_string(), "duration_ms" => start.elapsed().as_millis());
        return Reply::empty(StatusCode::INTERNAL_SERVER_ERROR);
    }
    event!("INFO", "year cache cleared", "cache", "cache_clear", "succeeded", "trigger" => "admin", "duration_ms" => start.elapsed().as_millis());
    Reply::json(StatusCode::OK, Bytes::from_static(br#"{"status":"ok"}"#))
}

pub(super) struct Reply {
    response: Response<Full<Bytes>>,
    len: usize,
}

impl Reply {
    fn new(status: StatusCode, body: Bytes) -> Self {
        let len = body.len();
        let mut response = Response::new(Full::new(body));
        *response.status_mut() = status;
        Self { response, len }
    }

    fn with_type(status: StatusCode, body: Bytes, content_type: &'static str) -> Self {
        let mut reply = Self::new(status, body);
        reply
            .response
            .headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
        reply
    }

    pub(super) fn json(status: StatusCode, body: Bytes) -> Self {
        Self::with_type(status, body, "application/json")
    }

    pub(super) fn plain(status: StatusCode, message: impl Into<String>) -> Self {
        let mut message = message.into();
        message.push('\n');
        let mut reply = Self::with_type(status, message.into(), "text/plain; charset=utf-8");
        reply.response.headers_mut().insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        reply
    }

    fn empty(status: StatusCode) -> Self {
        Self::new(status, Bytes::new())
    }

    pub(super) fn internal_error() -> Self {
        Self::plain(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
    }

    fn finish(mut self, method: &Method, version: Version) -> Response<Full<Bytes>> {
        // Go's HTTP server switches to streaming at its 2 KiB response buffer.
        if self.len > 2048 {
            if method == Method::HEAD {
                *self.response.body_mut() = Full::default();
            } else if version == Version::HTTP_11 {
                self.response.headers_mut().insert(
                    header::TRANSFER_ENCODING,
                    HeaderValue::from_static("chunked"),
                );
            }
        }
        self.response
    }
}

pub(super) struct RequestLog {
    method: Method,
    route: Route,
    status: StatusCode,
    pub started: Instant,
    pub season: Option<&'static str>,
    pub year: Option<i64>,
    pub category: Option<&'static str>,
    pub cache_state: Option<&'static str>,
    pub result_count: Option<usize>,
    pub degraded: bool,
    pub reason: Option<&'static str>,
    pub stage: Option<&'static str>,
    pub refresh: Option<Schedule>,
    pub winter_backfill: Option<Schedule>,
}

impl RequestLog {
    fn new(method: Method, started: Instant) -> Self {
        Self {
            method,
            route: Route::Unknown,
            status: StatusCode::OK,
            started,
            season: None,
            year: None,
            category: None,
            cache_state: None,
            result_count: None,
            degraded: false,
            reason: None,
            stage: None,
            refresh: None,
            winter_backfill: None,
        }
    }

    fn panic(&mut self) {
        self.reason = Some("panic");
        event!(
            "ERROR",
            "HTTP handler panic recovered",
            "http",
            "request",
            "failed"
        );
    }

    pub(super) fn emit(self, failure: Option<(&'static str, &'static str)>) {
        let outcome = if failure.is_some() || self.status.as_u16() >= 400 {
            "failed"
        } else if self.degraded {
            "degraded"
        } else {
            "succeeded"
        };
        if outcome == "succeeded"
            && matches!(self.route, Route::Health)
            && self.status == StatusCode::OK
        {
            return;
        }
        let level = if outcome == "succeeded" {
            "INFO"
        } else {
            "WARN"
        };
        if !model::enabled(level) {
            return;
        }
        let mut fields = Map::from_iter([
            ("method".into(), self.method.as_str().into()),
            ("route".into(), self.route.name().into()),
            ("status".into(), self.status.as_u16().into()),
            (
                "duration_ms".into(),
                (self.started.elapsed().as_millis() as u64).into(),
            ),
        ]);
        add(&mut fields, "season", self.season);
        add(&mut fields, "year", self.year);
        add(&mut fields, "category", self.category);
        add(&mut fields, "cache_state", self.cache_state);
        add(&mut fields, "result_count", self.result_count);
        let (reason, stage) = failure.map_or((self.reason, self.stage), |(reason, stage)| {
            (Some(reason), Some(stage))
        });
        add(&mut fields, "reason", reason);
        add(&mut fields, "stage", stage);
        schedule_fields(
            &mut fields,
            self.refresh,
            "refresh_outcome",
            "refresh_scheduled",
        );
        schedule_fields(
            &mut fields,
            self.winter_backfill,
            "winter_backfill_outcome",
            "winter_backfill_scheduled",
        );
        model::emit(
            level,
            "request completed",
            "http",
            "request",
            outcome,
            fields,
        );
    }
}

fn add(fields: &mut Map<String, Value>, key: &str, value: Option<impl Into<Value>>) {
    if let Some(value) = value {
        fields.insert(key.into(), value.into());
    }
}

fn schedule_fields(
    fields: &mut Map<String, Value>,
    attempt: Option<Schedule>,
    outcome: &str,
    flag: &str,
) {
    if let Some(attempt) = attempt {
        fields.insert(outcome.into(), attempt.as_str().into());
        if attempt == Schedule::Scheduled {
            fields.insert(flag.into(), true.into());
        }
    }
}

struct InFlight(Option<RequestLog>);

impl Drop for InFlight {
    fn drop(&mut self) {
        if let Some(log) = self.0.take() {
            log.emit(Some(("request_canceled", "handle")));
        }
    }
}
