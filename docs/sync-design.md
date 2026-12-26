# FocusFlow sync design

Status: **agreed in discussion on 2026-12-18**. The engine, the local folder backend and the Dropbox backend are implemented; attachments are not.

FocusFlow is a local-first task manager (Rust core; GTK for Linux, Compose for
Android; Windows/macOS later). This document defines how devices share data.
It is written so the same on-disk format works for every sync backend we plan:
a synced local folder now, the Dropbox API next, and possibly our own sync
server one day.

What is synced — entities, fields and their rules — is defined in
[`domain-model.md`](./domain-model.md). This document only defines how it
travels and merges. The old Laravel FocusFlow plays no part in sync; its data
enters once through the importer (domain-model, Appendix A).

---

## 1. Principles

1. **Local first.** Each device keeps its own SQLite database. That database
   is the truth for the device; the app works fully without any sync.
2. **Sync is optional.** By default nothing leaves the device. Sync starts only
   when the user connects a sync target.
3. **One writer per file.** A device writes only files in its own folder.
   Two devices never write the same file, so file-sync tools (Dropbox desktop
   client, Syncthing) never produce "conflicted copy" files.
4. **Merge per field, in the app.** Devices read every device's files and merge
   them item by item (by UUID) and field by field (by clock). The storage
   backend stays dumb.
5. **Readable format.** Plain JSON, never a binary, platform-specific format.
6. **Versioned from day one.** Every file carries `format_version`; old data
   is migrated forward, newer data is never overwritten by an older app.

## 2. Sync targets (backends)

The sync engine talks to storage through one small trait in the Rust core:

```rust
trait SyncBackend {
    fn list(&self, dir: &str) -> Result<Vec<Entry>>;          // name, is_dir; missing dir = empty
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>>;    // None = no such file
    fn write(&self, path: &str, bytes: &[u8]) -> Result<()>;  // atomic: temp file + rename
    fn delete(&self, path: &str) -> Result<()>;               // missing file is fine
    fn rename(&self, from: &str, to: &str) -> Result<()>;     // moves to history/
}
```

Implemented in `crates/sync` (`backend.rs`; `LocalFolder` is phase 1).

| Phase | Backend | Notes |
|---|---|---|
| 1 (now) | **Local folder** | Any folder the user picks. On Linux the intended one is `~/Dropbox/Apps/DigitalkuFocusFlow/`, synced by the Dropbox desktop client. Syncthing or Nextcloud folders work the same way. Android has no Dropbox desktop client: test there with Syncthing, or run Android local-only until phase 2. |
| 2 | **Dropbox API** | Dropbox app `DigitalkuFocusFlow` is already registered (App folder access). Desktop and Android use OAuth 2 **PKCE** with a refresh token; no app secret is shipped in the app. Same file layout, so data written in phase 1 is read as is. Implemented in `crates/sync` (`dropbox.rs`, `mirror.rs`): the engine runs on a local copy of the app folder; a pull brings the copy up to date by `list_folder` cursor and content hash, and a push sends the files the engine wrote, moved or deleted, kept on disk until sent. |
| 3 (maybe) | **Own sync server** | Starts as a file store with the same layout (WebDAV-like), can later accept item-level changes directly. |

The local folder backend must write atomically: write to a temporary name in
the same folder, then rename. The temporary name starts with `.~` and ends in
`.tmp` (e.g. `.~tasks.json.tmp`): Dropbox treats such names as temporary files
and does not upload them (to be verified against its current documentation
when implementing). Other sync tools may copy one briefly; that is harmless,
because readers ignore every file whose name they do not recognise.

## 3. Folder layout

```
<sync root>/                     e.g. ~/Dropbox/Apps/DigitalkuFocusFlow/
├── manifest.json                format_version, epoch; rarely written
├── devices/
│   ├── <device-uuid>/
│   │   ├── device.json          device name, platform, app version, file hashes
│   │   ├── folders.json         this device's FULL view of every entity type
│   │   ├── tasks.json           (actions and projects; not archived)
│   │   ├── tags.json
│   │   ├── task_tags.json
│   │   ├── perspectives.json
│   │   ├── settings.json        synced settings only
│   │   └── archive/
│   │       └── <year>.json      archived tasks, by year completed or dropped
│   └── <device-uuid>/
│       └── …
├── attachments/
│   └── <sha256>.<ext>           immutable, content-addressed
└── history/
    └── <YYYY-MM-DD-HHMMSS>-<reason>/   copies made before destructive operations
```

- Each device folder holds the **whole dataset as that device sees it**, split
  by entity type. A new device can bootstrap from any one device folder.
