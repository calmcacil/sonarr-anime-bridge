use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    time::Duration,
};

use bytes::Bytes;
use chrono::{DateTime, Datelike, Days, Local, NaiveDate, TimeDelta, TimeZone};
use hyper::{StatusCode, Uri};
use serde::{Serialize, Serializer, ser::SerializeSeq};
use tokio::time::{Instant, timeout_at};

use super::{
    config::{self, Config, YearError},
    http::{App, Reply, RequestLog},
    wire::{self, Query},
};
use crate::{
    event,
    mapping::Snapshot,
    model::{Discovery, Show, YearRow},
};

const FETCH_BUDGET: Duration = Duration::from_secs(90);

pub(super) async fn handle(app: &App, uri: &Uri, log: &mut RequestLog) -> Reply {
    let Ok(query) = Query::parse(uri.query().unwrap_or_default()) else {
        return Reply::plain(StatusCode::BAD_REQUEST, "invalid query encoding");
    };
    if query.repeated_country {
        return Reply::plain(StatusCode::BAD_REQUEST, "country must be specified once");
    }
    let explicit;
    let countries = match query.country.as_deref().map(wire::trim) {
        None => app.cfg.default_countries.as_slice(),
        Some(value) if value.eq_ignore_ascii_case(b"ALL") => &[],
        Some(value) => match config::countries(value) {
            Ok(countries) => {
                explicit = countries;
                &explicit
            }
            Err(error) => {
                return Reply::plain(
                    StatusCode::BAD_REQUEST,
                    format!("invalid country parameter: {error}"),
                );
            }
        },
    };
    let season_value = wire::trim(query.season.as_deref().unwrap_or_default());
    let normalized;
    let season_value = if season_value.is_ascii() {
        season_value
    } else if let Ok(value) = str::from_utf8(season_value) {
        normalized = wire::uppercase(value);
        normalized.as_bytes()
    } else {
        return Reply::plain(StatusCode::BAD_REQUEST, "invalid season parameter");
    };
    let season = match season_value {
        b"" => "ALL",
        value if value.eq_ignore_ascii_case(b"ALL") => "ALL",
        value if value.eq_ignore_ascii_case(b"WINTER") => "WINTER",
        value if value.eq_ignore_ascii_case(b"SPRING") => "SPRING",
        value if value.eq_ignore_ascii_case(b"SUMMER") => "SUMMER",
        value if value.eq_ignore_ascii_case(b"FALL") => "FALL",
        _ => return Reply::plain(StatusCode::BAD_REQUEST, "invalid season parameter"),
    };
    log.season = Some(season);
    let Some(snapshot) = app.mapping.snapshot() else {
        log.reason = Some("resolver_not_loaded");
        return Reply::json(
            StatusCode::SERVICE_UNAVAILABLE,
            Bytes::from_static(br#"{"status":"degraded","reason":"resolver not loaded"}"#),
        );
    };
    let now = Local::now();
    let year = match config::year(
        query.year.as_deref().unwrap_or_default(),
        i64::from(now.year()),
    ) {
        Ok(year) => year,
        Err(YearError::Invalid) => {
            return Reply::plain(StatusCode::BAD_REQUEST, "invalid year parameter");
        }
        Err(YearError::Range { year, min, max }) => {
            return Reply::plain(
                StatusCode::BAD_REQUEST,
                format!("year {year} out of range (must be within {min} to {max})"),
            );
        }
    };
    log.year = Some(year);
    let category = match wire::trim(query.category.as_deref().unwrap_or_default()) {
        b"" | b"series" => "series",
        b"series-new" => "series-new",
        value => {
            return Reply::plain(
                StatusCode::BAD_REQUEST,
                format!(
                    "invalid category: {} (valid values: series, series-new)",
                    wire::quote(value)
                ),
            );
        }
    };
    log.category = Some(category);
    let restricted = !countries.is_empty();
    let deadline = log.started + FETCH_BUDGET;
    let mut row = match read(app, year, deadline).await {
        Ok(row) => row,
        Err(error) => return cache_error(log, year, "cache_read", &error),
    };
    let fetch_trigger = match &row {
        YearRow::Missing => {
            log.cache_state = Some("miss");
            Some("cache_miss")
        }
        YearRow::Invalid => {
            log.cache_state = Some("invalid");
            Some("cache_recovery")
        }
        YearRow::Ready {
            complete: false, ..
        } if restricted => {
            log.cache_state = Some("invalid");
            Some("missing_country_metadata")
        }
        YearRow::Ready { stale, .. } => {
            log.cache_state = Some(if *stale { "stale" } else { "hit" });
            None
        }
    };
    if let Some(trigger) = fetch_trigger {
        event!("DEBUG", "list waiting for year fetch", "http", "list", "waiting", "year" => year, "trigger" => trigger);
        if app
            .years
            .fetch(year, restricted, trigger, deadline)
            .await
            .is_err()
        {
            return unavailable(log, "fetch_failed");
        }
        row = match read(app, year, deadline).await {
            Ok(row) => row,
            Err(error) => return cache_error(log, year, "cache_read", &error),
        };
    }
    let YearRow::Ready {
        shows,
        stale,
        complete,
    } = row
    else {
        return unavailable(log, "cache_unavailable_after_fetch");
    };
    if restricted && !complete {
        return unavailable(log, "cache_unavailable_after_fetch");
    }

    let mut prior = None;
    if season == "WINTER" {
        let prior_year = year - 1;
        let row = match read(app, prior_year, deadline).await {
            Ok(row) => row,
            Err(error) => return cache_error(log, prior_year, "prior_year_read", &error),
        };
        match row {
            YearRow::Ready {
                shows, complete, ..
            } if complete || !restricted => prior = Some(shows),
            _ => {
                if matches!(row, YearRow::Invalid) {
                    event!("WARN", "winter backfill cache payload invalid", "http", "winter_overflow", "degraded",
                        "trigger" => "request", "year" => prior_year, "reason" => "invalid_cache");
                }
                log.winter_backfill = Some(app.years.schedule(prior_year, restricted, true));
            }
        }
    }

    let selection = Selection {
        cfg: &app.cfg,
        countries,
        season,
        year,
        category,
        now,
    };
    let result = selection.process(&shows, prior.as_deref().unwrap_or_default(), &snapshot);
    if stale {
        log.refresh = Some(app.years.schedule(year, false, false));
    }
    log.result_count = Some(result.result_count);
    match wire::json(&result) {
        Ok(body) => {
            if result.result_count != 0 {
                app.years.discover(year, season, || result.discovery());
            }
            Reply::json(StatusCode::OK, body)
        }
        Err(error) => {
            log.stage = Some("encode");
            event!("ERROR", "list response encoding failed", "http", "list", "failed", "stage" => "encode", "error" => error.to_string());
            Reply::internal_error()
        }
    }
}

async fn read(app: &App, year: i64, deadline: Instant) -> anyhow::Result<YearRow> {
    timeout_at(deadline, app.years.read(year)).await?
}

fn cache_error(
    log: &mut RequestLog,
    year: i64,
    stage: &'static str,
    error: &anyhow::Error,
) -> Reply {
    log.stage = Some(stage);
    event!("ERROR", "list cache read failed", "http", "list", "failed", "stage" => stage, "year" => year,
        "error" => error.to_string());
    Reply::internal_error()
}

fn unavailable(log: &mut RequestLog, reason: &'static str) -> Reply {
    log.degraded = true;
    log.reason = Some(reason);
    log.result_count = Some(0);
    Reply::json(StatusCode::OK, Bytes::from_static(b"[]"))
}

#[derive(Serialize)]
struct Entry<'a> {
    #[serde(rename = "tvdbId")]
    tvdb_id: i64,
    title: &'a str,
}

