use std::{
    env,
    path::{Component, Path, PathBuf},
};

use anyhow::Result;
use chrono::{Datelike, Local};

use super::wire::quote;
use crate::{event, mapping};

const DEFAULT_PORT: u16 = 8080;
const DEFAULT_MAPPING_URL: &str =
    "https://github.com/anibridge/anibridge-mappings/releases/download/v3/mappings.json.zst";
const FORMATS: &[&str] = &["TV", "ONA", "MOVIE", "OVA", "SPECIAL", "TV_SHORT", "MUSIC"];

pub struct Config {
    pub port: u16,
    pub prewarm_years: Vec<i64>,
    pub cache_db_path: PathBuf,
    pub mapping_path: PathBuf,
    pub mapping_url: String,
    pub insecure: bool,
    pub(super) include_types: Vec<String>,
    pub(super) exclude_tags: Vec<String>,
    pub(super) default_countries: Vec<String>,
    pub(super) filter_future: bool,
    pub(super) debug_endpoints: bool,
    pub(super) authorization: Option<Vec<u8>>,
}

pub fn configure() -> Result<Config> {
    let port = port(true);
    let cache_db_path = data_path("CACHE_DB_PATH", "/data/cache.db");
    let mapping_path = data_path("MAPPING_PATH", "/data/anibridge_mappings.json.zst");
    let insecure = env::var_os("ALLOW_INSECURE_MAPPING_URL").is_some_and(|value| value == "1");
    let mapping_url = env_or("MAPPING_URL", DEFAULT_MAPPING_URL);
    let mapping_url = if mapping::allowed(&mapping_url, insecure) {
        mapping_url
    } else {
        event!("WARN", "MAPPING_URL invalid or disallowed; using default", "config", "config_load", "degraded",
            "key" => "MAPPING_URL", "reason" => "invalid_or_disallowed_url");
        DEFAULT_MAPPING_URL.into()
    };
    let prewarm_years = prewarm_years();
    let mut include_types = csv("INCLUDE_TYPES");
    if include_types.is_empty() {
        include_types.extend(["TV".into(), "ONA".into()]);
    }
    for value in &include_types {
        if !FORMATS.contains(&value.as_str()) {
            event!("WARN", "unrecognized include format; this format will match no shows", "config", "config_load", "degraded",
                "key" => "INCLUDE_TYPES", "value" => value, "known_formats" => FORMATS);
        }
    }
    let exclude_tags = csv("EXCLUDE_TAGS");
    let filter_future = boolean("FILTER_FUTURE_ENABLED", true);
    let debug_endpoints = boolean("DEBUG_ENDPOINTS_ENABLED", false);
    let authorization = env::var_os("ADMIN_TOKEN")
        .filter(|value| !value.is_empty())
        .map(|token| {
            let mut value = b"Bearer ".to_vec();
            value.extend_from_slice(token.as_encoded_bytes());
            value
        });
    event!("INFO", "configuration loaded", "config", "config_load", "succeeded",
        "port" => port, "prewarm_years" => prewarm_years, "include_types" => include_types,
        "exclude_tags" => (!exclude_tags.is_empty()).then_some(&exclude_tags),
        "filter_future_enabled" => filter_future, "debug_endpoints_enabled" => debug_endpoints,
        "cache_db_path" => cache_db_path.to_string_lossy(), "mapping_path" => mapping_path.to_string_lossy(),
        "log_level" => env_or("LOG_LEVEL", "info"));
    let raw = env::var_os("DEFAULT_COUNTRIES").unwrap_or_default();
    let raw = super::wire::trim(raw.as_encoded_bytes());
    let default_countries = if raw.is_empty() {
        Vec::new()
    } else {
        match countries(raw) {
            Ok(countries) => {
                event!("INFO", "default countries configured", "config", "config_load", "succeeded",
                    "default_countries" => countries);
                countries
            }
            Err(error) => {
                let error = format!("DEFAULT_COUNTRIES: {error}");
                event!("ERROR", "default countries invalid", "config", "config_load", "failed", "error" => error);
                anyhow::bail!(error);
            }
        }
    };
    Ok(Config {
        port,
        prewarm_years,
        cache_db_path,
        mapping_path,
        mapping_url,
        insecure,
        include_types,
        exclude_tags,
        default_countries,
        filter_future,
        debug_endpoints,
        authorization,
    })
}

pub(super) fn port(log: bool) -> u16 {
    let Some(value) = env::var_os("PORT").filter(|value| !value.is_empty()) else {
        return DEFAULT_PORT;
    };
    let message = match value.to_str().and_then(|value| value.parse::<i64>().ok()) {
        Some(n) => match u16::try_from(n) {
            Ok(n) if n != 0 => return n,
            _ => "PORT out of range; using default",
        },
        None => "integer configuration invalid; using default",
    };
    if log {
        event!("WARN", message, "config", "config_load", "degraded", "key" => "PORT", "default" => DEFAULT_PORT);
    }
    DEFAULT_PORT
}

