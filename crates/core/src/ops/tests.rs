use super::*;
use crate::compute::{Context, Status, compute};
use crate::ids::{copied_child_id, next_occurrence_id, task_tag_id};
use crate::model::{ProjectType, Repeat, RepeatFrom, TagStatus, Unit};
use crate::testkit::{Kit, d, ts};

fn ctx() -> OpContext {
    OpContext {
        now: ts("2026-12-18T10:00:00Z"),
        today: d(2026, 12, 18),
    }
}

fn done(o: Outcome) -> Changes {
    match o {
        Outcome::Done(c) => c,
        other => panic!("expected Done, got {other:?}"),
    }
}

fn weekly() -> Repeat {
    Repeat {
        unit: Unit::Week,
        interval: 1,
        from: RepeatFrom::Schedule,
    }
}

#[test]
fn completing_a_task_with_remaining_children_asks_first() {
    let mut k = Kit::new();
    let group = k.action(None, "group");
    let _a = k.action(Some(group), "a");
    let b = k.action(Some(group), "b");
    k.t(b).status = TaskStatus::Completed;

    let o = complete(&mut k.snap, group, false, &ctx()).unwrap();
    assert_eq!(
        o,
        Outcome::NeedsConfirmation {
            remaining_children: 1
        }
    );
    assert_eq!(k.snap.task(group).unwrap().status, TaskStatus::Active);

    let c = done(complete(&mut k.snap, group, true, &ctx()).unwrap());
    assert_eq!(c.tasks, vec![group], "children are not rewritten");
    assert_eq!(k.snap.task(group).unwrap().completed_at, Some(ctx().now));
}

#[test]
fn completing_twice_is_a_no_op() {
    let mut k = Kit::new();
    let a = k.action(None, "a");
    done(complete(&mut k.snap, a, false, &ctx()).unwrap());
    assert!(done(complete(&mut k.snap, a, false, &ctx()).unwrap()).is_empty());
    assert_eq!(
        complete(&mut k.snap, Uuid::nil(), false, &ctx()),
        Err(OpError::NotFound(Uuid::nil()))
    );
}

#[test]
fn complete_with_children_completes_the_parent_chain() {
    let mut k = Kit::new();
    let p = k.project("P", ProjectType::Parallel);
    let group = k.action(Some(p), "group");
    k.t(group).complete_with_children = true;
    k.t(p).complete_with_children = true;
    let a = k.action(Some(group), "a");
    let b = k.action(Some(group), "b");

    done(complete(&mut k.snap, a, false, &ctx()).unwrap());
    assert_eq!(k.snap.task(group).unwrap().status, TaskStatus::Active);

    let c = done(complete(&mut k.snap, b, false, &ctx()).unwrap());
    assert_eq!(c.tasks, vec![b, group, p]);
    assert_eq!(k.snap.task(p).unwrap().status, TaskStatus::Completed);
}

#[test]
fn completing_a_repeating_task_creates_the_next_occurrence() {
    let mut k = Kit::new();
    let p = k.project("Home", ProjectType::SingleActions);
    let other = k.action(Some(p), "other");
    let chores = k.action(Some(p), "Weekly chores");
    k.t(chores).repeat = Some(weekly());
    k.t(chores).start_date = Some(d(2026, 12, 14));
    k.t(chores).due_date = Some(d(2026, 12, 15));
    k.t(chores).waiting = true;
    let step = k.action(Some(chores), "Vacuum");
    let sub = k.action(Some(step), "Empty bag");
    k.t(sub).due_date = Some(d(2026, 12, 14));
    let tag = k.tag("Home", None, TagStatus::Active);
    k.link(chores, tag);
    k.link(sub, tag);
    done(complete(&mut k.snap, step, true, &ctx()).unwrap());

    let c = done(complete(&mut k.snap, chores, true, &ctx()).unwrap());
    let next = next_occurrence_id(chores);
    let step_copy = copied_child_id(next, step);
    let sub_copy = copied_child_id(step_copy, sub);
    assert_eq!(c.tasks, vec![chores, next, step_copy, sub_copy]);
    assert_eq!(
        c.task_tags,
        vec![task_tag_id(next, tag), task_tag_id(sub_copy, tag)]
    );

    let old = k.snap.task(chores).unwrap();
    assert_eq!(old.repeat, None, "the rule moved");
    assert_eq!(old.series_id, Some(chores));

    let n = k.snap.task(next).unwrap();
    assert_eq!(n.status, TaskStatus::Active);
    assert!(!n.waiting);
    assert_eq!(n.start_date, Some(d(2026, 12, 21)));
    assert_eq!(n.due_date, Some(d(2026, 12, 22)));
    assert_eq!(n.repeat, Some(weekly()));
    assert_eq!(n.series_id, Some(chores));
    assert_eq!(n.parent_id, Some(p));
    assert!(
        n.order > k.snap.task(other).unwrap().order,
        "goes to the end"
    );

    let s = k.snap.task(step_copy).unwrap();
    assert_eq!(
        (s.status, s.completed_at, s.parent_id),
        (TaskStatus::Active, None, Some(next))
    );
    let s = k.snap.task(sub_copy).unwrap();
    assert_eq!(s.parent_id, Some(step_copy));
    assert_eq!(s.due_date, Some(d(2026, 12, 21)), "moves with the start");

    let state = compute(
        &k.snap,
        &Context {
            today: d(2026, 12, 18),
            due_soon_days: 2,
        },
    );
    assert_eq!(state.get(next).unwrap().status, Status::Deferred);
    assert_eq!(state.get(sub_copy).unwrap().status, Status::Deferred);
}

