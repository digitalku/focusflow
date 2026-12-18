//! Stored entities (domain-model §3). These hold what the user decided;
//! everything derived from them is in [`crate::compute`].
//!
//! Field names and value spellings are the sync file format (sync-design §5).
//! Per-field clocks and unknown fields belong to the storage and sync layers,
//! not to these types.

use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Months, NaiveDate, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;

use crate::order::OrderKey;

// ---------------------------------------------------------------------------
// Folder (§3.1)

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderStatus {
    Active,
    Dropped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Folder {
    pub id: Uuid,
    #[serde(default)]
    pub deleted: bool,
    pub created_at: DateTime<Utc>,
    pub name: String,
    pub parent_id: Option<Uuid>,
    pub order: OrderKey,
    pub status: FolderStatus,
}

// ---------------------------------------------------------------------------
// Task (§3.2) and its project role (§3.3)

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Active,
    Completed,
    Dropped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Energy {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectType {
    Parallel,
    Sequential,
    SingleActions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectStatus {
    Active,
    OnHold,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectRole {
    #[serde(rename = "type")]
    pub kind: ProjectType,
    pub status: ProjectStatus,
    pub review_every: Option<Interval>,
    pub last_reviewed_at: Option<NaiveDate>,
    pub next_review_at: Option<NaiveDate>,
    #[serde(default)]
    pub default_tag_ids: Vec<Uuid>,
}

impl ProjectRole {
    pub fn new(kind: ProjectType, review_every: Option<Interval>) -> Self {
        Self {
            kind,
            status: ProjectStatus::Active,
            review_every,
            last_reviewed_at: None,
            next_review_at: None,
            default_tag_ids: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepeatFrom {
    Schedule,
    Completion,
}

/// A repeat rule (domain-model §7), e.g. `{"unit": "week", "interval": 1, "from": "schedule"}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repeat {
    pub unit: Unit,
    pub interval: u32,
    pub from: RepeatFrom,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub sha256: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub id: Uuid,
    #[serde(default)]
    pub deleted: bool,
    pub created_at: DateTime<Utc>,
    pub title: String,
    #[serde(default)]
    pub note: String,
    pub parent_id: Option<Uuid>,
    pub folder_id: Option<Uuid>,
    pub order: OrderKey,
    pub project: Option<ProjectRole>,
    #[serde(default)]
    pub sequential: bool,
    #[serde(default)]
    pub complete_with_children: bool,
    pub status: TaskStatus,
    pub completed_at: Option<DateTime<Utc>>,
    pub dropped_at: Option<DateTime<Utc>>,
    pub archived_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub flagged: bool,
    #[serde(default)]
    pub waiting: bool,
    pub start_date: Option<NaiveDate>,
    pub due_date: Option<NaiveDate>,
    pub energy: Option<Energy>,
    pub estimate_min: Option<u32>,
    pub repeat: Option<Repeat>,
    pub series_id: Option<Uuid>,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
}

impl Task {
    /// A new, empty, active Inbox item.
    pub fn new(
        id: Uuid,
        title: impl Into<String>,
        order: OrderKey,
        created_at: DateTime<Utc>,
    ) -> Self {
        Self {
            id,
            deleted: false,
            created_at,
            title: title.into(),
            note: String::new(),
            parent_id: None,
            folder_id: None,
            order,
            project: None,
            sequential: false,
            complete_with_children: false,
            status: TaskStatus::Active,
            completed_at: None,
            dropped_at: None,
            archived_at: None,
            flagged: false,
            waiting: false,
            start_date: None,
            due_date: None,
            energy: None,
            estimate_min: None,
            repeat: None,
            series_id: None,
            attachments: Vec::new(),
        }
    }

    pub fn is_project(&self) -> bool {
        self.project.is_some()
    }

    /// Children must be done in order (§6).
    pub fn is_sequential(&self) -> bool {
        match &self.project {
            Some(p) => p.kind == ProjectType::Sequential,
            None => self.sequential,
        }
    }

    /// Not completed and not dropped, by its own status.
    pub fn is_open(&self) -> bool {
        self.status == TaskStatus::Active
    }
}

// ---------------------------------------------------------------------------
// Tags (§3.4, §3.5)

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TagStatus {
    Active,
    OnHold,
    Dropped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tag {
    pub id: Uuid,
    #[serde(default)]
    pub deleted: bool,
    pub created_at: DateTime<Utc>,
    pub name: String,
    pub parent_id: Option<Uuid>,
    pub order: OrderKey,
    pub status: TagStatus,
    pub color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskTag {
    pub id: Uuid,
    #[serde(default)]
    pub deleted: bool,
    pub created_at: DateTime<Utc>,
    pub task_id: Uuid,
    pub tag_id: Uuid,
    pub order: OrderKey,
}

// ---------------------------------------------------------------------------
// Calendar periods, shared by repeat rules and review intervals

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    Day,
    Week,
    Month,
}

impl Unit {
    /// `date` plus `n` units. Months add without overflow: 31 January plus one
    /// month is the last day of February.
    pub fn add(self, date: NaiveDate, n: u32) -> NaiveDate {
        let added = match self {
            Unit::Day => date.checked_add_days(chrono::Days::new(n.into())),
            Unit::Week => date.checked_add_days(chrono::Days::new(u64::from(n) * 7)),
            Unit::Month => date.checked_add_months(Months::new(n)),
        };
        added.unwrap_or(NaiveDate::MAX)
    }
}

/// A count of calendar units, written `7d`, `2w` or `1m` (e.g. `review_every`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Interval {
    pub count: u32,
    pub unit: Unit,
}

impl Interval {
    pub const fn days(count: u32) -> Self {
        Self {
            count,
            unit: Unit::Day,
        }
    }

    pub fn add_to(self, date: NaiveDate) -> NaiveDate {
        self.unit.add(date, self.count)
    }
}

impl fmt::Display for Interval {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let u = match self.unit {
            Unit::Day => 'd',
            Unit::Week => 'w',
            Unit::Month => 'm',
        };
        write!(f, "{}{}", self.count, u)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid interval {0:?} (expected e.g. 7d, 2w, 1m)")]
pub struct ParseIntervalError(pub String);

impl FromStr for Interval {
    type Err = ParseIntervalError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || ParseIntervalError(s.to_owned());
        let last = s.chars().last().ok_or_else(err)?;
        let num = &s[..s.len() - last.len_utf8()];
        let unit = match last {
            'd' => Unit::Day,
            'w' => Unit::Week,
            'm' => Unit::Month,
            _ => return Err(err()),
        };
        if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
            return Err(err());
        }
        let count: u32 = num.parse().map_err(|_| err())?;
        if count == 0 {
            return Err(err());
        }
        Ok(Self { count, unit })
    }
}

impl Serialize for Interval {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Interval {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

// ---------------------------------------------------------------------------
// Synced settings (§3.7) that the rules need

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// A remaining task is "due soon" when due today or within this many days.
    pub due_soon_days: u32,
    /// `review_every` for new projects; `None` = never reviewed.
    pub default_review: Option<Interval>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            due_soon_days: 2,
            default_review: Some(Interval::days(7)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn months_add_without_overflow() {
        assert_eq!(Unit::Month.add(d(2027, 1, 31), 1), d(2027, 2, 28));
        assert_eq!(Unit::Month.add(d(2028, 1, 31), 1), d(2028, 2, 29));
        assert_eq!(Unit::Month.add(d(2027, 3, 31), 1), d(2027, 4, 30));
        assert_eq!(Unit::Week.add(d(2026, 12, 18), 2), d(2027, 1, 1));
    }

    #[test]
    fn interval_text_form() {
        for s in ["7d", "2w", "1m", "12m"] {
            assert_eq!(s.parse::<Interval>().unwrap().to_string(), s);
        }
        for bad in ["", "d", "0d", "7", "7x", "-1d", "1.5w"] {
            assert!(bad.parse::<Interval>().is_err(), "{bad}");
        }
    }

    #[test]
    fn task_json_uses_the_sync_field_names() {
        let now = DateTime::parse_from_rfc3339("2026-12-18T09:30:00Z")
            .unwrap()
            .to_utc();
        let mut t = Task::new(Uuid::from_u128(7), "Pay rent", OrderKey::first(), now);
        t.repeat = Some(Repeat {
            unit: Unit::Month,
            interval: 1,
            from: RepeatFrom::Schedule,
        });
        t.project = Some(ProjectRole::new(
            ProjectType::SingleActions,
            Some(Interval::days(7)),
        ));
        t.energy = Some(Energy::Low);
        let v = serde_json::to_value(&t).unwrap();
        assert_eq!(
            v["repeat"],
            serde_json::json!({"unit": "month", "interval": 1, "from": "schedule"})
        );
        assert_eq!(v["project"]["type"], "single_actions");
        assert_eq!(v["project"]["review_every"], "7d");
        assert_eq!(v["energy"], "low");
        assert_eq!(v["order"], "a0");
        assert_eq!(v["status"], "active");
        let back: Task = serde_json::from_value(v).unwrap();
        assert_eq!(back, t);
    }
}
