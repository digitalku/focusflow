//! A stored item as sync sees it: every field (known or not) with the clock of
//! its last change (sync-design §4, §7).

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use focusflow_core::hlc::Hlc;
use serde_json::{Map, Value};
use uuid::Uuid;

/// Entity kinds, one per sync file (sync-design §3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Folder,
    Task,
    Tag,
    TaskTag,
    Perspective,
    Setting,
}

impl Kind {
    pub const ALL: [Kind; 6] = [
        Kind::Folder,
        Kind::Task,
        Kind::Tag,
        Kind::TaskTag,
        Kind::Perspective,
        Kind::Setting,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Folder => "folder",
            Kind::Task => "task",
            Kind::Tag => "tag",
            Kind::TaskTag => "task_tag",
            Kind::Perspective => "perspective",
            Kind::Setting => "setting",
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Kind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Kind::ALL
            .into_iter()
            .find(|k| k.as_str() == s)
            .ok_or_else(|| format!("unknown entity kind {s:?}"))
    }
}

/// The name of the tombstone field.
pub const DELETED: &str = "deleted";

/// Set on a tombstone to purge it now rather than after 30 days ("Delete
/// now" in Recently deleted). It syncs like any field, so every device
/// purges it; it holds only while its clock is newer than the delete's, so
/// a later delete of a restored item is kept again.
pub const PURGED: &str = "purged";

/// One item: its fields (without `id`) and a clock for every field.
///
/// Invariant: `fields` and `clocks` have the same keys.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub kind: Kind,
    pub id: Uuid,
    pub fields: Map<String, Value>,
    pub clocks: BTreeMap<String, Hlc>,
}

impl Record {
    /// A record whose every field carries `clock`.
    pub fn new(kind: Kind, id: Uuid, fields: Map<String, Value>, clock: Hlc) -> Self {
        let clocks = fields.keys().map(|k| (k.clone(), clock)).collect();
        Self {
            kind,
            id,
            fields,
            clocks,
        }
    }

    pub fn is_deleted(&self) -> bool {
        self.fields
            .get(DELETED)
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    pub fn deleted_clock(&self) -> Option<Hlc> {
        self.clocks.get(DELETED).copied()
    }

    /// Whether the tombstone was asked to go now, after its last delete.
    pub fn purge_asked(&self) -> bool {
        self.is_deleted()
            && self.fields.get(PURGED).and_then(Value::as_bool) == Some(true)
            && self.clocks.get(PURGED) > self.clocks.get(DELETED)
    }

    /// Whether only the tombstone is left: no content to show or restore.
    pub fn is_purged(&self) -> bool {
        self.is_deleted() && self.fields.keys().all(|k| k == DELETED || k == PURGED)
    }

    pub fn max_clock(&self) -> Option<Hlc> {
        self.clocks.values().max().copied()
    }

    /// Set `field` to `value` with `clock` if the value differs. Returns
    /// whether anything changed.
    pub fn set(&mut self, field: &str, value: Value, clock: Hlc) -> bool {
        if self.fields.get(field) == Some(&value) {
            return false;
        }
        self.fields.insert(field.to_owned(), value);
        self.clocks.insert(field.to_owned(), clock);
        true
    }

    /// Per-field last-writer-wins (sync-design §7): for every field, the side
    /// with the higher clock wins. A field missing on one side (a newer app's
    /// field, or a purged tombstone) is taken from the other. Order-independent
    /// and idempotent. Returns whether `self` changed.
    pub fn merge(&mut self, other: &Record) -> bool {
        debug_assert_eq!((self.kind, self.id), (other.kind, other.id));
        let mut changed = false;
        for (field, &theirs) in &other.clocks {
            let Some(value) = other.fields.get(field) else {
                continue;
            };
            let take = match self.clocks.get(field) {
                Some(&ours) => theirs > ours,
                None => true,
            };
            if take {
                self.fields.insert(field.clone(), value.clone());
                self.clocks.insert(field.clone(), theirs);
                changed = true;
            }
        }
        changed
    }

    /// Drop the content of a tombstone, keeping `deleted`, `purged` and
    /// their clocks (sync-design §4, purge). Returns whether anything was
    /// dropped.
    pub fn purge(&mut self) -> bool {
        if self.is_purged() || !self.is_deleted() {
            return false;
        }
        self.fields.retain(|k, _| k == DELETED || k == PURGED);
        self.clocks.retain(|k, _| k == DELETED || k == PURGED);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn hlc(ms: u64, dev: u128) -> Hlc {
        Hlc::new(ms, 0, Uuid::from_u128(dev))
    }

    fn rec(fields: Value, clock: Hlc) -> Record {
        let Value::Object(map) = fields else { panic!() };
        Record::new(Kind::Task, Uuid::from_u128(1), map, clock)
    }

    #[test]
    fn each_field_takes_the_newer_side() {
        let mut a = rec(
            json!({"title": "A", "flagged": false, "deleted": false}),
            hlc(10, 1),
        );
        let mut b = a.clone();
        a.set("title", json!("A2"), hlc(20, 1));
        b.set("flagged", json!(true), hlc(15, 2));

        let mut ab = a.clone();
        ab.merge(&b);
        let mut ba = b.clone();
        ba.merge(&a);
        assert_eq!(ab, ba, "order-independent");
        assert_eq!(ab.fields["title"], json!("A2"));
        assert_eq!(ab.fields["flagged"], json!(true));
        assert!(!ab.clone().merge(&b), "idempotent");
    }

    #[test]
    fn delete_beats_an_older_edit_and_a_newer_undelete_beats_the_delete() {
        let base = rec(json!({"title": "A", "deleted": false}), hlc(10, 1));
        let mut deleted = base.clone();
        deleted.set("deleted", json!(true), hlc(30, 1));
        let mut edited = base.clone();
        edited.set("title", json!("B"), hlc(40, 2));

        let mut m = deleted.clone();
        m.merge(&edited);
        assert!(
            m.is_deleted(),
            "an edit of another field does not revive it"
        );
        assert_eq!(m.fields["title"], json!("B"));

        let mut restored = m.clone();
        restored.set("deleted", json!(false), hlc(50, 2));
        m.merge(&restored);
        assert!(!m.is_deleted());
    }

    #[test]
    fn unknown_fields_survive_a_merge() {
        let mut ours = rec(json!({"title": "A"}), hlc(10, 1));
        let theirs = rec(json!({"title": "A", "colour_v2": "teal"}), hlc(10, 2));
        ours.merge(&theirs);
        assert_eq!(ours.fields["colour_v2"], json!("teal"));
    }

    #[test]
    fn purge_keeps_only_the_tombstone() {
        let mut r = rec(json!({"title": "A", "deleted": false}), hlc(10, 1));
        assert!(!r.purge(), "live records are never purged");
        r.set("deleted", json!(true), hlc(30, 1));
        let full = r.clone();
        assert!(r.purge());
        assert_eq!(r.fields.len(), 1);
        assert_eq!(r.deleted_clock(), Some(hlc(30, 1)));
        // A device that has not purged yet brings the content back...
        r.merge(&full);
        assert_eq!(r.fields.len(), 2);
        // ...and the next purge drops it again.
        assert!(r.purge());
    }
}
