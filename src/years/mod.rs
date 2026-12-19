mod payload;
mod sqlite;
mod storage;
mod upstream;

use crate::model::{Discovery, DiscoverySource, ListEntry, Schedule, Stats, YearRow};
use anyhow::{Context, Result, anyhow, bail};
use bytes::Bytes;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use storage::Store;
use tokio::sync::{Semaphore, watch};
use tokio::time::{Instant, MissedTickBehavior, interval_at, sleep_until};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use upstream::AniList;

const REQUEST_BUDGET: Duration = Duration::from_secs(90);
const OWNER_BUDGET: Duration = Duration::from_secs(120);
const DISCOVERY_BUDGET: Duration = Duration::from_secs(5);
const MAINTENANCE_PERIOD: Duration = Duration::from_secs(10 * 60);
const VACUUM_PERIOD: Duration = Duration::from_secs(24 * 60 * 60);
const COOLDOWN_BASE: Duration = Duration::from_secs(15);
const COOLDOWN_MAX: Duration = Duration::from_secs(5 * 60);
const COOLDOWN_CAPACITY: usize = 256;

pub struct Years {
    store: Arc<Store>,
    upstream: AniList,
    stop: CancellationToken,
    workers: TaskTracker,
    cpu: Arc<Semaphore>,
    discovery: Arc<Semaphore>,
    jobs: Mutex<Jobs>,
}

#[derive(Default)]
struct Jobs {
    inflight: HashMap<i64, watch::Receiver<Option<FetchResult>>>,
    background: HashSet<i64>,
    failures: HashMap<i64, Failure>,
}

#[derive(Clone, Copy)]
struct Failure {
    retry: Instant,
    delay: Duration,
}

#[derive(Clone, Copy)]
enum Source {
    Fetched,
    Cached { complete: bool },
}

type FetchResult = Result<Source, Arc<anyhow::Error>>;

struct Completion {
    years: Arc<Years>,
    year: i64,
    result: watch::Sender<Option<FetchResult>>,
}

impl Completion {
    fn publish(&self, result: FetchResult) {
        let mut jobs = self.years.jobs.lock().unwrap();
        jobs.inflight.remove(&self.year);
        self.result.send_replace(Some(result));
    }
}

impl Drop for Completion {
    fn drop(&mut self) {
        if self.result.borrow().is_none() {
            self.publish(Err(Arc::new(Interrupted::Canceled.into())));
        }
    }
}

struct Reservation {
    years: Arc<Years>,
    year: i64,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.years
            .jobs
            .lock()
            .unwrap()
            .background
            .remove(&self.year);
    }
}

#[derive(Clone)]
struct Work {
    stop: CancellationToken,
    deadline: Option<Instant>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Interrupted {
    Canceled,
    Deadline,
}

impl std::fmt::Display for Interrupted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Canceled => "year work canceled",
            Self::Deadline => "year work deadline exceeded",
        })
    }
}

impl std::error::Error for Interrupted {}

impl Work {
    fn new(stop: CancellationToken, deadline: Option<Instant>) -> Self {
        Self { stop, deadline }
    }

    fn child(&self) -> Self {
        Self::new(self.stop.child_token(), self.deadline)
    }

    fn remaining(&self) -> Option<Duration> {
        self.deadline
            .map(|deadline| deadline.saturating_duration_since(Instant::now()))
    }

    fn check(&self) -> Result<()> {
        if self.stop.is_cancelled() {
            Err(Interrupted::Canceled.into())
        } else if self
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            Err(Interrupted::Deadline.into())
        } else {
            Ok(())
        }
    }

    fn sql_check(&self) -> rusqlite::Result<()> {
        self.check().map_err(|_| {
            rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_INTERRUPT),
                None,
            )
        })
    }

    async fn wait<F: Future>(&self, future: F) -> Result<F::Output> {
        self.check()?;
        let timeout = async {
            match self.deadline {
                Some(deadline) => sleep_until(deadline).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            biased;
            () = self.stop.cancelled() => Err(Interrupted::Canceled.into()),
            () = timeout => Err(Interrupted::Deadline.into()),
            value = future => Ok(value),
        }
    }
}

// Expiring at the caller's inherited deadline is a failed attempt, not an
// explicit cancellation. A dropped request before that deadline cancels work.
struct Owner(Work);

impl Drop for Owner {
    fn drop(&mut self) {
        if self
            .0
            .deadline
            .is_none_or(|deadline| Instant::now() < deadline)
        {
            self.0.stop.cancel();
        }
    }
}

