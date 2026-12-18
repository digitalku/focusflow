use std::cell::Cell;

use chrono::{DateTime, NaiveDate, Utc};
use focusflow_core::ids::{new_id, next_occurrence_id, task_tag_id};
use focusflow_core::model::{Repeat, RepeatFrom, Tag, TagStatus, Task, TaskStatus, TaskTag, Unit};
use focusflow_core::ops::{self, OpContext, Outcome};
use focusflow_core::order::OrderKey;
use serde_json::json;

use super::*;

const DAY_MS: u64 = 24 * 60 * 60 * 1000;
const T0: u64 = 1_797_000_000_000; // 2026-12-11

thread_local! {
    static NOW: Cell<u64> = const { Cell::new(T0) };
}

fn now() -> u64 {
    NOW.with(Cell::get)
}

fn advance(ms: u64) {
    NOW.with(|n| n.set(n.get() + ms));
}

fn store(dev: u128) -> Store {
    let mut s = Store::open_in_memory(Uuid::from_u128(dev)).unwrap();
    s.set_wall_clock(now);
    s
}

fn at() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(now() as i64).unwrap()
}

fn task(title: &str) -> Task {
    Task::new(new_id(), title, OrderKey::first(), at())
}

fn ctx() -> OpContext {
    OpContext {
        now: at(),
        today: NaiveDate::from_ymd_opt(2026, 12, 11).unwrap(),
    }
}

fn all_records(s: &Store) -> Vec<Record> {
    Kind::ALL
        .iter()
        .flat_map(|k| s.records(*k).unwrap())
        .collect()
}

#[test]
fn write_and_load_round_trip() {
    let mut s = store(1);
    let t = task("Buy milk");
    assert_eq!(s.write(&[&t]).unwrap(), vec![t.id]);
    let loaded = s.load().unwrap();
    assert!(loaded.skipped.is_empty());
    assert_eq!(loaded.snapshot.task(t.id), Some(&t));
}

#[test]
fn only_changed_fields_get_a_new_clock() {
    let mut s = store(1);
    let mut t = task("Buy milk");
    s.write(&[&t]).unwrap();
    let first = s.record(Kind::Task, t.id).unwrap().unwrap();

    advance(1000);
    assert!(s.write(&[&t]).unwrap().is_empty(), "nothing changed");
    t.flagged = true;
    assert_eq!(s.write(&[&t]).unwrap(), vec![t.id]);

    let second = s.record(Kind::Task, t.id).unwrap().unwrap();
    assert!(second.clocks["flagged"] > first.clocks["flagged"]);
    assert_eq!(second.clocks["title"], first.clocks["title"]);
}

#[test]
fn unknown_fields_survive_local_writes() {
    let mut s = store(1);
    let mut t = task("A");
    s.write(&[&t]).unwrap();
    let mut from_newer_app = s.record(Kind::Task, t.id).unwrap().unwrap();
    from_newer_app.set(
        "colour_v2",
        json!("teal"),
        Hlc::new(now(), 9, Uuid::from_u128(2)),
    );
    s.merge([from_newer_app]).unwrap();

    let mut loaded = s.load().unwrap().snapshot;
    t = loaded.tasks.remove(&t.id).unwrap();
    t.title = "A2".into();
    s.write(&[&t]).unwrap();
    let rec = s.record(Kind::Task, t.id).unwrap().unwrap();
    assert_eq!(rec.fields["colour_v2"], json!("teal"));
    assert_eq!(rec.fields["title"], json!("A2"));
}

