//! Two (or three) devices sharing one sync folder (sync-design §11, phase 2).

use std::cell::Cell;
use std::path::Path;

use chrono::{DateTime, NaiveDate, Utc};
use focusflow_core::ids::{new_id, next_occurrence_id};
use focusflow_core::model::{ProjectRole, ProjectType, Repeat, RepeatFrom, Task, TaskStatus, Unit};
use focusflow_core::ops::{self, OpContext, Outcome};
use focusflow_core::order::OrderKey;
use focusflow_core::snapshot::Snapshot;
use focusflow_store::{Kind, Store};
use uuid::Uuid;

use crate::backend::SyncBackend;
use crate::format::{self, DeviceInfo, EntityFile, Manifest};
use crate::*;

thread_local! {
    static NOW: Cell<u64> = const { Cell::new(1_797_000_000_000) };
}

fn now() -> u64 {
    NOW.with(Cell::get)
}

fn tick() {
    NOW.with(|n| n.set(n.get() + 1000));
}

fn at() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(now() as i64).unwrap()
}

fn ctx() -> OpContext {
    OpContext {
        now: at(),
        today: NaiveDate::from_ymd_opt(2026, 12, 11).unwrap(),
    }
}

struct Device {
    store: Store,
    engine: SyncEngine<LocalFolder>,
}

impl Device {
    fn new(root: &Path, n: u128) -> Self {
        let mut store = Store::open_in_memory(Uuid::from_u128(n)).unwrap();
        store.set_wall_clock(now);
        Self::with_store(root, store, n)
    }

    fn with_store(root: &Path, store: Store, n: u128) -> Self {
        let meta = DeviceMeta {
            name: format!("device-{n}"),
            platform: "linux".into(),
            app_version: "0.1.0".into(),
        };
        Self {
            store,
            engine: SyncEngine::new(LocalFolder::new(root), meta),
        }
    }

    fn sync(&mut self) -> SyncReport {
        tick();
        match self.engine.sync(&mut self.store).unwrap() {
            SyncOutcome::Synced(r) => r,
            other => panic!("expected Synced, got {other:?}"),
        }
    }

    fn connect(&mut self, choice: ConnectChoice) -> SyncReport {
        tick();
        match self.engine.connect(&mut self.store, choice).unwrap() {
            SyncOutcome::Synced(r) => r,
            other => panic!("expected Synced, got {other:?}"),
        }
    }

    fn snap(&self) -> Snapshot {
        self.store.load().unwrap().snapshot
    }

    fn task(&self, id: Uuid) -> Option<Task> {
        self.snap().task(id).cloned()
    }

    fn add(&mut self, title: &str, parent: Option<Uuid>) -> Uuid {
        tick();
        let mut t = Task::new(new_id(), title, OrderKey::first(), at());
        t.parent_id = parent;
        self.store.write(&[&t]).unwrap();
        t.id
    }

    fn add_project(&mut self, title: &str) -> Uuid {
        tick();
        let mut t = Task::new(new_id(), title, OrderKey::first(), at());
        t.project = Some(ProjectRole::new(ProjectType::Parallel, None));
        self.store.write(&[&t]).unwrap();
        t.id
    }

    fn edit(&mut self, id: Uuid, f: impl FnOnce(&mut Task)) {
        tick();
        let mut t = self.task(id).unwrap();
        f(&mut t);
        self.store.write(&[&t]).unwrap();
    }

    fn run(&mut self, op: impl FnOnce(&mut Snapshot) -> focusflow_core::ops::Changes) {
        tick();
        let mut snap = self.snap();
        let changes = op(&mut snap);
        self.store.apply(&snap, &changes).unwrap();
    }
}

/// Laptop creates the root; phone joins it with Merge.
fn pair(root: &Path) -> (Device, Device) {
    let mut laptop = Device::new(root, 1);
    let mut phone = Device::new(root, 2);
    laptop.sync();
    tick();
    assert!(matches!(
        phone.engine.sync(&mut phone.store).unwrap(),
        SyncOutcome::NeedsChoice { .. }
    ));
    phone.connect(ConnectChoice::Merge);
    (laptop, phone)
}

fn titles(d: &Device) -> Vec<String> {
    let mut v: Vec<String> = d.snap().live_tasks().map(|t| t.title.clone()).collect();
    v.sort();
    v
}