impl Years {
    pub async fn open(
        path: &Path,
        stop: CancellationToken,
        workers: TaskTracker,
    ) -> Result<Arc<Self>> {
        let upstream = AniList::new(upstream::ENDPOINT)?;
        let cpu = Arc::new(Semaphore::new(2));
        let store = Store::open(path, stop.clone(), workers.clone(), cpu.clone()).await?;
        Ok(Arc::new(Self {
            store,
            stop,
            workers,
            upstream,
            cpu,
            discovery: Arc::new(Semaphore::new(1)),
            jobs: Mutex::new(Jobs::default()),
        }))
    }

    fn work(&self, deadline: Option<Instant>) -> Work {
        Work::new(self.stop.clone(), deadline)
    }

    pub async fn read(self: &Arc<Self>, year: i64) -> Result<YearRow> {
        self.store.read(year, true, &self.work(None)).await
    }

    pub async fn ready(self: &Arc<Self>, years: &[i64]) -> Result<bool> {
        self.store.ready(&self.work(None), years).await
    }

    pub async fn stats(self: &Arc<Self>) -> Result<Stats> {
        self.store.stats(&self.work(None)).await
    }

    pub async fn clear(self: &Arc<Self>) -> Result<()> {
        self.store.clear(&self.work(None)).await
    }

    pub async fn close(self: &Arc<Self>) -> Result<()> {
        self.store.close().await
    }

    pub async fn fetch(
        self: &Arc<Self>,
        year: i64,
        repair: bool,
        trigger: &'static str,
        deadline: Instant,
    ) -> Result<()> {
        let deadline = deadline.min(Instant::now() + REQUEST_BUDGET);
        self.fetch_for(year, repair, trigger, &self.work(Some(deadline)))
            .await
            .map(|_| ())
    }

    pub fn schedule(self: &Arc<Self>, year: i64, repair: bool, winter: bool) -> Schedule {
        let work = self.work(Some(Instant::now() + REQUEST_BUDGET));
        let mut jobs = self.jobs.lock().unwrap();
        if self.stop.is_cancelled() {
            return Schedule::Rejected;
        }
        if !jobs.background.insert(year) {
            return Schedule::AlreadyPending;
        }
        let reservation = Reservation {
            years: Arc::clone(self),
            year,
        };
        let trigger = if winter {
            "winter_overflow"
        } else {
            "stale_refresh"
        };
        self.workers.spawn(async move {
            let _ = reservation
                .years
                .fetch_for(year, repair, trigger, &work)
                .await;
        });
        Schedule::Scheduled
    }

    async fn fetch_for(
        self: &Arc<Self>,
        year: i64,
        repair: bool,
        trigger: &'static str,
        work: &Work,
    ) -> Result<Source> {
        loop {
            work.check()?;
            let (mut result, _owner) = {
                let mut jobs = self.jobs.lock().unwrap();
                if let Some(working) = jobs.inflight.get(&year) {
                    crate::event!("DEBUG", "Waiting for year fetch", "fetch", "year_fetch", "waiting",
                        "year" => year, "trigger" => trigger, "reason" => "inflight");
                    (working.clone(), None)
                } else {
                    let (send, receive) = watch::channel(None);
                    jobs.inflight.insert(year, receive.clone());
                    let completion = Completion {
                        years: Arc::clone(self),
                        year,
                        result: send,
                    };
                    let now = Instant::now();
                    let owner = work.child();
                    let owner = Work::new(
                        owner.stop,
                        Some(
                            owner
                                .deadline
                                .map_or(now + OWNER_BUDGET, |end| end.min(now + OWNER_BUDGET)),
                        ),
                    );
                    let worker = owner.clone();
                    self.workers.spawn(async move {
                        let result = completion
                            .years
                            .own_fetch(year, repair, trigger, &worker)
                            .await;
                        completion.publish(result.map_err(Arc::new));
                    });
                    (receive, Some(Owner(owner)))
                }
            };
            let waiting = Instant::now();
            let result = work
                .wait(async {
                    result
                        .wait_for(Option::is_some)
                        .await
                        .map(|result| result.as_ref().unwrap().clone())
                })
                .await;
            let source = match result {
                Ok(Ok(result)) => result.map_err(|error| anyhow!(format!("{error:#}")))?,
                Ok(Err(_)) => bail!("year fetch result unavailable"),
                Err(error) => {
                    crate::event!("DEBUG", "Year fetch wait ended", "fetch", "year_fetch", "canceled",
                        "year" => year, "trigger" => trigger, "stage" => "wait", "reason" => error.to_string(), "duration_ms" => elapsed_ms(waiting));
                    return Err(error);
                }
            };
            if !repair || !matches!(source, Source::Cached { complete: false }) {
                return Ok(source);
            }
            // A repair may join an unrestricted fetch that skipped fresh legacy data.
        }
    }

