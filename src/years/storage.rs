use super::payload::Record;
use super::sqlite::{BUSY, Pool, busy_failure};
use super::{Work, blocking};
use crate::model::{Discovery, Show, Stats, YearRow};
use anyhow::{Context, Result};
use chrono::{Datelike, Local, Utc};
use rusqlite::types::ValueRef;
use rusqlite::{Error, OptionalExtension, TransactionBehavior, params};
use std::collections::{HashMap, VecDeque};
use std::mem::{size_of, size_of_val};
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::sync::{Mutex as AsyncMutex, Notify, RwLock, Semaphore};
use tokio::time::{Instant, MissedTickBehavior, interval_at};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

const DAY: i64 = 86_400;
const DEBOUNCE: i64 = 300;
const ACCESS_PERIOD: Duration = Duration::from_secs(5);
const ACCESS_BUDGET: Duration = Duration::from_secs(1);
const ACCESS_BUSY: Duration = Duration::from_millis(100);
const DECODED_YEARS: usize = 8;
const DECODED_BYTES: usize = 32 << 20;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS year_cache (
    year INTEGER NOT NULL PRIMARY KEY,
    data BLOB NOT NULL,
    fetched_at INTEGER NOT NULL,
    last_hit INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS seen_mappings (
    tvdb_id INTEGER NOT NULL,
    anilist_id INTEGER NOT NULL,
    title TEXT NOT NULL,
    season TEXT NOT NULL,
    year INTEGER NOT NULL,
    first_seen_at INTEGER NOT NULL,
    starts_at TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (tvdb_id, season, year)
);";

pub(super) struct Store {
    pool: Arc<Pool>,
    state: Arc<Mutex<State>>,
    retention_gate: Arc<RwLock<()>>,
    access_wake: Notify,
    cpu: Arc<Semaphore>,
    workers: TaskTracker,
}

#[derive(Default)]
struct State {
    hits: u64,
    misses: u64,
    last_access: HashMap<i64, i64>,
    pending: HashMap<i64, Pending>,
    decoded: VecDeque<Entry>,
    bytes: usize,
    generation: u64,
    decoders: HashMap<i64, Weak<AsyncMutex<()>>>,
}

struct Pending {
    time: i64,
    failed: bool,
}

struct Entry {
    year: i64,
    raw: Vec<u8>,
    value: Decoded,
    size: usize,
}

#[derive(Clone)]
struct Decoded {
    shows: Arc<[Show]>,
    complete: bool,
}

enum Contents {
    Decoded(Decoded),
    Bytes(Vec<u8>),
}

impl Store {
    pub(super) async fn open(
        path: &Path,
        stop: CancellationToken,
        workers: TaskTracker,
        cpu: Arc<Semaphore>,
    ) -> Result<Arc<Self>> {
        let pool = Pool::new(path.into(), workers.clone());
        let work = Work::new(stop.clone(), None);
        pool.run(&work, BUSY, |conn, _| {
            conn.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))?;
            conn.execute_batch(SCHEMA)?;
            conn.query_row("SELECT COUNT(*) FROM year_cache", [], |row| {
                row.get::<_, i64>(0)
            })
        })
        .await
        .context("initialize SQLite cache")?;
        let checkpoint = pool
            .run(&work, BUSY, |conn, _| {
                let busy: i64 =
                    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
                if busy != 0 {
                    return Err(Error::SqliteFailure(
                        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
                        None,
                    ));
                }
                Ok(())
            })
            .await;
        if let Err(error) = checkpoint {
            work.check()?;
            if busy_failure(&error) {
                return Err(error.context("startup WAL checkpoint"));
            }
            crate::event!("WARN", "SQLite startup checkpoint failed", "cache", "cache_open", "degraded",
                "stage" => "checkpoint", "error" => error.to_string());
        }
        let store = Arc::new(Self {
            pool,
            state: Arc::new(Mutex::new(State::default())),
            retention_gate: Arc::new(RwLock::new(())),
            access_wake: Notify::new(),
            cpu,
            workers: workers.clone(),
        });
        workers.spawn(Arc::clone(&store).run_access(stop));
        Ok(store)
    }

    pub(super) async fn read(
        self: &Arc<Self>,
        year: i64,
        access: bool,
        work: &Work,
    ) -> Result<YearRow> {
        let gate = if access {
            Some(work.wait(self.retention_gate.clone().read_owned()).await?)
        } else {
            None
        };
        let store = Arc::clone(self);
        let query = self
            .pool
            .run(work, BUSY, move |conn, _| {
                let _gate = &gate;
                let generation = store.state.lock().unwrap().generation;
                let value = conn
                    .query_row(
                        "SELECT data, fetched_at, last_hit FROM year_cache WHERE year=?1",
                        [year],
                        |row| {
                            let raw = match row.get_ref(0)? {
                                ValueRef::Blob(bytes) | ValueRef::Text(bytes) => bytes,
                                value => {
                                    return Err(Error::InvalidColumnType(
                                        0,
                                        "data".into(),
                                        value.data_type(),
                                    ));
                                }
                            };
                            let fetched: i64 = row.get(1)?;
                            let last_hit: i64 = row.get(2)?;
                            let now = Local::now();
                            let stale = now.timestamp().saturating_sub(fetched)
                                >= ttl(year, i64::from(now.year()));
                            let mut state = store.state.lock().unwrap();
                            if access {
                                state.hits += 1;
                                if state.record_access(year, last_hit, now.timestamp()) {
                                    store.access_wake.notify_one();
                                }
                            }
                            let contents = state
                                .lookup(year, raw, generation)
                                .map_or_else(|| Contents::Bytes(raw.to_vec()), Contents::Decoded);
                            Ok((contents, stale, generation))
                        },
                    )
                    .optional()?;
                if value.is_none() && access {
                    store.state.lock().unwrap().misses += 1;
                }
                Ok(value)
            })
            .await
            .context("read year cache")?;
        let Some((contents, stale, generation)) = query else {
            return Ok(YearRow::Missing);
        };
        let decoded = match contents {
            Contents::Decoded(decoded) => decoded,
            Contents::Bytes(raw) => {
                let gate = self.state.lock().unwrap().decoder(year);
                let guard = work.wait(gate.lock_owned()).await?;
                if let Some(decoded) = self.state.lock().unwrap().lookup(year, &raw, generation) {
                    return Ok(decoded.row(stale));
                }
                let state = self.state.clone();
                let value = blocking(&self.workers, &self.cpu, work, move |work| {
                    let _guard = guard;
                    let Some(shows) = decode(&raw) else {
                        return Ok(None);
                    };
                    work.check()?;
                    let complete = shows.iter().all(|show| show.country_of_origin.is_some());
                    let size = retained_size(&raw, &shows);
                    let decoded = Decoded { shows, complete };
                    state
                        .lock()
                        .unwrap()
                        .admit(year, raw, &decoded, size, generation);
                    Ok(Some(decoded))
                })
                .await?;
                let Some(decoded) = value else {
                    return Ok(YearRow::Invalid);
                };
                decoded
            }
        };
        Ok(decoded.row(stale))
    }

    pub(super) async fn set(&self, work: &Work, year: i64, data: Vec<u8>) -> Result<()> {
        let state = self.state.clone();
        self.pool.run(work, BUSY, move |conn, _| {
            let now = Utc::now().timestamp();
            conn.execute(
                "INSERT INTO year_cache (year,data,fetched_at,last_hit) VALUES (?1,?2,?3,?3)
                 ON CONFLICT(year) DO UPDATE SET data=excluded.data, fetched_at=excluded.fetched_at,
                 last_hit=CASE WHEN year_cache.last_hit>0 THEN year_cache.last_hit ELSE year_cache.fetched_at END",
                params![year, data, now],
            )?;
            state.lock().unwrap().invalidate_year(year);
            Ok(())
        }).await.context("write year cache")
    }

    pub(super) async fn ready(&self, work: &Work, years: &[i64]) -> Result<bool> {
        let mut years = years.to_vec();
        years.sort_unstable();
        years.dedup();
        self.pool
            .run(work, BUSY, move |conn, _| {
                let tx = conn.transaction()?;
                let ready = if years.is_empty() {
                    tx.query_row("SELECT COUNT(*) FROM year_cache WHERE 0", [], |_| Ok(true))?
                } else {
                    let mut query =
                        tx.prepare("SELECT EXISTS(SELECT 1 FROM year_cache WHERE year=?1)")?;
                    let mut found = true;
                    for &year in &years {
                        if !query.query_row([year], |row| row.get::<_, bool>(0))? {
                            found = false;
                            break;
                        }
                    }
                    found
                };
                tx.commit()?;
                Ok(ready)
            })
            .await
            .context("check year cache readiness")
    }

    pub(super) async fn stats(&self, work: &Work) -> Result<Stats> {
        let state = self.state.clone();
        self.pool
            .run(work, BUSY, move |conn, _| {
                let entries =
                    conn.query_row("SELECT COUNT(*) FROM year_cache", [], |row| row.get(0))?;
                let state = state.lock().unwrap();
                Ok(Stats {
                    entries,
                    hits: state.hits,
                    misses: state.misses,
                })
            })
            .await
            .context("count cached years")
    }

    pub(super) async fn clear(&self, work: &Work) -> Result<()> {
        let gate = work.wait(self.retention_gate.clone().write_owned()).await?;
        let state = self.state.clone();
        self.pool
            .run(work, BUSY, move |conn, _| {
                let _gate = &gate;
                conn.execute("DELETE FROM year_cache", [])?;
                let mut state = state.lock().unwrap();
                state.invalidate_all();
                state.hits = 0;
                state.misses = 0;
                state.pending.clear();
                state.last_access.clear();
                Ok(())
            })
            .await
            .context("clear year cache")
    }

    pub(super) async fn prune(&self, work: &Work) -> Result<usize> {
        let gate = work.wait(self.retention_gate.clone().write_owned()).await?;
        let state = self.state.clone();
        self.pool
            .run(work, BUSY, move |conn, work| {
                let _gate = &gate;
                let cutoff = Utc::now().timestamp() - 14 * DAY;
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                let mut remove = Vec::new();
                {
                    let mut query = tx.prepare(
                        "SELECT year FROM year_cache WHERE
                    CASE WHEN last_hit>0 THEN last_hit ELSE fetched_at END < ?1",
                    )?;
                    let mut rows = query.query([cutoff])?;
                    while let Some(row) = rows.next()? {
                        remove.push(row.get(0)?);
                    }
                }
                let state_guard = state.lock().unwrap();
                remove.retain(|year| {
                    !state_guard
                        .pending
                        .get(year)
                        .is_some_and(|hit| hit.time >= cutoff)
                });
                drop(state_guard);
                if !remove.is_empty() {
                    let mut delete = tx.prepare("DELETE FROM year_cache WHERE year=?1")?;
                    for &year in &remove {
                        work.sql_check()?;
                        delete.execute([year])?;
                    }
                }
                tx.commit()?;
                if !remove.is_empty() {
                    let mut state = state.lock().unwrap();
                    state.invalidate_all();
                    for year in &remove {
                        state.last_access.remove(year);
                        state.pending.remove(year);
                    }
                }
                Ok(remove.len())
            })
            .await
            .context("prune stale cache years")
    }

    pub(super) async fn stale(&self, work: &Work) -> Result<Vec<i64>> {
        self.pool
            .run(work, BUSY, |conn, _| {
                let now = Local::now();
                let current = i64::from(now.year());
                let mut select =
                    conn.prepare("SELECT year, fetched_at FROM year_cache ORDER BY year")?;
                let mut rows = select.query([])?;
                let mut years = Vec::new();
                while let Some(row) = rows.next()? {
                    let year = row.get(0)?;
                    let age = now.timestamp().saturating_sub(row.get(1)?);
                    let ttl = ttl(year, current);
                    if age > ttl || (age == ttl && now.timestamp_subsec_nanos() != 0) {
                        years.push(year);
                    }
                }
                Ok(years)
            })
            .await
            .context("scan stale cache years")
    }

    pub(super) async fn vacuum(&self, work: &Work) -> Result<()> {
        self.pool
            .run(work, BUSY, |conn, _| conn.execute_batch("VACUUM"))
            .await
            .context("vacuum year cache")
    }

    pub(super) async fn discover(
        &self,
        work: &Work,
        year: i64,
        season: &str,
        items: Vec<Discovery>,
    ) -> Result<(Vec<Discovery>, Vec<usize>)> {
        let season = season.to_owned();
        let mut items = Some(items);
        self.pool.run(work, BUSY, move |conn, work| {
            let now = Utc::now().timestamp();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let first = !tx.query_row("SELECT EXISTS(SELECT 1 FROM seen_mappings)", [], |row| row.get::<_, bool>(0))?;
            let mut new = Vec::new();
            {
                let mut insert = tx.prepare(
                    "INSERT INTO seen_mappings (tvdb_id,anilist_id,title,season,year,first_seen_at,starts_at)
                     VALUES (?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(tvdb_id,season,year) DO NOTHING"
                )?;
                for (index, item) in items.as_ref().unwrap().iter().enumerate() {
                    work.sql_check()?;
                    let changed = insert.execute(params![item.tvdb_id, item.anilist_id, item.title, season, year, now, item.starts_at])?;
                    if changed != 0 && !first {
                        new.push(index);
                    }
                }
            }
            tx.commit()?;
            Ok((items.take().unwrap(), new))
        }).await.context("record mapping discovery")
    }

    async fn run_access(self: Arc<Self>, stop: CancellationToken) {
        let mut timer = interval_at(Instant::now() + ACCESS_PERIOD, ACCESS_PERIOD);
        timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                () = stop.cancelled() => break,
                () = self.access_wake.notified() => {},
                _ = timer.tick() => {},
            }
            self.flush_access(stop.clone()).await;
        }
    }

    async fn flush_access(&self, stop: CancellationToken) {
        if self.state.lock().unwrap().pending.is_empty() {
            return;
        }
        let work = Work::new(stop, Some(Instant::now() + ACCESS_BUDGET));
        let result = self.write_access(&work).await;
        if let Err(error) = result
            && !work.stop.is_cancelled()
        {
            let pending = {
                let mut state = self.state.lock().unwrap();
                for hit in state.pending.values_mut() {
                    hit.failed = true;
                }
                state.pending.len()
            };
            crate::event!("WARN", "Cache access updates retained for retry", "cache", "cache_access_update", "degraded",
                "years" => pending, "retry_in_ms" => ACCESS_PERIOD.as_millis() as u64, "error" => format!("{error:#}"));
        }
    }

    async fn write_access(&self, work: &Work) -> Result<()> {
        let gate = work.wait(self.retention_gate.clone().read_owned()).await?;
        let state = self.state.clone();
        self.pool.run(work, ACCESS_BUSY, move |conn, work| {
            let _gate = &gate;
            let mut batch = Vec::new();
            {
                let state = state.lock().unwrap();
                batch.extend(state.pending.iter().map(|(&year, hit)| (year, hit.time, hit.failed)));
            }
            if batch.is_empty() {
                return Ok(());
            }
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            {
                let mut update = tx.prepare("UPDATE year_cache SET last_hit=MAX(last_hit,?2) WHERE year=?1")?;
                for &(year, time, _) in &batch {
                    work.sql_check()?;
                    update.execute(params![year, time])?;
                }
            }
            tx.commit()?;
            {
                let mut state = state.lock().unwrap();
                for &(year, time, _) in &batch {
                    if state.pending.get(&year).is_some_and(|hit| hit.time <= time) {
                        state.pending.remove(&year);
                    }
                }
            }
            for (year, _, recovered) in batch {
                if recovered {
                    crate::event!("INFO", "Cache access update recovered", "cache", "cache_access_update", "succeeded", "year" => year);
                }
            }
            Ok(())
        }).await.context("persist cache access timestamps")
    }

    pub(super) async fn close(&self) -> Result<()> {
        self.flush_access(CancellationToken::new()).await;
        self.pool.close().await?;
        self.state.lock().unwrap().invalidate_all();
        Ok(())
    }
}

