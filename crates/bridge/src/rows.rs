//! What the lists and the editor show, as JSON. Dates go out as
//! `2026-12-18`; the app words them.

use chrono::NaiveDate;
use focusflow_app::model::Model;
use focusflow_core::compute::{Kind, Status};
use focusflow_core::model::{FolderStatus, ProjectStatus, Tag, TagStatus, TaskStatus};
use focusflow_core::repeat::may_repeat;
use focusflow_core::views::{self, Focus, Group, Item, Perspective, Row, Toggles, View};
use serde_json::{Value, json};
use uuid::Uuid;

fn status_key(s: Status) -> &'static str {
    match s {
        Status::Dropped => "dropped",
        Status::Completed => "completed",
        Status::OnHold => "on_hold",
        Status::Waiting => "waiting",
        Status::Deferred => "deferred",
        Status::Blocked => "blocked",
        Status::Available => "available",
    }
}

fn group_key(g: Group) -> &'static str {
    match g {
        Group::Overdue => "overdue",
        Group::Today => "today",
        Group::AlreadyStarted => "already_started",
        Group::Upcoming => "upcoming",
    }
}

fn tag_json(t: &Tag) -> Value {
    json!({ "id": t.id, "name": t.name, "color": t.color })
}

pub fn task_row(m: &Model, id: Uuid, depth: u32, has_children: bool) -> Option<Value> {
    let t = m.snap.task(id)?;
    let s = m.computed.get(id)?;
    // Dates show where they are set; nested rows under a dated row would only
    // repeat them.
    let own_dates = s.kind != Kind::Nested || depth == 0;
    let due = s.effective_due.filter(|_| own_dates && s.is_remaining());
    let start = s
        .effective_start
        .filter(|_| own_dates && s.status == Status::Deferred);
    Some(json!({
        "type": "task",
        "id": id,
        "depth": depth,
        "has_children": has_children,
        "title": t.title,
        "note": t.note.lines().find(|l| !l.trim().is_empty()).unwrap_or_default(),
        "is_project": t.is_project(),
        "status": status_key(s.status),
        "own_status": t.status,
        "flagged": t.flagged,
        "waiting": t.waiting && t.status == TaskStatus::Active,
        "on_hold": views::project_on_hold(t),
        "nested": s.kind == Kind::Nested,
        "project": m.project_of(id).map(|p| p.title.clone()),
        "project_id": s.project_id,
        "due": due,
        "overdue": s.overdue,
        "due_soon": s.due_soon,
        "start": start,
        "repeats": t.repeat.is_some(),
        "tags": m.tags_of(id).into_iter().map(tag_json).collect::<Vec<_>>(),
    }))
}

fn row(m: &Model, r: &Row) -> Option<Value> {
    match r.item {
        Item::Task(id) => task_row(m, id, r.depth, r.has_children),
        Item::Folder(id) => {
            let f = m.snap.folder(id)?;
            Some(json!({
                "type": "folder", "id": id, "depth": r.depth, "has_children": r.has_children,
                "title": f.name, "dropped": f.status == FolderStatus::Dropped,
            }))
        }
        Item::Tag(id) => {
            let t = m.snap.tag(id)?;
            Some(json!({
                "type": "tag", "id": id, "depth": r.depth, "has_children": r.has_children,
                "title": t.name, "color": t.color,
            }))
        }
    }
}

