//! Repeating tasks (domain-model §7).

use chrono::{NaiveDate, TimeDelta};

use crate::ids::{copied_child_id, next_occurrence_id, task_tag_id};
use crate::model::{Repeat, RepeatFrom, Task, TaskStatus, TaskTag};
use crate::ops::{Changes, OpContext};
use crate::order::OrderKey;
use crate::snapshot::{Snapshot, TreeIndex};

/// Start and due dates of the occurrence after one with `start` and `due`.
///
/// - `schedule`: the old start (or due, or today) plus one period, rolled
///   forward until it is today or later.
/// - `completion`: today plus one period.
/// - The due date keeps its distance from the start date. With no start date
///   it advances by one period, but never to before the new start.
pub fn next_dates(
    rule: &Repeat,
    start: Option<NaiveDate>,
    due: Option<NaiveDate>,
    today: NaiveDate,
) -> (NaiveDate, Option<NaiveDate>) {
    let n = rule.interval.max(1);
    let step = |d: NaiveDate| rule.unit.add(d, n);
    let new_start = match rule.from {
        RepeatFrom::Completion => step(today),
        RepeatFrom::Schedule => {
            let mut next = step(start.or(due).unwrap_or(today));
            while next < today {
                next = step(next);
            }
            next
        }
    };
    let new_due = due.map(|due| match start {
        Some(start) => new_start
            .checked_add_signed(due - start)
            .unwrap_or(new_start),
        None => step(due).max(new_start),
    });
    (new_start, new_due)
}

/// Whether `task` is allowed to repeat: a top-level action or an Inbox item.
pub fn may_repeat(snap: &Snapshot, task: &Task) -> bool {
    !task.is_project() && snap.parent_of(task).is_none_or(Task::is_project)
}

/// Create the occurrence after `id`, which the caller has just completed or
/// dropped. The rule moves to the new occurrence, so this never runs twice
/// for one occurrence. Ids are deterministic: two devices that do this
/// offline create the same items.
pub fn spawn_next_occurrence(
    snap: &mut Snapshot,
    id: uuid::Uuid,
    ctx: &OpContext,
    changes: &mut Changes,
) {
    let Some(old) = snap.task(id).cloned() else {
        return;
    };
    let Some(rule) = old.repeat else { return };
    if !may_repeat(snap, &old) {
        return;
    }
    let series = old.series_id.unwrap_or(old.id);
    let next_id = next_occurrence_id(old.id);

    {
        let old_mut = snap.tasks.get_mut(&id).expect("checked above");
        old_mut.repeat = None;
        old_mut.series_id = Some(series);
    }
    changes.task(id);

    // Already there: created by another device, or a re-run after undo.
    if snap.tasks.contains_key(&next_id) {
        return;
    }

    let (start, due) = next_dates(&rule, old.start_date, old.due_date, ctx.today);
    let last_sibling = snap
        .live_tasks()
        .filter(|t| t.parent_id == old.parent_id && t.is_project() == old.is_project())
        .map(|t| &t.order)
        .max()
        .cloned();

    let mut next = reset_copy(&old, next_id, old.parent_id, ctx);
    next.order = OrderKey::after(last_sibling.as_ref());
    next.start_date = Some(start);
    next.due_date = due;
    next.repeat = Some(rule);
    next.series_id = Some(series);

    let index = TreeIndex::build(snap);
    let mut copies = vec![next];
    // Its subtasks' own dates move as far as it does.
    let shift = match (old.start_date, old.due_date, due) {
        (Some(from), _, _) => start - from,
        (None, Some(from), Some(to)) => to - from,
        _ => start - ctx.today,
    };
    copy_subtree(snap, &index, old.id, next_id, shift, ctx, &mut copies);
    let mut links = Vec::new();
    for (orig, copy) in std::iter::once(old.id)
        .chain(index_descendants(&index, old.id))
        .zip(copies.iter().map(|t| t.id))
    {
        for link in snap.links_of(orig) {
            links.push(TaskTag {
                id: task_tag_id(copy, link.tag_id),
                deleted: false,
                created_at: ctx.now,
                task_id: copy,
                tag_id: link.tag_id,
                order: link.order.clone(),
            });
        }
    }
    for t in copies {
        changes.task(t.id);
        snap.insert_task(t);
    }
    for l in links {
        changes.task_tag(l.id);
        snap.insert_task_tag(l);
    }
}

/// A copy of `t` with a new id and parent, every status reset.
fn reset_copy(t: &Task, id: uuid::Uuid, parent: Option<uuid::Uuid>, ctx: &OpContext) -> Task {
    let mut c = t.clone();
    c.id = id;
    c.parent_id = parent;
    c.created_at = ctx.now;
    c.status = TaskStatus::Active;
    c.completed_at = None;
    c.dropped_at = None;
    c.archived_at = None;
    c.waiting = false;
    c
}