impl Decoded {
    fn row(self, stale: bool) -> YearRow {
        YearRow::Ready {
            shows: self.shows,
            stale,
            complete: self.complete,
        }
    }
}

impl State {
    fn record_access(&mut self, year: i64, persisted: i64, now: i64) -> bool {
        let last = self.last_access.entry(year).or_insert(persisted);
        if now.saturating_sub((*last).max(persisted)) < DEBOUNCE {
            return false;
        }
        *last = now;
        let pending = self.pending.entry(year).or_insert(Pending {
            time: now,
            failed: false,
        });
        pending.time = now;
        true
    }

    fn decoder(&mut self, year: i64) -> Arc<AsyncMutex<()>> {
        if let Some(gate) = self.decoders.get(&year).and_then(Weak::upgrade) {
            return gate;
        }
        self.decoders.retain(|_, gate| gate.strong_count() > 0);
        let gate = Arc::new(AsyncMutex::new(()));
        self.decoders.insert(year, Arc::downgrade(&gate));
        gate
    }

    fn lookup(&mut self, year: i64, raw: &[u8], generation: u64) -> Option<Decoded> {
        let index = self.decoded.iter().position(|entry| entry.year == year)?;
        if self.decoded[index].raw == raw {
            let entry = self.decoded.remove(index).unwrap();
            let value = entry.value.clone();
            self.decoded.push_front(entry);
            Some(value)
        } else {
            if self.generation == generation {
                self.bytes -= self.decoded.remove(index).unwrap().size;
            }
            None
        }
    }