struct Resolved<'a> {
    tvdb_id: i64,
    title: Cow<'a, str>,
}

struct Processed<'a> {
    survivors: Vec<&'a Show>,
    resolved: HashMap<i64, Option<Resolved<'a>>>,
    result_count: usize,
}

impl Processed<'_> {
    fn mapped(&self) -> impl Iterator<Item = (&Show, &Resolved<'_>)> {
        self.survivors
            .iter()
            .filter_map(|&show| self.resolved[&show.id].as_ref().map(|entry| (show, entry)))
    }

    fn discovery(&self) -> Vec<Discovery> {
        let mut seen = HashSet::new();
        self.mapped()
            .filter(|&(_, entry)| seen.insert(entry.tvdb_id))
            .map(|(show, entry)| Discovery {
                tvdb_id: entry.tvdb_id,
                anilist_id: show.id,
                title: entry.title.to_string(),
                starts_at: starts_at(show),
            })
            .collect()
    }
}

impl Serialize for Processed<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.result_count))?;
        for (_, resolved) in self.mapped() {
            seq.serialize_element(&Entry {
                tvdb_id: resolved.tvdb_id,
                title: &resolved.title,
            })?;
        }
        seq.end()
    }
}

struct Selection<'a> {
    cfg: &'a Config,
    countries: &'a [String],
    season: &'static str,
    year: i64,
    category: &'static str,
    now: DateTime<Local>,
}

