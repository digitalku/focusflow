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
fn new_projects_get_the_default_review() {
    let mut m = model();
    let p = m.add_project("Home", None).unwrap();
    let role = m.snap.task(p).unwrap().project.clone().unwrap();
    assert_eq!(role.next_review_at, NaiveDate::from_ymd_opt(2026, 12, 25));
    m.edit_task(p, |t| {
        t.project.as_mut().unwrap().next_review_at = Some(today());
    })
    .unwrap();
    assert_eq!(titles(&m, Perspective::Review), ["Home"]);
    m.mark_reviewed(p).unwrap();
    assert!(titles(&m, Perspective::Review).is_empty());
    let role = m.snap.task(p).unwrap().project.clone().unwrap();
    assert_eq!(role.last_reviewed_at, Some(today()));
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
