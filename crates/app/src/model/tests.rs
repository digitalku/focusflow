use super::*;
use focusflow_core::views::Item;

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, 18).unwrap()
}

fn model() -> Model {
    Model::with_today(Store::open_in_memory(Uuid::from_u128(1)).unwrap(), today()).unwrap()
}

fn titles(m: &Model, p: Perspective) -> Vec<String> {
    m.view(p, Toggles::default())
        .rows()
        .map(|r| match r.item {
            Item::Task(id) => format!(
                "{}{}",
                "  ".repeat(r.depth as usize),
                m.snap.task(id).unwrap().title
            ),
            Item::Folder(id) => format!(
                "{}[{}]",
                "  ".repeat(r.depth as usize),
                m.snap.folder(id).unwrap().name
            ),
            Item::Tag(id) => format!(
                "{}<{}>",
                "  ".repeat(r.depth as usize),
                m.snap.tag(id).unwrap().name
            ),
        })
        .collect()
}

#[test]
fn new_tasks_go_to_the_end_of_their_list() {
    let mut m = model();
    m.add_task("one", Place::Inbox, false).unwrap();
    m.add_task("  two  ", Place::Inbox, true).unwrap();
    let p = m.add_project("Home", None).unwrap();
    m.add_task("a", Place::Under(p), false).unwrap();
    m.add_task("b", Place::Under(p), false).unwrap();
    assert_eq!(titles(&m, Perspective::Inbox), ["one", "two"]);
    assert_eq!(titles(&m, Perspective::Projects), ["Home", "  a", "  b"]);
    assert_eq!(titles(&m, Perspective::Flagged), ["two"]);
}

#[test]
fn a_task_beside_a_subtask_is_a_subtask_too() {
    let mut m = model();
    let p = m.add_project("Home", None).unwrap();
    let top = m.add_task("top", Place::Under(p), false).unwrap();
    let step = m.add_task("step", Place::Under(top), false).unwrap();
    let inbox = m.add_task("inbox", Place::Inbox, false).unwrap();
    for outline in [true, false] {
        assert_eq!(m.place_beside(step, outline), (Some(top), step));
        assert_eq!(m.place_beside(top, outline), (Some(p), top));
        assert_eq!(m.place_beside(inbox, outline), (None, inbox));
    }
    // A done task takes no new subtask from a list that is not the outline.
    m.complete(top, true).unwrap();
    assert_eq!(m.place_beside(step, false), (Some(p), top));
    assert_eq!(m.place_beside(step, true), (Some(top), step));
}

#[test]
fn new_projects_get_the_default_review() {
    let mut m = model();
    let p = m.add_project("Home", None).unwrap();
    let role = m.snap.task(p).unwrap().project.clone().unwrap();
    assert_eq!(role.next_review_at, NaiveDate::from_ymd_opt(2026, 12, 25));
}

#[test]
fn editing_without_a_change_writes_nothing() {
    let mut m = model();
    let id = m.add_task("same", Place::Inbox, false).unwrap();
    let before = m.store().last_clock();
    assert!(!m.edit_task(id, |t| t.title = "same".into()).unwrap());
    assert_eq!(m.store().last_clock(), before);
    assert!(m.edit_task(id, |t| t.title = "new".into()).unwrap());
    assert_ne!(m.store().last_clock(), before);
}

#[test]
fn moving_refuses_a_cycle() {
    let mut m = model();
    let p = m.add_project("P", None).unwrap();
    let a = m.add_task("a", Place::Under(p), false).unwrap();
    let b = m.add_task("b", Place::Under(a), false).unwrap();
    assert!(matches!(m.move_task(a, Some(b)), Err(ModelError::Cycle)));
    assert!(matches!(m.move_task(a, Some(a)), Err(ModelError::Cycle)));
    m.move_task(b, None).unwrap();
    assert_eq!(titles(&m, Perspective::Inbox), ["b"]);
    m.move_task(b, Some(p)).unwrap();
    assert_eq!(titles(&m, Perspective::Projects), ["P", "  a", "  b"]);
}

