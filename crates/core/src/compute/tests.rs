use super::*;
use crate::model::{Energy, FolderStatus, ProjectStatus, ProjectType, TagStatus, TaskStatus};
use crate::testkit::{Kit, d};

fn run(kit: &Kit, today: NaiveDate) -> Computed {
    compute(
        &kit.snap,
        &Context {
            today,
            due_soon_days: 2,
        },
    )
}

fn status(c: &Computed, id: Uuid) -> Status {
    c.get(id).unwrap().status
}

#[test]
fn kinds_follow_where_a_task_lives() {
    let mut k = Kit::new();
    let p = k.project("P", ProjectType::Parallel);
    let top = k.action(Some(p), "top");
    let nested = k.action(Some(top), "nested");
    let inbox = k.action(None, "inbox");
    let inbox_child = k.action(Some(inbox), "inbox child");
    let c = run(&k, d(2026, 12, 18));
    assert_eq!(c.get(p).unwrap().kind, Kind::Project);
    assert_eq!(c.get(top).unwrap().kind, Kind::TopLevel);
    assert_eq!(c.get(nested).unwrap().kind, Kind::Nested);
    assert_eq!(c.get(inbox).unwrap().kind, Kind::InboxItem);
    assert_eq!(c.get(inbox_child).unwrap().kind, Kind::Nested);
    assert_eq!(c.get(nested).unwrap().project_id, Some(p));
    assert_eq!(c.get(nested).unwrap().top_level_id, Some(top));
    assert_eq!(c.get(inbox_child).unwrap().top_level_id, Some(inbox));
}

/// The "Tax return" example in domain-model §4.
#[test]
fn tax_return_example() {
    let mut k = Kit::new();
    let p = k.project("Tax return", ProjectType::Parallel);
    k.t(p).start_date = Some(d(2027, 3, 1));
    k.t(p).due_date = Some(d(2027, 3, 31));
    let collect = k.action(Some(p), "Collect slips");
    let file = k.action(Some(p), "File the return");
    k.t(file).due_date = Some(d(2027, 3, 25));
    let step = k.action(Some(file), "Log in");

    let before = run(&k, d(2027, 2, 20));
    for id in [p, collect, file, step] {
        assert_eq!(status(&before, id), Status::Deferred, "{id}");
    }

    let during = run(&k, d(2027, 3, 2));
    assert_eq!(status(&during, collect), Status::Available);
    assert_eq!(
        during.get(collect).unwrap().effective_due,
        Some(d(2027, 3, 31))
    );
    assert_eq!(
        during.get(file).unwrap().effective_due,
        Some(d(2027, 3, 25))
    );
    assert_eq!(
        during.get(step).unwrap().effective_due,
        Some(d(2027, 3, 25))
    );
    assert_eq!(
        during.get(step).unwrap().effective_start,
        Some(d(2027, 3, 1))
    );
    // A group with remaining children is not itself available; its step is.
    assert_eq!(status(&during, file), Status::Blocked);
    assert_eq!(status(&during, step), Status::Available);
}

#[test]
fn start_is_the_later_and_due_the_earlier_of_action_and_project() {
    let mut k = Kit::new();
    let p = k.project("P", ProjectType::Parallel);
    k.t(p).start_date = Some(d(2027, 1, 10));
    k.t(p).due_date = Some(d(2027, 1, 20));
    let a = k.action(Some(p), "a");
    k.t(a).start_date = Some(d(2027, 1, 5));
    k.t(a).due_date = Some(d(2027, 1, 25));
    let b = k.action(Some(p), "b");
    k.t(b).start_date = Some(d(2027, 1, 15));
    k.t(b).due_date = Some(d(2027, 1, 18));
    let c = run(&k, d(2027, 1, 1));
    assert_eq!(c.get(a).unwrap().effective_start, Some(d(2027, 1, 10)));
    assert_eq!(c.get(a).unwrap().effective_due, Some(d(2027, 1, 20)));
    assert_eq!(c.get(b).unwrap().effective_start, Some(d(2027, 1, 15)));
    assert_eq!(c.get(b).unwrap().effective_due, Some(d(2027, 1, 18)));
}