#[test]
fn two_devices_completing_offline_create_the_same_items() {
    let mut k = Kit::new();
    let a = k.action(None, "Pay rent");
    k.t(a).repeat = Some(Repeat {
        unit: Unit::Month,
        interval: 1,
        from: RepeatFrom::Schedule,
    });
    k.t(a).start_date = Some(d(2026, 12, 1));
    k.action(Some(a), "Transfer");

    let mut phone = k.snap.clone();
    let mut laptop = k.snap.clone();
    let on_laptop = OpContext {
        now: ts("2026-12-18T11:30:00Z"),
        ..ctx()
    };
    let c1 = done(complete(&mut phone, a, true, &ctx()).unwrap());
    let c2 = done(complete(&mut laptop, a, true, &on_laptop).unwrap());
    assert_eq!(c1, c2, "same ids, so sync folds them into one");
    for id in &c1.tasks {
        let (p, l) = (phone.task(*id).unwrap(), laptop.task(*id).unwrap());
        assert_eq!(
            (&p.title, p.start_date, p.parent_id),
            (&l.title, l.start_date, l.parent_id)
        );
    }
    assert_eq!(
        phone.task(next_occurrence_id(a)).unwrap().start_date,
        Some(d(2027, 1, 1))
    );
}

#[test]
fn an_existing_next_occurrence_is_not_created_again() {
    let mut k = Kit::new();
    let a = k.action(None, "a");
    k.t(a).repeat = Some(weekly());
    let mut synced = k.snap.clone();
    done(complete(&mut synced, a, false, &ctx()).unwrap());
    let next = synced.task(next_occurrence_id(a)).unwrap().clone();
    k.snap.insert_task(next);

    let c = done(complete(&mut k.snap, a, false, &ctx()).unwrap());
    assert_eq!(c.tasks, vec![a]);
}

#[test]
fn dropping_an_occurrence_skips_to_the_next_one() {
    let mut k = Kit::new();
    let a = k.action(None, "a");
    k.t(a).repeat = Some(weekly());
    k.t(a).start_date = Some(d(2026, 12, 18));
    let c = drop_task(&mut k.snap, a, &ctx()).unwrap();
    assert_eq!(c.tasks, vec![a, next_occurrence_id(a)]);
    assert_eq!(k.snap.task(a).unwrap().status, TaskStatus::Dropped);
    assert_eq!(
        k.snap.task(next_occurrence_id(a)).unwrap().start_date,
        Some(d(2026, 12, 25))
    );
}

#[test]
fn nested_actions_never_repeat() {
    let mut k = Kit::new();
    let top = k.action(None, "top");
    let child = k.action(Some(top), "child");
    k.t(child).repeat = Some(weekly());
    let c = done(complete(&mut k.snap, child, false, &ctx()).unwrap());
    assert_eq!(c.tasks, vec![child]);
}

#[test]
fn undo_helpers_and_waiting() {
    let mut k = Kit::new();
    let a = k.action(None, "a");
    done(complete(&mut k.snap, a, false, &ctx()).unwrap());
    let c = set_waiting(&mut k.snap, a, true).unwrap();
    assert_eq!(c.tasks, vec![a]);
    let t = k.snap.task(a).unwrap();
    assert_eq!((t.status, t.waiting), (TaskStatus::Active, true));

    set_waiting(&mut k.snap, a, false).unwrap();
    assert!(!k.snap.task(a).unwrap().waiting);

    drop_task(&mut k.snap, a, &ctx()).unwrap();
    undrop(&mut k.snap, a).unwrap();
    let t = k.snap.task(a).unwrap();
    assert_eq!((t.status, t.dropped_at), (TaskStatus::Active, None));
    assert!(uncomplete(&mut k.snap, a).unwrap().is_empty());
}

