//! FocusFlow's local database (sync-design §1, §4).
//!
//! Every synced item is one row: its fields as a JSON object and a clock for
//! every field. Unknown fields stay in the row untouched, so an older app never
//! strips data a newer one wrote. The app works on a [`Snapshot`] loaded from
//! here, changes it with `focusflow_core::ops`, and writes the changed items
//! back with [`Store::apply`], which stamps every changed field with one new
//! clock per transaction.

pub mod backup;
pub mod laravel;
mod record;
mod schema;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use focusflow_core::hlc::{ClockAhead, Hlc, HlcClock, wall_clock_ms};
use focusflow_core::model::{Folder, Tag, Task, TaskTag};
use focusflow_core::ops::Changes;
use focusflow_core::snapshot::Snapshot;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use uuid::Uuid;

pub use record::{DELETED, Kind, PURGED, Record};

/// How long a tombstone keeps its content (domain-model §9).
pub const RECENTLY_DELETED_MS: u64 = 30 * 24 * 60 * 60 * 1000;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error(
        "this database was written by a newer FocusFlow (schema {found}, this app knows {known})"
    )]
    NewerSchema { found: i64, known: i64 },
    #[error("corrupt row {kind}/{id}: {reason}")]
    Corrupt {
        kind: String,
        id: String,
        reason: String,
    },
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// A domain type stored as records of one kind.
pub trait Entity: Serialize + DeserializeOwned {
    const KIND: Kind;
    fn id(&self) -> Uuid;
    fn is_deleted(&self) -> bool;
    fn set_deleted(&mut self);
}

macro_rules! entity {
    ($t:ty, $k:expr) => {
        impl Entity for $t {
            const KIND: Kind = $k;
            fn id(&self) -> Uuid {
                self.id
            }
            fn is_deleted(&self) -> bool {
                self.deleted
            }
            fn set_deleted(&mut self) {
                self.deleted = true;
            }
        }
    };
}
entity!(Folder, Kind::Folder);
entity!(Task, Kind::Task);
entity!(Tag, Kind::Tag);
entity!(TaskTag, Kind::TaskTag);

/// The result of [`Store::load`].
#[derive(Debug, Default)]
pub struct Loaded {
    pub snapshot: Snapshot,
    /// Rows that could not be read as their type (kind, id, reason). They stay
    /// in the database untouched.
    pub skipped: Vec<(Kind, Uuid, String)>,
}

#[derive(Debug, Default)]
pub struct MergeReport {
    /// Items whose stored state changed.
    pub changed: Vec<(Kind, Uuid)>,
    /// Remote clocks too far in the future (sync-design §7): merged, not followed.
    pub clock_warnings: Vec<ClockAhead>,
    pub purged: usize,
}

/// The result of [`Store::replace_all`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Replaced {
    /// Items written from the new data (new or changed).
    pub written: usize,
    /// Live items that were not in the new data and are now deleted.
    pub removed: usize,
}

/// A row of the Recently deleted perspective.
#[derive(Debug, Clone, PartialEq)]
pub struct DeletedTask {
    pub id: Uuid,
    pub title: String,
    pub deleted: Hlc,
}

pub struct Store {
    conn: Connection,
    clock: HlcClock,
    wall: fn() -> u64,
}

impl Store {
    pub fn open(path: &Path, device: Uuid) -> Result<Self> {
        Self::init(Connection::open(path)?, device)
    }

    pub fn open_in_memory(device: Uuid) -> Result<Self> {
        Self::init(Connection::open_in_memory()?, device)
    }

    fn init(mut conn: Connection, device: Uuid) -> Result<Self> {
        schema::prepare(&mut conn)?;
        let mut last: Option<Hlc> = meta_get(&conn, "last_hlc")?.and_then(|s| s.parse().ok());
        let in_rows: Option<String> =
            conn.query_row("SELECT max(max_clock) FROM records", [], |r| r.get(0))?;
        if let Some(h) = in_rows.and_then(|s| s.parse::<Hlc>().ok()) {
            last = last.max(Some(h));
        }
        Ok(Self {
            conn,
            clock: HlcClock::resume(device, last),
            wall: wall_clock_ms,
        })
    }

    /// Use another wall clock (tests).
    #[doc(hidden)]
    pub fn set_wall_clock(&mut self, wall: fn() -> u64) {
        self.wall = wall;
    }