#[test]
fn completing_a_parent_asks_first() {
    let mut m = model();
    let a = m.add_task("a", Place::Inbox, false).unwrap();
    m.add_task("step", Place::Under(a), false).unwrap();
    assert_eq!(
        m.complete(a, false).unwrap(),
        Outcome::NeedsConfirmation {
            remaining_children: 1
        }
    );
    assert!(!m.is_done(a));
    assert!(matches!(m.complete(a, true).unwrap(), Outcome::Done(_)));
    assert!(m.is_done(a));
    m.uncomplete(a).unwrap();
    assert!(!m.is_done(a));
}

#[test]
fn delete_and_restore() {
    let mut m = model();
    let a = m.add_task("a", Place::Inbox, false).unwrap();
    m.add_task("step", Place::Under(a), false).unwrap();
    m.delete(a).unwrap();
    assert!(titles(&m, Perspective::Inbox).is_empty());
    let deleted = m.recently_deleted().unwrap();
    assert_eq!(deleted.len(), 1);
    assert_eq!(m.restore(a).unwrap().len(), 2);
    assert_eq!(titles(&m, Perspective::Inbox), ["a", "  step"]);
}

#[test]
fn deleting_a_folder_keeps_its_contents() {
    let mut m = model();
    let outer = m.add_folder("Outer", None).unwrap();
    let inner = m.add_folder("Inner", Some(outer)).unwrap();
    m.add_project("P", Some(inner)).unwrap();
    m.add_folder("Sub", Some(inner)).unwrap();
    m.delete_folder(inner).unwrap();
    assert_eq!(
        titles(&m, Perspective::Projects),
        ["[Outer]", "  P", "  [Sub]"]
    );
}

#[test]
fn inbox_items_turn_into_projects_and_back() {
    let mut m = model();
    let a = m.add_task("Plan trip", Place::Inbox, false).unwrap();
    m.add_task("Book flights", Place::Under(a), false).unwrap();
    m.set_project(a, true).unwrap();
    assert!(titles(&m, Perspective::Inbox).is_empty());
    assert_eq!(
        titles(&m, Perspective::Projects),
        ["Plan trip", "  Book flights"]
    );
    assert_eq!(m.projects().len(), 1);
    m.set_project(a, false).unwrap();
    assert_eq!(
        titles(&m, Perspective::Inbox),
        ["Plan trip", "  Book flights"]
    );
}

#[test]
fn hashtags_in_quick_entry_tag_the_task() {
    let mut m = model();
    let deep = m.add_tag("Deep work", None).unwrap();
    let errands = m.add_tag("Errands", None).unwrap();
    let a = m
        .add_from_text(
            "Fix issue #123 #deep-work  in C# #nope #Errands",
            Place::Inbox,
            false,
            &[],
        )
        .unwrap();
    assert_eq!(m.snap.task(a).unwrap().title, "Fix issue #123 in C# #nope");
    let tags: Vec<Uuid> = m.tags_of(a).iter().map(|t| t.id).collect();
    assert_eq!(tags, [deep, errands]);
    // A tag given by the view comes after the typed ones, once.
    let b = m
        .add_from_text("Call #errands", Place::Inbox, false, &[deep, errands])
        .unwrap();
    let tags: Vec<Uuid> = m.tags_of(b).iter().map(|t| t.id).collect();
    assert_eq!(tags, [errands, deep]);
    assert_eq!(
        titles(&m, Perspective::Tags),
        [
            "<Deep work>",
            "  Fix issue #123 in C# #nope",
            "  Call",
            "<Errands>",
            "  Fix issue #123 in C# #nope",
            "  Call"
        ]
    );
}

#[test]
fn tags_nest_and_refuse_a_cycle() {
    let mut m = model();
    let places = m.add_tag("Places", None).unwrap();
    let office = m.add_tag("Office", None).unwrap();
    assert!(m.move_tag(office, Some(places)).unwrap());
    assert!(!m.move_tag(office, Some(places)).unwrap());
    assert!(matches!(
        m.move_tag(places, Some(office)),
        Err(ModelError::Cycle)
    ));
    let names: Vec<(String, u32)> = m.tags().into_iter().map(|(_, n, d)| (n, d)).collect();
    assert_eq!(names, [("Places".into(), 0), ("Office".into(), 1)]);

    // Dropped tags leave the pickers but still name a tag in quick entry.
    m.edit_tag(office, |t| t.status = TagStatus::Dropped)
        .unwrap();
    assert_eq!(m.tags().len(), 1);
    assert_eq!(m.find_tag("office"), Some(office));
}