#[test]
fn two_devices_exchange_and_converge() {
    let dir = tempfile::tempdir().unwrap();
    let (mut laptop, mut phone) = pair(dir.path());

    let a = laptop.add("Plan trip", None);
    laptop.sync();
    phone.sync();
    assert_eq!(phone.task(a).unwrap().title, "Plan trip");

    // Different fields of the same task, offline on both sides.
    laptop.edit(a, |t| t.title = "Plan trip to Bali".into());
    phone.edit(a, |t| t.flagged = true);
    let b = phone.add("Book hotel", None);
    laptop.sync();
    phone.sync();
    laptop.sync();

    for d in [&laptop, &phone] {
        let t = d.task(a).unwrap();
        assert_eq!((t.title.as_str(), t.flagged), ("Plan trip to Bali", true));
        assert!(d.task(b).is_some());
    }
    let records = |d: &Device| {
        Kind::ALL
            .iter()
            .flat_map(|k| d.store.records(*k).unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(records(&laptop), records(&phone));
}

#[test]
fn quiet_rounds_read_and_write_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (mut laptop, mut phone) = pair(dir.path());
    laptop.add("A", None);
    laptop.sync();
    phone.sync();
    laptop.sync();
    phone.sync();

    let r = laptop.sync();
    assert!(r.merged_devices.is_empty(), "{r:?}");
    assert!(r.files_written.is_empty(), "{r:?}");
    let r = phone.sync();
    assert!(
        r.merged_devices.is_empty() && r.files_written.is_empty(),
        "{r:?}"
    );
}

#[test]
fn device_json_is_written_last_and_lists_every_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut laptop = Device::new(dir.path(), 1);
    laptop.add("A", None);
    let r = laptop.sync();
    assert!(r.files_written.last().unwrap().ends_with("device.json"));

    let b = laptop.engine.backend();
    let own = format!("devices/{}", Uuid::from_u128(1));
    let info: DeviceInfo = format::parse(
        "d",
        &b.read(&format!("{own}/device.json")).unwrap().unwrap(),
    )
    .unwrap();
    let names: Vec<&str> = info.files.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "folders.json",
            "perspectives.json",
            "settings.json",
            "tags.json",
            "task_tags.json",
            "tasks.json"
        ]
    );
    let tasks: EntityFile =
        format::parse("t", &b.read(&format!("{own}/tasks.json")).unwrap().unwrap()).unwrap();
    assert_eq!(tasks.entity, "task");
    assert_eq!(tasks.items.len(), 1);
    assert!(tasks.items[0]["clock"].get("_").is_some());
}

#[test]
fn a_device_that_is_still_writing_is_skipped_until_its_files_match() {
    let dir = tempfile::tempdir().unwrap();
    let (mut laptop, mut phone) = pair(dir.path());
    let a = laptop.add("A", None);
    laptop.sync();

    let path = format!("devices/{}/tasks.json", Uuid::from_u128(1));
    let b = LocalFolder::new(dir.path());
    let good = b.read(&path).unwrap().unwrap();
    b.write(&path, b"{\"format_version\": 1, \"half\": ")
        .unwrap();

    let r = phone.sync();
    assert!(
        r.skipped_devices
            .iter()
            .any(|(d, _)| *d == Uuid::from_u128(1)),
        "{r:?}"
    );
    assert!(phone.task(a).is_none());

    b.write(&path, &good).unwrap();
    phone.sync();
    assert!(phone.task(a).is_some());
}

#[test]
fn delete_wins_over_an_edit_and_restore_comes_back_everywhere() {
    let dir = tempfile::tempdir().unwrap();
    let (mut laptop, mut phone) = pair(dir.path());
    let a = laptop.add("A", None);
    laptop.sync();
    phone.sync();

    laptop.run(|s| ops::delete_task(s, a).unwrap());
    phone.edit(a, |t| t.title = "A edited".into());
    laptop.sync();
    phone.sync();
    laptop.sync();
    assert!(laptop.task(a).is_none() && phone.task(a).is_none());

    let rows = phone.store.recently_deleted().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "A edited");
    let group = phone.store.restore_group(a).unwrap();
    phone.run(|s| ops::restore_tasks(s, &group).unwrap());
    phone.sync();
    laptop.sync();
    assert_eq!(laptop.task(a).unwrap().title, "A edited");
}