    async fn own_fetch(
        self: &Arc<Self>,
        year: i64,
        repair: bool,
        trigger: &'static str,
        work: &Work,
    ) -> Result<Source> {
        let started = Instant::now();
        let mut stage = "cache_check";
        let mut attempted = false;
        let mut trigger = trigger;
        let result = async {
            match self.store.read(year, false, work).await? {
                YearRow::Ready { stale: false, complete, .. } if !repair || complete => {
                    crate::event!("DEBUG", "Year fetch skipped", "fetch", "year_fetch", "skipped",
                        "year" => year, "trigger" => trigger, "stage" => stage,
                        "reason" => "fresh_cache", "duration_ms" => elapsed_ms(started));
                    return Ok(Source::Cached { complete });
                }
                YearRow::Invalid => {
                    if trigger == "cache_miss" {
                        trigger = "cache_recovery";
                    }
                    crate::event!("WARN", "Invalid cached year; fetching replacement", "fetch", "year_fetch", "degraded",
                        "year" => year, "trigger" => trigger, "stage" => stage, "reason" => "invalid_cache");
                }
                _ => {}
            }
            work.check()?;
            let retry = self.cooldown(year);
            if !retry.is_zero() {
                stage = "cooldown";
                crate::event!("DEBUG", "Year fetch skipped", "fetch", "year_fetch", "skipped",
                    "year" => year, "trigger" => trigger, "stage" => stage, "reason" => "cooldown",
                    "retry_in_ms" => retry.as_millis() as u64, "duration_ms" => elapsed_ms(started));
                bail!("year fetch in cooldown");
            }
            stage = "upstream";
            attempted = true;
            crate::event!("INFO", "Fetching year", "fetch", "year_fetch", "started",
                "year" => year, "trigger" => trigger, "stage" => stage);
            let shows = self.upstream.year(work, &self.workers, &self.cpu, year).await?;
            let count = shows.len();
            stage = "encode";
            let data = blocking(&self.workers, &self.cpu, work, move |_| {
                serde_json::to_vec(&shows).map_err(|_| anyhow!("encode AniList year"))
            }).await?;
            stage = "cache_write";
            self.store.set(work, year, data).await?;
            crate::event!("INFO", "Year cached", "fetch", "year_fetch", "succeeded",
                "year" => year, "trigger" => trigger, "stage" => stage, "shows" => count, "duration_ms" => elapsed_ms(started));
            Ok(Source::Fetched)
        }.await;
        match &result {
            Ok(_) => {
                self.jobs.lock().unwrap().failures.remove(&year);
            }
            Err(error) if stage != "cooldown" => {
                let interruption = error.downcast_ref::<Interrupted>();
                if attempted && !matches!(interruption, Some(Interrupted::Canceled)) {
                    self.jobs.lock().unwrap().record_failure(year);
                }
                let (level, outcome) = match interruption {
                    Some(Interrupted::Canceled) => ("INFO", "canceled"),
                    Some(Interrupted::Deadline) => ("WARN", "canceled"),
                    None => ("WARN", "failed"),
                };
                crate::event!(level, "Year fetch ended", "fetch", "year_fetch", outcome,
                    "year" => year, "trigger" => trigger, "stage" => stage, "error" => error.to_string(),
                    "retry_in_ms" => self.cooldown(year).as_millis() as u64, "duration_ms" => elapsed_ms(started));
            }
            Err(_) => {}
        }
        result
    }

    fn cooldown(&self, year: i64) -> Duration {
        self.jobs
            .lock()
            .unwrap()
            .failures
            .get(&year)
            .map_or(Duration::ZERO, |failure| {
                failure.retry.saturating_duration_since(Instant::now())
            })
    }