impl Selection<'_> {
    fn process<'a>(
        &self,
        primary: &'a [Show],
        prior: &'a [Show],
        snapshot: &Snapshot,
    ) -> Processed<'a> {
        let start = tokio::time::Instant::now();
        let future_month = self.cfg.filter_future.then(|| horizon_month(self.now));
        let mut counters = Counters::default();
        let mut survivors: Vec<&Show> = Vec::new();
        let mut overflow = prior
            .iter()
            .filter(|show| show.start_date.month == Some(12) && in_season(show, "WINTER"))
            .peekable();
        let mut seen = if overflow.peek().is_some() {
            primary.iter().map(|show| show.id).collect::<HashSet<_>>()
        } else {
            HashSet::new()
        };
        let input = primary
            .iter()
            .chain(overflow.filter(|show| seen.insert(show.id)));
        for show in input {
            counters.after_winter += 1;
            if !in_season(show, self.season) {
                continue;
            }
            counters.after_season += 1;
            if !self.countries.is_empty()
                && !show
                    .country_of_origin
                    .as_ref()
                    .is_some_and(|origin| self.countries.contains(origin))
            {
                counters.country += 1;
                continue;
            }
            if !self.cfg.include_types.contains(&show.format) {
                continue;
            }
            counters.after_format += 1;
            if show.duration.is_some_and(|duration| duration <= 10) {
                counters.duration += 1;
                continue;
            }
            if self.cfg.exclude_tags.iter().any(|exclude| {
                show.tags
                    .iter()
                    .any(|tag| wire::fold_equal(exclude, &tag.name))
            }) {
                counters.tags += 1;
                continue;
            }
            if future_month.is_some_and(|limit| is_future(show, limit)) {
                counters.future += 1;
                continue;
            }
            if self.category == "series-new"
                && show.relations.as_ref().is_some_and(|relations| {
                    relations
                        .edges
                        .iter()
                        .any(|edge| matches!(edge.relation_type.as_str(), "PREQUEL" | "PARENT"))
                })
            {
                counters.first_season += 1;
                continue;
            }
            survivors.push(show);
        }

        // Resolve only the last surviving occurrence, retaining misses as well.
        let mut resolved = HashMap::new();
        for show in survivors.iter().rev() {
            resolved.entry(show.id).or_insert_with(|| {
                let tvdb_id = snapshot.resolve(show.id_mal, show.id);
                let result = tvdb_id.map(|tvdb_id| Resolved { tvdb_id, title: title(show) });
                event!("DEBUG", "resolved AniList show", "resolver", "show_resolution", if result.is_some() { "succeeded" } else { "skipped" },
                    "trigger" => "request", "anilist" => show.id, "mal" => show.id_mal, "tvdb" => tvdb_id,
                    "title" => result.as_ref().map(|r| r.title.as_ref()));
                result
            });
        }
        let result_count = survivors
            .iter()
            .filter(|show| resolved[&show.id].is_some())
            .count();
        event!("DEBUG", "processed filters", "filter", "show_process", "succeeded", "trigger" => "request",
            "resolver_loaded" => true, "year" => self.year, "season" => self.season, "category" => self.category,
            "input" => primary.len(), "after_winter_overflow" => counters.after_winter, "after_season" => counters.after_season,
            "after_format" => counters.after_format, "skipped_country" => counters.country, "skipped_duration" => counters.duration,
            "skipped_tags" => counters.tags, "skipped_future" => counters.future, "skipped_first_season" => counters.first_season,
            "resolved" => result_count, "unresolved" => survivors.len() - result_count, "duration_ms" => start.elapsed().as_millis());
        Processed {
            survivors,
            resolved,
            result_count,
        }
    }
}

#[derive(Default)]
struct Counters {
    after_winter: usize,
    after_season: usize,
    after_format: usize,
    country: usize,
    duration: usize,
    tags: usize,
    future: usize,
    first_season: usize,
}

fn in_season(show: &Show, season: &str) -> bool {
    if season == "ALL" {
        return true;
    }
    if !show.season.is_empty() {
        return show.season == season;
    }
    match show.start_date.month {
        Some(12 | 1..=3) => season == "WINTER",
        Some(4..=6) => season == "SPRING",
        Some(7..=9) => season == "SUMMER",
        Some(10..=11) => season == "FALL",
        _ => false,
    }
}

fn horizon_month(now: DateTime<Local>) -> i128 {
    let month = now.month0() + 3;
    let first = NaiveDate::from_ymd_opt(now.year() + (month / 12) as i32, month % 12 + 1, 1)
        .expect("local month");
    let wall = first
        .checked_add_days(Days::new(u64::from(now.day0())))
        .expect("local calendar rollover")
        .and_time(now.time());
    // Resolve the local wall time with Go's offset lookup. This matters across
    // time-zone transitions and preserves overflow instead of clamping the day.
    let offset = |wall| {
        TimeDelta::seconds(i64::from(
            Local.offset_from_utc_datetime(&wall).local_minus_utc(),
        ))
    };
    let utc = wall - offset(wall - offset(wall));
    i128::from(utc.year()) * 12 + i128::from(utc.month0())
}

fn is_future(show: &Show, horizon_month: i128) -> bool {
    let (Some(year), Some(month)) = (show.start_date.year, show.start_date.month) else {
        return false;
    };
    i128::from(year) * 12 + i128::from(month) - 1 > horizon_month
}

fn title(show: &Show) -> Cow<'_, str> {
    show.title
        .english
        .as_deref()
        .filter(|title| !title.is_empty())
        .or_else(|| {
            show.title
                .romaji
                .as_deref()
                .filter(|title| !title.is_empty())
        })
        .map_or_else(|| Cow::Owned(format!("Anime #{}", show.id)), Cow::Borrowed)
}

fn starts_at(show: &Show) -> String {
    match (
        show.start_date.day,
        show.start_date.month,
        show.start_date.year,
    ) {
        (Some(day), Some(month), Some(year)) => format!("{day:02}.{month:02}.{:02}", year % 100),
        _ => String::new(),
    }
}