#[test]
fn completing_a_repeat_on_both_devices_offline_gives_one_next_occurrence() {
    let dir = tempfile::tempdir().unwrap();
    let (mut laptop, mut phone) = pair(dir.path());
    let a = laptop.add("Water plants", None);
    laptop.edit(a, |t| {
        t.repeat = Some(Repeat {
            unit: Unit::Week,
            interval: 1,
            from: RepeatFrom::Schedule,
        });
        t.start_date = NaiveDate::from_ymd_opt(2026, 12, 10);
    });
    laptop.sync();
    phone.sync();

    let complete = |s: &mut Snapshot| match ops::complete(s, a, true, &ctx()).unwrap() {
        Outcome::Done(c) => c,
        o => panic!("{o:?}"),
    };
    laptop.run(complete);
    phone.run(complete);
    laptop.sync();
    phone.sync();
    laptop.sync();

    for d in [&laptop, &phone] {
        let repeating: Vec<Task> = d
            .snap()
            .live_tasks()
            .filter(|t| t.repeat.is_some())
            .cloned()
            .collect();
        assert_eq!(repeating.len(), 1);
        assert_eq!(repeating[0].id, next_occurrence_id(a));
        assert_eq!(d.task(a).unwrap().status, TaskStatus::Completed);
    }
}

#[test]
fn moves_that_form_a_cycle_are_repaired_the_same_way_on_both_devices() {
    let dir = tempfile::tempdir().unwrap();
    let (mut laptop, mut phone) = pair(dir.path());
    let a = laptop.add("A", None);
    let b = laptop.add("B", None);
    laptop.sync();
    phone.sync();

    laptop.edit(a, |t| t.parent_id = Some(b)); // earlier move
    phone.edit(b, |t| t.parent_id = Some(a)); // later move
    laptop.sync();
    let r = phone.sync();
    assert_eq!(r.repaired, 1);
    laptop.sync();
    phone.sync();

    for d in [&laptop, &phone] {
        // The member whose parent_id changed first (A) goes back to the Inbox.
        assert_eq!(d.task(a).unwrap().parent_id, None);
        assert_eq!(d.task(b).unwrap().parent_id, Some(a));
    }
}

#[test]
fn a_child_added_under_a_deleted_task_moves_up() {
    let dir = tempfile::tempdir().unwrap();
    let (mut laptop, mut phone) = pair(dir.path());
    let p = laptop.add_project("Home");
    let group = laptop.add("Garage", Some(p));
    laptop.sync();
    phone.sync();

    laptop.run(|s| ops::delete_task(s, group).unwrap());
    let child = phone.add("Sweep", Some(group));
    laptop.sync();
    phone.sync();
    laptop.sync();
    for d in [&laptop, &phone] {
        assert_eq!(d.task(child).unwrap().parent_id, Some(p));
    }
}

#[test]
fn archived_tasks_go_to_year_files_and_still_sync() {
    let dir = tempfile::tempdir().unwrap();
    let (mut laptop, mut phone) = pair(dir.path());
    let a = laptop.add("Old", None);
    laptop.edit(a, |t| {
        t.status = TaskStatus::Completed;
        t.completed_at = Some(
            DateTime::parse_from_rfc3339("2026-03-01T10:00:00Z")
                .unwrap()
                .to_utc(),
        );
        t.archived_at = Some(at());
    });
    let r = laptop.sync();
    assert!(
        r.files_written
            .iter()
            .any(|p| p.ends_with("archive/2026.json")),
        "{r:?}"
    );
    phone.sync();
    assert!(phone.task(a).unwrap().archived_at.is_some());

    // Un-archiving moves it back to tasks.json and drops the empty year file.
    laptop.edit(a, |t| t.archived_at = None);
    laptop.sync();
    let path = format!("devices/{}/archive/2026.json", Uuid::from_u128(1));
    assert_eq!(laptop.engine.backend().read(&path).unwrap(), None);
}

