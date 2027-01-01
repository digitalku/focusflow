use super::*;
use crate::compute::{Context, compute};
use crate::model::{Energy, FolderStatus, ProjectType, TagStatus, TaskStatus};
use crate::testkit::{Kit, d, ts};

const TODAY: (i32, u32, u32) = (2026, 12, 18);

fn today() -> NaiveDate {
    d(TODAY.0, TODAY.1, TODAY.2)
}

/// Titles with two spaces of indent per depth, sections separated by their
/// group name.
fn show(k: &Kit, p: Perspective, toggles: Toggles) -> Vec<String> {
    show_filtered(k, p, toggles, &Filter::default())
}

fn show_filtered(k: &Kit, p: Perspective, toggles: Toggles, filter: &Filter) -> Vec<String> {
    show_with(k, p, toggles, filter, None)
}

fn show_focused(k: &Kit, p: Perspective, f: Focus) -> Vec<String> {
    show_with(k, p, NONE, &Filter::default(), Some(f))
}

fn show_with(
    k: &Kit,
    p: Perspective,
    toggles: Toggles,
    filter: &Filter,
    f: Option<Focus>,
) -> Vec<String> {
    let computed = compute(
        &k.snap,
        &Context {
            today: today(),
            due_soon_days: 2,
        },
    );
    let index = TreeIndex::build(&k.snap);
    let ctx = Ctx::new(&k.snap, &computed, &index, today());
    let mut view = narrow(&ctx, build(&ctx, p, toggles), filter);
    if let Some(f) = f {
        view = focus(&ctx, view, f);
    }
    render(&k.snap, &view)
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
                Item::Tag(t) => format!("<{}>", snap.tag(t).unwrap().name),
                Item::Task(t) => snap.task(t).unwrap().title.clone(),
            };
            out.push(format!("{}{}", "  ".repeat(r.depth as usize), name));
        }
    }
    out
}

const NONE: Toggles = Toggles {
    deferred: DeferredShow::Hide,
    completed: DoneShow::Hide,
    waiting: WaitingShow::Hide,
};

const ALL: Toggles = Toggles::ALL;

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
                waiting: WaitingShow::Show,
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
            deferred: DeferredShow::All,
            ..NONE
        },
    );
    assert_eq!(
        &with_deferred[with_deferred.len() - 2..],
        ["# Upcoming", "Deferred"]
    );
}

