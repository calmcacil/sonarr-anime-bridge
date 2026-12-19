use super::Work;
use anyhow::{Context, Result, anyhow};
use rand::Rng;
use rusqlite::{Connection, Error, ErrorCode, OpenFlags};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio::time::{Instant, sleep};
use tokio_util::task::TaskTracker;

pub(super) const BUSY: Duration = Duration::from_secs(5);
const LIFETIME: Duration = Duration::from_secs(5 * 60);
const ATTEMPTS: usize = 5;

pub(super) struct Pool {
    path: PathBuf,
    memory: bool,
    limit: u32,
    slots: Arc<Semaphore>,
    idle: Mutex<Option<(Instant, Connection)>>,
    workers: TaskTracker,
}

impl Pool {
    pub(super) fn new(path: PathBuf, workers: TaskTracker) -> Arc<Self> {
        let memory = path.as_os_str() == ":memory:";
        let limit = if memory { 1 } else { 5 };
        Arc::new(Self {
            path,
            memory,
            limit,
            slots: Arc::new(Semaphore::new(limit as usize)),
            idle: Mutex::new(None),
            workers,
        })
    }

    fn take(&self) -> rusqlite::Result<(Instant, Connection, bool)> {
        if let Some((opened, connection)) = self.idle.lock().unwrap().take()
            && (self.memory || opened.elapsed() < LIFETIME)
        {
            return Ok((opened, connection, false));
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let connection = Connection::open_with_flags(&self.path, flags)?;
        Ok((Instant::now(), connection, true))
    }

    pub(super) async fn run<T, F>(
        self: &Arc<Self>,
        work: &Work,
        busy: Duration,
        mut operation: F,
    ) -> Result<T>
    where
        T: Send + 'static,
        F: FnMut(&mut Connection, &Work) -> rusqlite::Result<T> + Send + 'static,
    {
        let work = work.child();
        let _cancel = work.stop.clone().drop_guard();
        for attempt in 0..ATTEMPTS {
            let pool = Arc::clone(self);
            // Keep the slot reserved until blocking work ends, even if the
            // caller drops its future.
            let permit = work
                .wait(self.slots.clone().acquire_owned())
                .await?
                .context("SQLite pool closed")?;
            let job_work = work.clone();
            let job = self.workers.spawn_blocking(move || {
                let _permit = permit;
                let result = pool.once(&job_work, busy, &mut operation);
                (operation, result)
            });
            let (again, result) = job.await.context("SQLite worker failed")?;
            operation = again;
            match result {
                Ok(value) => return Ok(value),
                Err(error) => {
                    work.check()?;
                    if !is_busy(&error) || attempt + 1 == ATTEMPTS {
                        if is_busy(&error) {
                            crate::event!("DEBUG", "SQLite busy retries exhausted", "cache", "sqlite_retry", "failed",
                                "attempts" => ATTEMPTS, "error" => describe(&error));
                        }
                        return Err(Failure(error.sqlite_error_code(), describe(&error)).into());
                    }
                    let base = 50_u64 << attempt;
                    let delay =
                        Duration::from_millis(base + rand::thread_rng().gen_range(0..=base / 2));
                    work.wait(sleep(delay)).await?;
                }
            }
        }
        unreachable!()
    }

    fn once<T, F>(&self, work: &Work, busy: Duration, operation: &mut F) -> rusqlite::Result<T>
    where
        F: FnMut(&mut Connection, &Work) -> rusqlite::Result<T>,
    {
        work.sql_check()?;
        let (opened, mut connection, opened_now) = self.take()?;
        // SQLite's built-in timeout cannot observe cancellation while it sleeps.
        // Keep the same per-lock budget while periodically checking the owner.
        let busy_work = work.clone();
        let mut began = std::time::Instant::now();
        connection.busy_handler(Some(move |attempt: i32| {
            if attempt == 0 {
                began = std::time::Instant::now();
            }
            let remaining = busy.saturating_sub(began.elapsed());
            let remaining = busy_work
                .remaining()
                .map_or(remaining, |time| time.min(remaining));
            if remaining.is_zero() || busy_work.stop.is_cancelled() {
                return false;
            }
            let delay = Duration::from_millis(
                [1, 2, 5, 10, 20]
                    .get(attempt as usize)
                    .copied()
                    .unwrap_or(25),
            );
            std::thread::sleep(delay.min(remaining));
            busy_work.check().is_ok() && began.elapsed() < busy
        }))?;
        if opened_now && !self.memory {
            connection.pragma_update(None, "synchronous", "NORMAL")?;
            if let Err(error) = connection.pragma_update(None, "wal_autocheckpoint", 1000) {
                if is_busy(&error) {
                    return Err(error);
                }
                crate::event!("WARN", "SQLite auto-checkpoint configuration failed", "cache", "cache_open", "degraded",
                    "stage" => "wal_autocheckpoint", "error" => describe(&error));
            }
        }
        let progress = work.clone();
        connection.progress_handler(1_000, Some(move || progress.check().is_err()))?;
        let commit = work.clone();
        connection.commit_hook(Some(move || commit.check().is_err()))?;
        let result = operation(&mut connection, work);
        connection.progress_handler(0, None::<fn() -> bool>)?;
        connection.commit_hook(None::<fn() -> bool>)?;
        connection.busy_timeout(BUSY)?;
        let mut idle = self.idle.lock().unwrap();
        if idle.is_none() && (self.memory || opened.elapsed() < LIFETIME) {
            *idle = Some((opened, connection));
        }
        result
    }

    pub(super) async fn close(self: &Arc<Self>) -> Result<()> {
        let _slots = self
            .slots
            .acquire_many(self.limit)
            .await
            .context("SQLite pool closed")?;
        self.slots.close();
        let idle = self.idle.lock().unwrap().take();
        if let Some((_, connection)) = idle {
            tokio::task::spawn_blocking(move || {
                connection
                    .close()
                    .map_err(|(_, error)| anyhow!(describe(&error)))
            })
            .await
            .context("SQLite close worker failed")??;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct Failure(Option<ErrorCode>, String);

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

impl std::error::Error for Failure {}

pub(super) fn busy_failure(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<Failure>()
        .is_some_and(|failure| failure.0 == Some(ErrorCode::DatabaseBusy))
}

fn is_busy(error: &Error) -> bool {
    error.sqlite_error_code() == Some(ErrorCode::DatabaseBusy)
}

pub(super) fn describe(error: &Error) -> String {
    match error {
        Error::SqliteFailure(code, _) => format!("SQLite {:?} ({})", code.code, code.extended_code),
        Error::InvalidColumnType(_, name, ty) => {
            format!("SQLite unexpected type {ty:?} for {name}")
        }
        Error::QueryReturnedNoRows => "SQLite query returned no rows".into(),
        _ => "SQLite operation failed".into(),
    }
}