    fn admit(&mut self, year: i64, raw: Vec<u8>, decoded: &Decoded, size: usize, generation: u64) {
        if self.generation != generation || size > DECODED_BYTES {
            return;
        }
        self.remove(year);
        while self.decoded.len() >= DECODED_YEARS || self.bytes + size > DECODED_BYTES {
            self.bytes -= self.decoded.pop_back().unwrap().size;
        }
        self.bytes += size;
        self.decoded.push_front(Entry {
            year,
            raw,
            value: decoded.clone(),
            size,
        });
    }

    fn invalidate_year(&mut self, year: i64) {
        self.generation += 1;
        self.remove(year);
    }

    fn remove(&mut self, year: i64) {
        if let Some(index) = self.decoded.iter().position(|entry| entry.year == year) {
            self.bytes -= self.decoded.remove(index).unwrap().size;
        }
    }

    fn invalidate_all(&mut self) {
        self.generation += 1;
        self.decoded.clear();
        self.bytes = 0;
    }
}

fn ttl(year: i64, current: i64) -> i64 {
    if year == current { DAY } else { 7 * DAY }
}

fn decode(raw: &[u8]) -> Option<Arc<[Show]>> {
    let records: Vec<Record<false>> = serde_json::from_slice(raw).ok()?;
    Some(
        records
            .into_iter()
            .map(|record| record.0)
            .collect::<Vec<_>>()
            .into(),
    )
}

fn retained_size(raw: &Vec<u8>, shows: &[Show]) -> usize {
    let mut size = size_of::<Entry>() + raw.capacity() + size_of_val(shows);
    for show in shows {
        size += show.format.capacity() + show.season.capacity();
        size += [
            &show.title.english,
            &show.title.romaji,
            &show.country_of_origin,
        ]
        .into_iter()
        .filter_map(Option::as_ref)
        .map(String::capacity)
        .sum::<usize>();
        size += show.tags.capacity() * size_of::<crate::model::Tag>();
        size += show
            .tags
            .iter()
            .map(|tag| tag.name.capacity())
            .sum::<usize>();
        if let Some(relations) = &show.relations {
            size += relations.edges.capacity() * size_of::<crate::model::Edge>();
            size += relations
                .edges
                .iter()
                .map(|edge| edge.relation_type.capacity())
                .sum::<usize>();
        }
    }
    size
}
