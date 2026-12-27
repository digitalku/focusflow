//! The commands that read or change the model.

use std::collections::HashSet;

use chrono::NaiveDate;
use focusflow_app::model::{BulkStatus, Model, ModelError, NewTask, Place, Spot, Undone};
use focusflow_core::model::{Energy, ProjectStatus, ProjectType, Repeat, TagStatus, Task};
use focusflow_core::views::{
    DeferredShow, DoneShow, Focus, Item, Perspective, Toggles, WaitingShow,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::host::Answer;
use crate::rows;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum View {
    Inbox,
    Projects,
    Tags,
    Forecast,
    Flagged,
    NoDate,
    Completed,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Show {
    deferred: String,
    completed: String,
    waiting: String,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum What {
    Task,
    Folder,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Before,
    After,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Want {
    Active,
    Waiting,
    Completed,
    Dropped,
}

#[derive(Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Cmd {
    // Reading
    View {
        view: View,
        #[serde(default)]
        show: Show,
        /// Tasks that stay listed until the user leaves the page.
        #[serde(default)]
        kept: HashSet<Uuid>,
        /// With `projects` or `tags`: only what is inside this one.
        inside: Option<Uuid>,
        /// The folder or project in focus. The Inbox and the page of one
        /// project do not use it.
        focus: Option<Uuid>,
    },
    Search {
        query: String,
    },
    Outline {
        focus: Option<Uuid>,
    },
    Tags,
    Counts {
        focus: Option<Uuid>,
    },
    /// The name of the folder or project in focus; `null` when it is gone.
    Focused {
        id: Uuid,
    },
    Deleted,
    Task {
        id: Uuid,
    },
    Backup,
    // Changing
    /// Where a task added next to this one goes, and the dates it starts
    /// with; `null` when the task is gone.
    NewBelow {
        id: Uuid,
        /// The list shows the user's own order (the Inbox, a project).
        #[serde(default)]
        outline: bool,
    },
    Add {
        /// Chosen by the caller, so that the next task can go after it.
        id: Option<Uuid>,
        /// The sibling it comes right after; last when missing.
        after: Option<Uuid>,
        title: String,
        #[serde(default)]
        note: String,
        /// A project or action; the Inbox when missing.
        parent: Option<Uuid>,
        #[serde(default)]
        flagged: bool,
        #[serde(default)]
        tags: Vec<Uuid>,
        start: Option<NaiveDate>,
        due: Option<NaiveDate>,
    },
    AddProject {
        name: String,
        folder: Option<Uuid>,
    },
    AddFolder {
        name: String,
        parent: Option<Uuid>,
    },
    AddTag {
        name: String,
        parent: Option<Uuid>,
    },
    /// Change the fields named in `set`; `null` clears one.
    Edit {
        id: Uuid,
        set: Map<String, Value>,
    },
    Status {
        id: Uuid,
        want: Want,
        #[serde(default)]
        confirmed: bool,
    },
    Move {
        id: Uuid,
        to: Option<Uuid>,
    },
    MoveProject {
        id: Uuid,
        folder: Option<Uuid>,
    },
    /// Put a task, project or folder next to another one.
    Place {
        id: Uuid,
        what: What,
        side: Side,
        target: Uuid,
        target_what: What,
    },
    Indent {
        id: Uuid,
    },
    Outdent {
        id: Uuid,
    },
    SetProject {
        id: Uuid,
        on: bool,
    },
    TagTask {
        id: Uuid,
        tag: Uuid,
        on: bool,
    },
    Delete {
        id: Uuid,
    },
    Restore {
        id: Uuid,
    },
    Purge {
        id: Uuid,
    },
    RenameFolder {
        id: Uuid,
        name: String,
    },
    DeleteFolder {
        id: Uuid,
    },
    EditTag {
        id: Uuid,
        name: Option<String>,
        color: Option<String>,
        on_hold: Option<bool>,
    },
    DeleteTag {
        id: Uuid,
    },
    /// Take back the step `step`, or the last one.
    Undo {
        step: Option<u64>,
    },
    // Sync (handled by the host)
    SyncStatus,
    Sync {
        choice: Option<String>,
    },
    SignInStart,
    SignInWait,
    SignInCancel,
    UseToken {
        token: String,
    },
    Disconnect,
}

fn say(e: impl ToString) -> String {
    e.to_string()
}

fn toggles(s: &Show) -> Toggles {
    Toggles {
        deferred: match s.deferred.as_str() {
            "hide" => DeferredShow::Hide,
            "all" => DeferredShow::All,
            _ => DeferredShow::Soon,
        },
        completed: match s.completed.as_str() {
            "hide" => DoneShow::Hide,
            "all" => DoneShow::All,
            _ => DoneShow::Recent,
        },
        waiting: match s.waiting.as_str() {
            "hide" => WaitingShow::Hide,
            "only" => WaitingShow::Only,
            _ => WaitingShow::Show,
        },
    }
}

fn item(id: Uuid, what: What) -> Item {
    match what {
        What::Task => Item::Task(id),
        What::Folder => Item::Folder(id),
    }
}

/// Run an edit as one undo step: `{"step": 3, …}`, `step` null when nothing
/// changed.
fn edit(m: &mut Model, f: impl FnOnce(&mut Model) -> Result<Value, ModelError>) -> Answer {
    let (mut out, step) = m.recorded(f).map_err(say)?;
    if !out.is_object() {
        out = json!({});
    }
    out["step"] = json!(step);
    Ok(out)
}

fn field<T: DeserializeOwned>(name: &str, v: Value) -> Result<T, String> {
    serde_json::from_value(v).map_err(|e| format!("{name}: {e}"))
}

/// One change to a task's own fields, checked before anything is written.
type Change = Box<dyn FnOnce(&mut Task)>;

fn change(name: &str, v: Value) -> Result<Change, String> {
    Ok(match name {
        "title" => {
            let x: String = field(name, v)?;
            Box::new(move |t| t.title = x)
        }
        "note" => {
            let x: String = field(name, v)?;
            Box::new(move |t| t.note = x)
        }
        "flagged" => {
            let x: bool = field(name, v)?;
            Box::new(move |t| t.flagged = x)
        }
        "sequential" => {
            let x: bool = field(name, v)?;
            Box::new(move |t| t.sequential = x)
        }
        "start" => {
            let x: Option<NaiveDate> = field(name, v)?;
            Box::new(move |t| t.start_date = x)
        }
        "due" => {
            let x: Option<NaiveDate> = field(name, v)?;
            Box::new(move |t| t.due_date = x)
        }
        "energy" => {
            let x: Option<Energy> = field(name, v)?;
            Box::new(move |t| t.energy = x)
        }
        "repeat" => {
            let x: Option<Repeat> = field(name, v)?;
            if x.is_some_and(|r| r.interval == 0) {
                return Err("repeat: the interval starts at 1".into());
            }
            Box::new(move |t| t.repeat = x)
        }
        "project_type" => {
            let x: ProjectType = field(name, v)?;
            Box::new(move |t| {
                if let Some(p) = &mut t.project {
                    p.kind = x;
                }
            })
        }
        "on_hold" => {
            let x: bool = field(name, v)?;
            Box::new(move |t| {
                if let Some(p) = &mut t.project {
                    p.status = if x {
                        ProjectStatus::OnHold
                    } else {
                        ProjectStatus::Active
                    };
                }
            })
        }
        other => return Err(format!("unknown field {other}")),
    })
}

/// Dates, energy and repeat live on top-level actions only (domain-model §4).
fn allowed(m: &Model, id: Uuid, name: &str) -> bool {
    match name {
        "start" | "due" => m.owns_dates(id),
        "energy" | "repeat" => m.owns_dates(id) && m.snap.task(id).is_some_and(|t| !t.is_project()),
        _ => true,
    }
}

fn undone(u: Option<Undone>) -> Value {
    json!({ "what": u.map(|u| u.what) })
}

pub fn run(m: &mut Model, c: Cmd) -> Answer {
    match c {
        Cmd::View {
            view,
            show,
            kept,
            inside,
            focus,
        } => {
            let p = match view {
                View::Inbox => Perspective::Inbox,
                View::Projects => Perspective::Projects,
                View::Tags => Perspective::Tags,
                View::Forecast => Perspective::Forecast,
                View::Flagged => Perspective::Flagged,
                View::NoDate => Perspective::NoDate,
                View::Completed => Perspective::Completed,
            };
            let mut v = m.view_keeping(p, toggles(&show), &kept);
            let own_page = matches!(p, Perspective::Projects) && inside.is_some();
            if !own_page {
                v = rows::focused(m, p, v, focus);
            }
            if let Some(id) = inside {
                let top = if m.snap.tag(id).is_some() {
                    Item::Tag(id)
                } else {
                    match Focus::of(&m.snap, id) {
                        Some(Focus::Folder(f)) => Item::Folder(f),
                        _ => Item::Task(id),
                    }
                };
                v = rows::inside(v, top);
            }
            Ok(rows::view_json(m, &v))
        }
        Cmd::Search { query } => Ok(rows::view_json(m, &m.search(&query))),
        Cmd::Outline { focus } => Ok(rows::outline(m, focus)),
        Cmd::Tags => Ok(rows::tags(m)),
        Cmd::Counts { focus } => Ok(rows::counts(m, focus)),
        Cmd::Focused { id } => Ok(rows::focus_name(m, id)),
        Cmd::Deleted => Ok(json!(
            m.recently_deleted()
                .map_err(say)?
                .iter()
                .map(|d| json!({ "id": d.id, "title": d.title, "at": d.deleted.ms }))
                .collect::<Vec<_>>()
        )),
        Cmd::Task { id } => Ok(rows::task_detail(m, id)),
        Cmd::Backup => Ok(json!(m.backup().to_json())),

        Cmd::NewBelow { id, outline } => Ok(rows::new_below(m, id, outline)),
        Cmd::Add {
            id,
            after,
            title,
            note,
            parent,
            flagged,
            tags,
            start,
            due,
        } => edit(m, |m| {
            let mut new = NewTask {
                after,
                flagged,
                tags,
                start,
                due,
                ..NewTask::new(parent.map_or(Place::Inbox, Place::Under))
            };
            if let Some(id) = id.filter(|id| !m.snap.tasks.contains_key(id)) {
                new.id = id;
            }
            let id = m.add_new(&new, &title)?;
            if !note.trim().is_empty() {
                m.edit_task(id, |t| t.note = note)?;
            }
            Ok(json!({ "id": id }))
        }),
        Cmd::AddProject { name, folder } => {
            edit(m, |m| Ok(json!({ "id": m.add_project(&name, folder)? })))
        }
        Cmd::AddFolder { name, parent } => {
            edit(m, |m| Ok(json!({ "id": m.add_folder(&name, parent)? })))
        }
        Cmd::AddTag { name, parent } => edit(m, |m| Ok(json!({ "id": m.add_tag(&name, parent)? }))),
        Cmd::Edit { id, set } => {
            let mut changes = Vec::new();
            for (name, v) in set {
                if !allowed(m, id, &name) {
                    return Err(format!("this task cannot have its own {name}"));
                }
                changes.push(change(&name, v)?);
            }
            edit(m, |m| {
                m.edit_task(id, |t| changes.into_iter().for_each(|c| c(t)))?;
                Ok(Value::Null)
            })
        }
        Cmd::Status {
            id,
            want,
            confirmed,
        } => {
            if matches!(want, Want::Completed) && !confirmed {
                let open = m.open_subtasks_besides(&[id]);
                if open > 0 {
                    return Ok(json!({ "step": null, "confirm": open }));
                }
            }
            let want = match want {
                Want::Active => BulkStatus::Active,
                Want::Waiting => BulkStatus::Waiting,
                Want::Completed => BulkStatus::Completed,
                Want::Dropped => BulkStatus::Dropped,
            };
            edit(m, |m| m.set_status(&[id], want).map(|()| Value::Null))
        }
        Cmd::Move { id, to } => edit(m, |m| m.move_task(id, to).map(Value::from)),
        Cmd::MoveProject { id, folder } => edit(m, |m| m.move_project(id, folder).map(Value::from)),
        Cmd::Place {
            id,
            what,
            side,
            target,
            target_what,
        } => {
            let to = item(target, target_what);
            let spot = match side {
                Side::Before => Spot::Before(to),
                Side::After => Spot::After(to),
            };
            edit(m, |m| m.move_item(item(id, what), spot).map(Value::from))
        }
        Cmd::Indent { id } => edit(m, |m| m.indent(id).map(Value::from)),
        Cmd::Outdent { id } => edit(m, |m| m.outdent(id).map(Value::from)),
        Cmd::SetProject { id, on } => edit(m, |m| m.set_project(id, on).map(Value::from)),
        Cmd::TagTask { id, tag, on } => edit(m, |m| {
            if on {
                m.tag_task(id, tag)?;
            } else {
                m.untag_task(id, tag)?;
            }
            Ok(Value::Null)
        }),
        Cmd::Delete { id } => edit(m, |m| m.delete(id).map(|()| Value::Null)),
        Cmd::Restore { id } => edit(m, |m| m.restore(id).map(|_| Value::Null)),
        // For good: no undo step.
        Cmd::Purge { id } => {
            m.purge_deleted(&[id]).map_err(say)?;
            m.forget_history();
            Ok(json!({ "step": null }))
        }
        Cmd::RenameFolder { id, name } => {
            edit(m, |m| m.edit_folder(id, |f| f.name = name).map(Value::from))
        }
        Cmd::DeleteFolder { id } => {
            let (open, done) = m.projects_inside(id);
            if open + done > 0 {
                return Err("Move or delete the projects in this folder first".into());
            }
            edit(m, |m| m.delete_folder(id).map(|()| Value::Null))
        }
        Cmd::EditTag {
            id,
            name,
            color,
            on_hold,
        } => edit(m, |m| {
            m.edit_tag(id, |t| {
                if let Some(n) = name {
                    t.name = n;
                }
                if let Some(c) = color {
                    t.color = (!c.is_empty()).then_some(c);
                }
                match on_hold {
                    Some(true) => t.status = TagStatus::OnHold,
                    Some(false) if t.status == TagStatus::OnHold => t.status = TagStatus::Active,
                    _ => {}
                }
            })
            .map(Value::from)
        }),
        Cmd::DeleteTag { id } => edit(m, |m| m.delete_tag(id).map(|()| Value::Null)),
        Cmd::Undo { step } => {
            let done = match step {
                Some(s) => m.undo_step(s),
                None => m.undo(),
            };
            Ok(undone(done.map_err(say)?))
        }

        Cmd::SyncStatus
        | Cmd::Sync { .. }
        | Cmd::SignInStart
        | Cmd::SignInWait
        | Cmd::SignInCancel
        | Cmd::UseToken { .. }
        | Cmd::Disconnect => unreachable!("the host runs these"),
    }
}
