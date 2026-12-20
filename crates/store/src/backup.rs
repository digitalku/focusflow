//! Backup files: every live item, as JSON, in the sync field names
//! (domain-model §11: manual export). Restoring one replaces what is stored
//! with what the file holds, as one local change ([`Store::replace_all`]).
//!
//! Recently deleted is not part of a backup, and neither are device settings.

use chrono::{DateTime, Utc};
use focusflow_core::model::{Folder, Tag, Task, TaskTag};
use focusflow_core::snapshot::Snapshot;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[cfg(doc)]
use crate::Store;

/// The `format` field of every backup file.
pub const FORMAT: &str = "focusflow-backup";
/// The newest backup layout this app reads and the one it writes.
pub const VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error("this file is not JSON ({0})")]
    NotJson(serde_json::Error),
    #[error(
        "this is an export from the FocusFlow web app. Use Restore → From FocusFlow Laravel instead"
    )]
    Laravel,
    #[error("this file is not a FocusFlow backup")]
    NotBackup,
    #[error("this backup was made by a newer FocusFlow (version {0}); update FocusFlow first")]
    Newer(u32),
    #[error("this backup is damaged: {0}")]
    Damaged(serde_json::Error),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Backup {
    pub format: String,
    pub version: u32,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub folders: Vec<Folder>,
    #[serde(default)]
    pub tasks: Vec<Task>,
    #[serde(default)]
    pub tags: Vec<Tag>,
    #[serde(default)]
    pub task_tags: Vec<TaskTag>,
}

impl Backup {
    /// The live items of `snap`, sorted by id so that two backups of the same
    /// data are the same file.
    pub fn of(snap: &Snapshot, created_at: DateTime<Utc>) -> Self {
        fn live<T: Clone>(items: impl Iterator<Item = T>, id: impl Fn(&T) -> uuid::Uuid) -> Vec<T> {
            let mut v: Vec<T> = items.collect();
            v.sort_by_key(|x| id(x));
            v
        }
        Self {
            format: FORMAT.into(),
            version: VERSION,
            created_at,
            folders: live(snap.folders.values().filter(|f| !f.deleted).cloned(), |f| {
                f.id
            }),
            tasks: live(snap.live_tasks().cloned(), |t| t.id),
            tags: live(snap.tags.values().filter(|t| !t.deleted).cloned(), |t| t.id),
            task_tags: live(
                snap.task_tags
                    .values()
                    .filter(|l| !l.deleted && snap.task(l.task_id).is_some())
                    .cloned(),
                |l| l.id,
            ),
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("a backup is plain data")
    }

    /// Read a backup file, telling a FocusFlow Laravel export apart from it.
    pub fn parse(text: &str) -> Result<Self, BackupError> {
        let value: Value = serde_json::from_str(text).map_err(BackupError::NotJson)?;
        let Some(obj) = value.as_object() else {
            return Err(BackupError::NotBackup);
        };
        if obj.get("format").and_then(Value::as_str) != Some(FORMAT) {
            let laravel = obj.contains_key("projects") && obj.contains_key("tasks");
            return Err(if laravel {
                BackupError::Laravel
            } else {
                BackupError::NotBackup
            });
        }
        match obj.get("version").and_then(Value::as_u64) {
            Some(v) if v > u64::from(VERSION) => {
                return Err(BackupError::Newer(u32::try_from(v).unwrap_or(u32::MAX)));
            }
            _ => {}
        }
        serde_json::from_value(value).map_err(BackupError::Damaged)
    }

    /// The items, ready for [`Store::replace_all`]. Items marked deleted are
    /// left out: a backup holds live items only.
    pub fn into_snapshot(self) -> Snapshot {
        let mut snap = Snapshot::default();
        for f in self.folders.into_iter().filter(|f| !f.deleted) {
            snap.insert_folder(f);
        }
        for t in self.tasks.into_iter().filter(|t| !t.deleted) {
            snap.insert_task(t);
        }
        for t in self.tags.into_iter().filter(|t| !t.deleted) {
            snap.insert_tag(t);
        }
        for l in self.task_tags.into_iter().filter(|l| !l.deleted) {
            snap.insert_task_tag(l);
        }
        snap
    }
}

/// How many items of each kind a snapshot holds, live ones only: what a
/// restore is about to bring.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub folders: usize,
    pub projects: usize,
    pub tasks: usize,
    pub tags: usize,
}

impl Counts {
    pub fn of(snap: &Snapshot) -> Self {
        let projects = snap.live_tasks().filter(|t| t.is_project()).count();
        Self {
            folders: snap.folders.values().filter(|f| !f.deleted).count(),
            projects,
            tasks: snap.live_tasks().count() - projects,
            tags: snap.tags.values().filter(|t| !t.deleted).count(),
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}
