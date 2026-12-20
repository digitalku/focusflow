//! TEMPORARY: reads a backup of the old FocusFlow web app (Laravel) into this
//! model (domain-model Appendix A). It exists only to bring that data over
//! once; delete this file, its `pub mod` line in `lib.rs` and the app's
//! "From FocusFlow Laravel" menu item once it is no longer needed.
//!
//! The export is Settings → Backup → Export: `version: 1` with `settings`,
//! `tags`, `projects` and `tasks`. Ids there are numbers; every item gets a new
//! UUIDv7 here. Positions become order keys in the same order.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, TimeZone, Utc};
use focusflow_core::ids::{new_id, task_tag_id};
use focusflow_core::model::{
    Energy, Interval, ProjectRole, ProjectStatus, ProjectType, Repeat, RepeatFrom, Tag, TagStatus,
    Task, TaskStatus, TaskTag, Unit,
};
use focusflow_core::order::OrderKey;
use focusflow_core::snapshot::Snapshot;
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum LaravelError {
    #[error("this file is not JSON ({0})")]
    NotJson(serde_json::Error),
    #[error("this is a FocusFlow backup. Use Restore → From a FocusFlow Backup instead")]
    Native,
    #[error("this file is not an export from the FocusFlow web app")]
    NotExport,
    #[error("this export has version {0}; only version 1 can be read")]
    Version(u64),
    #[error("this export is damaged: {0}")]
    Damaged(serde_json::Error),
}

/// What the export held and what was left out.
#[derive(Debug, Clone, Default)]
pub struct Imported {
    pub snapshot: Snapshot,
    /// Tasks that were in the web app's Trash, left out with their subtasks.
    pub skipped_deleted: usize,
}

#[derive(Deserialize)]
struct Export {
    #[serde(default)]
    exported_at: Option<String>,
    #[serde(default)]
    tags: Vec<LTag>,
    #[serde(default)]
    projects: Vec<LProject>,
    #[serde(default)]
    tasks: Vec<LTask>,
}

#[derive(Deserialize)]
struct LTag {
    id: i64,
    name: String,
    #[serde(default)]
    color: Option<String>,
    #[serde(default)]
    position: i64,
    #[serde(default)]
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct LProject {
    id: i64,
    name: String,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    position: i64,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
}

#[derive(Deserialize)]
struct LTask {
    id: i64,
    title: String,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    start_date: Option<String>,
    #[serde(default)]
    due_date: Option<String>,
    #[serde(default)]
    completed_at: Option<String>,
    #[serde(default, deserialize_with = "flag")]
    flagged: bool,
    #[serde(default, deserialize_with = "flag")]
    waiting: bool,
    #[serde(default)]
    energy: Option<String>,
    #[serde(default)]
    repeat: Option<Value>,
    #[serde(default)]
    project_id: Option<i64>,
    #[serde(default)]
    parent_id: Option<i64>,
    #[serde(default)]
    position: i64,
    #[serde(default)]
    deleted_at: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    tag_ids: Vec<i64>,
}

/// `true`/`false`, `1`/`0` or null.
fn flag<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Bool(b) => b,
        Value::Number(n) => n.as_i64().is_some_and(|n| n != 0),
        Value::String(s) => s == "1" || s == "true",
        _ => false,
    })
}

/// Read a Laravel export. `today` and `review` set the first review of each
/// project, as for a project made in this app.
pub fn read(
    text: &str,
    today: NaiveDate,
    review: Option<Interval>,
) -> Result<Imported, LaravelError> {
    let value: Value = serde_json::from_str(text).map_err(LaravelError::NotJson)?;
    let Some(obj) = value.as_object() else {
        return Err(LaravelError::NotExport);
    };
    if obj.get("format").and_then(Value::as_str) == Some(crate::backup::FORMAT) {
        return Err(LaravelError::Native);
    }
    if !(obj.contains_key("projects") && obj.contains_key("tasks")) {
        return Err(LaravelError::NotExport);
    }
    match obj.get("version").and_then(Value::as_u64) {
        Some(1) | None => {}
        Some(v) => return Err(LaravelError::Version(v)),
    }
    let export: Export = serde_json::from_value(value).map_err(LaravelError::Damaged)?;
    Ok(convert(export, today, review))
}