#[test]
fn delete_takes_the_subtree_and_restore_brings_it_back() {
    let mut k = Kit::new();
    let p = k.project("P", ProjectType::Parallel);
    let a = k.action(Some(p), "a");
    let a1 = k.action(Some(a), "a1");
    let a11 = k.action(Some(a1), "a11");
    let b = k.action(Some(p), "b");

    let c = delete_task(&mut k.snap, a).unwrap();
    assert_eq!(c.tasks, vec![a, a1, a11]);
    assert!(k.snap.task(a11).is_none());
    assert!(k.snap.task(b).is_some());

    let c = restore_tasks(&mut k.snap, &[a, a1, a11]).unwrap();
    assert_eq!(c.tasks, vec![a, a1, a11]);
    assert!(k.snap.task(a11).is_some());
    assert_eq!(
        delete_task(&mut k.snap, Uuid::nil()),
        Err(OpError::NotFound(Uuid::nil()))
    );
}

#[test]
fn tags_are_added_after_the_others_and_come_back_as_the_same_link() {
    let mut k = Kit::new();
    let a = k.action(None, "a");
    let office = k.tag("Office", None, TagStatus::Active);
    let phone = k.tag("Phone", None, TagStatus::Active);

    let c = add_tag(&mut k.snap, a, office, &ctx()).unwrap();
    assert_eq!(c.task_tags, vec![task_tag_id(a, office)]);
    add_tag(&mut k.snap, a, phone, &ctx()).unwrap();
    let tags = |k: &Kit| -> Vec<Uuid> { k.snap.links_of(a).iter().map(|l| l.tag_id).collect() };
    assert_eq!(tags(&k), vec![office, phone]);
    // Already there: nothing to write.
    assert!(add_tag(&mut k.snap, a, office, &ctx()).unwrap().is_empty());

    let c = remove_tag(&mut k.snap, a, office);
    assert_eq!(c.task_tags, vec![task_tag_id(a, office)]);
    assert_eq!(tags(&k), vec![phone]);
    assert!(remove_tag(&mut k.snap, a, office).is_empty());

    // Added again: the same link, now last, created_at kept.
    let created = k.snap.task_tags[&task_tag_id(a, office)].created_at;
    add_tag(&mut k.snap, a, office, &ctx()).unwrap();
    assert_eq!(tags(&k), vec![phone, office]);
    assert_eq!(
        k.snap.task_tags[&task_tag_id(a, office)].created_at,
        created
    );

    assert_eq!(
        add_tag(&mut k.snap, a, Uuid::nil(), &ctx()),
        Err(OpError::NotFound(Uuid::nil()))
    );
}

#[test]
fn unlinking_a_tag_keeps_the_tasks() {
    let mut k = Kit::new();
    let a = k.action(None, "a");
    let b = k.action(None, "b");
    let office = k.tag("Office", None, TagStatus::Active);
    let home = k.tag("Home", None, TagStatus::Active);
    k.link(a, office);
    k.link(b, office);
    k.link(b, home);

    let c = unlink_tag(&mut k.snap, office);
    assert_eq!(c.task_tags.len(), 2);
    assert!(c.tasks.is_empty());
    assert!(k.snap.links_of(a).is_empty());
    assert_eq!(k.snap.links_of(b)[0].tag_id, home);
    assert!(k.snap.task(a).is_some());
}

#[test]
fn new_actions_take_the_default_tags_of_the_nearest_project() {
    let mut k = Kit::new();
    let office = k.tag("Office", None, TagStatus::Active);
    let phone = k.tag("Phone", None, TagStatus::Active);
    let old = k.tag("Old", None, TagStatus::Dropped);
    let gone = k.tag("Gone", None, TagStatus::Active);
    k.snap.tags.get_mut(&gone).unwrap().deleted = true;
    let p = k.project("Launch", ProjectType::Parallel);
    k.t(p).project.as_mut().unwrap().default_tag_ids = vec![phone, old, gone, office, phone];
    let group = k.action(Some(p), "group");
    let loose = k.action(None, "loose");

    assert_eq!(default_tags(&k.snap, Some(p)), vec![phone, office]);
    assert_eq!(default_tags(&k.snap, Some(group)), vec![phone, office]);
    assert!(default_tags(&k.snap, Some(loose)).is_empty());
    assert!(default_tags(&k.snap, None).is_empty());

    // A cycle in parents (a bad sync) does not hang.
    k.t(loose).parent_id = Some(loose);
    assert!(default_tags(&k.snap, Some(loose)).is_empty());
}

#[test]
fn unlinking_a_tag_takes_it_out_of_project_defaults() {
    let mut k = Kit::new();
    let office = k.tag("Office", None, TagStatus::Active);
    let phone = k.tag("Phone", None, TagStatus::Active);
    let p = k.project("Launch", ProjectType::Parallel);
    let q = k.project("Other", ProjectType::Parallel);
    k.t(p).project.as_mut().unwrap().default_tag_ids = vec![office, phone];
    k.t(q).project.as_mut().unwrap().default_tag_ids = vec![phone];

    let c = unlink_tag(&mut k.snap, office);
    assert_eq!(c.tasks, vec![p]);
    assert_eq!(
        k.snap
            .task(p)
            .unwrap()
            .project
            .as_ref()
            .unwrap()
            .default_tag_ids,
        vec![phone]
    );
}
