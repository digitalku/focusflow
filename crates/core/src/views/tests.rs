use super::*;
use crate::compute::{Context, compute};
use crate::model::{FolderStatus, ProjectType, TaskStatus};
use crate::testkit::{Kit, d, ts};

const TODAY: (i32, u32, u32) = (2026, 12, 18);

fn today() -> NaiveDate {
    d(TODAY.0, TODAY.1, TODAY.2)
}

/// Titles with two spaces of indent per depth, sections separated by their
/// group name.
fn show(k: &Kit, p: Perspective, toggles: Toggles) -> Vec<String> {
    let computed = compute(
        &k.snap,
        &Context {
            today: today(),
            due_soon_days: 2,
        },
    );
    let index = TreeIndex::build(&k.snap);
    let ctx = Ctx::new(&k.snap, &computed, &index, today());
    render(&k.snap, &build(&ctx, p, toggles))
}

fn render(snap: &Snapshot, view: &View) -> Vec<String> {
    let mut out = Vec::new();
    for s in &view.sections {
        if let Some(g) = s.group {
            out.push(format!("# {g:?}"));
        }
        for r in &s.rows {
            let name = match r.item {
                Item::Folder(f) => format!("[{}]", snap.folder(f).unwrap().name),
                Item::Task(t) => snap.task(t).unwrap().title.clone(),
            };
            out.push(format!("{}{}", "  ".repeat(r.depth as usize), name));
        }
    }
    out
}

const NONE: Toggles = Toggles {
    show_deferred: false,
    show_completed: false,
    show_waiting: false,
};

const ALL: Toggles = Toggles {
    show_deferred: true,
    show_completed: true,
    show_waiting: true,
};

#[test]
fn inbox_shows_items_with_their_steps_and_hides_deferred_and_done() {
    let mut k = Kit::new();
    let a = k.action(None, "Call bank");
    k.action(Some(a), "Find account number");
    let done = k.action(None, "Done thing");
    k.t(done).status = TaskStatus::Completed;
    let later = k.action(None, "Later");
    k.t(later).start_date = Some(d(2026, 12, 25));
    let p = k.project("P", ProjectType::Parallel);
    k.action(Some(p), "In a project");

    assert_eq!(
        show(&k, Perspective::Inbox, NONE),
        ["Call bank", "  Find account number"]
    );
    assert_eq!(
        show(&k, Perspective::Inbox, ALL),
        ["Call bank", "  Find account number", "Done thing", "Later"]
    );
}

#[test]
fn hiding_a_task_hides_its_subtree() {
    let mut k = Kit::new();
    let a = k.action(None, "Waiting on Sam");
    k.t(a).waiting = true;
    k.action(Some(a), "Step");
    assert!(show(&k, Perspective::Inbox, NONE).is_empty());
    assert_eq!(
        show(
            &k,
            Perspective::Inbox,
            Toggles {
                show_waiting: true,
                ..NONE
            }
        ),
        ["Waiting on Sam", "  Step"]
    );
}

#[test]
fn projects_nest_folders_and_projects_in_user_order() {
    let mut k = Kit::new();
    let work = k.folder("Work", None, FolderStatus::Active);
    let p1 = k.project("Website", ProjectType::Parallel);
    k.t(p1).folder_id = Some(work);
    let sub = k.folder("Clients", Some(work), FolderStatus::Active);
    let p2 = k.project("Acme", ProjectType::Sequential);
    k.t(p2).folder_id = Some(sub);
    k.action(Some(p2), "Kickoff");
    let old = k.folder("Old", None, FolderStatus::Dropped);
    let p3 = k.project("Archive me", ProjectType::Parallel);
    k.t(p3).folder_id = Some(old);
    k.project("Loose project", ProjectType::SingleActions);
    // A project whose folder is gone sits at the top level.
    let p4 = k.project("Orphan", ProjectType::Parallel);
    k.t(p4).folder_id = Some(Uuid::from_u128(9));

    assert_eq!(
        show(&k, Perspective::Projects, NONE),
        [
            "[Work]",
            "  Website",
            "  [Clients]",
            "    Acme",
            "      Kickoff",
            "Loose project",
            "Orphan",
        ]
    );
    let all = show(&k, Perspective::Projects, ALL);
    assert!(all.contains(&"[Old]".to_string()));
    assert!(all.contains(&"  Archive me".to_string()));
}

#[test]
fn folder_rows_know_whether_they_have_children() {
    let mut k = Kit::new();
    k.folder("Empty", None, FolderStatus::Active);
    let full = k.folder("Full", None, FolderStatus::Active);
    let p = k.project("P", ProjectType::Parallel);
    k.t(p).folder_id = Some(full);
    let computed = compute(&k.snap, &Context::new(today(), &Default::default()));
    let index = TreeIndex::build(&k.snap);
    let ctx = Ctx::new(&k.snap, &computed, &index, today());
    let view = build(&ctx, Perspective::Projects, NONE);
    let flags: Vec<bool> = view.rows().map(|r| r.has_children).collect();
    assert_eq!(flags, [false, true, false]);
}

