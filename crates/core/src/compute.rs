//! Derived state (domain-model §4–§6): effective dates and energy, effective
//! status, the display status, due flags and next actions. Nothing here is
//! stored; it is recomputed from a [`Snapshot`] whenever the data changes.

use std::collections::{HashMap, HashSet};

use chrono::NaiveDate;
use uuid::Uuid;

use crate::model::{Energy, ProjectStatus, ProjectType, Settings, Task, TaskStatus};
use crate::snapshot::{Snapshot, TreeIndex};

/// Where a task sits in the tree (domain-model §3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Project,
    /// An action with no project and no parent.
    InboxItem,
    /// A direct child of a project. Carries energy and repeat.
    TopLevel,
    /// Below another action. May have its own dates; its energy is its
    /// top-level action's.
    Nested,
}

/// The display status, checked in this order (domain-model §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Status {
    Dropped,
    Completed,
    OnHold,
    Waiting,
    Deferred,
    Blocked,
    Available,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TaskState {
    pub kind: Kind,
    /// The project this task is in; itself for a project.
    pub project_id: Option<Uuid>,
    /// The top-level action (or Inbox item) this action belongs to; itself for
    /// one. `None` for projects.
    pub top_level_id: Option<Uuid>,
    pub effective_status: TaskStatus,
    pub effective_start: Option<NaiveDate>,
    pub effective_due: Option<NaiveDate>,
    pub effective_energy: Option<Energy>,
    pub status: Status,
    pub has_remaining_children: bool,
    pub overdue: bool,
    pub due_today: bool,
    pub due_soon: bool,
}

