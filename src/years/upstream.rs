use super::payload::{Object, Record};
use super::{Work, blocking, elapsed_ms};
use crate::model::Show;
use anyhow::{Result, anyhow, bail};
use bytes::Bytes;
use chrono::Utc;
use rand::Rng;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap};
use reqwest::{Client, Response, StatusCode};
use serde::{Deserialize, de::IgnoredAny};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{Notify, Semaphore};
use tokio::time::{Instant, sleep_until};
use tokio_util::task::TaskTracker;

pub(super) const ENDPOINT: &str = "https://graphql.anilist.co";
const TIMEOUT: Duration = Duration::from_secs(30);
const ATTEMPTS: u32 = 5;
const MAX_WAIT: Duration = Duration::from_secs(120);
const DEFAULT_INTERVAL: Duration = Duration::from_millis(2300);
const MAX_ERROR_BODY: usize = 64 << 10;
const MAX_BODY: usize = 10 << 20;
const LAST_PAGE: i32 = 100;
const BATCH_SIZE: i32 = 4;

const YEAR_QUERY: &str = "query($y: Int, $p0: Int, $p1: Int, $p2: Int, $p3: Int, $perPage: Int) {
 page0: Page(page: $p0, perPage: $perPage) {
  pageInfo { hasNextPage currentPage }
  media(seasonYear: $y, type: ANIME, sort: POPULARITY_DESC) { ...YearMedia }
 }
 page1: Page(page: $p1, perPage: $perPage) {
  pageInfo { hasNextPage currentPage }
  media(seasonYear: $y, type: ANIME, sort: POPULARITY_DESC) { ...YearMedia }
 }
 page2: Page(page: $p2, perPage: $perPage) {
  pageInfo { hasNextPage currentPage }
  media(seasonYear: $y, type: ANIME, sort: POPULARITY_DESC) { ...YearMedia }
 }
 page3: Page(page: $p3, perPage: $perPage) {
  pageInfo { hasNextPage currentPage }
  media(seasonYear: $y, type: ANIME, sort: POPULARITY_DESC) { ...YearMedia }
 }
}
fragment YearMedia on Media {
 id
 idMal
 title { romaji english }
 format
 countryOfOrigin
 duration
 tags { name }
 season
 startDate { year month day }
 relations { edges { relationType } }
}";

pub(super) struct AniList {
    endpoint: &'static str,
    http: Client,
    pace: Mutex<Pace>,
    updated: Notify,
}

struct Pace {
    last: Option<Instant>,
    interval: Duration,
    cooldown: Option<Instant>,
}

#[derive(Deserialize)]
struct Envelope {
    data: Option<Object<Pages>>,
    errors: Option<Vec<IgnoredAny>>,
}

#[derive(Deserialize)]
struct Pages {
    page0: Object<Page>,
    page1: Object<Page>,
    page2: Object<Page>,
    page3: Object<Page>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    page_info: Object<PageInfo>,
    media: Vec<Record<true>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    current_page: i32,
    has_next_page: bool,
}

struct Retry {
    reason: &'static str,
    status: u16,
    retry_after: &'static str,
}

impl AniList {
    pub(super) fn new(endpoint: &'static str) -> Result<Self> {
        let http = Client::builder()
            .user_agent("sonarr-anime-bridge/1.0")
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(TIMEOUT)
            .build()
            .map_err(|_| anyhow!("initialize AniList HTTP client"))?;
        Ok(Self {
            endpoint,
            http,
            pace: Mutex::new(Pace {
                last: None,
                interval: DEFAULT_INTERVAL,
                cooldown: None,
            }),
            updated: Notify::new(),
        })
    }