#[test]
fn an_operation_is_written_with_one_clock() {
    let mut s = store(1);
    let mut t = task("Water plants");
    t.repeat = Some(Repeat {
        unit: Unit::Week,
        interval: 1,
        from: RepeatFrom::Schedule,
    });
    let tag = Tag {
        id: new_id(),
        deleted: false,
        created_at: at(),
        name: "Home".into(),
        parent_id: None,
        order: OrderKey::first(),
        status: TagStatus::Active,
        color: None,
    };
    let link = TaskTag {
        id: task_tag_id(t.id, tag.id),
        deleted: false,
        created_at: at(),
        task_id: t.id,
        tag_id: tag.id,
        order: OrderKey::first(),
    };
    s.write(&[&t]).unwrap();
    s.write(&[&tag]).unwrap();
    s.write(&[&link]).unwrap();

    advance(1000);
    let mut snap = s.load().unwrap().snapshot;
    let Outcome::Done(changes) = ops::complete(&mut snap, t.id, false, &ctx()).unwrap() else {
        panic!()
    };
    let written = s.apply(&snap, &changes).unwrap();
    let next = next_occurrence_id(t.id);
    assert_eq!(
        written,
        vec![
            (Kind::Task, t.id),
            (Kind::Task, next),
            (Kind::TaskTag, task_tag_id(next, tag.id))
        ]
    );

    let old = s.record(Kind::Task, t.id).unwrap().unwrap();
    let new = s.record(Kind::Task, next).unwrap().unwrap();
    assert_eq!(old.clocks["status"], new.clocks["title"]);
    let reloaded = s.load().unwrap().snapshot;
    assert_eq!(reloaded.task(t.id).unwrap().status, TaskStatus::Completed);
    assert_eq!(reloaded.links_of(next).len(), 1);
}

#[test]
fn two_devices_converge() {
    let mut laptop = store(1);
    let mut phone = store(2);
    let mut t = task("Plan trip");
    laptop.write(&[&t]).unwrap();
    phone.merge(all_records(&laptop)).unwrap();

    advance(1000);
    t.title = "Plan trip to Bali".into();
    laptop.write(&[&t]).unwrap();
    let mut on_phone = phone.load().unwrap().snapshot.tasks.remove(&t.id).unwrap();
    on_phone.flagged = true;
    phone.write(&[&on_phone]).unwrap();

    let from_laptop = all_records(&laptop);
    let from_phone = all_records(&phone);
    laptop.merge(from_phone.clone()).unwrap();
    phone.merge(from_laptop.clone()).unwrap();
    assert_eq!(all_records(&laptop), all_records(&phone));

    let merged = laptop.load().unwrap().snapshot;
    let m = merged.task(t.id).unwrap();
    assert_eq!((m.title.as_str(), m.flagged), ("Plan trip to Bali", true));

    // Merging the same records again changes nothing.
    assert!(laptop.merge(from_phone).unwrap().changed.is_empty());
}

#[test]
fn local_clock_moves_past_merged_clocks_but_not_far_future_ones() {
    let mut s = store(1);
    let t = task("A");
    s.write(&[&t]).unwrap();
    let mut rec = s.record(Kind::Task, t.id).unwrap().unwrap();
    rec.set(
        "title",
        json!("B"),
        Hlc::new(now() + 5_000, 0, Uuid::from_u128(2)),
    );
    s.merge([rec.clone()]).unwrap();
    assert!(s.last_clock().unwrap().ms >= now() + 5_000);

    rec.set(
        "title",
        json!("C"),
        Hlc::new(now() + 3 * DAY_MS, 0, Uuid::from_u128(3)),
    );
    let report = s.merge([rec]).unwrap();
    assert_eq!(report.clock_warnings.len(), 1);
    assert_eq!(
        s.load().unwrap().snapshot.task(t.id).unwrap().title,
        "C",
        "still merged"
    );
    assert!(s.last_clock().unwrap().ms < now() + DAY_MS);
}

#[test]
fn recently_deleted_lists_one_row_per_delete_and_restores_exactly_it() {
    let mut s = store(1);
    let mut group = task("Group");
    let mut a = task("a");
    let mut b = task("b");
    a.parent_id = Some(group.id);
    b.parent_id = Some(group.id);
    group.order = OrderKey::first();
    s.write(&[&group, &a, &b]).unwrap();

    // b is deleted first, on its own; later the whole group.
    advance(1000);
    let mut snap = s.load().unwrap().snapshot;
    let c = ops::delete_task(&mut snap, b.id).unwrap();
    s.apply(&snap, &c).unwrap();
    advance(1000);
    let c = ops::delete_task(&mut snap, group.id).unwrap();
    s.apply(&snap, &c).unwrap();

    let rows = s.recently_deleted().unwrap();
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    assert_eq!(
        ids,
        vec![group.id, b.id],
        "newest first; a went with its group"
    );

    let group_ids = s.restore_group(group.id).unwrap();
    assert_eq!(group_ids, vec![group.id, a.id]);
    let c = ops::restore_tasks(&mut snap, &group_ids).unwrap();
    s.apply(&snap, &c).unwrap();
    let after = s.load().unwrap().snapshot;
    assert!(after.task(a.id).is_some());
    assert!(after.task(b.id).is_none(), "deleted earlier, stays deleted");
    assert_eq!(s.recently_deleted().unwrap().len(), 1);
}