#[test]
fn deleting_a_tag_keeps_its_tasks_and_child_tags() {
    let mut m = model();
    let places = m.add_tag("Places", None).unwrap();
    let office = m.add_tag("Office", Some(places)).unwrap();
    let a = m.add_task("a", Place::Inbox, false).unwrap();
    m.tag_task(a, places).unwrap();
    m.tag_task(a, office).unwrap();
    m.delete_tag(places).unwrap();
    assert!(m.snap.tag(places).is_none());
    assert_eq!(m.snap.tag(office).unwrap().parent_id, None);
    let tags: Vec<Uuid> = m.tags_of(a).iter().map(|t| t.id).collect();
    assert_eq!(tags, [office]);
    assert_eq!(titles(&m, Perspective::Inbox), ["a"]);

    m.untag_task(a, office).unwrap();
    assert!(m.tags_of(a).is_empty());
    // Stored, not just in memory.
    m.reload().unwrap();
    assert!(m.tags_of(a).is_empty());
    assert!(m.snap.tag(places).is_none());
}

#[test]
fn new_actions_in_a_project_start_with_its_default_tags() {
    let mut m = model();
    let office = m.add_tag("Office", None).unwrap();
    let phone = m.add_tag("Phone", None).unwrap();
    let errands = m.add_tag("Errands", None).unwrap();
    let p = m.add_project("Launch", None).unwrap();
    assert!(m.add_default_tag(p, office).unwrap());
    assert!(m.add_default_tag(p, phone).unwrap());
    assert!(!m.add_default_tag(p, office).unwrap());
    let ids = |tags: Vec<&Tag>| -> Vec<Uuid> { tags.iter().map(|t| t.id).collect() };
    assert_eq!(ids(m.default_tags_of(p)), [office, phone]);

    // Typed tags first, then the defaults, each once.
    let a = m
        .add_from_text("Call printer #phone #errands", Place::Under(p), false, &[])
        .unwrap();
    assert_eq!(ids(m.tags_of(a)), [phone, errands, office]);
    // A step inside an action of the project gets them too.
    let b = m
        .add_tagged_task("Step", Place::Under(a), false, &[])
        .unwrap();
    assert_eq!(ids(m.tags_of(b)), [office, phone]);
    // Only new actions: one moved in keeps its own tags.
    let c = m.add_task("Inbox item", Place::Inbox, false).unwrap();
    assert!(m.tags_of(c).is_empty());
    m.move_task(c, Some(p)).unwrap();
    assert!(m.tags_of(c).is_empty());

    // A dropped default is skipped; a deleted one leaves the list.
    m.edit_tag(phone, |t| t.status = TagStatus::Dropped)
        .unwrap();
    let d = m.add_task("d", Place::Under(p), false).unwrap();
    assert_eq!(ids(m.tags_of(d)), [office]);
    m.delete_tag(office).unwrap();
    m.reload().unwrap();
    assert_eq!(ids(m.default_tags_of(p)), [phone]);
    assert!(m.remove_default_tag(p, phone).unwrap());
    assert!(m.default_tags_of(p).is_empty());
}