impl TaskState {
    /// Not completed and not dropped (domain-model §2).
    pub fn is_remaining(&self) -> bool {
        self.effective_status == TaskStatus::Active && self.status != Status::Dropped
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Context {
    pub today: NaiveDate,
    pub due_soon_days: u32,
}

impl Context {
    pub fn new(today: NaiveDate, settings: &Settings) -> Self {
        Self {
            today,
            due_soon_days: settings.due_soon_days,
        }
    }
}

#[derive(Debug, Default)]
pub struct Computed {
    pub states: HashMap<Uuid, TaskState>,
    /// Project id → its next action (§6). Single-actions projects have none.
    pub next_actions: HashMap<Uuid, Uuid>,
}

impl Computed {
    pub fn get(&self, id: Uuid) -> Option<&TaskState> {
        self.states.get(&id)
    }
}

/// What a child takes from its parent while walking down the tree.
#[derive(Clone, Copy)]
struct Inherited {
    parent_kind: Kind,
    project_id: Option<Uuid>,
    top_level_id: Option<Uuid>,
    effective_status: TaskStatus,
    start: Option<NaiveDate>,
    due: Option<NaiveDate>,
    energy: Option<Energy>,
    folder_dropped: bool,
    on_hold: bool,
    waiting: bool,
    blocked_by_order: bool,
}

pub fn compute(snap: &Snapshot, ctx: &Context) -> Computed {
    let index = TreeIndex::build(snap);
    let tag_hold = TagHold::build(snap);
    let mut walker = Walker {
        snap,
        ctx,
        index: &index,
        tag_hold,
        out: Computed::default(),
        visited: HashSet::new(),
    };

    for &root in index.roots() {
        walker.visit(root, None, false);
    }
    // Tasks in a parent cycle are unreachable from the roots. Integrity repair
    // (domain-model §10) fixes the data after sync; until then show them as roots.
    let mut rest: Vec<Uuid> = snap
        .live_tasks()
        .map(|t| t.id)
        .filter(|id| !walker.visited.contains(id))
        .collect();
    rest.sort();
    for id in rest {
        if !walker.visited.contains(&id) {
            walker.visit(id, None, false);
        }
    }

    let mut out = walker.out;
    for &root in index.roots() {
        let Some(p) = snap.task(root) else { continue };
        let Some(role) = &p.project else { continue };
        if role.kind == ProjectType::SingleActions {
            continue;
        }
        if let Some(next) = first_available(&index, &out, root) {
            out.next_actions.insert(root, next);
        }
    }
    out
}

/// Depth-first, in order: the first available action under `id`.
fn first_available(index: &TreeIndex, out: &Computed, id: Uuid) -> Option<Uuid> {
    for &child in index.children(id) {
        let Some(state) = out.states.get(&child) else {
            continue;
        };
        if state.status == Status::Available {
            return Some(child);
        }
        if state.status == Status::Blocked && state.has_remaining_children {
            if let Some(found) = first_available(index, out, child) {
                return Some(found);
            }
        }
    }
    None
}

/// Per task: does any of its own tags hold it (domain-model §5)?
struct TagHold(HashSet<Uuid>);

impl TagHold {
    fn build(snap: &Snapshot) -> Self {
        let mut holding_tags: HashMap<Uuid, bool> = HashMap::new();
        let mut held = HashSet::new();
        for link in snap.task_tags.values().filter(|l| !l.deleted) {
            let holds = *holding_tags
                .entry(link.tag_id)
                .or_insert_with(|| snap.tag_holds(link.tag_id));
            if holds {
                held.insert(link.task_id);
            }
        }
        Self(held)
    }
}

struct Walker<'a> {
    snap: &'a Snapshot,
    ctx: &'a Context,
    index: &'a TreeIndex,
    tag_hold: TagHold,
    out: Computed,
    visited: HashSet<Uuid>,
}

impl Walker<'_> {
    fn visit(&mut self, id: Uuid, parent: Option<Inherited>, blocked_by_sibling: bool) {
        if !self.visited.insert(id) {
            return;
        }
        let Some(task) = self.snap.task(id) else {
            return;
        };
        let ctx = self.ctx;

        let kind = match (task.is_project(), parent.map(|p| p.parent_kind)) {
            (true, _) => Kind::Project,
            (false, None) => Kind::InboxItem,
            (false, Some(Kind::Project)) => Kind::TopLevel,
            (false, Some(_)) => Kind::Nested,
        };

        let (start, due, energy) = match kind {
            Kind::Project => (task.start_date, task.due_date, None),
            Kind::InboxItem => (task.start_date, task.due_date, task.energy),
            Kind::TopLevel => {
                let p = parent.expect("top-level action has a parent");
                (
                    later(task.start_date, p.start),
                    earlier(task.due_date, p.due),
                    task.energy,
                )
            }
            Kind::Nested => {
                let p = parent.expect("nested action has a parent");
                (
                    later(task.start_date, p.start),
                    earlier(task.due_date, p.due),
                    p.energy,
                )
            }
        };

        // The task's own completed/dropped wins; otherwise the nearest ancestor's.
        let effective_status = match (task.status, parent) {
            (TaskStatus::Active, Some(p)) => p.effective_status,
            (own, _) => own,
        };

        let folder_dropped = match kind {
            Kind::Project => self.snap.folder_dropped(task.folder_id),
            _ => parent.is_some_and(|p| p.folder_dropped),
        };
        let project_on_hold = task
            .project
            .as_ref()
            .is_some_and(|r| r.status == ProjectStatus::OnHold);
        let on_hold =
            project_on_hold || self.tag_hold.0.contains(&id) || parent.is_some_and(|p| p.on_hold);
        // A waiting action's subtree waits with it (domain-model §5). A project
        // does not pass waiting on; projects pause with on hold.
        let waiting = task.waiting || parent.is_some_and(|p| p.waiting);
        let blocked_by_order = blocked_by_sibling || parent.is_some_and(|p| p.blocked_by_order);

        let children = self.index.children(id);
        let has_remaining_children = children
            .iter()
            .any(|c| self.snap.task(*c).is_some_and(Task::is_open));

        let status = if effective_status == TaskStatus::Dropped || folder_dropped {
            Status::Dropped
        } else if effective_status == TaskStatus::Completed {
            Status::Completed
        } else if on_hold {
            Status::OnHold
        } else if waiting {
            Status::Waiting
        } else if start.is_some_and(|s| s > ctx.today) {
            Status::Deferred
        } else if blocked_by_order || (kind != Kind::Project && has_remaining_children) {
            Status::Blocked
        } else {
            Status::Available
        };

        let remaining = matches!(
            status,
            Status::OnHold
                | Status::Waiting
                | Status::Deferred
                | Status::Blocked
                | Status::Available
        );
        let (overdue, due_today, due_soon) = match due.filter(|_| remaining) {
            Some(d) => {
                let soon_limit = chrono::Days::new(ctx.due_soon_days.into());
                let within = ctx
                    .today
                    .checked_add_days(soon_limit)
                    .is_none_or(|limit| d <= limit);
                (d < ctx.today, d == ctx.today, d >= ctx.today && within)
            }
            None => (false, false, false),
        };

        let project_id = match kind {
            Kind::Project => Some(id),
            _ => parent.and_then(|p| p.project_id),
        };
        let top_level_id = match kind {
            Kind::Project => None,
            Kind::InboxItem | Kind::TopLevel => Some(id),
            Kind::Nested => parent.and_then(|p| p.top_level_id),
        };

        self.out.states.insert(
            id,
            TaskState {
                kind,
                project_id,
                top_level_id,
                effective_status,
                effective_start: start,
                effective_due: due,
                effective_energy: energy,
                status,
                has_remaining_children,
                overdue,
                due_today,
                due_soon,
            },
        );

        let inherited = Inherited {
            parent_kind: kind,
            project_id,
            top_level_id,
            effective_status,
            start,
            due,
            energy,
            folder_dropped,
            on_hold,
            waiting: waiting && kind != Kind::Project,
            blocked_by_order,
        };
        // In a sequential container only the first remaining child may be available.
        let sequential = task.is_sequential();
        let mut seen_open = false;
        for &child in children {
            let open = self.snap.task(child).is_some_and(Task::is_open);
            self.visit(child, Some(inherited), sequential && open && seen_open);
            seen_open |= open;
        }
    }
}

fn later(a: Option<NaiveDate>, b: Option<NaiveDate>) -> Option<NaiveDate> {
    a.max(b)
}

fn earlier(a: Option<NaiveDate>, b: Option<NaiveDate>) -> Option<NaiveDate> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

#[cfg(test)]
mod tests;