fn convert(export: Export, today: NaiveDate, review: Option<Interval>) -> Imported {
    // The web app stored times without a zone, in its own zone, which is the
    // one `exported_at` carries.
    let zone = export
        .exported_at
        .as_deref()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map_or_else(|| FixedOffset::east_opt(0).expect("UTC"), |t| *t.offset());
    let now = Utc::now();
    let time = |s: &Option<String>| -> Option<DateTime<Utc>> {
        let s = s.as_deref()?;
        if let Ok(t) = DateTime::parse_from_rfc3339(s) {
            return Some(t.to_utc());
        }
        let naive = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S")
            .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f"))
            .ok()?;
        zone.from_local_datetime(&naive)
            .single()
            .map(|t| t.to_utc())
    };
    let day = |s: &Option<String>| -> Option<NaiveDate> {
        let s = s.as_deref()?;
        NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok()
    };

    let mut snap = Snapshot::default();

    // Tags, top level, in their order.
    let mut tags = export.tags;
    tags.sort_by_key(|t| (t.position, t.id));
    let tag_keys = keys(tags.len());
    let mut tag_ids: HashMap<i64, Uuid> = HashMap::new();
    for (t, order) in tags.into_iter().zip(tag_keys) {
        let id = new_id();
        tag_ids.insert(t.id, id);
        snap.insert_tag(Tag {
            id,
            deleted: false,
            created_at: time(&t.created_at).unwrap_or(now),
            name: t.name.trim().to_owned(),
            parent_id: None,
            order,
            status: TagStatus::Active,
            color: t.color.filter(|c| is_color(c)).map(|c| c.to_lowercase()),
        });
    }

    // Projects first, then Inbox items: both are top-level tasks.
    let mut projects = export.projects;
    projects.sort_by_key(|p| (p.position, p.id));
    let tasks = export.tasks;
    let by_id: HashMap<i64, &LTask> = tasks.iter().map(|t| (t.id, t)).collect();

    // Tasks in the Trash are left out, with everything under them.
    let mut gone: HashSet<i64> = HashSet::new();
    for t in &tasks {
        let mut cur = Some(t);
        let mut seen = HashSet::new();
        while let Some(c) = cur {
            if c.deleted_at.is_some() {
                gone.insert(t.id);
                break;
            }
            if !seen.insert(c.id) {
                break; // a parent loop; it is broken below
            }
            cur = c.parent_id.and_then(|p| by_id.get(&p).copied());
        }
    }
    let skipped_deleted = gone.len();

    let project_ids: HashMap<i64, Uuid> = projects.iter().map(|p| (p.id, new_id())).collect();
    let task_ids: HashMap<i64, Uuid> = tasks
        .iter()
        .filter(|t| !gone.contains(&t.id))
        .map(|t| (t.id, new_id()))
        .collect();

    // Where each task goes: under its parent task when that is kept and is
    // not itself under this task, else in its project, else the Inbox.
    #[derive(Clone, Copy, PartialEq, Eq, Hash)]
    enum Home {
        Task(i64),
        Project(i64),
        Inbox,
    }
    let home_of = |t: &LTask| -> Home {
        if let Some(p) = t.parent_id.filter(|p| task_ids.contains_key(p))
            && !is_below(&by_id, p, t.id)
        {
            return Home::Task(p);
        }
        match t.project_id.filter(|p| project_ids.contains_key(p)) {
            Some(p) => Home::Project(p),
            None => Home::Inbox,
        }
    };
    let mut groups: HashMap<Home, Vec<&LTask>> = HashMap::new();
    for t in tasks.iter().filter(|t| !gone.contains(&t.id)) {
        groups.entry(home_of(t)).or_default().push(t);
    }
    for g in groups.values_mut() {
        g.sort_by_key(|t| (t.position, t.id));
    }

    let inbox = groups.remove(&Home::Inbox).unwrap_or_default();
    let mut top = keys(projects.len() + inbox.len()).into_iter();
    for p in &projects {
        let mut role = ProjectRole::new(ProjectType::Parallel, review);
        role.next_review_at = review.map(|r| r.add_to(today));
        let updated = time(&p.updated_at).unwrap_or(now);
        let mut t = Task::new(
            project_ids[&p.id],
            p.name.trim(),
            top.next().expect("a key per item"),
            time(&p.created_at).unwrap_or(now),
        );
        t.note = p.notes.clone().unwrap_or_default();
        match p.status.as_deref().unwrap_or("active") {
            "on-hold" | "on_hold" | "onhold" | "hold" => role.status = ProjectStatus::OnHold,
            "done" | "completed" | "complete" => {
                t.status = TaskStatus::Completed;
                t.completed_at = Some(updated);
            }
            "dropped" => {
                t.status = TaskStatus::Dropped;
                t.dropped_at = Some(updated);
            }
            _ => {}
        }
        t.project = Some(role);
        snap.insert_task(t);
    }

    let place = |t: &LTask, parent: Option<Uuid>, order: OrderKey, snap: &mut Snapshot| {
        let id = task_ids[&t.id];
        let mut n = Task::new(
            id,
            t.title.trim(),
            order,
            time(&t.created_at).unwrap_or(now),
        );
        n.note = t.notes.clone().unwrap_or_default();
        n.parent_id = parent;
        if let Some(done) = &t.completed_at {
            n.status = TaskStatus::Completed;
            n.completed_at = time(&Some(done.clone())).or(Some(now));
        }
        n.flagged = t.flagged;
        n.waiting = t.waiting;
        n.start_date = day(&t.start_date);
        n.due_date = day(&t.due_date);
        n.energy = match t.energy.as_deref() {
            Some("low") => Some(Energy::Low),
            Some("medium") => Some(Energy::Medium),
            Some("high") => Some(Energy::High),
            _ => None,
        };
        n.repeat = t.repeat.as_ref().and_then(repeat);
        n.series_id = n.repeat.map(|_| new_id());
        snap.insert_task(n);
        let mut links = Vec::new();
        for tag in &t.tag_ids {
            if let Some(&tag_id) = tag_ids.get(tag)
                && !links.contains(&tag_id)
            {
                links.push(tag_id);
            }
        }
        for (tag_id, order) in links.iter().zip(keys(links.len())) {
            snap.insert_task_tag(TaskTag {
                id: task_tag_id(id, *tag_id),
                deleted: false,
                created_at: time(&t.created_at).unwrap_or(now),
                task_id: id,
                tag_id: *tag_id,
                order,
            });
        }
    };

    for t in &inbox {
        place(t, None, top.next().expect("a key per item"), &mut snap);
    }
    // Children, from each placed parent down.
    let mut queue: Vec<Home> = projects.iter().map(|p| Home::Project(p.id)).collect();
    queue.extend(inbox.iter().map(|t| Home::Task(t.id)));
    while let Some(home) = queue.pop() {
        let Some(children) = groups.remove(&home) else {
            continue;
        };
        let parent = match home {
            Home::Task(id) => task_ids[&id],
            Home::Project(id) => project_ids[&id],
            Home::Inbox => continue,
        };
        for (t, order) in children.iter().zip(keys(children.len())) {
            place(t, Some(parent), order, &mut snap);
            queue.push(Home::Task(t.id));
        }
    }

    Imported {
        snapshot: snap,
        skipped_deleted,
    }
}