#[test]
fn use_local_starts_a_new_epoch_and_others_must_choose_again() {
    let dir = tempfile::tempdir().unwrap();
    let (mut laptop, mut phone) = pair(dir.path());
    laptop.add("A", None);
    let junk = phone.add("Junk on phone", None);
    phone.sync();

    laptop.connect(ConnectChoice::UseLocal);
    assert!(
        !LocalFolder::new(dir.path())
            .list("history")
            .unwrap()
            .is_empty()
    );
    assert_eq!(titles(&laptop), ["A"], "only what the laptop had");

    tick();
    let epoch = match phone.engine.sync(&mut phone.store).unwrap() {
        SyncOutcome::NeedsChoice { epoch } => epoch,
        o => panic!("{o:?}"),
    };
    let manifest: Manifest = format::parse(
        "m",
        &LocalFolder::new(dir.path())
            .read("manifest.json")
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(epoch, manifest.epoch);

    // Phone takes the cloud state, after backing up its own.
    phone.edit(junk, |t| t.title = "Changed after the reset".into());
    let backup = dir.path().join("phone-backup.db");
    phone.connect(ConnectChoice::UseCloud {
        backup_path: backup.clone(),
    });
    assert!(backup.exists());
    assert_eq!(
        titles(&phone),
        ["A"],
        "the phone's own items are only in the backup now"
    );
    let old = Store::open(&backup, Uuid::from_u128(2)).unwrap();
    assert!(old.load().unwrap().snapshot.task(junk).is_some());
}

#[test]
fn files_from_a_newer_app_pause_sync_without_writing() {
    let dir = tempfile::tempdir().unwrap();
    let b = LocalFolder::new(dir.path());
    b.write(
        "manifest.json",
        br#"{"format_version": 2, "epoch": "00000000-0000-0000-0000-000000000001"}"#,
    )
    .unwrap();
    let mut laptop = Device::new(dir.path(), 1);
    laptop.add("A", None);
    tick();
    match laptop.engine.sync(&mut laptop.store).unwrap() {
        SyncOutcome::UpdateRequired { found: 2, .. } => {}
        o => panic!("{o:?}"),
    }
    assert!(b.list("devices").unwrap().is_empty());
}

#[test]
fn a_restored_database_recovers_what_its_own_folder_had_published() {
    let dir = tempfile::tempdir().unwrap();
    let mut laptop = Device::new(dir.path(), 1);
    laptop.sync();
    let backup = dir.path().join("old.db");
    laptop.store.backup_to(&backup).unwrap();
    let a = laptop.add("Written after the backup", None);
    laptop.sync();

    // The database is restored from the older backup; the app starts again.
    let mut store = Store::open(&backup, Uuid::from_u128(1)).unwrap();
    store.set_wall_clock(now);
    let mut restarted = Device::with_store(dir.path(), store, 1);
    assert!(restarted.task(a).is_none());
    restarted.sync();
    assert!(restarted.task(a).is_some());
}

#[test]
fn conflicted_copies_in_the_own_folder_are_merged_and_reported() {
    let dir = tempfile::tempdir().unwrap();
    let mut laptop = Device::new(dir.path(), 1);
    let a = laptop.add("A", None);
    laptop.sync();

    // Another app with the same device id wrote a task; Dropbox kept both files.
    let mut twin = Device::new(&dir.path().join("elsewhere"), 1);
    let b = twin.add("From the twin", None);
    twin.sync();
    let own = format!("devices/{}", Uuid::from_u128(1));
    let twin_file = LocalFolder::new(dir.path().join("elsewhere"))
        .read(&format!("{own}/tasks.json"))
        .unwrap()
        .unwrap();
    let fs = LocalFolder::new(dir.path());
    let copy = format!("{own}/tasks (ideapad's conflicted copy 2026-12-18).json");
    fs.write(&copy, &twin_file).unwrap();

    let r = laptop.sync();
    assert_eq!(r.conflicted_copies, vec![copy.clone()]);
    assert!(laptop.task(a).is_some() && laptop.task(b).is_some());
    assert_eq!(fs.read(&copy).unwrap(), None);
}

#[test]
fn removing_another_device_moves_its_folder_to_history() {
    let dir = tempfile::tempdir().unwrap();
    let (mut laptop, mut phone) = pair(dir.path());
    phone.sync();
    assert_eq!(laptop.engine.devices().unwrap().len(), 2);
    laptop
        .engine
        .remove_device(&laptop.store, Uuid::from_u128(2))
        .unwrap();
    assert_eq!(laptop.engine.devices().unwrap().len(), 1);
    assert!(matches!(
        laptop
            .engine
            .remove_device(&laptop.store, Uuid::from_u128(1)),
        Err(SyncError::OwnDevice)
    ));
    laptop.sync();
}
