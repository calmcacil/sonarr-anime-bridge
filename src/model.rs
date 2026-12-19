use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::sync::{Arc, LazyLock};

fn collection<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Vec<T>, D::Error> {
    Ok(Option::<Vec<T>>::deserialize(d)?.unwrap_or_default())
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Show {
    pub id: i64,
    pub id_mal: Option<i64>,
    pub title: Title,
    pub format: String,
    pub duration: Option<i64>,
    #[serde(deserialize_with = "collection")]
    pub tags: Vec<Tag>,
    pub season: String,
    pub start_date: Date,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relations: Option<Relations>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub country_of_origin: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
pub struct Title {
    pub english: Option<String>,
    pub romaji: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
pub struct Date {
    pub year: Option<i64>,
    pub month: Option<i64>,
    pub day: Option<i64>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Tag {
    pub name: String,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Relations {
    #[serde(deserialize_with = "collection")]
    pub edges: Vec<Edge>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Edge {
    pub relation_type: String,
}

#[derive(Deserialize, Serialize)]
pub struct ListEntry<'a> {
    #[serde(rename = "tvdbId")]
    pub tvdb_id: i64,
    #[serde(borrow)]
    pub title: Cow<'a, str>,
}

pub struct DiscoverySource {
    pub anilist_id: i64,
    pub date: Option<[i64; 3]>,
}

#[derive(Debug)]
pub struct Discovery {
    pub tvdb_id: i64,
    pub anilist_id: i64,
    pub title: String,
    pub starts_at: String,
}

#[derive(Debug, Serialize)]
pub struct Stats {
    pub entries: i64,
    pub hits: u64,
    pub misses: u64,
}

#[derive(Debug)]
pub enum YearRow {
    Missing,
    Invalid,
    Ready {
        shows: Arc<[Show]>,
        stale: bool,
        complete: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Schedule {
    Scheduled,
    AlreadyPending,
    Rejected,
}

impl Schedule {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::AlreadyPending => "already_pending",
            Self::Rejected => "rejected",
        }
    }
}

fn severity(level: &str) -> u8 {
    match level {
        "DEBUG" => 0,
        "WARN" | "WARNING" => 2,
        "ERROR" => 3,
        _ => 1,
    }
}

pub fn enabled(level: &str) -> bool {
    static MIN: LazyLock<u8> = LazyLock::new(|| {
        severity(
            &std::env::var("LOG_LEVEL")
                .unwrap_or_default()
                .to_ascii_uppercase(),
        )
    });
    severity(level) >= *MIN
}

pub fn emit(
    level: &str,
    msg: &str,
    kind: &str,
    task: &str,
    outcome: &str,
    mut fields: Map<String, Value>,
) {
    if !enabled(level) {
        return;
    }
    for (key, value) in [
        ("level", level),
        ("msg", msg),
        ("type", kind),
        ("task", task),
        ("outcome", outcome),
    ] {
        fields.insert(key.into(), value.into());
    }
    fields.insert("time".into(), chrono::Utc::now().to_rfc3339().into());
    use std::io::Write;
    let _ = writeln!(std::io::stderr().lock(), "{}", Value::Object(fields));
}

#[macro_export]
macro_rules! event {
    ($level:expr, $msg:expr, $kind:expr, $task:expr, $outcome:expr $(, $key:expr => $value:expr)* $(,)?) => {{
        if $crate::model::enabled($level) {
            let fields = serde_json::Map::from_iter([$((String::from($key), serde_json::json!($value))),*]);
            $crate::model::emit($level, $msg, $kind, $task, $outcome, fields);
        }
    }};
}
