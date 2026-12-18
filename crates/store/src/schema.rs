//! SQLite schema and its migrations (sync-design §9: local only, never seen by
//! other devices). `PRAGMA user_version` holds the schema version.

use rusqlite::Connection;

use crate::{Result, StoreError};

/// Each entry moves the schema from version `i` to `i + 1`.
const MIGRATIONS: &[&str] = &[
    // 1: records with per-field clocks, local metadata, device settings.
    "CREATE TABLE meta (
        key   TEXT PRIMARY KEY,
        value TEXT NOT NULL
    ) WITHOUT ROWID;

    CREATE TABLE records (
        kind          TEXT NOT NULL,
        id            TEXT NOT NULL,
        fields        TEXT NOT NULL,  -- JSON object: every field except id
        clocks        TEXT NOT NULL,  -- JSON object: field -> HLC, one per field
        deleted       INTEGER NOT NULL,
        deleted_clock TEXT,
        max_clock     TEXT NOT NULL,
        PRIMARY KEY (kind, id)
    ) WITHOUT ROWID;

    CREATE INDEX records_by_clock ON records (kind, max_clock);
    CREATE INDEX records_deleted ON records (kind, deleted_clock) WHERE deleted = 1;

    CREATE TABLE device_settings (
        key   TEXT PRIMARY KEY,
        value TEXT NOT NULL
    ) WITHOUT ROWID;",
];

pub const VERSION: i64 = MIGRATIONS.len() as i64;

pub fn prepare(conn: &mut Connection) -> Result<()> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;

    let found: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if found > VERSION {
        return Err(StoreError::NewerSchema {
            found,
            known: VERSION,
        });
    }
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(found as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", i as i64 + 1)?;
        tx.commit()?;
    }
    Ok(())
}