/// The cases of the Laravel forecast tests.
#[test]
fn forecast_groups() {
    let mut k = Kit::new();
    let yesterday = d(2026, 12, 17);
    let tomorrow = d(2026, 12, 19);
    let mk = |k: &mut Kit, title: &str, start, due| {
        let id = k.action(None, title);
        k.t(id).start_date = start;
        k.t(id).due_date = due;
        id
    };
    mk(&mut k, "Overdue", None, Some(yesterday));
    mk(&mut k, "Due today", None, Some(today()));
    mk(&mut k, "Starts today", Some(today()), None);
    mk(&mut k, "Future due", None, Some(tomorrow));
    mk(&mut k, "Deferred", Some(tomorrow), None);
    let flagged = k.action(None, "Just flagged");
    k.t(flagged).flagged = true;
    mk(&mut k, "Started, no due", Some(yesterday), None);
    mk(&mut k, "Started, due today", Some(yesterday), Some(today()));
    mk(&mut k, "Started, overdue", Some(yesterday), Some(yesterday));
    let parent = mk(&mut k, "Overdue parent", None, Some(d(2026, 12, 10)));
    k.action(Some(parent), "Following sub");

    assert_eq!(
        show(&k, Perspective::Forecast, NONE),
        [
            "# Overdue",
            "Overdue parent",
            "  Following sub",
            "Overdue",
            "Started, overdue",
            "# Today",
            "Due today",
            "Starts today",
            "# AlreadyStarted",
            "Started, due today",
            "Started, no due",
        ]
    );
    let with_deferred = show(
        &k,
        Perspective::Forecast,
        Toggles {
            show_deferred: true,
            ..NONE
        },
    );
    assert_eq!(
        &with_deferred[with_deferred.len() - 2..],
        ["# Upcoming", "Deferred"]
    );
}

#[test]
fn forecast_includes_dated_projects() {
    let mut k = Kit::new();
    let p = k.project("Launch", ProjectType::Parallel);
    k.t(p).due_date = Some(today());
    k.action(Some(p), "Ship it");
    assert_eq!(
        show(&k, Perspective::Forecast, NONE),
        ["# Today", "Launch", "  Ship it"]
    );
}

#[test]
fn flagged_shows_each_match_once() {
    let mut k = Kit::new();
    let p = k.project("P", ProjectType::Parallel);
    let a = k.action(Some(p), "Flagged parent");
    k.t(a).flagged = true;
    let b = k.action(Some(a), "Flagged child");
    k.t(b).flagged = true;
    let c = k.action(Some(p), "Plain");
    let d_ = k.action(Some(c), "Flagged under plain");
    k.t(d_).flagged = true;
    assert_eq!(
        show(&k, Perspective::Flagged, NONE),
        ["Flagged parent", "  Flagged child", "Flagged under plain"]
    );
}

#[test]
fn no_date_skips_anything_with_an_effective_date() {
    let mut k = Kit::new();
    let p = k.project("Dated", ProjectType::Parallel);
    k.t(p).due_date = Some(d(2027, 1, 5));
    k.action(Some(p), "Follows the project date");
    let q = k.project("Undated", ProjectType::Parallel);
    let a = k.action(Some(q), "Someday");
    k.action(Some(a), "Step");
    assert_eq!(show(&k, Perspective::NoDate, NONE), ["Someday", "  Step"]);
}

#[test]
fn review_lists_projects_due_for_review() {
    let mut k = Kit::new();
    let due = k.project("Due", ProjectType::Parallel);
    k.t(due).project.as_mut().unwrap().next_review_at = Some(today());
    let later = k.project("Later", ProjectType::Parallel);
    k.t(later).project.as_mut().unwrap().next_review_at = Some(d(2026, 12, 20));
    let done = k.project("Done", ProjectType::Parallel);
    k.t(done).project.as_mut().unwrap().next_review_at = Some(d(2026, 12, 1));
    k.t(done).status = TaskStatus::Completed;
    k.action(Some(due), "Step");
    assert_eq!(show(&k, Perspective::Review, NONE), ["Due"]);
}

#[test]
fn completed_is_newest_first_and_skips_archived() {
    let mut k = Kit::new();
    let a = k.action(None, "First done");
    k.t(a).status = TaskStatus::Completed;
    k.t(a).completed_at = Some(ts("2026-12-10T10:00:00Z"));
    let b = k.action(None, "Last done");
    k.t(b).status = TaskStatus::Completed;
    k.t(b).completed_at = Some(ts("2026-12-17T10:00:00Z"));
    let c = k.action(None, "Archived");
    k.t(c).status = TaskStatus::Completed;
    k.t(c).completed_at = Some(ts("2026-12-01T10:00:00Z"));
    k.t(c).archived_at = Some(ts("2026-12-02T10:00:00Z"));
    k.action(None, "Open");
    assert_eq!(
        show(&k, Perspective::Completed, ALL),
        ["Last done", "First done"]
    );
}

#[test]
fn toggles_a_perspective_does_not_offer_stay_off() {
    let mut k = Kit::new();
    let a = k.action(None, "Waiting");
    k.t(a).waiting = true;
    let b = k.action(None, "Done");
    k.t(b).status = TaskStatus::Completed;
    // No Date offers "show waiting" but not "show completed".
    assert_eq!(show(&k, Perspective::NoDate, ALL), ["Waiting"]);
}

#[test]
fn search_matches_every_word_in_title_or_note() {
    let mut k = Kit::new();
    let a = k.action(None, "Call the Bank");
    k.t(a).note = "about the mortgage".into();
    let b = k.action(None, "Bank holiday");
    k.t(b).status = TaskStatus::Completed;
    k.action(None, "Something else");
    let computed = compute(&k.snap, &Context::new(today(), &Default::default()));
    let index = TreeIndex::build(&k.snap);
    let ctx = Ctx::new(&k.snap, &computed, &index, today());
    assert_eq!(
        render(&k.snap, &search(&ctx, "bank")),
        ["Call the Bank", "Bank holiday"]
    );
    assert_eq!(
        render(&k.snap, &search(&ctx, "BANK mortgage")),
        ["Call the Bank"]
    );
    assert!(search(&ctx, "  ").is_empty());
}