    pub(super) async fn year(
        &self,
        work: &Work,
        workers: &TaskTracker,
        cpu: &Arc<Semaphore>,
        year: i64,
    ) -> Result<Vec<Show>> {
        let mut shows = Vec::new();
        for page in (1..=LAST_PAGE).step_by(BATCH_SIZE as usize) {
            let started = Instant::now();
            crate::event!("DEBUG", "AniList batch started", "fetch", "year_fetch", "started",
                "stage" => "batch", "year" => year, "batch_start" => page, "batch_end" => page + BATCH_SIZE - 1);
            let body = self.batch(work, year, page).await?;
            let pages = blocking(workers, cpu, work, move |work| {
                let Object(envelope) =
                    serde_json::from_slice::<Object<Envelope>>(&body).map_err(|error| {
                        anyhow!(
                            "invalid AniList response for page {page} (line {}, column {})",
                            error.line(),
                            error.column()
                        )
                    })?;
                work.check()?;
                if let Some(errors) = envelope.errors
                    && !errors.is_empty()
                {
                    bail!("AniList GraphQL reported {} errors", errors.len());
                }
                envelope
                    .data
                    .map(|Object(pages)| pages)
                    .ok_or_else(|| anyhow!("missing AniList page data"))
            })
            .await?;
            let pages = [pages.page0.0, pages.page1.0, pages.page2.0, pages.page3.0];
            let mut terminal = None;
            for (index, entry) in pages.iter().enumerate() {
                let page_number = page + index as i32;
                let info = &entry.page_info.0;
                if info.current_page != page_number {
                    bail!("mismatched AniList page {page_number}");
                }
                if terminal.is_some() && (info.has_next_page || !entry.media.is_empty()) {
                    bail!("inconsistent terminal AniList page {page_number}");
                }
                if !info.has_next_page && terminal.is_none() {
                    terminal = Some(index);
                }
            }
            let count = terminal.map_or(BATCH_SIZE as usize, |index| index + 1);
            for (index, entry) in pages.into_iter().take(count).enumerate() {
                let number = entry.media.len();
                shows.extend(entry.media.into_iter().map(|record| record.0));
                crate::event!("DEBUG", "AniList page fetched", "fetch", "year_fetch", "completed",
                    "stage" => "page", "year" => year, "page" => page + index as i32, "shows" => number,
                    "total_shows" => shows.len(), "has_next_page" => entry.page_info.0.has_next_page);
            }
            crate::event!("DEBUG", "AniList batch completed", "fetch", "year_fetch", "completed",
                "stage" => "batch", "year" => year, "batch_start" => page, "batch_end" => page + BATCH_SIZE - 1,
                "pages" => count, "duration_ms" => elapsed_ms(started));
            if terminal.is_some() {
                return Ok(shows);
            }
        }
        bail!("AniList still advertises more after page {LAST_PAGE}")
    }

    async fn batch(&self, work: &Work, year: i64, page: i32) -> Result<Vec<u8>> {
        let payload = serde_json::json!({
            "query": YEAR_QUERY,
            "variables": {"y": year, "p0": page, "p1": page + 1, "p2": page + 2, "p3": page + 3, "perPage": 50}
        });
        let payload = Bytes::from(serde_json::to_vec(&payload)?);
        let mut retry: Option<Retry> = None;
        for attempt in 1..=ATTEMPTS {
            work.check()?;
            let retry_at = retry.take().map(|retry| {
                let base = 1000_u64 << (attempt - 1);
                let quarter = base / 4;
                let millis = rand::thread_rng().gen_range(base - quarter..=base + quarter);
                crate::event!("WARN", "AniList request retry scheduled", "fetch", "year_fetch", "retrying",
                    "year" => year, "page" => page, "attempt" => attempt - 1, "next_attempt" => attempt,
                    "max_attempts" => ATTEMPTS, "reason" => retry.reason, "status" => retry.status,
                    "retry_in_ms" => millis, "retry_after" => retry.retry_after);
                Instant::now() + Duration::from_millis(millis)
            });
            self.admit(work, retry_at).await?;
            crate::event!("DEBUG", "AniList HTTP attempt", "fetch", "year_fetch", "started",
                "stage" => "http", "year" => year, "batch_start" => page, "attempt" => attempt);
            let result = work.wait(self.attempt(payload.clone())).await??;
            match result {
                Ok(body) => {
                    crate::event!("DEBUG", "AniList HTTP batch completed", "fetch", "year_fetch", "completed",
                        "stage" => "http", "year" => year, "batch_start" => page, "http_attempts" => attempt, "retries" => attempt - 1);
                    return Ok(body);
                }
                Err(failed) if attempt == ATTEMPTS => {
                    bail!(
                        "AniList {} after {attempt} attempts (status {})",
                        failed.reason,
                        failed.status
                    );
                }
                Err(failed) => retry = Some(failed),
            }
        }
        unreachable!()
    }