#[test]
fn moving_actions_by_position_indent_and_outdent() {
    let mut m = model();
    let p = m.add_project("P", None).unwrap();
    let a = m.add_task("a", Place::Under(p), false).unwrap();
    let b = m.add_task("b", Place::Under(p), false).unwrap();
    let c = m.add_task("c", Place::Under(p), false).unwrap();
    let projects = |m: &Model| titles(m, Perspective::Projects);
    assert_eq!(projects(&m), ["P", "  a", "  b", "  c"]);

    // Before and after another action.
    assert!(
        m.move_item(Item::Task(c), Spot::Before(Item::Task(a)))
            .unwrap()
    );
    assert_eq!(projects(&m), ["P", "  c", "  a", "  b"]);
    assert!(
        m.move_item(Item::Task(c), Spot::After(Item::Task(a)))
            .unwrap()
    );
    assert_eq!(projects(&m), ["P", "  a", "  c", "  b"]);

    // Indent: into the action above, as its last step; outdent: back after it.
    assert!(m.indent(c).unwrap());
    assert!(m.indent(b).unwrap());
    assert_eq!(projects(&m), ["P", "  a", "    c", "    b"]);
    assert!(!m.indent(a).unwrap(), "nothing above a");
    assert!(m.outdent(c).unwrap());
    assert_eq!(projects(&m), ["P", "  a", "    b", "  c"]);
    assert!(!m.outdent(a).unwrap(), "a project's action stays in it");

    // Into another action; never into itself or its own steps.
    assert!(matches!(
        m.move_item(Item::Task(a), Spot::Into(Item::Task(b))),
        Err(ModelError::Cycle)
    ));
    assert!(matches!(
        m.move_item(Item::Task(a), Spot::Before(Item::Task(p))),
        Err(ModelError::NotThere(_))
    ));

    // Inbox items reorder among themselves; a step leaves to the Inbox.
    let x = m.add_task("x", Place::Inbox, false).unwrap();
    let y = m.add_task("y", Place::Inbox, false).unwrap();
    assert!(
        m.move_item(Item::Task(y), Spot::Before(Item::Task(x)))
            .unwrap()
    );
    assert!(
        m.move_item(Item::Task(b), Spot::After(Item::Task(x)))
            .unwrap()
    );
    assert_eq!(titles(&m, Perspective::Inbox), ["y", "x", "b"]);
    assert!(m.indent(b).unwrap());
    assert_eq!(titles(&m, Perspective::Inbox), ["y", "x", "  b"]);
    assert!(m.outdent(b).unwrap());
    assert_eq!(titles(&m, Perspective::Inbox), ["y", "x", "b"]);
}

#[test]
fn moving_projects_and_folders() {
    let mut m = model();
    let work = m.add_folder("Work", None).unwrap();
    let home = m.add_folder("Home", None).unwrap();
    let p = m.add_project("P", None).unwrap();
    let q = m.add_project("Q", Some(work)).unwrap();
    let projects = |m: &Model| titles(m, Perspective::Projects);
    assert_eq!(projects(&m), ["[Work]", "  Q", "[Home]", "P"]);

    assert!(
        m.move_item(Item::Task(p), Spot::Into(Item::Folder(home)))
            .unwrap()
    );
    assert!(
        m.move_item(Item::Task(q), Spot::Before(Item::Task(p)))
            .unwrap()
    );
    assert_eq!(projects(&m), ["[Work]", "[Home]", "  Q", "  P"]);
    assert!(
        m.move_item(Item::Folder(home), Spot::Before(Item::Folder(work)))
            .unwrap()
    );
    assert!(
        m.move_item(Item::Folder(work), Spot::Into(Item::Folder(home)))
            .unwrap()
    );
    assert_eq!(projects(&m), ["[Home]", "  Q", "  P", "  [Work]"]);
    assert!(matches!(
        m.move_item(Item::Folder(home), Spot::Into(Item::Folder(work))),
        Err(ModelError::Cycle)
    ));
    assert!(matches!(
        m.move_item(Item::Task(p), Spot::Into(Item::Task(q))),
        Err(ModelError::NotThere(_))
    ));
    // Stored, not just in memory.
    m.reload().unwrap();
    assert_eq!(projects(&m), ["[Home]", "  Q", "  P", "  [Work]"]);
}

#[test]
fn a_new_task_goes_right_after_its_sibling() {
    let mut m = model();
    let p = m.add_project("P", None).unwrap();
    let a = m.add_task("a", Place::Under(p), false).unwrap();
    m.add_task("b", Place::Under(p), false).unwrap();
    let after_a = NewTask {
        after: Some(a),
        ..NewTask::new(Place::Under(p))
    };
    let id = m.add_new(&after_a, "a2").unwrap();
    assert_eq!(id, after_a.id, "the id chosen up front");
    assert_eq!(
        titles(&m, Perspective::Projects),
        ["P", "  a", "  a2", "  b"]
    );
    // Not a sibling there: last.
    let elsewhere = NewTask {
        after: Some(p),
        ..NewTask::new(Place::Under(p))
    };
    m.add_new(&elsewhere, "z").unwrap();
    assert_eq!(
        titles(&m, Perspective::Projects),
        ["P", "  a", "  a2", "  b", "  z"]
    );
    // In the Inbox too.
    let x = m.add_task("x", Place::Inbox, false).unwrap();
    m.add_task("y", Place::Inbox, false).unwrap();
    let after_x = NewTask {
        after: Some(x),
        ..NewTask::new(Place::Inbox)
    };
    m.add_new(&after_x, "x2").unwrap();
    assert_eq!(titles(&m, Perspective::Inbox), ["x", "x2", "y"]);
}