    pub fn discover(
        self: &Arc<Self>,
        year: i64,
        season: &'static str,
        body: &Bytes,
        sources: impl FnOnce() -> Vec<DiscoverySource>,
    ) {
        if self.stop.is_cancelled() {
            return;
        }
        let Ok(permit) = self.discovery.clone().try_acquire_owned() else {
            return;
        };
        let started = Instant::now();
        let work = self.work(Some(started + DISCOVERY_BUDGET));
        // Share the serialized titles, not the decoded year snapshots.
        let body = body.clone();
        let sources = sources();
        let store = Arc::clone(&self.store);
        let cpu = Arc::clone(&self.cpu);
        let workers = self.workers.clone();
        self.workers.spawn(async move {
            let mut stage = "prepare";
            let result = async {
                let (permit, items) = blocking(&workers, &cpu, &work, move |work| {
                    prepare_discovery(work, &body, sources).map(|items| (permit, items))
                })
                .await?;
                stage = "record_seen";
                let (items, new) = store.discover(&work, year, season, items).await?;
                Ok((permit, items, new))
            }
            .await;
            match result {
                Ok((_permit, items, new)) if !new.is_empty() => {
                    crate::event!("INFO", "New mappings discovered", "mapping", "mapping_discovery", "succeeded",
                        "trigger" => "request", "year" => year, "season" => season, "count" => new.len(), "duration_ms" => elapsed_ms(started));
                    for index in new {
                        let item = &items[index];
                        crate::event!("DEBUG", "Mapping added", "mapping", "mapping_discovery", "succeeded",
                            "trigger" => "request", "year" => year, "season" => season, "tvdbid" => item.tvdb_id,
                            "title" => item.title, "starts_at" => item.starts_at);
                    }
                }
                Err(error) => {
                    let (level, outcome) = task_failure(&error);
                    crate::event!(level, "Mapping discovery ended", "mapping", "mapping_discovery", outcome,
                        "trigger" => "request", "stage" => stage, "year" => year, "season" => season,
                        "error" => error.to_string(), "duration_ms" => elapsed_ms(started));
                }
                _ => {}
            }
        });
    }

    pub async fn prewarm(self: &Arc<Self>, years: &[i64]) {
        let started = Instant::now();
        crate::event!("INFO", "Prewarming years", "scheduler", "prewarm", "started", "trigger" => "startup", "configured" => years.len());
        let (mut cached, mut fetched, mut failed) = (0, 0, 0);
        for &year in years {
            if self.stop.is_cancelled() {
                break;
            }
            let work = self.work(Some(Instant::now() + OWNER_BUDGET));
            match self.fetch_for(year, false, "prewarm", &work).await {
                Ok(Source::Cached { .. }) => cached += 1,
                Ok(Source::Fetched) => {
                    fetched += 1;
                    if let Err(error) = self.store.read(year, false, &self.work(None)).await {
                        crate::event!("WARN", "Could not hydrate prewarmed year", "scheduler", "prewarm", "degraded",
                            "trigger" => "startup", "stage" => "hydrate", "year" => year, "error" => error.to_string());
                    }
                }
                Err(_) => failed += 1,
            }
        }
        let (level, outcome) = if self.stop.is_cancelled() {
            ("INFO", "canceled")
        } else if failed > 0 {
            ("WARN", "degraded")
        } else {
            ("INFO", "succeeded")
        };
        crate::event!(level, "Prewarm ended", "scheduler", "prewarm", outcome, "trigger" => "startup",
            "configured" => years.len(), "cached" => cached, "fetched" => fetched, "failed" => failed, "duration_ms" => elapsed_ms(started));
    }