- Splitting by type keeps uploads small: renaming a tag rewrites only
  `tags.json`. Most day-to-day changes touch only `tasks.json`.
- **Archive**: tasks with `archived_at` (domain-model §3.2) are written to
  `archive/<year>.json` instead of `tasks.json`. An archive file changes only
  when something is archived or an archived item is edited, so `tasks.json`
  stays small however long the app is used. For merging, a device's
  `tasks.json` and its archive files are one set of tasks.
- Data size is small (the Laravel app's whole SQLite database is ~258 KB), so
  N devices × full copy is not a concern.
- **Device settings** (sync target, interval, window size, theme…) are never
  written to the sync root (domain-model §3.7).

## 4. Data model requirements

These must be in the SQLite schema from the first version, because adding them
later is far harder than adding them now. The entities themselves are in
domain-model §3.

Implemented in `crates/store`: one row per item, holding its fields as a JSON
object and a clock for every field (stored expanded, without the `_` default
that the sync files use). Unknown fields are simply more keys in that object.

- **UUID identity** for every synced entity. UUIDv7 (time-ordered) for new
  items; deterministic **UUIDv5** where two devices must create the same item
  independently: task-tag links (`UUIDv5(task_id, tag_id)`) and the next
  occurrence of a repeating task and its copied children (domain-model §7).
  Exact form: namespace `c0d9bcb0-62ae-4fc5-9fb3-bd398e0b0df3`, name = an
  ASCII kind, `:`, then the raw 16 bytes of each id in order:
  `task-tag:<task><tag>`, `next-occurrence:<completed>`,
  `copied-child:<new parent><original child>`. Every platform must build them
  exactly so (`crates/core/src/ids.rs`).
  Integer row IDs, if any, stay local and never appear in sync files.
- **A clock per field.** Every change to a field stamps that field with a
  hybrid logical clock (HLC). Format: `<unix_ms>-<counter>-<device-uuid>`,
  fixed width (14-digit zero-padded ms, 4-digit counter) so clocks compare as
  strings. If the counter would pass 9999 within one millisecond, the clock
  moves to the next millisecond. On reading remote items the local clock is
  advanced past the highest clock seen (with the guard in §7).
- **Tombstones**: deleting an item sets its `deleted` field to `true` with a new
  clock; the row stays, with all its fields, so Recently deleted can restore it
  (domain-model §9). Without this a deleted item reappears from another
  device's file. "Dropped" is an ordinary field, not a tombstone.
- **Purge**: when the timestamp in an item's `deleted` clock is more than 30
  days old (the clock's time, not when the change arrived, so all devices agree),
  the device drops every field except `id`, `deleted` and the `deleted` clock.
  The rule runs after each merge, so content merged in from a device that has
  not purged yet is dropped again. A restore made on a device that was offline
  carries a newer `deleted: false` clock, wins, and brings the content back
  from that device's file. Purged tombstones are kept indefinitely in v1 (they
  are tiny).
- **Purge now** ("Delete now" in Recently deleted): the device sets a `purged:
  true` field on the tombstone with a new clock and purges it at once, keeping
  `id`, `deleted`, `purged` and their clocks. The field syncs like any other,
  and the purge rule after each merge also drops tombstones whose `purged`
  clock is newer than their `deleted` clock, so every device purges them and
  content from a device that has not seen the flag is dropped again. A
  restore on such a device still wins (newer `deleted: false`). A later delete
  has a newer `deleted` clock than the old flag, so that delete is kept for
  30 days as usual.
- **Relations by UUID**: `parent_id`, `folder_id`, tag `parent_id`, and
  task-tag links as their own entity (`task_tags.json`), so tags added on two
  devices at once are both kept.
- **Ordering by fractional index** (`order`, a string key): moving an item
  changes only that item.
- **Settings** that sync are items too (one item per key), so they merge the
  same way.
- **Unknown fields are preserved** with their clocks (§5).

## 5. File formats

### `manifest.json`

```json
{
  "format_version": 1,
  "epoch": "0193e4a2-…",
  "created_at": "2026-12-18T09:30:00+07:00"
}
```

`epoch` changes only when a device chooses "Use local data" (§8).

### `devices/<uuid>/device.json`

```json
{
  "format_version": 1,
  "device_id": "0193e4a2-…",
  "name": "ideapad-linux",
  "platform": "linux",
  "app_version": "0.1.0",
  "epoch": "0193e4a2-…",
  "last_sync_hlc": "01734500000000-0003-0193e4a2-…",
  "files": {
    "folders.json": "<sha256>", "tasks.json": "<sha256>", "tags.json": "<sha256>",
    "task_tags.json": "<sha256>", "perspectives.json": "<sha256>",
    "settings.json": "<sha256>", "archive/2026.json": "<sha256>"
  }
}
```

`device.json` is written **last** in every sync, and only when a file or the
device's own details changed: other devices treat an unchanged `device.json`
(same SHA-256 as last merged) as "nothing new" and skip reading that device.
Its `files` hashes let a reader detect a sync that is still in progress (a hash
that does not match the file it can see): it then skips that device this round
and tries again later.

### Entity files

Every entity file has the same envelope:

```json
{
  "format_version": 1,
  "device_id": "0193e4a2-…",
  "entity": "task",
  "items": [ … ]
}
```

An item holds its fields flat, plus `id` and `clock`:

```json
{
  "id": "0193e4b0-…",
  "clock": {
    "_": "01734500000000-0001-0193e4a2-…",
    "title": "01734600000000-0000-0193e4c7-…",
    "status": "01734700000000-0002-0193e4a2-…"
  },
  "deleted": false,
  "title": "Collect withholding slips",
  "note": "",
  "parent_id": "0193e4b1-…",
  "folder_id": null,
  "project": null,
  "order": "a0V",
  "sequential": false,
  "complete_with_children": false,
  "status": "completed",
  "completed_at": "2026-12-20T10:12:00Z",
  "dropped_at": null,
  "archived_at": null,
  "flagged": false,
  "waiting": false,
  "start_date": null,
  "due_date": null,
  "energy": null,
  "estimate_min": 30,
  "repeat": null,
  "series_id": null,
  "attachments": [
    { "sha256": "3f9a…c21e", "name": "slip.pdf", "mime": "application/pdf", "size": 48213 }
  ]
}
```

- **`clock`** maps a field name to the HLC of its last change. The key `_` is
  the default: every field not listed has the `_` clock. A new item needs only
  `_`; a field edited later gets its own entry. Writers choose `_` freely (e.g.
  the most common clock) as long as every field's clock stays the same after
  expansion.
- An object-valued field (`project`, `repeat`) is **one field**: it changes and
  merges as a whole.
- A task-tag link item: `{ "id", "clock", "deleted", "task_id", "tag_id", "order" }`.
- The exact field list per entity is in domain-model §3. **Unknown fields must
  be preserved**: the app stores fields it does not recognise, with their
  clocks, and writes them back unchanged, so an older app never strips data
  added by a newer one.

## 6. Sync cycle

Triggered on app start, after local changes (debounced, e.g. 5 s), on a timer
while the app is open, and by a "Sync now" button. Desktop also watches the
sync folder (inotify) in phase 1 and uses Dropbox long-polling in phase 2.

1. **Read** `manifest.json`. If its `format_version` is newer than this app
   supports → pause sync, show "Update FocusFlow to keep syncing". Local use
   continues. If its `epoch` differs from the one this device joined → see §8.
2. **List** `devices/`. Skip every device whose `device.json` `epoch` differs
   from the manifest's (an offline device still writing an old epoch). For
   each other device whose `device.json` changed since last time and whose
   file hashes match, read its entity files.
3. **Own folder**: on the first sync after app start, read this device's own
   folder too and merge it like any other. If the local database was restored
   from an older backup, this recovers what the device had already published.
4. **Migrate** each file read to the current `format_version` in memory (§9).
5. **Merge** remote items into the local database (§7).
6. **Repair** integrity (domain-model §10).
7. **Write** this device's entity files (only the types that changed), then
   `device.json` last.
8. **Attachments**: upload local attachments missing from `attachments/`;
   download referenced attachments that are missing locally (on demand on
   mobile, eagerly on desktop — a device setting).

## 7. Merge rules

- Items are matched by `id`. An item known on only one side is taken as is.
- For an item on both sides, **each field is merged on its own: the value with
  the higher clock wins** (per-field last-writer-wins). Clocks never tie, as
  they end in the device id. `deleted` is a field like any other, so:
  - a delete on one device and an edit of another field on another device
    → the item stays deleted;
  - an explicit undelete (undo or Restore) has a newer clock on `deleted` → it
    returns.
- Merging is order-independent: reading devices in any order, or the same file
  twice, gives the same result.
- **Clock guard**: a remote clock more than 24 hours ahead of the local wall
  clock is not trusted to advance the local clock (a phone with a wrong date
  would otherwise drag every device into the future). The item still merges;
  the app shows a warning naming the device.
- **Integrity** after merging (cycles, missing parents, misplaced fields, equal
  order keys) is repaired by the deterministic rules in domain-model §10. A
  repair that changes stored data is a local change with a new clock, so it
  syncs out; all devices reach the same result.
- **Repeating tasks**: two devices completing the same occurrence offline
  create the next occurrence with the same deterministic ids (domain-model
  §7), so the merge folds them into one item.

## 8. Connecting, disconnecting, resetting

**Connecting a device to a sync root:**

- **Empty root** → create `manifest.json`, write this device's folder.
- **Root already has data** → the user chooses:
  - **Merge** (default): normal sync cycle; local and remote items are combined.
  - **Use cloud data**: copy the local database to a local backup file, clear
    local data, then sync (local becomes the merged remote state).
  - **Use local data**: move every existing `devices/*` folder to
    `history/<timestamp>-replaced/`, write a new `epoch` to `manifest.json`,
    then write this device's folder. Other devices see the new epoch on their
    next sync and must choose again (they cannot silently re-merge old data
    into the new epoch).

**Disconnecting** keeps local data untouched and leaves the device folder in
the sync root (other devices keep its data). "Remove this device from sync"
additionally moves `devices/<own-uuid>/` to `history/<timestamp>-left/`.

**Removing another device** (e.g. a lost phone): the sync settings list every
device folder with its name and last sync time; removing one moves its folder
to `history/<timestamp>-removed/`. Nothing is lost, because every item it had
is already in the other devices' folders once they have synced.

**Device identity**: the device UUID is generated on first run and stored
outside anything that gets copied or backed up to another device (on Android:
excluded from Auto Backup through `dataExtractionRules`). If two running apps
ever share one device UUID (a cloned profile), they would both write the same
files and the sync client would create conflicted copies. The app checks its
own folder for conflicted-copy files (`* (… conflicted copy …)*`,
`*.sync-conflict-*`); if it finds any, it merges them in, deletes them,
generates a new device UUID and warns the user.

## 9. Format versioning

Three versions are independent:

- **App version** (e.g. 0.4.2) — changes with any release.
- **SQLite schema** — local migrations, never visible to other devices.
- **`format_version`** of the sync files — bumps only when the meaning or shape
  of synced data changes.

Rules:

| Change | Example | `format_version` |
|---|---|---|
| Additive, optional | a new `priority` field | unchanged — older apps ignore it and preserve it with its clock |
| Breaking | rename `start_date`, restructure `repeat`, rename a file | +1, with a migration function `vN → vN+1` |

- Reading older data: run migrations in a chain (`v1 → v2 → v3`) in memory,
  then write the current version. Before the first write in a new version, copy
  the device folder to `history/<timestamp>-upgrade-vN/`.
- Reading newer data than the app supports: **never write**. Pause sync with an
  "update the app" message; keep working locally.
- `manifest.json`'s `format_version` is raised only when the device raising it
  writes in that version; it never goes down.

## 10. Attachments

- Stored as the original file at `attachments/<sha256>.<ext>`, never embedded
  in JSON (base64 would add ~33% and make every sync slow).
- Content-addressed, so files are immutable (no conflicts), identical files are
  stored once, and upload means "only if the name is not there yet".
- Locally they live under the app's data directory with the same naming, so
  attachment sync is a comparison of two name lists.
- **Garbage collection** is delayed: an attachment no item references is
  deleted only after a grace period (e.g. 30 days), because another device may
  not have synced the change that dropped it yet. A tombstone that is not purged
  yet still counts as a reference, so Restore brings its attachments back.
- Large files on the Dropbox API (> 150 MB) need upload sessions; set a size
  limit in the app instead, at least initially.

Attachments are a new feature (the Laravel app has none); the UI (attach,
preview, size limit) is designed separately. The layout above only reserves the
place for them.

## 11. Implementation phases

1. **Core data model** (domain-model.md) with UUIDs, per-field clocks,
   tombstones, fractional order keys, preserved unknown fields.
2. **Local folder backend + sync engine** (this document, §2–§9), tested with
   two app instances (two data directories, two device UUIDs) on one folder,
   then Linux ↔ Android via Syncthing.
3. **Import from the Laravel app** (domain-model, Appendix A).
4. **Dropbox API backend** (PKCE, refresh token, same layout).
5. **Attachments.**
6. Own sync server — only if needed.

## 12. Open questions

- Gzip the entity files from v1, or only when size demands it? Suggested: not
  in v1 (small data, readable files help debugging); switching later is a
  breaking change (+1 `format_version`).
- Keep scheduled snapshots, or only copies before destructive operations?
  Suggested: only before destructive operations in the sync root (Dropbox keeps
  file version history itself), plus daily **local** backups (e.g. keep 14).
- Sync interval while the app is open on Android (battery) vs. desktop.
  Suggested: on open/close and after changes, plus WorkManager periodic sync
  (15 minutes is Android's minimum) in the background.