#[test]
fn placing_between_equal_keys_moves_the_later_ones_on() {
    let mut m = model();
    // Two devices handed out the same key.
    let a = m.add_task("a", Place::Inbox, false).unwrap();
    let b = m.add_task("b", Place::Inbox, false).unwrap();
    m.add_task("c", Place::Inbox, false).unwrap();
    let key = m.snap.task(a).unwrap().order.clone();
    m.edit_task(b, |t| t.order = key).unwrap();
    let first = if a < b { "a" } else { "b" };
    let (x, y) = if a < b { (a, "b") } else { (b, "a") };

    let after_first = NewTask {
        after: Some(x),
        ..NewTask::new(Place::Inbox)
    };
    m.add_new(&after_first, "new").unwrap();
    assert_eq!(titles(&m, Perspective::Inbox), [first, "new", y, "c"]);

    // Moving goes through the same place.
    let c = m.add_task("d", Place::Inbox, false).unwrap();
    let new_key = m.snap.task(after_first.id).unwrap().order.clone();
    m.edit_task(c, |t| t.order = new_key).unwrap();
    let shown = titles(&m, Perspective::Inbox);
    let (lo, hi) = if after_first.id < c {
        ("new", "d")
    } else {
        ("d", "new")
    };
    assert_eq!(shown, [first, lo, hi, y, "c"]);
    let lo_id = if lo == "new" { after_first.id } else { c };
    let z = m.add_task("z", Place::Inbox, false).unwrap();
    assert!(
        m.move_item(Item::Task(z), Spot::After(Item::Task(lo_id)))
            .unwrap()
    );
    assert_eq!(titles(&m, Perspective::Inbox), [first, lo, "z", hi, y, "c"]);
}

#[test]
fn the_project_column_lists_folders_and_open_projects() {
    let mut m = model();
    let work = m.add_folder("Work", None).unwrap();
    let clients = m.add_folder("Clients", Some(work)).unwrap();
    let acme = m.add_project("Acme", Some(clients)).unwrap();
    m.add_project("Report", Some(work)).unwrap();
    let done = m.add_project("Done", Some(work)).unwrap();
    let old = m.add_folder("Old", None).unwrap();
    m.add_project("Trip", None).unwrap();
    m.complete(done, true).unwrap();
    m.edit_folder(old, |f| f.status = FolderStatus::Dropped)
        .unwrap();

    let lines = |m: &Model, within| -> Vec<String> {
        m.project_tree(within)
            .iter()
            .map(|l| format!("{}{}", "  ".repeat(l.depth as usize), l.name))
            .collect()
    };
    assert_eq!(
        lines(&m, None),
        ["Work", "  Clients", "    Acme", "  Report", "Trip"]
    );
    assert_eq!(
        lines(&m, Some(Focus::Folder(work))),
        ["Work", "  Clients", "    Acme", "  Report"]
    );
    assert_eq!(lines(&m, Some(Focus::Project(acme))), ["Acme"]);
    let tree = m.project_tree(None);
    assert_eq!(tree[0].kind, None, "a folder");
    assert!(tree[2].kind.is_some(), "a project");
}