#[test]
fn nested_actions_may_have_dates_but_not_energy_of_their_own() {
    let mut k = Kit::new();
    let top = k.action(None, "top");
    k.t(top).energy = Some(Energy::High);
    k.t(top).start_date = Some(d(2027, 1, 3));
    k.t(top).due_date = Some(d(2027, 1, 9));
    let plain = k.action(Some(top), "plain");
    let own = k.action(Some(top), "own");
    k.t(own).start_date = Some(d(2027, 1, 5));
    k.t(own).due_date = Some(d(2027, 1, 7));
    // Invalid data: a nested action never stores energy. It is ignored.
    k.t(own).energy = Some(Energy::Low);
    let below = k.action(Some(own), "below");
    let wide = k.action(Some(top), "wide");
    k.t(wide).start_date = Some(d(2027, 1, 1));
    k.t(wide).due_date = Some(d(2027, 1, 20));
    let c = run(&k, d(2027, 1, 4));
    let dates = |id| {
        let s = c.get(id).unwrap();
        (s.effective_start.unwrap(), s.effective_due.unwrap())
    };
    assert_eq!(dates(plain), (d(2027, 1, 3), d(2027, 1, 9)));
    assert_eq!(dates(own), (d(2027, 1, 5), d(2027, 1, 7)));
    assert_eq!(
        dates(below),
        dates(own),
        "follows the nearest one with dates"
    );
    assert_eq!(dates(wide), dates(top), "never outside its parent's");
    assert_eq!(c.get(own).unwrap().effective_energy, Some(Energy::High));
    assert_eq!(status(&c, own), Status::Deferred);
    assert_eq!(status(&c, plain), Status::Available);
}

#[test]
fn completed_and_dropped_flow_down_and_the_nearest_decides() {
    let mut k = Kit::new();
    let p = k.project("P", ProjectType::Parallel);
    let group = k.action(Some(p), "group");
    let child = k.action(Some(group), "child");
    let dropped_child = k.action(Some(group), "dropped child");
    k.t(dropped_child).status = TaskStatus::Dropped;
    k.t(group).status = TaskStatus::Completed;
    let c = run(&k, d(2026, 12, 18));
    assert_eq!(status(&c, child), Status::Completed);
    assert_eq!(status(&c, dropped_child), Status::Dropped);
    assert!(!c.get(child).unwrap().is_remaining());
}

#[test]
fn dropped_folder_drops_everything_inside() {
    let mut k = Kit::new();
    let outer = k.folder("Outer", None, FolderStatus::Dropped);
    let inner = k.folder("Inner", Some(outer), FolderStatus::Active);
    let p = k.project("P", ProjectType::Parallel);
    k.t(p).folder_id = Some(inner);
    let a = k.action(Some(p), "a");
    let c = run(&k, d(2026, 12, 18));
    assert_eq!(status(&c, p), Status::Dropped);
    assert_eq!(status(&c, a), Status::Dropped);
}

#[test]
fn on_hold_comes_from_the_project_or_a_tag_but_not_a_dropped_tag() {
    let mut k = Kit::new();
    let p = k.project("P", ProjectType::Parallel);
    let a = k.action(Some(p), "a");
    let places = k.tag("Places", None, TagStatus::OnHold);
    let office = k.tag("Office", Some(places), TagStatus::Active);
    let old = k.tag("Old", Some(places), TagStatus::Dropped);
    let b = k.action(Some(p), "b");
    let b_step = k.action(Some(b), "b step");
    let e = k.action(Some(p), "e");
    k.link(b, office);
    k.link(e, old);

    let c = run(&k, d(2026, 12, 18));
    assert_eq!(status(&c, a), Status::Available);
    assert_eq!(status(&c, b), Status::OnHold, "parent tag on hold");
    assert_eq!(
        status(&c, b_step),
        Status::OnHold,
        "subtree of a held action"
    );
    assert_eq!(
        status(&c, e),
        Status::Available,
        "dropped tag has no effect"
    );

    k.t(p).project.as_mut().unwrap().status = ProjectStatus::OnHold;
    let c = run(&k, d(2026, 12, 18));
    assert_eq!(status(&c, p), Status::OnHold);
    assert_eq!(status(&c, a), Status::OnHold);
}

#[test]
fn waiting_holds_its_subtree_and_ranks_below_on_hold() {
    let mut k = Kit::new();
    let p = k.project("P", ProjectType::Parallel);
    let a = k.action(Some(p), "a");
    let step = k.action(Some(a), "step");
    k.t(a).waiting = true;
    let c = run(&k, d(2026, 12, 18));
    assert_eq!(status(&c, a), Status::Waiting);
    assert_eq!(status(&c, step), Status::Waiting);

    let hold = k.tag("Hold", None, TagStatus::OnHold);
    k.link(a, hold);
    let c = run(&k, d(2026, 12, 18));
    assert_eq!(status(&c, a), Status::OnHold);
}