    pub fn device_id(&self) -> Uuid {
        self.clock.device()
    }

    /// The highest clock this device has issued or followed.
    pub fn last_clock(&self) -> Option<Hlc> {
        self.clock.last()
    }

    // -----------------------------------------------------------------------
    // Reading

    /// Everything the rules need. Deleted items are included (as tombstones,
    /// which `Snapshot` accessors skip); purged ones are left out.
    pub fn load(&self) -> Result<Loaded> {
        let mut out = Loaded::default();
        self.load_kind::<Folder>(&mut out, |s, v| s.insert_folder(v))?;
        self.load_kind::<Task>(&mut out, |s, v| s.insert_task(v))?;
        self.load_kind::<Tag>(&mut out, |s, v| s.insert_tag(v))?;
        self.load_kind::<TaskTag>(&mut out, |s, v| s.insert_task_tag(v))?;
        Ok(out)
    }

    fn load_kind<E: Entity>(
        &self,
        out: &mut Loaded,
        insert: impl Fn(&mut Snapshot, E),
    ) -> Result<()> {
        for rec in self.records(E::KIND)? {
            if rec.is_purged() {
                continue;
            }
            let mut obj = rec.fields.clone();
            obj.insert("id".into(), Value::String(rec.id.to_string()));
            match serde_json::from_value::<E>(Value::Object(obj)) {
                Ok(v) => insert(&mut out.snapshot, v),
                Err(e) => out.skipped.push((E::KIND, rec.id, e.to_string())),
            }
        }
        Ok(())
    }

    pub fn record(&self, kind: Kind, id: Uuid) -> Result<Option<Record>> {
        get_record(&self.conn, kind, id)
    }