#[test]
fn a_new_task_takes_its_dates_and_repeat_where_it_may_have_them() {
    use focusflow_core::model::{Repeat, RepeatFrom, Unit};
    let mut m = model();
    let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 21);
    let rule = Repeat {
        unit: Unit::Week,
        interval: 1,
        from: RepeatFrom::Schedule,
    };
    let top = NewTask {
        start: day,
        due: day,
        repeat: Some(rule),
        ..NewTask::new(Place::Inbox)
    };
    let a = m.add_new(&top, "a").unwrap();
    let t = m.snap.task(a).unwrap();
    assert_eq!((t.start_date, t.due_date, t.repeat), (day, day, Some(rule)));
    // Inside another task: dates of its own, but no repeat.
    let inner = NewTask {
        start: day,
        repeat: Some(rule),
        ..NewTask::new(Place::Under(a))
    };
    let b = m.add_new(&inner, "b").unwrap();
    let t = m.snap.task(b).unwrap();
    assert_eq!((t.start_date, t.repeat), (day, None));
    // Without its own due date it shows the one it follows.
    let (start, due) = m.dates(b).unwrap();
    assert_eq!((start.date, start.follows), (day, false));
    assert_eq!((due.date, due.follows), (day, true));
    assert_eq!(m.row_shows_dates(b, 1), (true, false));
    assert_eq!(m.row_shows_dates(a, 1), (true, true));
}

/// Every live item with its fields, to compare whole states.
fn state(m: &Model) -> Vec<String> {
    let s = &m.snap;
    let mut all: Vec<String> = s.live_tasks().map(|t| format!("{t:?}")).collect();
    all.extend(
        s.folders
            .values()
            .filter(|f| !f.deleted)
            .map(|f| format!("{f:?}")),
    );
    all.extend(
        s.tags
            .values()
            .filter(|t| !t.deleted)
            .map(|t| format!("{t:?}")),
    );
    all.extend(
        s.task_tags
            .values()
            .filter(|l| !l.deleted)
            .map(|l| format!("{l:?}")),
    );
    all.sort();
    all
}

#[test]
fn every_edit_can_be_undone_and_redone() {
    let mut m = model();
    let work = m.add_folder("Work", None).unwrap();
    let p = m.add_project("P", Some(work)).unwrap();
    let a = m.add_task("a", Place::Under(p), false).unwrap();
    let step = m.add_task("step", Place::Under(a), false).unwrap();
    let c = m.add_task("c", Place::Under(p), false).unwrap();
    let tag = m.add_tag("home", None).unwrap();
    m.tag_tasks(&[a], tag).unwrap();
    m.edit_task(c, |t| {
        t.start_date = Some(today());
        t.repeat = Some(focusflow_core::model::Repeat {
            unit: focusflow_core::model::Unit::Week,
            interval: 1,
            from: focusflow_core::model::RepeatFrom::Schedule,
        });
    })
    .unwrap();
    let start = state(&m);

    type Edit = fn(&mut Model, [Uuid; 6]) -> Result<()>;
    let edits: [(&str, Edit); 11] = [
        ("Move “c”", |m, [_, _, a, _, c, _]| {
            m.move_item(Item::Task(c), Spot::Before(Item::Task(a)))
                .map(drop)
        }),
        ("Move “step”", |m, [_, p, _, step, ..]| {
            m.move_item(Item::Task(step), Spot::Into(Item::Task(p)))
                .map(drop)
        }),
        ("Move “P”", |m, [_, p, ..]| {
            m.move_project(p, None).map(drop)
        }),
        ("Delete “P”", |m, [_, p, ..]| m.delete(p)),
        ("Delete “Work”", |m, [work, ..]| m.delete_folder(work)),
        ("Delete “home”", |m, [.., tag]| m.delete_tag(tag)),
        ("Complete “a”", |m, [_, _, a, ..]| {
            m.complete(a, true).map(drop)
        }),
        // Completing a repeating task adds the next one.
        ("Complete “c”", |m, [.., c, _]| {
            m.complete(c, false).map(drop)
        }),
        ("Drop “c”", |m, [.., c, _]| m.drop_task(c).map(drop)),
        ("Add “new”", |m, [_, p, ..]| {
            m.add_task("new", Place::Under(p), false).map(drop)
        }),
        ("Edit “c”", |m, [.., c, _]| {
            m.edit_task(c, |t| t.due_date = Some(today())).map(drop)
        }),
    ];
    let ids = [work, p, a, step, c, tag];
    for (what, edit) in edits {
        m.recorded(|m| edit(m, ids)).unwrap();
        let after = state(&m);
        assert_ne!(after, start, "{what}");
        assert_eq!(m.undo().unwrap().unwrap().what, what);
        assert_eq!(state(&m), start, "{what}");
        assert_eq!(m.redo().unwrap().unwrap().what, what);
        assert_eq!(state(&m), after, "{what}");
        m.undo().unwrap();
        assert_eq!(state(&m), start, "{what}");
    }
    assert_eq!(m.undo().unwrap(), None);
}