#[test]
fn forecast_lists_subtasks_with_dates_of_their_own() {
    let mut k = Kit::new();
    let top = k.action(None, "Trip");
    k.t(top).due_date = Some(d(2027, 1, 20));
    k.action(Some(top), "Pack");
    let visa = k.action(Some(top), "Visa");
    k.t(visa).due_date = Some(today());
    k.action(Some(visa), "Photo");
    // The trip itself has no group yet; only the dated subtask is listed.
    assert_eq!(
        show(&k, Perspective::Forecast, NONE),
        ["# Today", "Visa", "  Photo"]
    );
    // In one group with its parent it is listed once, under it.
    k.t(top).due_date = Some(today());
    assert_eq!(
        show(&k, Perspective::Forecast, NONE),
        ["# Today", "Trip", "  Pack", "  Visa", "    Photo"]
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

#[test]
fn tags_show_the_tag_tree_with_each_tags_actions() {
    let mut k = Kit::new();
    let places = k.tag("Places", None, TagStatus::Active);
    let office = k.tag("Office", Some(places), TagStatus::Active);
    let people = k.tag("People", None, TagStatus::Active);
    let old = k.tag("Old", None, TagStatus::Dropped);
    let p = k.project("P", ProjectType::Parallel);
    let print = k.action(Some(p), "Print forms");
    let staple = k.action(Some(print), "Staple");
    let call = k.action(None, "Call Budi");
    let done = k.action(None, "Done thing");
    k.t(done).status = TaskStatus::Completed;
    k.link(print, office);
    k.link(staple, office); // shown once, under its tagged parent
    k.link(call, people);
    k.link(call, office); // a task with two tags is under both
    k.link(done, people);
    k.link(call, old);
    // Order keys: Places, Office, People, Old were all made with the same key,
    // so they sort by id (creation order here).
    assert_eq!(
        show(&k, Perspective::Tags, NONE),
        [
            "<Places>",
            "  <Office>",
            "    Print forms",
            "      Staple",
            "    Call Budi",
            "<People>",
            "  Call Budi",
        ]
    );
    // Dropped tags and completed tasks come with "show completed".
    let all = show(&k, Perspective::Tags, ALL);
    assert!(all.contains(&"  Done thing".to_string()));
    assert_eq!(all.last().unwrap(), "  Call Budi");
    assert!(all.contains(&"<Old>".to_string()));
}

#[test]
fn tag_tree_rows_know_their_children() {
    let mut k = Kit::new();
    let places = k.tag("Places", None, TagStatus::Active);
    k.tag("Office", Some(places), TagStatus::Active);
    k.tag("Empty", None, TagStatus::Active);
    let computed = compute(
        &k.snap,
        &Context {
            today: today(),
            due_soon_days: 2,
        },
    );
    let index = TreeIndex::build(&k.snap);
    let ctx = Ctx::new(&k.snap, &computed, &index, today());
    let v = build(&ctx, Perspective::Tags, NONE);
    let kids: Vec<bool> = v.rows().map(|r| r.has_children).collect();
    assert_eq!(kids, [true, false, false]);
}

#[test]
fn the_quick_filter_keeps_matches_with_their_context_and_steps() {
    let mut k = Kit::new();
    let places = k.tag("Places", None, TagStatus::Active);
    let office = k.tag("Office", Some(places), TagStatus::Active);
    let f = k.folder("Work", None, FolderStatus::Active);
    let p = k.project("P", ProjectType::Parallel);
    k.t(p).folder_id = Some(f);
    let a = k.action(Some(p), "a");
    let a1 = k.action(Some(a), "a1");
    k.action(Some(a1), "a11");
    k.action(Some(p), "b");
    let c = k.action(Some(p), "c");
    let c1 = k.action(Some(c), "c1");
    k.action(Some(c), "c2");
    k.action(None, "inbox");
    k.link(a1, office);
    k.link(c1, office);
    k.t(c).energy = Some(Energy::Low);

    // Filtering by the parent tag includes its child tags.
    let by_tag = Filter {
        tags: vec![places],
        energy: None,
    };
    assert_eq!(
        show_filtered(&k, Perspective::Projects, NONE, &by_tag),
        [
            "[Work]",
            "  P",
            "    a",
            "      a1",
            "        a11",
            "    c",
            "      c1"
        ]
    );
    assert!(show_filtered(&k, Perspective::Inbox, NONE, &by_tag).is_empty());

    // Energy is the effective one: c's steps follow c.
    let low = Filter {
        tags: vec![],
        energy: Some(EnergyFilter::Is(Energy::Low)),
    };
    assert_eq!(
        show_filtered(&k, Perspective::Projects, NONE, &low),
        ["[Work]", "  P", "    c", "      c1", "      c2"]
    );
    // Both: tag and energy.
    let both = Filter {
        tags: vec![office],
        energy: Some(EnergyFilter::Is(Energy::Low)),
    };
    assert_eq!(
        show_filtered(&k, Perspective::Projects, NONE, &both),
        ["[Work]", "  P", "    c", "      c1"]
    );
    let unset = Filter {
        tags: vec![],
        energy: Some(EnergyFilter::NotSet),
    };
    assert_eq!(
        show_filtered(&k, Perspective::Inbox, NONE, &unset),
        ["inbox"]
    );
}

#[test]
fn focus_narrows_to_a_project_or_a_folder_with_what_is_inside() {
    let mut k = Kit::new();
    let work = k.folder("Work", None, FolderStatus::Active);
    let clients = k.folder("Clients", Some(work), FolderStatus::Active);
    let home = k.folder("Home", None, FolderStatus::Active);
    let acme = k.project("Acme", ProjectType::Parallel);
    k.t(acme).folder_id = Some(clients);
    let paint = k.project("Paint", ProjectType::Parallel);
    k.t(paint).folder_id = Some(home);
    let loose = k.project("Loose", ProjectType::Parallel);
    let a = k.action(Some(acme), "Call Acme");
    k.action(Some(a), "Find number");
    let b = k.action(Some(paint), "Buy paint");
    let c = k.action(Some(loose), "Loose end");
    let i = k.action(None, "Inbox item");
    let phone = k.tag("Phone", None, TagStatus::Active);
    for t in [a, b, c, i] {
        k.t(t).flagged = true;
        k.link(t, phone);
    }

    let snap = &k.snap;
    assert_eq!(Focus::of(snap, work), Some(Focus::Folder(work)));
    assert_eq!(Focus::of(snap, acme), Some(Focus::Project(acme)));
    assert_eq!(Focus::of(snap, a), None, "an action is not a focus");
    assert_eq!(Focus::of(snap, phone), None);

    // A folder: its subfolders and their projects, with the folders above.
    let on_work = Focus::Folder(work);
    assert_eq!(
        show_focused(&k, Perspective::Projects, on_work),
        [
            "[Work]",
            "  [Clients]",
            "    Acme",
            "      Call Acme",
            "        Find number"
        ]
    );
    assert_eq!(
        show_focused(&k, Perspective::Projects, Focus::Folder(clients)),
        [
            "[Work]",
            "  [Clients]",
            "    Acme",
            "      Call Acme",
            "        Find number"
        ]
    );
    // A project: only it, under its folders.
    assert_eq!(
        show_focused(&k, Perspective::Projects, Focus::Project(paint)),
        ["[Home]", "  Paint", "    Buy paint"]
    );
    assert_eq!(
        show_focused(&k, Perspective::Flagged, Focus::Project(loose)),
        ["Loose end"]
    );
    // Inbox items are in no project, so never in a focus.
    assert_eq!(
        show_focused(&k, Perspective::Flagged, on_work),
        ["Call Acme", "  Find number"]
    );
    assert!(show_focused(&k, Perspective::Inbox, on_work).is_empty());
    assert_eq!(
        show_focused(&k, Perspective::Tags, Focus::Project(paint)),
        ["<Phone>", "  Buy paint"]
    );
    // Gone: the focus no longer exists.
    k.t(paint).deleted = true;
    assert!(!Focus::Project(paint).exists(&k.snap));
    assert!(Focus::Folder(home).exists(&k.snap));
}

#[test]
fn recent_soon_and_only_waiting() {
    let mut k = Kit::new();
    let p = k.project("P", ProjectType::Parallel);
    let old = k.action(Some(p), "Done long ago");
    k.t(old).status = TaskStatus::Completed;
    k.t(old).completed_at = Some(ts("2026-12-01T10:00:00Z"));
    let fresh = k.action(Some(p), "Done this week");
    k.t(fresh).status = TaskStatus::Completed;
    k.t(fresh).completed_at = Some(ts("2026-12-12T10:00:00Z"));
    let dropped = k.action(Some(p), "Dropped today");
    k.t(dropped).status = TaskStatus::Dropped;
    k.t(dropped).dropped_at = Some(ts("2026-12-18T08:00:00Z"));
    // Its parent was completed recently: it follows the parent.
    let done_group = k.action(Some(p), "Group done yesterday");
    k.t(done_group).status = TaskStatus::Completed;
    k.t(done_group).completed_at = Some(ts("2026-12-17T08:00:00Z"));
    k.action(Some(done_group), "Step");
    let soon = k.action(Some(p), "Starts in 3 days");
    k.t(soon).start_date = Some(d(2026, 12, 21));
    let later = k.action(Some(p), "Starts next month");
    k.t(later).start_date = Some(d(2027, 1, 20));
    let waiting = k.action(Some(p), "Waiting on Sam");
    k.t(waiting).waiting = true;
    k.action(Some(p), "Plain");

    let with = |t: Toggles| show(&k, Perspective::Projects, t);
    assert_eq!(with(NONE), ["P", "  Plain"]);
    // The week counts today and the 6 days before: the 12th is in.
    assert_eq!(
        with(Toggles {
            completed: DoneShow::Recent,
            ..NONE
        }),
        [
            "P",
            "  Done this week",
            "  Dropped today",
            "  Group done yesterday",
            "    Step",
            "  Plain"
        ]
    );
    assert_eq!(
        with(Toggles {
            deferred: DeferredShow::Soon,
            ..NONE
        }),
        ["P", "  Starts in 3 days", "  Plain"]
    );
    assert_eq!(
        with(Toggles {
            waiting: WaitingShow::Only,
            ..NONE
        }),
        ["P", "  Waiting on Sam"]
    );
    assert_eq!(
        show(
            &k,
            Perspective::Forecast,
            Toggles {
                deferred: DeferredShow::Soon,
                ..NONE
            }
        ),
        ["# Upcoming", "Starts in 3 days"]
    );
}

#[test]
fn tasks_just_checked_off_stay_listed_with_their_subtree() {
    let mut k = Kit::new();
    let p = k.project("P", ProjectType::Parallel);
    let now = k.action(Some(p), "Done just now");
    k.t(now).status = TaskStatus::Completed;
    k.action(Some(now), "Its step");
    let before = k.action(Some(p), "Done before");
    k.t(before).status = TaskStatus::Completed;
    k.action(Some(p), "Open");

    let computed = compute(
        &k.snap,
        &Context {
            today: today(),
            due_soon_days: 2,
        },
    );
    let index = TreeIndex::build(&k.snap);
    let kept = HashSet::from([now]);
    let ctx = Ctx::new(&k.snap, &computed, &index, today()).keeping(&kept);
    let shown = |p| render(&k.snap, &build(&ctx, p, NONE));

    assert_eq!(
        shown(Perspective::Projects),
        ["P", "  Done just now", "    Its step", "  Open"]
    );
    // Perspectives that list only what is left to do keep it too.
    assert_eq!(
        shown(Perspective::NoDate),
        ["Done just now", "  Its step", "Open"]
    );
    // Without it, the view is as before.
    assert_eq!(show(&k, Perspective::Projects, NONE), ["P", "  Open"]);
}

#[test]
fn tasks_just_given_other_dates_stay_listed() {
    let mut k = Kit::new();
    let later = k.action(None, "Now starts next month");
    k.t(later).start_date = Some(d(2027, 1, 20));
    let dated = k.action(None, "Now has a due date");
    k.t(dated).due_date = Some(d(2026, 12, 18));
    k.action(None, "Untouched");

    let computed = compute(
        &k.snap,
        &Context {
            today: today(),
            due_soon_days: 2,
        },
    );
    let index = TreeIndex::build(&k.snap);
    let kept = HashSet::from([later, dated]);
    let ctx = Ctx::new(&k.snap, &computed, &index, today()).keeping(&kept);
    let shown = |p| render(&k.snap, &build(&ctx, p, NONE));

    // Deferred past what the toggles show.
    assert_eq!(
        shown(Perspective::Inbox),
        ["Now starts next month", "Now has a due date", "Untouched"]
    );
    // No longer without a date.
    assert_eq!(
        shown(Perspective::NoDate),
        ["Now starts next month", "Now has a due date", "Untouched"]
    );
    // Moved to Upcoming although deferred tasks are hidden.
    assert_eq!(
        shown(Perspective::Forecast),
        [
            "# Today",
            "Now has a due date",
            "# Upcoming",
            "Now starts next month"
        ]
    );
    assert_eq!(show(&k, Perspective::NoDate, NONE), ["Untouched"]);
}

#[test]
fn tasks_moved_away_are_held_where_they_were() {
    let mut k = Kit::new();
    let p = k.project("P", ProjectType::Parallel);
    k.action(None, "First");
    let moved = k.action(None, "Moved");
    k.action(Some(moved), "Its step");
    k.action(None, "Last");
    let gone = k.action(None, "Deleted");

    let ctx_of = |snap: &Snapshot| {
        let computed = compute(
            snap,
            &Context {
                today: today(),
                due_soon_days: 2,
            },
        );
        let index = TreeIndex::build(snap);
        (computed, index)
    };
    let (c, i) = ctx_of(&k.snap);
    let prev = build(
        &Ctx::new(&k.snap, &c, &i, today()),
        Perspective::Inbox,
        NONE,
    );

    // Moved into P, and another one gone for good.
    k.t(moved).parent_id = Some(p);
    k.snap.tasks.remove(&gone);
    let (c, i) = ctx_of(&k.snap);
    let next = build(
        &Ctx::new(&k.snap, &c, &i, today()),
        Perspective::Inbox,
        NONE,
    );
    assert_eq!(render(&k.snap, &next), ["First", "Last"]);

    // The caller keeps only tasks that are still there.
    let kept = |id| (id == moved || id == gone) && k.snap.task(id).is_some();
    let held = hold(&prev, next.clone(), kept);
    assert_eq!(
        render(&k.snap, &held),
        ["First", "Moved", "  Its step", "Last"]
    );
    // Held again on the next change, from the view as shown.
    assert_eq!(
        render(&k.snap, &hold(&held, next.clone(), kept)),
        render(&k.snap, &held)
    );
    // Not kept: gone.
    assert_eq!(
        render(&k.snap, &hold(&prev, next, |_| false)),
        ["First", "Last"]
    );
}

#[test]
fn a_held_row_brings_back_its_section() {
    let a = Uuid::from_u128(1);
    let b = Uuid::from_u128(2);
    let row = |id| Row {
        item: Item::Task(id),
        depth: 0,
        has_children: false,
    };
    let prev = View {
        sections: vec![
            Section {
                group: Some(Group::Today),
                rows: vec![row(a)],
            },
            Section {
                group: Some(Group::Upcoming),
                rows: vec![row(b)],
            },
        ],
    };
    let next = View {
        sections: vec![Section {
            group: Some(Group::Upcoming),
            rows: vec![row(b)],
        }],
    };
    let held = hold(&prev, next, |id| id == a);
    let groups: Vec<_> = held.sections.iter().map(|s| s.group).collect();
    assert_eq!(groups, [Some(Group::Today), Some(Group::Upcoming)]);
    assert_eq!(held.sections[0].rows, [row(a)]);
}