    /// Every record of a kind, by id.
    pub fn records(&self, kind: Kind) -> Result<Vec<Record>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, fields, clocks FROM records WHERE kind = ?1 ORDER BY id")?;
        let rows = stmt.query_map([kind.as_str()], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, fields, clocks) = row?;
            out.push(decode(kind, &id, &fields, &clocks)?);
        }
        Ok(out)
    }

    // -----------------------------------------------------------------------
    // Local changes

    /// Write items of one type. Every field that differs from what is stored
    /// gets one new clock; unchanged items are not touched. Returns the ids
    /// that changed.
    pub fn write<E: Entity>(&mut self, items: &[&E]) -> Result<Vec<Uuid>> {
        let clock = self.clock.tick((self.wall)());
        let tx = self.conn.transaction()?;
        let changed = write_items(&tx, clock, items)?;
        meta_set(&tx, "last_hlc", &clock.to_string())?;
        tx.commit()?;
        Ok(changed)
    }

    /// Write what a `focusflow_core::ops` operation changed, in one
    /// transaction with one clock. Returns the items that changed.
    pub fn apply(&mut self, snap: &Snapshot, changes: &Changes) -> Result<Vec<(Kind, Uuid)>> {
        let clock = self.clock.tick((self.wall)());
        let tx = self.conn.transaction()?;
        let tasks: Vec<&Task> = changes
            .tasks
            .iter()
            .filter_map(|id| snap.tasks.get(id))
            .collect();
        let links: Vec<&TaskTag> = changes
            .task_tags
            .iter()
            .filter_map(|id| snap.task_tags.get(id))
            .collect();
        let mut out: Vec<(Kind, Uuid)> = write_items(&tx, clock, &tasks)?
            .into_iter()
            .map(|id| (Kind::Task, id))
            .collect();
        out.extend(
            write_items(&tx, clock, &links)?
                .into_iter()
                .map(|id| (Kind::TaskTag, id)),
        );
        meta_set(&tx, "last_hlc", &clock.to_string())?;
        tx.commit()?;
        Ok(out)
    }

    /// Make the stored items those of `with` (a restored backup), as one
    /// local change with one clock, so it syncs out like any edit and wins
    /// over older edits on other devices.
    ///
    /// Live items missing from `with` are deleted, not erased: removed tasks
    /// show in Recently deleted as one delete. Tag links of those tasks stay
    /// as they are, as with any delete, so Restore brings the tags back too.
    pub fn replace_all(&mut self, with: &Snapshot) -> Result<Replaced> {
        let current = self.load()?.snapshot;
        let clock = self.clock.tick((self.wall)());
        let tx = self.conn.transaction()?;
        let mut out = Replaced::default();
        replace_kind(
            &tx,
            clock,
            &with.folders,
            &current.folders,
            |_| true,
            &mut out,
        )?;
        replace_kind(&tx, clock, &with.tags, &current.tags, |_| true, &mut out)?;
        replace_kind(&tx, clock, &with.tasks, &current.tasks, |_| true, &mut out)?;
        let kept = |l: &TaskTag| with.tasks.contains_key(&l.task_id);
        replace_kind(
            &tx,
            clock,
            &with.task_tags,
            &current.task_tags,
            kept,
            &mut out,
        )?;
        meta_set(&tx, "last_hlc", &clock.to_string())?;
        tx.commit()?;
        Ok(out)
    }

    // -----------------------------------------------------------------------
    // Sync

    /// Merge records read from other devices (sync-design §7), then purge old
    /// tombstones. Order-independent: reading devices in any order, or the
    /// same record twice, gives the same result.
    pub fn merge(&mut self, remote: impl IntoIterator<Item = Record>) -> Result<MergeReport> {
        let wall = (self.wall)();
        let mut report = MergeReport::default();
        let tx = self.conn.transaction()?;
        for theirs in remote {
            if let Some(max) = theirs.max_clock()
                && let Err(w) = self.clock.observe(max, wall)
            {
                report.clock_warnings.push(w);
            }
            match get_record(&tx, theirs.kind, theirs.id)? {
                Some(mut ours) => {
                    if ours.merge(&theirs) {
                        put_record(&tx, &ours)?;
                        report.changed.push((theirs.kind, theirs.id));
                    }
                }
                None => {
                    put_record(&tx, &theirs)?;
                    report.changed.push((theirs.kind, theirs.id));
                }
            }
        }
        report.purged = purge_in(&tx, wall)?;
        if let Some(last) = self.clock.last() {
            meta_set(&tx, "last_hlc", &last.to_string())?;
        }
        tx.commit()?;
        Ok(report)
    }

    /// Drop the content of tombstones older than 30 days, counted from their
    /// `deleted` clock (sync-design §4).
    pub fn purge(&mut self) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let n = purge_in(&tx, (self.wall)())?;
        tx.commit()?;
        Ok(n)
    }

    /// Purge these deleted tasks now, without waiting 30 days ("Delete now"
    /// in Recently deleted), as one local change that syncs out so every
    /// device purges them. Live tasks are left alone. Returns how many were
    /// purged.
    pub fn purge_now(&mut self, ids: &[Uuid]) -> Result<usize> {
        let clock = self.clock.tick((self.wall)());
        let tx = self.conn.transaction()?;
        let mut n = 0;
        for &id in ids {
            let Some(mut rec) = get_record(&tx, Kind::Task, id)? else {
                continue;
            };
            if !rec.is_deleted() {
                continue;
            }
            // Not `set`: the flag may be there already from an older delete,
            // and it is the new clock that makes it count.
            rec.fields.insert(PURGED.to_owned(), Value::Bool(true));
            rec.clocks.insert(PURGED.to_owned(), clock);
            rec.purge();
            put_record(&tx, &rec)?;
            n += 1;
        }
        meta_set(&tx, "last_hlc", &clock.to_string())?;
        tx.commit()?;
        Ok(n)
    }

    // -----------------------------------------------------------------------
    // Recently deleted (domain-model §9)

    /// Tasks deleted in the last 30 days, one per delete (the deleted task
    /// whose parent was not deleted with it), newest first.
    pub fn recently_deleted(&self) -> Result<Vec<DeletedTask>> {
        let cutoff = cutoff((self.wall)());
        let mut stmt = self.conn.prepare(
            "SELECT id, fields, clocks FROM records
             WHERE kind = 'task' AND deleted = 1 AND deleted_clock >= ?1
             ORDER BY deleted_clock DESC, id",
        )?;
        let rows = stmt.query_map([cutoff], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, fields, clocks) = row?;
            let rec = decode(Kind::Task, &id, &fields, &clocks)?;
            let Some(deleted) = rec.deleted_clock() else {
                continue;
            };
            if rec.is_purged() || rec.purge_asked() {
                continue;
            }
            let parent = parent_id(&rec)
                .map(|p| get_record(&self.conn, Kind::Task, p))
                .transpose()?
                .flatten();
            let deleted_with_parent =
                parent.is_some_and(|p| p.is_deleted() && p.deleted_clock() == Some(deleted));
            if !deleted_with_parent {
                let title = rec
                    .fields
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                out.push(DeletedTask {
                    id: rec.id,
                    title,
                    deleted,
                });
            }
        }
        Ok(out)
    }

    /// The tasks Restore brings back for `id`: it and the descendants deleted
    /// in the same operation (same `deleted` clock). Descendants deleted
    /// earlier stay deleted.
    pub fn restore_group(&self, id: Uuid) -> Result<Vec<Uuid>> {
        let Some(rec) = self.record(Kind::Task, id)? else {
            return Ok(Vec::new());
        };
        let Some(clock) = rec.deleted_clock().filter(|_| rec.is_deleted()) else {
            return Ok(Vec::new());
        };
        let mut stmt = self.conn.prepare(
            "SELECT id FROM records
             WHERE kind = 'task' AND deleted = 1 AND deleted_clock = ?1
               AND json_extract(fields, '$.parent_id') = ?2
             ORDER BY id",
        )?;
        let mut out = vec![id];
        let mut i = 0;
        while i < out.len() {
            let parent = out[i].to_string();
            let children = stmt
                .query_map(params![clock.to_string(), parent], |r| {
                    r.get::<_, String>(0)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for c in children {
                out.push(parse_id("task", &c)?);
            }
            i += 1;
        }
        Ok(out)
    }

    // -----------------------------------------------------------------------
    // Device-only state and backups

    /// A device setting (domain-model §3.7): never synced.
    pub fn device_setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT value FROM device_settings WHERE key = ?1",
                [key],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn set_device_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO device_settings (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    /// Remove every device setting whose key starts with `prefix`.
    pub fn delete_device_settings(&self, prefix: &str) -> Result<usize> {
        let pattern = format!(
            "{}%",
            prefix
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        Ok(self.conn.execute(
            "DELETE FROM device_settings WHERE key LIKE ?1 ESCAPE '\\'",
            [pattern],
        )?)
    }

    /// Write a consistent copy of the database to `path`, which must not exist.
    pub fn backup_to(&self, path: &Path) -> Result<()> {
        self.conn
            .execute("VACUUM INTO ?1", [path.to_string_lossy()])?;
        Ok(())
    }

    /// Remove every synced item, keeping device settings and the clock. Used by
    /// "Use cloud data" (sync-design §8) after a backup.
    pub fn clear_synced_data(&mut self) -> Result<()> {
        self.conn.execute("DELETE FROM records", [])?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Row helpers

fn write_items<E: Entity>(tx: &Transaction<'_>, clock: Hlc, items: &[&E]) -> Result<Vec<Uuid>> {
    let mut changed = Vec::new();
    let mut seen = HashSet::new();
    for item in items {
        let id = item.id();
        if !seen.insert(id) {
            continue;
        }
        let Value::Object(mut fields) = serde_json::to_value(item)? else {
            return Err(StoreError::Corrupt {
                kind: E::KIND.to_string(),
                id: id.to_string(),
                reason: "not a JSON object".into(),
            });
        };
        fields.remove("id");
        let rec = match get_record(tx, E::KIND, id)? {
            Some(mut rec) => {
                let mut any = false;
                for (k, v) in fields {
                    any |= rec.set(&k, v, clock);
                }
                if !any {
                    continue;
                }
                rec
            }
            None => Record::new(E::KIND, id, fields, clock),
        };
        put_record(tx, &rec)?;
        changed.push(id);
    }
    Ok(changed)
}

/// Write `new` and delete the live items of `old` that `new` lacks and
/// `remove` agrees to.
fn replace_kind<E: Entity + Clone>(
    tx: &Transaction<'_>,
    clock: Hlc,
    new: &HashMap<Uuid, E>,
    old: &HashMap<Uuid, E>,
    remove: impl Fn(&E) -> bool,
    out: &mut Replaced,
) -> Result<()> {
    let mut items: Vec<&E> = new.values().filter(|e| !e.is_deleted()).collect();
    items.sort_by_key(|e| e.id());
    out.written += write_items(tx, clock, &items)?.len();
    let mut gone: Vec<E> = old
        .values()
        .filter(|e| !e.is_deleted() && !new.contains_key(&e.id()) && remove(e))
        .cloned()
        .collect();
    gone.sort_by_key(|e| e.id());
    for e in &mut gone {
        e.set_deleted();
    }
    let gone: Vec<&E> = gone.iter().collect();
    out.removed += write_items(tx, clock, &gone)?.len();
    Ok(())
}

fn get_record(conn: &Connection, kind: Kind, id: Uuid) -> Result<Option<Record>> {
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT fields, clocks FROM records WHERE kind = ?1 AND id = ?2",
            params![kind.as_str(), id.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    row.map(|(f, c)| decode(kind, &id.to_string(), &f, &c))
        .transpose()
}

fn put_record(conn: &Connection, rec: &Record) -> Result<()> {
    let clocks: BTreeMap<&str, String> = rec
        .clocks
        .iter()
        .map(|(k, v)| (k.as_str(), v.to_string()))
        .collect();
    conn.execute(
        "INSERT INTO records (kind, id, fields, clocks, deleted, deleted_clock, max_clock)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (kind, id) DO UPDATE SET
           fields = excluded.fields, clocks = excluded.clocks, deleted = excluded.deleted,
           deleted_clock = excluded.deleted_clock, max_clock = excluded.max_clock",
        params![
            rec.kind.as_str(),
            rec.id.to_string(),
            serde_json::to_string(&rec.fields)?,
            serde_json::to_string(&clocks)?,
            rec.is_deleted(),
            rec.deleted_clock().map(|c| c.to_string()),
            rec.max_clock().map(|c| c.to_string()).unwrap_or_default(),
        ],
    )?;
    Ok(())
}

fn decode(kind: Kind, id: &str, fields: &str, clocks: &str) -> Result<Record> {
    let corrupt = |reason: String| StoreError::Corrupt {
        kind: kind.to_string(),
        id: id.to_owned(),
        reason,
    };
    let fields: Map<String, Value> = serde_json::from_str(fields)?;
    let raw: BTreeMap<String, String> = serde_json::from_str(clocks)?;
    let mut clock_map = BTreeMap::new();
    for (k, v) in raw {
        let h = v.parse::<Hlc>().map_err(|e| corrupt(e.to_string()))?;
        clock_map.insert(k, h);
    }
    if fields.keys().any(|k| !clock_map.contains_key(k)) {
        return Err(corrupt("a field has no clock".into()));
    }
    Ok(Record {
        kind,
        id: parse_id(kind.as_str(), id)?,
        fields,
        clocks: clock_map,
    })
}

fn parse_id(kind: &str, id: &str) -> Result<Uuid> {
    Uuid::try_parse(id).map_err(|e| StoreError::Corrupt {
        kind: kind.into(),
        id: id.into(),
        reason: e.to_string(),
    })
}

fn parent_id(rec: &Record) -> Option<Uuid> {
    rec.fields
        .get("parent_id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::try_parse(s).ok())
}

/// Clocks below this string are older than 30 days. Clocks are fixed-width,
/// so comparing with just the millisecond part works.
fn cutoff(wall_ms: u64) -> String {
    format!("{:014}", wall_ms.saturating_sub(RECENTLY_DELETED_MS))
}

/// Purge tombstones older than 30 days and those asked to go now. Runs after
/// every merge, so content merged in from a device that has not purged yet
/// is dropped again.
fn purge_in(tx: &Transaction<'_>, wall_ms: u64) -> Result<usize> {
    let cutoff = cutoff(wall_ms);
    let ids: Vec<(String, String)> = {
        let mut stmt = tx.prepare(
            "SELECT kind, id FROM records
             WHERE deleted = 1
               AND (deleted_clock < ?1 OR json_extract(fields, '$.purged') = 1)
               AND fields <> '{\"deleted\":true}'",
        )?;
        stmt.query_map([&cutoff], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    let mut n = 0;
    for (kind, id) in ids {
        let kind: Kind = kind.parse().map_err(|reason| StoreError::Corrupt {
            kind: kind.clone(),
            id: id.clone(),
            reason,
        })?;
        if let Some(mut rec) = get_record(tx, kind, parse_id(kind.as_str(), &id)?)?
            && (rec.purge_asked() || rec.deleted_clock().is_some_and(|c| c.to_string() < cutoff))
            && rec.purge()
        {
            put_record(tx, &rec)?;
            n += 1;
        }
    }
    Ok(n)
}

fn meta_get(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()?)
}

fn meta_set(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        [key, value],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;