#[test]
fn undo_steps_go_back_one_by_one_and_an_edit_ends_redo() {
    let mut m = model();
    let a = m.add_task("a", Place::Inbox, false).unwrap();
    let b = m.add_task("b", Place::Inbox, false).unwrap();
    let flag = |m: &mut Model, id: Uuid| {
        m.recorded(|m| m.edit_task(id, |t| t.flagged = true))
            .unwrap()
            .1
    };
    let first = flag(&mut m, a).unwrap();
    flag(&mut m, b).unwrap();
    // An edit that changes nothing is no step.
    assert_eq!(flag(&mut m, b), None);
    // A toast's Undo takes back its own edit, once.
    assert!(m.undo_step(first).unwrap().is_some());
    assert_eq!(titles(&m, Perspective::Flagged), ["b"]);
    assert_eq!(m.undo_step(first).unwrap(), None);
    m.undo().unwrap().unwrap();
    assert!(titles(&m, Perspective::Flagged).is_empty());
    flag(&mut m, b).unwrap();
    assert_eq!(m.redo().unwrap(), None);
}

#[test]
fn typing_is_one_undo_step() {
    let mut m = model();
    let a = m.add_task("a", Place::Inbox, false).unwrap();
    for text in ["ab", "abc", "abcd"] {
        m.recorded(|m| m.edit_task(a, |t| t.title = text.into()))
            .unwrap();
    }
    m.undo().unwrap().unwrap();
    assert_eq!(titles(&m, Perspective::Inbox), ["a"]);
    m.redo().unwrap().unwrap();
    assert_eq!(titles(&m, Perspective::Inbox), ["abcd"]);
}

#[test]
fn undo_leaves_what_changed_since() {
    let mut m = model();
    let a = m.add_task("a", Place::Inbox, false).unwrap();
    m.recorded(|m| {
        m.edit_task(a, |t| {
            t.title = "b".into();
            t.flagged = true;
        })
    })
    .unwrap();
    // As a sync would: not one of this session's edits.
    m.edit_task(a, |t| t.title = "from elsewhere".into())
        .unwrap();
    m.undo().unwrap().unwrap();
    let t = m.snap.task(a).unwrap();
    assert_eq!((t.title.as_str(), t.flagged), ("from elsewhere", false));

    // Deleted for good: nothing to bring back.
    m.recorded(|m| m.delete(a)).unwrap();
    m.recorded(|m| m.purge_deleted(&[a])).unwrap();
    assert_eq!(m.undo().unwrap(), None);
    assert!(titles(&m, Perspective::Inbox).is_empty());
}

#[test]
fn several_tasks_are_deleted_and_restored_together() {
    let mut m = model();
    let a = m.add_task("a", Place::Inbox, false).unwrap();
    let step = m.add_task("step", Place::Under(a), false).unwrap();
    let b = m.add_task("b", Place::Inbox, false).unwrap();
    m.add_task("c", Place::Inbox, false).unwrap();
    // The step goes with its parent, not on its own.
    assert_eq!(m.outermost(&[a, step, b]), [a, b]);
    let deleted = m.delete_tasks(&[a, step, b]).unwrap();
    assert_eq!(titles(&m, Perspective::Inbox), ["c"]);
    assert_eq!(m.restore_tasks(&deleted).unwrap(), 3);
    assert_eq!(titles(&m, Perspective::Inbox), ["a", "  step", "b", "c"]);
}

#[test]
fn several_tasks_take_one_edit() {
    let mut m = model();
    let a = m.add_task("a", Place::Inbox, false).unwrap();
    let b = m.add_task("b", Place::Inbox, true).unwrap();
    assert_eq!(m.edit_tasks(&[a, b], |t| t.flagged = true).unwrap(), 1);
    assert!(m.snap.task(a).unwrap().flagged);
    assert_eq!(m.edit_tasks(&[a, b], |t| t.flagged = true).unwrap(), 0);
}

