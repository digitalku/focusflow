//! Sync file formats (sync-design §3, §5).

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};
use focusflow_core::hlc::Hlc;
use focusflow_store::{Kind, Record};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// The newest `format_version` this app reads and writes.
pub const FORMAT_VERSION: u32 = 1;

pub const MANIFEST: &str = "manifest.json";
pub const DEVICES: &str = "devices";
pub const HISTORY: &str = "history";
pub const DEVICE_JSON: &str = "device.json";
pub const ARCHIVE_DIR: &str = "archive";
/// The key of the default clock in an item's `clock` map.
pub const DEFAULT_CLOCK: &str = "_";

#[derive(Debug, thiserror::Error)]
pub enum FormatError {
    #[error("{file}: written in format {found}, this app reads up to {FORMAT_VERSION}")]
    Newer { file: String, found: u64 },
    #[error("{file}: {reason}")]
    Invalid { file: String, reason: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub format_version: u32,
    pub epoch: Uuid,
    pub created_at: DateTime<Utc>,
    /// Fields from newer apps, kept when rewriting.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub format_version: u32,
    pub device_id: Uuid,
    pub name: String,
    pub platform: String,
    pub app_version: String,
    pub epoch: Uuid,
    pub last_sync_hlc: Option<Hlc>,
    /// File name (relative to the device folder) → SHA-256 of its bytes.
    pub files: BTreeMap<String, String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntityFile {
    pub format_version: u32,
    pub device_id: Uuid,
    pub entity: String,
    pub items: Vec<Map<String, Value>>,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn to_bytes<T: Serialize>(value: &T) -> Vec<u8> {
    let mut v = serde_json::to_vec_pretty(value).expect("sync types always serialize");
    v.push(b'\n');
    v
}

/// Parse a sync file after checking its `format_version` (sync-design §9).
/// There is only version 1 so far, so nothing needs migrating yet.
pub fn parse<T: for<'de> Deserialize<'de>>(file: &str, bytes: &[u8]) -> Result<T, FormatError> {
    let invalid = |reason: String| FormatError::Invalid {
        file: file.to_owned(),
        reason,
    };
    let value: Value = serde_json::from_slice(bytes).map_err(|e| invalid(e.to_string()))?;
    let found = value
        .get("format_version")
        .and_then(Value::as_u64)
        .ok_or_else(|| invalid("no format_version".into()))?;
    if found > u64::from(FORMAT_VERSION) {
        return Err(FormatError::Newer {
            file: file.to_owned(),
            found,
        });
    }
    serde_json::from_value(value).map_err(|e| invalid(e.to_string()))
}

/// The file a kind is written to (archived tasks aside).
pub fn file_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Folder => "folders.json",
        Kind::Task => "tasks.json",
        Kind::Tag => "tags.json",
        Kind::TaskTag => "task_tags.json",
        Kind::Perspective => "perspectives.json",
        Kind::Setting => "settings.json",
    }
}

/// An item as written to a file: `id`, `clock` and the fields, flat. The most
/// common clock becomes the `_` default; only fields with another clock are
/// listed (sync-design §5).
pub fn encode_item(rec: &Record) -> Map<String, Value> {
    let mut counts: HashMap<Hlc, usize> = HashMap::new();
    for c in rec.clocks.values() {
        *counts.entry(*c).or_default() += 1;
    }
    let default = counts
        .iter()
        .max_by_key(|(c, n)| (**n, **c))
        .map(|(c, _)| *c);

    let mut clock = Map::new();
    if let Some(d) = default {
        clock.insert(DEFAULT_CLOCK.into(), Value::String(d.to_string()));
    }
    for (field, c) in &rec.clocks {
        if Some(*c) != default {
            clock.insert(field.clone(), Value::String(c.to_string()));
        }
    }
    let mut out = rec.fields.clone();
    out.insert("id".into(), Value::String(rec.id.to_string()));
    out.insert("clock".into(), Value::Object(clock));
    out
}

/// The inverse of [`encode_item`]. Every field must get a clock.
pub fn decode_item(kind: Kind, mut item: Map<String, Value>) -> Result<Record, String> {
    let id = item
        .remove("id")
        .and_then(|v| v.as_str().and_then(|s| Uuid::try_parse(s).ok()))
        .ok_or("missing or invalid id")?;
    let Some(Value::Object(clock)) = item.remove("clock") else {
        return Err(format!("{id}: missing clock"));
    };
    let mut parsed: BTreeMap<String, Hlc> = BTreeMap::new();
    for (k, v) in clock {
        let h = v
            .as_str()
            .and_then(|s| s.parse::<Hlc>().ok())
            .ok_or_else(|| format!("{id}: invalid clock for {k}"))?;
        parsed.insert(k, h);
    }
    let default = parsed.remove(DEFAULT_CLOCK);
    let mut clocks = BTreeMap::new();
    for field in item.keys() {
        let c = parsed
            .get(field)
            .copied()
            .or(default)
            .ok_or_else(|| format!("{id}: no clock for {field}"))?;
        clocks.insert(field.clone(), c);
    }
    Ok(Record {
        kind,
        id,
        fields: item,
        clocks,
    })
}

/// The archive file of an archived task, by the year it was completed or
/// dropped (sync-design §3). `None` for tasks that are not archived.
pub fn archive_file(rec: &Record) -> Option<String> {
    if rec.kind != Kind::Task {
        return None;
    }
    let year_of = |field: &str| {
        rec.fields
            .get(field)
            .and_then(Value::as_str)
            .and_then(|s| s.get(..4))
            .filter(|y| y.bytes().all(|b| b.is_ascii_digit()))
            .map(str::to_owned)
    };
    year_of("archived_at")?;
    let year = year_of("completed_at")
        .or_else(|| year_of("dropped_at"))
        .or_else(|| year_of("archived_at"))?;
    Some(format!("{ARCHIVE_DIR}/{year}.json"))
}

/// The kind stored in a file, from its `entity` name.
pub fn kind_of(entity: &str) -> Option<Kind> {
    entity.parse().ok()
}

/// A file name in a device folder that a sync tool made when two writers
/// collided (sync-design §8).
pub fn is_conflicted_copy(name: &str) -> bool {
    name.contains("conflicted copy") || name.contains(".sync-conflict-")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn hlc(ms: u64) -> Hlc {
        Hlc::new(ms, 0, Uuid::from_u128(9))
    }

    #[test]
    fn items_round_trip_with_a_default_clock() {
        let Value::Object(fields) = json!({"title": "A", "deleted": false, "flagged": true}) else {
            panic!()
        };
        let mut rec = Record::new(Kind::Task, Uuid::from_u128(1), fields, hlc(10));
        rec.clocks.insert("flagged".into(), hlc(20));

        let item = encode_item(&rec);
        let clock = item["clock"].as_object().unwrap();
        assert_eq!(clock.len(), 2, "default plus the one differing field");
        assert_eq!(clock["_"], json!(hlc(10).to_string()));
        assert_eq!(clock["flagged"], json!(hlc(20).to_string()));
        assert_eq!(decode_item(Kind::Task, item).unwrap(), rec);
    }

    #[test]
    fn decoding_rejects_fields_without_a_clock() {
        let Value::Object(item) = json!({
            "id": Uuid::from_u128(1).to_string(),
            "clock": {"title": hlc(1).to_string()},
            "title": "A", "note": ""
        }) else {
            panic!()
        };
        assert!(decode_item(Kind::Task, item).is_err());
    }

    #[test]
    fn archive_file_uses_the_completion_year() {
        let Value::Object(fields) = json!({
            "archived_at": "2027-02-01T00:00:00Z",
            "completed_at": "2026-12-30T10:00:00Z"
        }) else {
            panic!()
        };
        let rec = Record::new(Kind::Task, Uuid::from_u128(1), fields, hlc(1));
        assert_eq!(archive_file(&rec).as_deref(), Some("archive/2026.json"));
        let Value::Object(live) = json!({"archived_at": null}) else {
            panic!()
        };
        assert_eq!(
            archive_file(&Record::new(Kind::Task, Uuid::from_u128(2), live, hlc(1))),
            None
        );
    }

    #[test]
    fn newer_formats_are_refused() {
        let err = parse::<Manifest>("manifest.json", br#"{"format_version": 2}"#).unwrap_err();
        assert!(matches!(err, FormatError::Newer { found: 2, .. }));
    }
}