pub fn view_json(m: &Model, view: &View) -> Value {
    let sections: Vec<Value> = view
        .sections
        .iter()
        .filter(|s| !s.rows.is_empty())
        .map(|s| {
            json!({
                "group": s.group.map(group_key),
                "rows": s.rows.iter().filter_map(|r| row(m, r)).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({ "today": m.today, "sections": sections })
}

/// Only what is under `top`, moved out to the left edge: the page of one
/// project or tag, whose name is the page's title.
pub fn inside(view: View, top: Item) -> View {
    let mut sections = Vec::new();
    for mut s in view.sections {
        let Some(at) = s.rows.iter().position(|r| r.item == top) else {
            continue;
        };
        let depth = s.rows[at].depth;
        s.rows = s
            .rows
            .drain(at + 1..)
            .take_while(|r| r.depth > depth)
            .map(|r| Row {
                depth: r.depth - depth - 1,
                ..r
            })
            .collect();
        sections.push(s);
    }
    View { sections }
}

/// Narrowed to the folder or project in focus. The Inbox stays whole: its
/// tasks are in no project.
pub fn focused(m: &Model, p: Perspective, view: View, focus: Option<Uuid>) -> View {
    match focus.and_then(|id| Focus::of(&m.snap, id)) {
        Some(f) if p != Perspective::Inbox => m.focus(view, f),
        _ => view,
    }
}

pub fn focus_name(m: &Model, id: Uuid) -> Value {
    let (title, is_project) = match Focus::of(&m.snap, id) {
        Some(Focus::Folder(f)) => (m.snap.folder(f).map(|f| &f.name), false),
        Some(Focus::Project(p)) => (m.snap.task(p).map(|t| &t.title), true),
        None => return Value::Null,
    };
    json!({ "id": id, "title": title, "is_project": is_project })
}

/// Remaining actions in a project, steps included.
fn remaining_in(m: &Model, project: Uuid) -> usize {
    m.computed
        .states
        .values()
        .filter(|s| s.kind != Kind::Project && s.project_id == Some(project) && s.is_remaining())
        .count()
}

/// Folders and projects still to do, for the Projects page and pickers.
pub fn outline(m: &Model, focus: Option<Uuid>) -> Value {
    let lines: Vec<Value> = m
        .project_tree(focus.and_then(|id| Focus::of(&m.snap, id)))
        .into_iter()
        .map(|l| {
            let id = l.item.id();
            let folder = matches!(l.item, Focus::Folder(_));
            let due = m.computed.get(id);
            json!({
                "id": id,
                "folder": folder,
                "depth": l.depth,
                "name": l.name,
                "type": l.kind,
                "on_hold": l.on_hold,
                "count": if folder { 0 } else { remaining_in(m, id) },
                "due": due.and_then(|s| s.effective_due),
                "overdue": due.is_some_and(|s| s.overdue),
                "deferred": due.is_some_and(|s| s.status == Status::Deferred),
            })
        })
        .collect();
    json!(lines)
}

pub fn tags(m: &Model) -> Value {
    let tags: Vec<Value> = views::tag_tree(&m.snap, false)
        .into_iter()
        .filter_map(|(id, depth)| {
            let t = m.snap.tag(id)?;
            let count = m
                .snap
                .task_tags
                .values()
                .filter(|l| !l.deleted && l.tag_id == id)
                .filter(|l| {
                    m.snap.task(l.task_id).is_some()
                        && m.computed.get(l.task_id).is_some_and(|s| s.is_remaining())
                })
                .count();
            Some(json!({
                "id": id, "name": t.name, "color": t.color, "depth": depth,
                "on_hold": t.status == TagStatus::OnHold, "count": count,
            }))
        })
        .collect();
    json!(tags)
}

/// The numbers beside Inbox, Forecast (overdue and today) and Flagged.
pub fn counts(m: &Model, focus: Option<Uuid>) -> Value {
    let top = |p: Perspective, only_now: bool| {
        focused(m, p, m.view(p, Toggles::default()), focus)
            .sections
            .iter()
            .filter(|s| !only_now || matches!(s.group, Some(Group::Overdue | Group::Today)))
            .flat_map(|s| s.rows.iter())
            .filter(|r| r.depth == 0)
            .count()
    };
    json!({
        "inbox": top(Perspective::Inbox, false),
        "forecast": top(Perspective::Forecast, true),
        "flagged": top(Perspective::Flagged, false),
    })
}

/// Where a task added next to `id` goes, as + does on Linux: right under it
/// with the dates of its top-level action. For a project: its last action.
pub fn new_below(m: &Model, id: Uuid, outline: bool) -> Value {
    let Some(t) = m.snap.task(id) else {
        return Value::Null;
    };
    let place = |id: Uuid| {
        let p = m.snap.task(id)?;
        Some(json!({ "id": id, "title": p.title, "is_project": p.is_project() }))
    };
    if t.is_project() {
        return json!({ "parent": place(id) });
    }
    let state = m.computed.get(id);
    let top = state.and_then(|s| s.top_level_id).unwrap_or(id);
    let (parent, after) = if outline {
        (t.parent_id, id)
    } else {
        // Its project (or the Inbox), right after its action.
        (state.and_then(|s| s.project_id), top)
    };
    let top = m.snap.task(top);
    json!({
        "parent": parent.and_then(place),
        "after": after,
        "start": top.and_then(|t| t.start_date),
        "due": top.and_then(|t| t.due_date),
    })
}

/// Everything the editor shows; `null` when the task is gone.
pub fn task_detail(m: &Model, id: Uuid) -> Value {
    let (Some(t), Some(s)) = (m.snap.task(id), m.computed.get(id)) else {
        return Value::Null;
    };
    let owns = m.owns_dates(id);
    let date =
        |own: Option<NaiveDate>, followed: Option<NaiveDate>| if owns { own } else { followed };
    let steps: Vec<Value> = if t.is_project() {
        Vec::new()
    } else {
        m.index
            .children(id)
            .iter()
            // One level down: they do not repeat this task's dates.
            .filter_map(|c| task_row(m, *c, 1, false))
            .collect()
    };
    let project = t.project.as_ref().map(|p| {
        json!({
            "type": p.kind,
            "on_hold": p.status == ProjectStatus::OnHold,
            "folder": t.folder_id.and_then(|f| m.snap.folder(f))
                .map(|f| json!({ "id": f.id, "title": f.name })),
        })
    });
    json!({
        "id": id,
        "today": m.today,
        "title": t.title,
        "note": t.note,
        "own_status": t.status,
        "status": status_key(s.status),
        "waiting": t.waiting,
        "flagged": t.flagged,
        "project_role": project,
        "sequential": t.sequential,
        "owns_dates": owns,
        "start": date(t.start_date, s.effective_start),
        "due": date(t.due_date, s.effective_due),
        "energy": if owns { t.energy } else { s.effective_energy },
        "may_repeat": may_repeat(&m.snap, t),
        "repeat": t.repeat,
        "parent": m.snap.parent_of(t).map(|p| json!({
            "id": p.id, "title": p.title, "is_project": p.is_project(),
        })),
        "in_project": m.project_of(id).map(|p| json!({ "id": p.id, "title": p.title })),
        "tags": m.tags_of(id).into_iter().map(tag_json).collect::<Vec<_>>(),
        "steps": steps,
    })
}
