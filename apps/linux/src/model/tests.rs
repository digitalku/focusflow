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
