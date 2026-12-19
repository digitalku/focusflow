//! Operations that change several things at once (domain-model §4, §7, §9).
//! Each works on a [`Snapshot`] and reports which entities it changed, so the
//! storage layer can stamp their changed fields with new clocks.

use chrono::{DateTime, NaiveDate, Utc};
use uuid::Uuid;

use crate::ids::task_tag_id;
use crate::model::{TagStatus, TaskStatus, TaskTag};
use crate::order::OrderKey;
use crate::repeat::spawn_next_occurrence;
use crate::snapshot::Snapshot;

#[derive(Debug, Clone, Copy)]
pub struct OpContext {
    pub now: DateTime<Utc>,
    /// The device's local date.
    pub today: NaiveDate,
}

/// Ids of the entities an operation wrote, in the order it wrote them.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Changes {
    pub tasks: Vec<Uuid>,
    pub task_tags: Vec<Uuid>,
}

impl Changes {
    pub(crate) fn task(&mut self, id: Uuid) {
        if !self.tasks.contains(&id) {
            self.tasks.push(id);
        }
    }

    pub(crate) fn task_tag(&mut self, id: Uuid) {
        if !self.task_tags.contains(&id) {
            self.task_tags.push(id);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty() && self.task_tags.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done(Changes),
    /// The task still has remaining children. Ask "Complete all" / "Cancel",
    /// then call again with `confirmed = true`.
    NeedsConfirmation {
        remaining_children: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OpError {
    #[error("task {0} not found")]
    NotFound(Uuid),
}

fn open_children(snap: &Snapshot, id: Uuid) -> usize {
    snap.live_tasks()
        .filter(|t| t.parent_id == Some(id) && t.is_open())
        .count()
}

/// Complete a task. Its children are not rewritten: they are completed through
/// it (§4). A repeating occurrence creates the next one (§7). A parent with
/// `complete_with_children` completes itself when its last child is done (§6).
pub fn complete(
    snap: &mut Snapshot,
    id: Uuid,
    confirmed: bool,
    ctx: &OpContext,
) -> Result<Outcome, OpError> {
    let task = snap.task(id).ok_or(OpError::NotFound(id))?;
    if task.status != TaskStatus::Active {
        return Ok(Outcome::Done(Changes::default()));
    }
    let remaining = open_children(snap, id);
    if remaining > 0 && !confirmed {
        return Ok(Outcome::NeedsConfirmation {
            remaining_children: remaining,
        });
    }
    let mut changes = Changes::default();
    complete_one(snap, id, ctx, &mut changes);
    Ok(Outcome::Done(changes))
}

fn complete_one(snap: &mut Snapshot, id: Uuid, ctx: &OpContext, changes: &mut Changes) {
    let Some(task) = snap.tasks.get_mut(&id) else {
        return;
    };
    task.status = TaskStatus::Completed;
    task.completed_at = Some(ctx.now);
    let parent = task.parent_id;
    changes.task(id);
    spawn_next_occurrence(snap, id, ctx, changes);

    if let Some(p) = parent.and_then(|p| snap.task(p))
        && p.complete_with_children
        && p.status == TaskStatus::Active
        && open_children(snap, p.id) == 0
    {
        complete_one(snap, p.id, ctx, changes);
    }
}

/// Mark a completed task active again. Only this task changes; a completed
/// ancestor still completes it (§4).
pub fn uncomplete(snap: &mut Snapshot, id: Uuid) -> Result<Changes, OpError> {
    snap.task(id).ok_or(OpError::NotFound(id))?;
    let mut changes = Changes::default();
    let task = snap.tasks.get_mut(&id).expect("checked above");
    if task.status == TaskStatus::Completed {
        task.status = TaskStatus::Active;
        task.completed_at = None;
        changes.task(id);
    }
    Ok(changes)
}

/// Drop a task: "I will not do this" (§9). Dropping a repeating occurrence
/// skips to the next one (§7).
pub fn drop_task(snap: &mut Snapshot, id: Uuid, ctx: &OpContext) -> Result<Changes, OpError> {
    snap.task(id).ok_or(OpError::NotFound(id))?;
    let mut changes = Changes::default();
    let task = snap.tasks.get_mut(&id).expect("checked above");
    if task.status != TaskStatus::Active {
        return Ok(changes);
    }
    task.status = TaskStatus::Dropped;
    task.dropped_at = Some(ctx.now);
    changes.task(id);
    spawn_next_occurrence(snap, id, ctx, &mut changes);
    Ok(changes)
}

/// Make a dropped task active again.
pub fn undrop(snap: &mut Snapshot, id: Uuid) -> Result<Changes, OpError> {
    snap.task(id).ok_or(OpError::NotFound(id))?;
    let mut changes = Changes::default();
    let task = snap.tasks.get_mut(&id).expect("checked above");
    if task.status == TaskStatus::Dropped {
        task.status = TaskStatus::Active;
        task.dropped_at = None;
        changes.task(id);
    }
    Ok(changes)
}

/// The Inspector's Active / Waiting choice (§5). Choosing Waiting un-completes
/// the task first if needed; choosing Active clears `waiting`.
pub fn set_waiting(snap: &mut Snapshot, id: Uuid, waiting: bool) -> Result<Changes, OpError> {
    let mut changes = if waiting {
        uncomplete(snap, id)?
    } else {
        Changes::default()
    };
    let task = snap
        .tasks
        .get_mut(&id)
        .filter(|t| !t.deleted)
        .ok_or(OpError::NotFound(id))?;
    if task.waiting != waiting {
        task.waiting = waiting;
        changes.task(id);
    }
    Ok(changes)
}

/// Delete a task with its whole subtree (§9): each gets a tombstone. The
/// storage layer writes them in one transaction, so they share one `deleted`
/// clock; Restore uses that to bring back exactly this delete.
pub fn delete_task(snap: &mut Snapshot, id: Uuid) -> Result<Changes, OpError> {
    snap.task(id).ok_or(OpError::NotFound(id))?;
    let mut ids = vec![id];
    let mut i = 0;
    while i < ids.len() {
        let parent = ids[i];
        let mut children: Vec<Uuid> = snap
            .live_tasks()
            .filter(|t| t.parent_id == Some(parent) && !ids.contains(&t.id))
            .map(|t| t.id)
            .collect();
        children.sort();
        ids.extend(children);
        i += 1;
    }
    let mut changes = Changes::default();
    for id in ids {
        if let Some(t) = snap.tasks.get_mut(&id) {
            t.deleted = true;
            changes.task(id);
        }
    }
    Ok(changes)
}

/// Undelete tasks (Restore, §9). Which tasks belong to one delete is decided
/// by the storage layer from their `deleted` clocks.
pub fn restore_tasks(snap: &mut Snapshot, ids: &[Uuid]) -> Result<Changes, OpError> {
    let mut changes = Changes::default();
    for &id in ids {
        let t = snap.tasks.get_mut(&id).ok_or(OpError::NotFound(id))?;
        if t.deleted {
            t.deleted = false;
            changes.task(id);
        }
    }
    Ok(changes)
}

/// Put a tag on a task, after its other tags. The link id is the same on
/// every device (domain-model §3.5); a removed link comes back as the same
/// item. Nothing changes when the task already has the tag.
pub fn add_tag(
    snap: &mut Snapshot,
    task_id: Uuid,
    tag_id: Uuid,
    ctx: &OpContext,
) -> Result<Changes, OpError> {
    snap.task(task_id).ok_or(OpError::NotFound(task_id))?;
    snap.tag(tag_id).ok_or(OpError::NotFound(tag_id))?;
    let mut changes = Changes::default();
    let id = task_tag_id(task_id, tag_id);
    if snap.task_tags.get(&id).is_some_and(|l| !l.deleted) {
        return Ok(changes);
    }
    let order = OrderKey::after(snap.links_of(task_id).last().map(|l| &l.order));
    let link = match snap.task_tags.get(&id) {
        Some(old) => TaskTag {
            deleted: false,
            order,
            ..old.clone()
        },
        None => TaskTag {
            id,
            deleted: false,
            created_at: ctx.now,
            task_id,
            tag_id,
            order,
        },
    };
    snap.insert_task_tag(link);
    changes.task_tag(id);
    Ok(changes)
}

/// Take a tag off a task (the link gets a tombstone).
pub fn remove_tag(snap: &mut Snapshot, task_id: Uuid, tag_id: Uuid) -> Changes {
    let mut changes = Changes::default();
    let id = task_tag_id(task_id, tag_id);
    if let Some(l) = snap.task_tags.get_mut(&id).filter(|l| !l.deleted) {
        l.deleted = true;
        changes.task_tag(id);
    }
    changes
}

/// The tags a new action under `parent` starts with: the default tags of
/// the nearest project above it (domain-model §3.3), in their order. Deleted
/// and dropped tags are left out.
pub fn default_tags(snap: &Snapshot, parent: Option<Uuid>) -> Vec<Uuid> {
    let mut seen = Vec::new();
    let mut cur = parent.and_then(|p| snap.task(p));
    while let Some(t) = cur {
        if seen.contains(&t.id) {
            break;
        }
        seen.push(t.id);
        if let Some(p) = &t.project {
            let mut out: Vec<Uuid> = Vec::new();
            for &id in &p.default_tag_ids {
                let usable = snap.tag(id).is_some_and(|g| g.status != TagStatus::Dropped);
                if usable && !out.contains(&id) {
                    out.push(id);
                }
            }
            return out;
        }
        cur = snap.parent_of(t);
    }
    Vec::new()
}

/// Remove every link to a tag, for deleting the tag (§9): the tasks stay,
/// and projects stop giving it to new actions.
pub fn unlink_tag(snap: &mut Snapshot, tag_id: Uuid) -> Changes {
    let mut changes = Changes::default();
    let mut projects: Vec<Uuid> = snap
        .tasks
        .values()
        .filter(|t| {
            t.project
                .as_ref()
                .is_some_and(|p| p.default_tag_ids.contains(&tag_id))
        })
        .map(|t| t.id)
        .collect();
    projects.sort();
    for id in projects {
        if let Some(p) = snap.tasks.get_mut(&id).and_then(|t| t.project.as_mut()) {
            p.default_tag_ids.retain(|&t| t != tag_id);
            changes.task(id);
        }
    }
    let mut ids: Vec<Uuid> = snap
        .task_tags
        .values()
        .filter(|l| !l.deleted && l.tag_id == tag_id)
        .map(|l| l.id)
        .collect();
    ids.sort();
    for id in ids {
        if let Some(l) = snap.task_tags.get_mut(&id) {
            l.deleted = true;
            changes.task_tag(id);
        }
    }
    changes
}

#[cfg(test)]
mod tests;