/// Copies of every descendant of `orig`, depth-first in order, matching
/// [`index_descendants`].
fn copy_subtree(
    snap: &Snapshot,
    index: &TreeIndex,
    orig: uuid::Uuid,
    new_parent: uuid::Uuid,
    shift: TimeDelta,
    ctx: &OpContext,
    out: &mut Vec<Task>,
) {
    for &child in index.children(orig) {
        let Some(t) = snap.task(child) else { continue };
        let copy_id = copied_child_id(new_parent, child);
        let mut c = reset_copy(t, copy_id, Some(new_parent), ctx);
        c.start_date = t.start_date.and_then(|d| d.checked_add_signed(shift));
        c.due_date = t.due_date.and_then(|d| d.checked_add_signed(shift));
        // Nested actions never store energy or repeat (§4).
        c.energy = None;
        c.repeat = None;
        c.series_id = None;
        out.push(c);
        copy_subtree(snap, index, child, copy_id, shift, ctx, out);
    }
}

fn index_descendants(index: &TreeIndex, id: uuid::Uuid) -> Vec<uuid::Uuid> {
    let mut out = Vec::new();
    for &child in index.children(id) {
        out.push(child);
        out.extend(index_descendants(index, child));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Unit;
    use crate::testkit::d;

    fn rule(unit: Unit, interval: u32, from: RepeatFrom) -> Repeat {
        Repeat {
            unit,
            interval,
            from,
        }
    }

    #[test]
    fn schedule_adds_one_period_to_the_start() {
        let r = rule(Unit::Week, 1, RepeatFrom::Schedule);
        let (s, due) = next_dates(
            &r,
            Some(d(2026, 12, 14)),
            Some(d(2026, 12, 16)),
            d(2026, 12, 15),
        );
        assert_eq!(s, d(2026, 12, 21));
        assert_eq!(due, Some(d(2026, 12, 23)), "due keeps its 2-day distance");
    }

    #[test]
    fn schedule_rolls_forward_past_today_when_completed_late() {
        let r = rule(Unit::Day, 3, RepeatFrom::Schedule);
        let (s, _) = next_dates(&r, Some(d(2026, 12, 1)), None, d(2026, 12, 18));
        // 4, 7, 10, 13, 16, 19 → the first on or after the 18th.
        assert_eq!(s, d(2026, 12, 19));
        let (s, _) = next_dates(&r, Some(d(2026, 12, 15)), None, d(2026, 12, 18));
        assert_eq!(s, d(2026, 12, 18), "today itself is fine");
    }

    #[test]
    fn completion_counts_from_today() {
        let r = rule(Unit::Week, 2, RepeatFrom::Completion);
        let (s, due) = next_dates(
            &r,
            Some(d(2026, 11, 2)),
            Some(d(2026, 11, 3)),
            d(2026, 12, 18),
        );
        assert_eq!(s, d(2027, 1, 1));
        assert_eq!(due, Some(d(2027, 1, 2)));
    }

    #[test]
    fn months_keep_the_day_without_overflowing() {
        let r = rule(Unit::Month, 1, RepeatFrom::Schedule);
        let (s, _) = next_dates(&r, Some(d(2027, 1, 31)), None, d(2027, 1, 31));
        assert_eq!(s, d(2027, 2, 28));
    }

    #[test]
    fn due_only_tasks_count_from_the_due_date() {
        let r = rule(Unit::Week, 1, RepeatFrom::Schedule);
        let (s, due) = next_dates(&r, None, Some(d(2026, 12, 14)), d(2026, 12, 15));
        assert_eq!((s, due), (d(2026, 12, 21), Some(d(2026, 12, 21))));

        // Completed late: the start rolls forward, the due date never ends up before it.
        let (s, due) = next_dates(&r, None, Some(d(2026, 12, 1)), d(2026, 12, 18));
        assert_eq!(s, d(2026, 12, 22));
        assert_eq!(due, Some(d(2026, 12, 22)));
    }

    #[test]
    fn no_dates_at_all_starts_from_today() {
        let r = rule(Unit::Day, 1, RepeatFrom::Schedule);
        assert_eq!(
            next_dates(&r, None, None, d(2026, 12, 18)),
            (d(2026, 12, 19), None)
        );
    }

    #[test]
    fn zero_interval_is_treated_as_one() {
        let r = rule(Unit::Day, 0, RepeatFrom::Schedule);
        assert_eq!(
            next_dates(&r, Some(d(2026, 12, 18)), None, d(2026, 12, 18)).0,
            d(2026, 12, 19)
        );
    }
}