/// Whether `id` is `of` or below it, following parents.
fn is_below(by_id: &HashMap<i64, &LTask>, id: i64, of: i64) -> bool {
    let mut cur = Some(id);
    let mut seen = HashSet::new();
    while let Some(c) = cur {
        if c == of {
            return true;
        }
        if !seen.insert(c) {
            return false;
        }
        cur = by_id.get(&c).and_then(|t| t.parent_id);
    }
    false
}

fn keys(n: usize) -> Vec<OrderKey> {
    OrderKey::n_between(None, None, n).expect("keys after nothing always exist")
}

fn is_color(c: &str) -> bool {
    c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// `{unit, interval, from}`, the same rule as here.
fn repeat(v: &Value) -> Option<Repeat> {
    let unit = match v.get("unit")?.as_str()? {
        "day" => Unit::Day,
        "week" => Unit::Week,
        "month" => Unit::Month,
        _ => return None,
    };
    let interval = u32::try_from(v.get("interval")?.as_u64()?)
        .ok()
        .filter(|&n| n > 0)?;
    let from = match v.get("from").and_then(Value::as_str).unwrap_or("schedule") {
        "completion" => RepeatFrom::Completion,
        _ => RepeatFrom::Schedule,
    };
    Some(Repeat {
        unit,
        interval,
        from,
    })
}

#[cfg(test)]
mod tests;