#[test]
fn tombstones_are_purged_after_30_days() {
    let mut s = store(1);
    let t = task("Old");
    s.write(&[&t]).unwrap();
    let mut snap = s.load().unwrap().snapshot;
    let c = ops::delete_task(&mut snap, t.id).unwrap();
    s.apply(&snap, &c).unwrap();
    let full = s.record(Kind::Task, t.id).unwrap().unwrap();

    advance(29 * DAY_MS);
    assert_eq!(s.purge().unwrap(), 0);
    assert_eq!(s.recently_deleted().unwrap().len(), 1);

    advance(2 * DAY_MS);
    assert!(s.recently_deleted().unwrap().is_empty());
    assert_eq!(s.purge().unwrap(), 1);
    let rec = s.record(Kind::Task, t.id).unwrap().unwrap();
    assert_eq!(rec.fields.len(), 1);
    assert!(s.load().unwrap().snapshot.tasks.is_empty());

    // A device that has not purged yet sends the content back: purged again.
    let report = s.merge([full]).unwrap();
    assert_eq!(report.purged, 1);
    assert_eq!(s.record(Kind::Task, t.id).unwrap().unwrap().fields.len(), 1);
}

#[test]
fn reopening_resumes_the_clock_and_refuses_newer_schemas() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("focusflow.db");
    let dev = Uuid::from_u128(1);
    let t = task("A");
    let first = {
        let mut s = Store::open(&path, dev).unwrap();
        s.set_wall_clock(now);
        s.write(&[&t]).unwrap();
        s.set_device_setting("theme", "dark").unwrap();
        s.last_clock().unwrap()
    };
    {
        // The wall clock went back an hour; clocks still move forward.
        let mut s = Store::open(&path, dev).unwrap();
        s.set_wall_clock(|| T0 - 3_600_000);
        let mut t2 = t.clone();
        t2.title = "B".into();
        s.write(&[&t2]).unwrap();
        assert!(s.last_clock().unwrap() > first);
        assert_eq!(s.device_setting("theme").unwrap().as_deref(), Some("dark"));
        assert_eq!(s.device_setting("missing").unwrap(), None);

        let backup = dir.path().join("backup.db");
        s.backup_to(&backup).unwrap();
        let copy = Store::open(&backup, dev).unwrap();
        assert_eq!(copy.load().unwrap().snapshot.task(t.id).unwrap().title, "B");
    }
    Connection::open(&path)
        .unwrap()
        .pragma_update(None, "user_version", 99)
        .unwrap();
    assert!(matches!(
        Store::open(&path, dev),
        Err(StoreError::NewerSchema { found: 99, .. })
    ));
}

#[test]
fn unreadable_rows_are_reported_not_fatal() {
    let mut s = store(1);
    let t = task("ok");
    s.write(&[&t]).unwrap();
    let mut broken = Record::new(
        Kind::Task,
        new_id(),
        json!({"title": "no other fields", "deleted": false})
            .as_object()
            .unwrap()
            .clone(),
        Hlc::new(now(), 0, Uuid::from_u128(2)),
    );
    broken.set(
        "status",
        json!("someday"),
        Hlc::new(now(), 1, Uuid::from_u128(2)),
    );
    s.merge([broken.clone()]).unwrap();
    let loaded = s.load().unwrap();
    assert_eq!(loaded.snapshot.tasks.len(), 1);
    assert_eq!(loaded.skipped.len(), 1);
    assert_eq!(loaded.skipped[0].1, broken.id);
}

#[test]
fn device_settings_can_be_cleared_by_prefix() {
    let s = store(1);
    s.set_device_setting("sync.seen.a", "1").unwrap();
    s.set_device_setting("sync.seen.b", "2").unwrap();
    s.set_device_setting("sync_seen_x", "literal underscore")
        .unwrap();
    s.set_device_setting("theme", "dark").unwrap();
    assert_eq!(s.delete_device_settings("sync.seen.").unwrap(), 2);
    assert_eq!(
        s.delete_device_settings("sync_").unwrap(),
        1,
        "_ is not a wildcard"
    );
    assert_eq!(s.device_setting("theme").unwrap().as_deref(), Some("dark"));
}