#[test]
fn sequential_containers_block_all_but_the_first_remaining_child() {
    let mut k = Kit::new();
    let p = k.project("P", ProjectType::Sequential);
    let first = k.action(Some(p), "first");
    let second = k.action(Some(p), "second");
    let third = k.action(Some(p), "third");
    let third_step = k.action(Some(third), "third step");
    let c = run(&k, d(2026, 12, 18));
    assert_eq!(status(&c, first), Status::Available);
    assert_eq!(status(&c, second), Status::Blocked);
    assert_eq!(status(&c, third_step), Status::Blocked);
    assert_eq!(c.next_actions.get(&p), Some(&first));

    k.t(first).status = TaskStatus::Completed;
    let c = run(&k, d(2026, 12, 18));
    assert_eq!(status(&c, second), Status::Available);
    assert_eq!(c.next_actions.get(&p), Some(&second));
}

#[test]
fn a_waiting_first_child_still_blocks_the_next_one() {
    let mut k = Kit::new();
    let p = k.project("P", ProjectType::Sequential);
    let first = k.action(Some(p), "first");
    let second = k.action(Some(p), "second");
    k.t(first).waiting = true;
    let c = run(&k, d(2026, 12, 18));
    assert_eq!(status(&c, second), Status::Blocked);
    assert_eq!(c.next_actions.get(&p), None);
}

#[test]
fn sequential_group_inside_a_parallel_project() {
    let mut k = Kit::new();
    let p = k.project("P", ProjectType::Parallel);
    let group = k.action(Some(p), "group");
    k.t(group).sequential = true;
    let g1 = k.action(Some(group), "g1");
    let g2 = k.action(Some(group), "g2");
    let other = k.action(Some(p), "other");
    let c = run(&k, d(2026, 12, 18));
    assert_eq!(status(&c, g1), Status::Available);
    assert_eq!(status(&c, g2), Status::Blocked);
    assert_eq!(status(&c, other), Status::Available);
    assert_eq!(
        c.next_actions.get(&p),
        Some(&g1),
        "found depth-first in order"
    );
}

#[test]
fn group_becomes_available_when_its_last_child_is_done() {
    let mut k = Kit::new();
    let group = k.action(None, "group");
    let child = k.action(Some(group), "child");
    assert_eq!(status(&run(&k, d(2026, 12, 18)), group), Status::Blocked);
    k.t(child).status = TaskStatus::Completed;
    assert_eq!(status(&run(&k, d(2026, 12, 18)), group), Status::Available);
}

#[test]
fn single_actions_projects_have_no_next_action() {
    let mut k = Kit::new();
    let p = k.project("Errands", ProjectType::SingleActions);
    let a = k.action(Some(p), "a");
    let c = run(&k, d(2026, 12, 18));
    assert_eq!(status(&c, a), Status::Available);
    assert!(!c.next_actions.contains_key(&p));
}

#[test]
fn due_flags() {
    let mut k = Kit::new();
    let today = d(2026, 12, 18);
    let mk = |k: &mut Kit, due| {
        let id = k.action(None, "x");
        k.t(id).due_date = Some(due);
        id
    };
    let late = mk(&mut k, d(2026, 12, 17));
    let now = mk(&mut k, today);
    let soon = mk(&mut k, d(2026, 12, 20));
    let later = mk(&mut k, d(2026, 12, 21));
    let done = mk(&mut k, d(2026, 12, 1));
    k.t(done).status = TaskStatus::Completed;
    let c = run(&k, today);
    let flags = |id| {
        let s = c.get(id).unwrap();
        (s.overdue, s.due_today, s.due_soon)
    };
    assert_eq!(flags(late), (true, false, false));
    assert_eq!(flags(now), (false, true, true));
    assert_eq!(flags(soon), (false, false, true));
    assert_eq!(flags(later), (false, false, false));
    assert_eq!(flags(done), (false, false, false));
}

#[test]
fn deleted_tasks_and_links_are_ignored_and_orphans_become_roots() {
    let mut k = Kit::new();
    let p = k.project("P", ProjectType::Parallel);
    let gone = k.action(Some(p), "gone");
    let orphan = k.action(Some(gone), "orphan");
    let hold = k.tag("Hold", None, TagStatus::OnHold);
    let a = k.action(Some(p), "a");
    k.link(a, hold);
    k.t(gone).deleted = true;
    k.snap.task_tags.values_mut().for_each(|l| l.deleted = true);
    let c = run(&k, d(2026, 12, 18));
    assert!(c.get(gone).is_none());
    assert_eq!(c.get(orphan).unwrap().kind, Kind::InboxItem);
    assert_eq!(status(&c, a), Status::Available);
}

#[test]
fn parent_cycles_do_not_hang() {
    let mut k = Kit::new();
    let a = k.action(None, "a");
    let b = k.action(Some(a), "b");
    k.t(a).parent_id = Some(b);
    let c = run(&k, d(2026, 12, 18));
    assert_eq!(c.states.len(), 2);
}