pub(super) fn parse_bool(value: &[u8]) -> Option<bool> {
    match value {
        b"1" | b"t" | b"T" | b"TRUE" | b"true" | b"True" => Some(true),
        b"0" | b"f" | b"F" | b"FALSE" | b"false" | b"False" => Some(false),
        _ => None,
    }
}

pub(super) fn countries(value: &[u8]) -> Result<Vec<String>, String> {
    let mut countries = Vec::new();
    for code in value.split(|&c| c == b',').map(super::wire::trim) {
        let &[a, b] = code else {
            return Err(country_error(code));
        };
        if !a.is_ascii_alphabetic() || !b.is_ascii_alphabetic() {
            return Err(country_error(code));
        }
        let code = [a.to_ascii_uppercase(), b.to_ascii_uppercase()];
        let code = str::from_utf8(&code).expect("ASCII country code");
        if !countries.iter().any(|old| old == code) {
            countries.push(code.into());
        }
    }
    Ok(countries)
}

fn country_error(code: &[u8]) -> String {
    format!("expected a two-letter country code, got {}", quote(code))
}

pub(super) enum YearError {
    Invalid,
    Range { year: i64, min: i64, max: i64 },
}

pub(super) fn year(value: &[u8], current: i64) -> Result<i64, YearError> {
    if value.is_empty() {
        return Ok(current);
    }
    let year = str::from_utf8(value)
        .ok()
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|&y| y > 0)
        .ok_or(YearError::Invalid)?;
    let (min, max) = (current - 10, current + 10);
    if !(min..=max).contains(&year) {
        return Err(YearError::Range { year, min, max });
    }
    Ok(year)
}

fn prewarm_years() -> Vec<i64> {
    let current = i64::from(Local::now().year());
    let raw = env::var_os("PREWARM_YEARS").unwrap_or_default();
    if raw.is_empty() {
        return vec![current];
    }
    let mut years = Vec::new();
    for value in raw
        .as_encoded_bytes()
        .split(|&c| c == b',')
        .map(super::wire::trim)
        .filter(|s| !s.is_empty())
    {
        match year(value, current) {
            Ok(y) => years.push(y),
            Err(YearError::Invalid) => {
                event!("WARN", "prewarm year invalid; skipping entry", "config", "config_load", "degraded",
                "key" => "PREWARM_YEARS")
            }
            Err(YearError::Range { year, min, max }) => {
                event!("WARN", "prewarm year out of range; skipping entry", "config", "config_load", "degraded",
                "key" => "PREWARM_YEARS", "year" => year, "min" => min, "max" => max)
            }
        }
    }
    if years.is_empty() {
        event!("WARN", "no valid prewarm years; using current year", "config", "config_load", "degraded",
            "key" => "PREWARM_YEARS", "default" => [current]);
        years.push(current);
    }
    years
}

fn env_or(key: &str, fallback: &str) -> String {
    env::var_os(key)
        .filter(|value| !value.is_empty())
        .map_or_else(|| fallback.into(), |s| s.to_string_lossy().into_owned())
}

fn boolean(key: &str, fallback: bool) -> bool {
    if let Some(value) = env::var_os(key).filter(|value| !value.is_empty()) {
        if let Some(value) = parse_bool(value.as_encoded_bytes()) {
            return value;
        }
        event!("WARN", "boolean configuration invalid; using default", "config", "config_load", "degraded",
            "key" => key, "default" => fallback);
    }
    fallback
}

fn csv(key: &str) -> Vec<String> {
    let raw = env::var_os(key).unwrap_or_default();
    raw.to_string_lossy()
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(super::wire::uppercase)
        .collect()
}

fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            part => out.push(part.as_os_str()),
        }
    }
    out
}

fn data_path(key: &str, fallback: &str) -> PathBuf {
    let path = env::var_os(key)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| fallback.into());
    if path == ":memory:" {
        return path.into();
    }
    let raw = path.as_encoded_bytes();
    let path = Path::new(&path);
    let reason =
        if raw.contains(&b'?') || raw.contains(&b'&') || raw.windows(3).any(|w| w == b"://") {
            "path_not_plain"
        } else if !path.is_absolute() {
            "path_not_absolute"
        } else {
            let cleaned = clean(path);
            let temp = env::temp_dir();
            if cleaned.starts_with("/data")
                || (temp.is_absolute() && cleaned.starts_with(clean(&temp)))
            {
                return cleaned;
            }
            "path_outside_allowed_roots"
        };
    event!("WARN", "data path invalid; using default", "config", "config_load", "degraded",
        "key" => key, "default" => fallback, "reason" => reason);
    fallback.into()
}