#[test]
fn several_actions_move_to_a_project_in_order() {
    let mut m = model();
    let p = m.add_project("P", None).unwrap();
    let a = m.add_task("a", Place::Inbox, false).unwrap();
    let step = m.add_task("step", Place::Under(a), false).unwrap();
    let b = m.add_task("b", Place::Inbox, false).unwrap();
    let q = m.add_project("Q", None).unwrap();
    assert_eq!(m.move_tasks(&[a, step, b, q], Some(p)).unwrap(), 2);
    assert_eq!(
        titles(&m, Perspective::Projects),
        ["P", "  a", "    step", "  b", "Q"]
    );
    // Into one of themselves: that one stays.
    assert_eq!(m.move_tasks(&[a, b], Some(a)).unwrap(), 1);
    assert_eq!(m.snap.task(b).unwrap().parent_id, Some(a));
}

#[test]
fn several_tasks_get_one_status() {
    let mut m = model();
    let a = m.add_task("a", Place::Inbox, false).unwrap();
    m.add_task("step", Place::Under(a), false).unwrap();
    let b = m.add_task("b", Place::Inbox, false).unwrap();
    assert_eq!(m.open_subtasks_besides(&[a, b]), 1);
    m.set_status(&[a, b], BulkStatus::Completed).unwrap();
    assert!(m.is_done(a) && m.is_done(b));
    m.set_status(&[a, b], BulkStatus::Waiting).unwrap();
    for id in [a, b] {
        let t = m.snap.task(id).unwrap();
        assert_eq!((t.status, t.waiting), (TaskStatus::Active, true));
    }
    m.set_status(&[a, b], BulkStatus::Dropped).unwrap();
    assert_eq!(m.snap.task(b).unwrap().status, TaskStatus::Dropped);
    m.set_status(&[a, b], BulkStatus::Active).unwrap();
    let t = m.snap.task(b).unwrap();
    assert_eq!((t.status, t.waiting), (TaskStatus::Active, false));
}

#[test]
fn a_tag_goes_on_and_off_several_tasks() {
    let mut m = model();
    let a = m.add_task("a", Place::Inbox, false).unwrap();
    let b = m.add_task("b", Place::Inbox, false).unwrap();
    let tag = m.add_tag("home", None).unwrap();
    m.tag_task(a, tag).unwrap();
    m.tag_tasks(&[a, b], tag).unwrap();
    assert_eq!(m.tags_of(b).len(), 1);
    assert_eq!(m.tags_of(a).len(), 1);
    m.untag_tasks(&[a, b], tag).unwrap();
    assert!(m.tags_of(a).is_empty() && m.tags_of(b).is_empty());
}

#[test]
fn what_is_inside_a_project_is_counted_at_any_depth() {
    let mut m = model();
    let p = m.add_project("P", None).unwrap();
    let a = m.add_task("a", Place::Under(p), false).unwrap();
    m.add_task("step", Place::Under(a), false).unwrap();
    let gone = m.add_task("gone", Place::Under(p), false).unwrap();
    m.delete(gone).unwrap();
    let q = m.add_project("Q", None).unwrap();
    m.add_task("b", Place::Under(q), false).unwrap();
    assert_eq!(m.count_inside(&[p]), 2);
    assert_eq!(m.count_inside(&[p, q]), 3);
}

#[test]
fn projects_in_a_folder_are_counted_with_its_subfolders() {
    let mut m = model();
    let work = m.add_folder("Work", None).unwrap();
    let inner = m.add_folder("Inner", Some(work)).unwrap();
    m.add_project("Elsewhere", None).unwrap();
    assert_eq!(m.projects_inside(work), (0, 0));
    m.add_project("P", Some(inner)).unwrap();
    let done = m.add_project("Done", Some(work)).unwrap();
    m.complete(done, true).unwrap();
    let gone = m.add_project("Gone", Some(work)).unwrap();
    m.delete(gone).unwrap();
    assert_eq!(m.projects_inside(work), (1, 1));
    assert_eq!(m.projects_inside(inner), (1, 0));
}