    async fn attempt(&self, payload: Bytes) -> Result<Result<Vec<u8>, Retry>> {
        let response = self
            .http
            .post(self.endpoint)
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json")
            .body(payload)
            .send()
            .await;
        let Ok(mut response) = response else {
            return Ok(Err(Retry {
                reason: "network_error",
                status: 0,
                retry_after: "not_applicable",
            }));
        };
        let status = response.status();
        let retry_after = self.observe(status, response.headers())?;
        if status == StatusCode::TOO_MANY_REQUESTS {
            return Ok(Err(Retry {
                reason: "rate_limited",
                status: status.as_u16(),
                retry_after,
            }));
        }
        if status != StatusCode::OK {
            discard(&mut response).await;
            if status.is_client_error() {
                bail!("AniList HTTP {}", status.as_u16());
            }
            return Ok(Err(Retry {
                reason: "http_error",
                status: status.as_u16(),
                retry_after,
            }));
        }

        let length = response.content_length().unwrap_or(0);
        if length > MAX_BODY as u64 {
            bail!("AniList response exceeds {MAX_BODY} bytes");
        }
        let mut body = Vec::with_capacity(length as usize);
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if chunk.len() > MAX_BODY - body.len() {
                        bail!("AniList response exceeds {MAX_BODY} bytes");
                    }
                    if body.capacity() - body.len() < chunk.len() {
                        let needed = body.len() + chunk.len();
                        let capacity = (body.capacity().saturating_mul(2))
                            .max(needed)
                            .min(MAX_BODY);
                        body.reserve_exact(capacity - body.len());
                    }
                    body.extend_from_slice(&chunk);
                }
                Ok(None) => return Ok(Ok(body)),
                Err(_) => {
                    return Ok(Err(Retry {
                        reason: "network_error",
                        status: status.as_u16(),
                        retry_after,
                    }));
                }
            }
        }
    }

    async fn admit(&self, work: &Work, retry_at: Option<Instant>) -> Result<()> {
        loop {
            work.check()?;
            let updated = self.updated.notified();
            let (ready, reason) = {
                let now = Instant::now();
                let mut state = self.pace.lock().unwrap();
                let ready = state
                    .last
                    .map(|last| last + state.interval)
                    .max(state.cooldown)
                    .max(retry_at);
                match ready {
                    Some(ready) if ready > now => {
                        if ready - now > MAX_WAIT {
                            bail!("AniList admission wait exceeds 120 seconds");
                        }
                        let reason = if state.cooldown.is_some_and(|until| until > now) {
                            "cooldown"
                        } else {
                            "pacing"
                        };
                        (ready, reason)
                    }
                    _ => {
                        state.last = Some(now);
                        return Ok(());
                    }
                }
            };
            crate::event!("DEBUG", "AniList admission waiting", "fetch", "year_fetch", "waiting",
                "stage" => "admission", "reason" => reason,
                "wait_ms" => ready.saturating_duration_since(Instant::now()).as_millis() as u64);
            work.wait(async {
                tokio::select! { () = sleep_until(ready) => {}, () = updated => {} }
            })
            .await?;
        }
    }

    fn observe(&self, status: StatusCode, headers: &HeaderMap) -> Result<&'static str> {
        let mut state = self.pace.lock().unwrap();
        let now = Instant::now();
        if let Some(limit) = number::<i32>(headers, "x-ratelimit-limit").filter(|&n| n > 0) {
            let interval =
                DEFAULT_INTERVAL.max(Duration::from_secs_f64(60.0 / (0.9 * f64::from(limit))));
            if interval != state.interval {
                state.interval = interval;
                self.updated.notify_waiters();
            }
        }
        let limited = status == StatusCode::TOO_MANY_REQUESTS;
        if !limited && number::<i64>(headers, "x-ratelimit-remaining") != Some(0) {
            return Ok("not_applicable");
        }
        let wall = Utc::now();
        let reset = number::<i64>(headers, "x-ratelimit-reset")
            .filter(|&seconds| seconds > wall.timestamp())
            .map(|seconds| {
                bounded_seconds(seconds.saturating_sub(wall.timestamp()))
                    .saturating_sub(Duration::from_nanos(wall.timestamp_subsec_nanos().into()))
            });
        let (retry, retry_after) = if limited {
            match number::<i64>(headers, "retry-after").filter(|&n| n > 0) {
                Some(seconds) => (Some(bounded_seconds(seconds)), "valid"),
                None if headers.contains_key("retry-after") => (None, "invalid"),
                None => (None, "missing"),
            }
        } else {
            (None, "not_applicable")
        };
        let until = now + retry.max(reset).unwrap_or(Duration::from_secs(60));
        if state.cooldown.is_none_or(|known| until > known) {
            state.cooldown = Some(until);
            self.updated.notify_waiters();
        }
        if limited && state.cooldown.is_some_and(|until| until - now > MAX_WAIT) {
            bail!("AniList HTTP 429 cooldown exceeds 120 seconds");
        }
        Ok(retry_after)
    }
}

fn number<T: std::str::FromStr>(headers: &HeaderMap, name: &'static str) -> Option<T> {
    headers.get(name)?.to_str().ok()?.parse().ok()
}

fn bounded_seconds(seconds: i64) -> Duration {
    Duration::from_secs(seconds as u64).min(Duration::from_nanos(i64::MAX as u64))
}

async fn discard(response: &mut Response) {
    let mut left = MAX_ERROR_BODY;
    while left > 0 {
        match response.chunk().await {
            Ok(Some(chunk)) => left = left.saturating_sub(chunk.len()),
            _ => break,
        }
    }
}