    pub async fn maintain(self: &Arc<Self>) {
        let mut timer = interval_at(Instant::now() + MAINTENANCE_PERIOD, MAINTENANCE_PERIOD);
        timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let work = self.work(None);
        let mut last_vacuum = None;
        while work.wait(timer.tick()).await.is_ok() {
            let started = Instant::now();
            crate::event!("DEBUG", "Checking stale cache entries", "scheduler", "cache_prune", "started", "trigger" => "scheduled");
            match self.store.prune(&work).await {
                Ok(count) => {
                    let level = if count == 0 { "DEBUG" } else { "INFO" };
                    crate::event!(level, "Cache prune complete", "scheduler", "cache_prune", "succeeded",
                        "trigger" => "scheduled", "count" => count, "duration_ms" => elapsed_ms(started));
                    if count > 0
                        && last_vacuum.is_none_or(|last: Instant| last.elapsed() >= VACUUM_PERIOD)
                        && work.check().is_ok()
                    {
                        let started = Instant::now();
                        last_vacuum = Some(started);
                        crate::event!("INFO", "Vacuuming cache", "scheduler", "cache_vacuum", "started", "trigger" => "prune");
                        match self.store.vacuum(&work).await {
                            Ok(()) => {
                                crate::event!("INFO", "Cache vacuum complete", "scheduler", "cache_vacuum", "succeeded",
                                "trigger" => "prune", "duration_ms" => elapsed_ms(started))
                            }
                            Err(error) => {
                                log_maintenance_failure("cache_vacuum", "prune", started, &error)
                            }
                        }
                    }
                }
                Err(error) => log_maintenance_failure("cache_prune", "scheduled", started, &error),
            }
            if self.stop.is_cancelled() {
                break;
            }
            let started = Instant::now();
            match self.store.stale(&work).await {
                Ok(years) => {
                    crate::event!("DEBUG", "Stale year scan complete", "scheduler", "stale_year_scan", "succeeded",
                        "trigger" => "scheduled", "count" => years.len(), "duration_ms" => elapsed_ms(started));
                    for year in years {
                        if self.stop.is_cancelled() {
                            break;
                        }
                        let work = self.work(Some(Instant::now() + OWNER_BUDGET));
                        let _ = self.fetch_for(year, false, "stale_refresh", &work).await;
                    }
                }
                Err(error) => {
                    log_maintenance_failure("stale_year_scan", "scheduled", started, &error)
                }
            }
            if self.stop.is_cancelled() {
                break;
            }
            let started = Instant::now();
            match self.stats().await {
                Ok(stats) => {
                    crate::event!("DEBUG", "Cache stats", "scheduler", "cache_stats", "succeeded",
                    "trigger" => "scheduled", "entries" => stats.entries, "hits" => stats.hits, "misses" => stats.misses,
                    "duration_ms" => elapsed_ms(started))
                }
                Err(error) => log_maintenance_failure("cache_stats", "scheduled", started, &error),
            }
        }
    }
}

impl Jobs {
    fn record_failure(&mut self, year: i64) {
        let now = Instant::now();
        let delay = self.failures.get(&year).map_or(COOLDOWN_BASE, |failure| {
            (failure.delay * 2).min(COOLDOWN_MAX)
        });
        self.failures
            .retain(|_, failure| now.saturating_duration_since(failure.retry) <= COOLDOWN_MAX);
        if self.failures.len() >= COOLDOWN_CAPACITY
            && !self.failures.contains_key(&year)
            && let Some((&earliest, _)) = self
                .failures
                .iter()
                .min_by_key(|(_, failure)| failure.retry)
        {
            self.failures.remove(&earliest);
        }
        self.failures.insert(
            year,
            Failure {
                retry: now + delay,
                delay,
            },
        );
    }
}

fn prepare_discovery(
    work: &Work,
    body: &[u8],
    sources: Vec<DiscoverySource>,
) -> Result<Vec<Discovery>> {
    let entries: Vec<ListEntry<'_>> =
        serde_json::from_slice(body).context("decode list response")?;
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    for (entry, source) in entries.into_iter().zip(sources) {
        work.check()?;
        if seen.insert(entry.tvdb_id) {
            items.push(Discovery {
                tvdb_id: entry.tvdb_id,
                anilist_id: source.anilist_id,
                title: entry.title.into_owned(),
                starts_at: source.date.map_or_else(String::new, |[year, month, day]| {
                    format!("{day:02}.{month:02}.{:02}", year % 100)
                }),
            });
        }
    }
    Ok(items)
}

fn task_failure(error: &anyhow::Error) -> (&'static str, &'static str) {
    match error.downcast_ref::<Interrupted>() {
        Some(Interrupted::Canceled) => ("INFO", "canceled"),
        Some(Interrupted::Deadline) => ("WARN", "canceled"),
        None => ("WARN", "failed"),
    }
}

fn log_maintenance_failure(task: &str, trigger: &str, started: Instant, error: &anyhow::Error) {
    let (level, outcome) = task_failure(error);
    crate::event!(level, "Cache maintenance task ended", "scheduler", task, outcome,
        "trigger" => trigger, "error" => format!("{error:#}"), "duration_ms" => elapsed_ms(started));
}

fn elapsed_ms(started: Instant) -> u64 {
    started.elapsed().as_millis() as u64
}

async fn blocking<T, F>(
    workers: &TaskTracker,
    cpu: &Arc<Semaphore>,
    work: &Work,
    task: F,
) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce(&Work) -> Result<T> + Send + 'static,
{
    let permit = work
        .wait(cpu.clone().acquire_owned())
        .await?
        .context("year CPU pool closed")?;
    let job_work = work.child();
    let _cancel = job_work.stop.clone().drop_guard();
    let job = workers.spawn_blocking(move || {
        let _permit = permit;
        job_work.check()?;
        task(&job_work)
    });
    work.wait(job)
        .await?
        .context("year processing worker failed")?
}
