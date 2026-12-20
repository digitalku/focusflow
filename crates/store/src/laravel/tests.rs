use chrono::{NaiveDate, TimeZone, Utc};
use focusflow_core::model::{
    Energy, Interval, ProjectStatus, Repeat, RepeatFrom, TaskStatus, Unit,
};
use serde_json::json;

use super::*;

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, 20).unwrap()
}

fn export() -> String {
    json!({
        "version": 1,
        "exported_at": "2026-11-08T12:33:29+07:00",
        "settings": {"views": {}},
        "tags": [
            {"id": 2, "name": "Errands", "color": "#F59E0B", "position": 2,
             "created_at": "2026-06-28 12:08:46", "updated_at": "2026-06-28 12:08:46"},
            {"id": 1, "name": "Home", "color": "teal", "position": 1,
             "created_at": "2026-06-28 12:08:46", "updated_at": "2026-06-28 12:08:46"}
        ],
        "projects": [
            {"id": 20, "name": "House", "notes": null, "status": "on-hold", "position": 2,
             "created_at": "2026-06-28 11:24:42", "updated_at": "2026-09-13 12:38:46"},
            {"id": 10, "name": "Blog", "notes": "posts", "status": "active", "position": 1,
             "created_at": "2026-06-28 11:24:42", "updated_at": "2026-09-13 12:38:46"},
            {"id": 30, "name": "Old", "notes": null, "status": "done", "position": 3,
             "created_at": "2026-06-28 11:24:42", "updated_at": "2026-09-13 12:38:46"}
        ],
        "tasks": [
            {"id": 101, "title": "Second post", "notes": null, "start_date": null,
             "due_date": "2027-01-13", "completed_at": null, "flagged": true, "waiting": false,
             "energy": "low", "repeat": null, "project_id": 10, "parent_id": null,
             "position": 2, "deleted_at": null, "created_at": "2026-07-01 08:00:00",
             "updated_at": "2026-07-01 08:00:00", "tag_ids": [1, 2, 1]},
            {"id": 100, "title": "First post", "notes": "draft", "start_date": "2026-12-16",
             "due_date": null, "completed_at": "2026-10-21 12:49:40", "flagged": false,
             "waiting": true, "energy": null, "repeat": null, "project_id": 10,
             "parent_id": null, "position": -5, "deleted_at": null,
             "created_at": "2026-07-01 08:00:00", "updated_at": "2026-07-01 08:00:00",
             "tag_ids": []},
            {"id": 102, "title": "Outline", "notes": null, "start_date": null,
             "due_date": null, "completed_at": null, "flagged": 0, "waiting": 1,
             "energy": "high", "repeat": null, "project_id": 10, "parent_id": 101,
             "position": 1, "deleted_at": null, "created_at": "2026-07-01 08:00:00",
             "updated_at": "2026-07-01 08:00:00", "tag_ids": []},
            {"id": 200, "title": "Pay rent", "notes": null, "start_date": "2027-01-01",
             "due_date": "2027-01-01", "completed_at": null, "flagged": false,
             "waiting": false, "energy": "medium",
             "repeat": {"unit": "month", "interval": 1, "from": "schedule"},
             "project_id": null, "parent_id": null, "position": 1, "deleted_at": null,
             "created_at": "2026-07-01 08:00:00", "updated_at": "2026-07-01 08:00:00",
             "tag_ids": [2]},
            {"id": 300, "title": "Binned", "notes": null, "start_date": null,
             "due_date": null, "completed_at": null, "flagged": false, "waiting": false,
             "energy": null, "repeat": null, "project_id": null, "parent_id": null,
             "position": 2, "deleted_at": "2026-08-01 08:00:00",
             "created_at": "2026-07-01 08:00:00", "updated_at": "2026-07-01 08:00:00",
             "tag_ids": []},
            {"id": 301, "title": "Under binned", "notes": null, "start_date": null,
             "due_date": null, "completed_at": null, "flagged": false, "waiting": false,
             "energy": null, "repeat": null, "project_id": null, "parent_id": 300,
             "position": 1, "deleted_at": null, "created_at": "2026-07-01 08:00:00",
             "updated_at": "2026-07-01 08:00:00", "tag_ids": []}
        ]
    })
    .to_string()
}

fn by_title<'a>(snap: &'a Snapshot, title: &str) -> &'a Task {
    snap.live_tasks()
        .find(|t| t.title == title)
        .unwrap_or_else(|| panic!("no task {title:?}"))
}

#[test]
fn an_export_becomes_projects_actions_and_tags() {
    let review = Some(Interval::days(7));
    let out = read(&export(), today(), review).unwrap();
    let s = &out.snapshot;
    assert_eq!(
        out.skipped_deleted, 2,
        "the binned task and the one under it"
    );
    assert_eq!(s.live_tasks().count(), 7);
    assert_eq!(s.tags.len(), 2);

    // Projects keep their order and status; their actions sit under them.
    let blog = by_title(s, "Blog");
    let house = by_title(s, "House");
    let old = by_title(s, "Old");
    assert!(blog.order < house.order && house.order < old.order);
    assert_eq!(blog.note, "posts");
    let role = house.project.as_ref().unwrap();
    assert_eq!(role.status, ProjectStatus::OnHold);
    assert_eq!(
        role.next_review_at,
        Some(NaiveDate::from_ymd_opt(2026, 12, 27).unwrap())
    );
    assert_eq!(old.status, TaskStatus::Completed);
    assert!(old.completed_at.is_some());

    let first = by_title(s, "First post");
    let second = by_title(s, "Second post");
    assert_eq!(first.parent_id, Some(blog.id));
    assert_eq!(second.parent_id, Some(blog.id));
    assert!(first.order < second.order, "position -5 comes first");
    assert_eq!(first.status, TaskStatus::Completed);
    // 12:49:40 at +07:00
    assert_eq!(
        first.completed_at,
        Some(Utc.with_ymd_and_hms(2026, 10, 21, 5, 49, 40).unwrap())
    );
    assert!(first.waiting);
    assert_eq!(first.note, "draft");
    assert_eq!(first.start_date, NaiveDate::from_ymd_opt(2026, 12, 16));
    assert!(second.flagged);
    assert_eq!(second.energy, Some(Energy::Low));
    assert_eq!(second.due_date, NaiveDate::from_ymd_opt(2027, 1, 13));

    let outline = by_title(s, "Outline");
    assert_eq!(outline.parent_id, Some(second.id));
    assert!(outline.waiting && !outline.flagged, "0 and 1 read as flags");
    assert_eq!(outline.energy, Some(Energy::High));

    // Inbox items come after the projects.
    let rent = by_title(s, "Pay rent");
    assert_eq!(rent.parent_id, None);
    assert!(!rent.is_project());
    assert!(old.order < rent.order);
    assert_eq!(
        rent.repeat,
        Some(Repeat {
            unit: Unit::Month,
            interval: 1,
            from: RepeatFrom::Schedule
        })
    );
    assert!(rent.series_id.is_some());
    assert_eq!(rent.energy, Some(Energy::Medium));
}

#[test]
fn tags_keep_their_order_color_and_links() {
    let s = read(&export(), today(), None).unwrap().snapshot;
    let mut tags: Vec<&Tag> = s.tags.values().collect();
    tags.sort_by(|a, b| a.order.cmp(&b.order));
    assert_eq!(tags[0].name, "Home");
    assert_eq!(tags[0].color, None, "not #rrggbb");
    assert_eq!(tags[1].name, "Errands");
    assert_eq!(tags[1].color.as_deref(), Some("#f59e0b"));

    let second = by_title(&s, "Second post");
    let names: Vec<&str> = s
        .links_of(second.id)
        .iter()
        .map(|l| s.tag(l.tag_id).unwrap().name.as_str())
        .collect();
    assert_eq!(names, ["Home", "Errands"], "the repeated id counts once");
    assert_eq!(
        by_title(&s, "First post")
            .project
            .as_ref()
            .map(|p| p.review_every),
        None
    );
}

#[test]
fn other_files_are_told_apart() {
    assert!(matches!(
        read("not json", today(), None),
        Err(LaravelError::NotJson(_))
    ));
    assert!(matches!(
        read(r#"{"a": 1}"#, today(), None),
        Err(LaravelError::NotExport)
    ));
    assert!(matches!(
        read(
            r#"{"format": "focusflow-backup", "version": 1, "tasks": [], "projects": []}"#,
            today(),
            None
        ),
        Err(LaravelError::Native)
    ));
    assert!(matches!(
        read(
            r#"{"version": 2, "tasks": [], "projects": []}"#,
            today(),
            None
        ),
        Err(LaravelError::Version(2))
    ));
}
