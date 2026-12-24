//! Undo and redo for the session (domain-model §9). A step holds the fields
//! one edit changed, with their values before and after. Undoing writes the
//! old values as a new local change, so it syncs like any edit. A field that
//! changed again since (here, or by a sync) is left as it is now.

use std::collections::HashMap;

use focusflow_core::model::{Folder, Tag, Task, TaskTag};
use focusflow_store::Entity;
use serde_json::{Map, Value};

use super::*;

/// How many steps are kept.
const STEPS: usize = 100;

struct Field {
    name: String,
    before: Value,
    after: Value,
}

struct Edited {
    id: Uuid,
    /// What to call it: its title or name.
    name: String,
    fields: Vec<Field>,
}

impl Edited {
    fn field(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.name == name)
    }
}

struct Step {
    id: u64,
    folders: Vec<Edited>,
    tasks: Vec<Edited>,
    tags: Vec<Edited>,
    links: Vec<Edited>,
}

/// What an undo or redo did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Undone {
    /// What the step had done, e.g. `Move “Buy milk”`.
    pub what: String,
    /// The item to show: the one the step was about.
    pub item: Option<Item>,
}

#[derive(Default)]
pub struct History {
    last_id: u64,
    undo: Vec<Step>,
    redo: Vec<Step>,
}

fn fields_of<E: Entity>(e: &E) -> Map<String, Value> {
    match serde_json::to_value(e) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

/// The items `new` has otherwise than `old`. A new item counts as one that
/// was deleted before, so undoing its creation deletes it.
fn diff<E: Entity + PartialEq>(
    old: &HashMap<Uuid, E>,
    new: &HashMap<Uuid, E>,
    name: impl Fn(&E) -> &str,
) -> Vec<Edited> {
    let mut out: Vec<Edited> = new
        .iter()
        .filter(|(id, e)| old.get(id) != Some(e))
        .filter_map(|(id, e)| {
            let after = fields_of(e);
            let fields: Vec<Field> = match old.get(id) {
                Some(o) => {
                    let mut before = fields_of(o);
                    after
                        .into_iter()
                        .filter_map(|(name, after)| {
                            let before = before.remove(&name).unwrap_or(Value::Null);
                            (before != after).then_some(Field {
                                name,
                                before,
                                after,
                            })
                        })
                        .collect()
                }
                None => vec![Field {
                    name: "deleted".into(),
                    before: Value::Bool(true),
                    after: Value::Bool(false),
                }],
            };
            (!fields.is_empty()).then(|| Edited {
                id: *id,
                name: name(e).to_string(),
                fields,
            })
        })
        .collect();
    out.sort_by_key(|e| e.id);
    out
}

/// The items as they are now with the step's old (or, for a redo, new)
/// values put in. Items that are gone for good are skipped.
fn put_back<E: Entity>(now: &HashMap<Uuid, E>, edited: &[Edited], undo: bool) -> Vec<E> {
    edited
        .iter()
        .filter_map(|e| {
            let mut fields = fields_of(now.get(&e.id)?);
            let mut any = false;
            for f in &e.fields {
                let (from, to) = if undo {
                    (&f.after, &f.before)
                } else {
                    (&f.before, &f.after)
                };
                if fields.get(&f.name).unwrap_or(&Value::Null) == from {
                    fields.insert(f.name.clone(), to.clone());
                    any = true;
                }
            }
            any.then(|| serde_json::from_value(Value::Object(fields)).ok())?
        })
        .collect()
}

/// What happened to an item, from the fields that changed.
fn verb(e: &Edited) -> &'static str {
    if let Some(f) = e.field("deleted") {
        return if f.after == Value::Bool(true) {
            "Delete"
        } else {
            "Add"
        };
    }
    if let Some(f) = e.field("status") {
        return match f.after.as_str() {
            Some("completed") => "Complete",
            Some("dropped") => "Drop",
            _ => "Change the status of",
        };
    }
    if ["parent_id", "folder_id", "order"]
        .iter()
        .any(|f| e.field(f).is_some())
    {
        return "Move";
    }
    "Edit"
}

impl Step {
    fn is_empty(&self) -> bool {
        [&self.folders, &self.tasks, &self.tags, &self.links]
            .iter()
            .all(|l| l.is_empty())
    }

    /// The item the step was about: the one deleted or completed with what
    /// is in it, not one of its subtasks; the one moved, not a sibling that
    /// only got another place in the order.
    fn main(&self) -> Option<(&Edited, Item)> {
        let rank = |e: &&Edited| match verb(e) {
            "Delete" | "Complete" | "Drop" => 0,
            "Move" if e.fields.iter().all(|f| f.name == "order") => 2,
            _ => 1,
        };
        let first = |l: &[Edited], item: fn(Uuid) -> Item| {
            l.iter().min_by_key(rank).map(|e| (e.id, item(e.id)))
        };
        let (id, item) = first(&self.tags, Item::Tag)
            .or_else(|| first(&self.folders, Item::Folder))
            .or_else(|| first(&self.tasks, Item::Task))?;
        let all = self.tags.iter().chain(&self.folders).chain(&self.tasks);
        all.into_iter().find(|e| e.id == id).map(|e| (e, item))
    }

    /// Whether this step only typed on in the same text as `before`.
    fn types_on(&self, before: &Step) -> bool {
        let text = |s: &Step| {
            let mut all = s.folders.iter().chain(&s.tasks).chain(&s.tags);
            let one = all.next()?;
            if all.next().is_some() || !s.links.is_empty() || one.fields.len() != 1 {
                return None;
            }
            let field = one.fields[0].name.clone();
            matches!(field.as_str(), "title" | "note" | "name").then_some((one.id, field))
        };
        text(self).is_some_and(|t| text(before) == Some(t))
    }
}

impl Model {
    /// Run an edit and remember it for undo. Returns the step's id too,
    /// for [`Self::undo_step`]; none when nothing changed.
    pub fn recorded<T>(
        &mut self,
        edit: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<(T, Option<u64>)> {
        let before = self.snap.clone();
        let out = edit(self)?;
        let step = Step {
            id: self.history.last_id + 1,
            folders: diff(&before.folders, &self.snap.folders, |f| &f.name),
            tasks: diff(&before.tasks, &self.snap.tasks, |t| &t.title),
            tags: diff(&before.tags, &self.snap.tags, |t| &t.name),
            links: diff(&before.task_tags, &self.snap.task_tags, |_| ""),
        };
        if step.is_empty() {
            return Ok((out, None));
        }
        let h = &mut self.history;
        h.last_id += 1;
        h.redo.clear();
        // Text saves every half second while typing: that is one step.
        if let Some(last) = h.undo.last_mut()
            && step.types_on(last)
        {
            let old = last
                .folders
                .iter_mut()
                .chain(&mut last.tasks)
                .chain(&mut last.tags);
            let new = step.folders.into_iter().chain(step.tasks).chain(step.tags);
            for (o, n) in old.zip(new) {
                o.name = n.name;
                for (of, nf) in o.fields.iter_mut().zip(n.fields) {
                    of.after = nf.after;
                }
            }
            return Ok((out, Some(last.id)));
        }
        let id = step.id;
        h.undo.push(step);
        if h.undo.len() > STEPS {
            h.undo.remove(0);
        }
        Ok((out, Some(id)))
    }

    /// Take back the last edit. `None` when there is none left. Edits that
    /// can no longer be taken back (all of it changed since) are passed over.
    pub fn undo(&mut self) -> Result<Option<Undone>> {
        while let Some(step) = self.history.undo.pop() {
            if let Some(done) = self.put(&step, true)? {
                self.history.redo.push(step);
                return Ok(Some(done));
            }
        }
        Ok(None)
    }

    /// Do again what was undone last.
    pub fn redo(&mut self) -> Result<Option<Undone>> {
        while let Some(step) = self.history.redo.pop() {
            if let Some(done) = self.put(&step, false)? {
                self.history.undo.push(step);
                return Ok(Some(done));
            }
        }
        Ok(None)
    }

    /// Take back one edit, for the Undo button of its toast. `None` when it
    /// was already undone.
    pub fn undo_step(&mut self, id: u64) -> Result<Option<Undone>> {
        let Some(i) = self.history.undo.iter().position(|s| s.id == id) else {
            return Ok(None);
        };
        let step = self.history.undo.remove(i);
        let done = self.put(&step, true)?;
        if done.is_some() {
            self.history.redo.push(step);
        }
        Ok(done)
    }

    /// Write a step's old (`undo`) or new values. `None` when none apply.
    fn put(&mut self, step: &Step, undo: bool) -> Result<Option<Undone>> {
        let folders: Vec<Folder> = put_back(&self.snap.folders, &step.folders, undo);
        let tasks: Vec<Task> = put_back(&self.snap.tasks, &step.tasks, undo);
        let tags: Vec<Tag> = put_back(&self.snap.tags, &step.tags, undo);
        let links: Vec<TaskTag> = put_back(&self.snap.task_tags, &step.links, undo);
        if folders.is_empty() && tasks.is_empty() && tags.is_empty() && links.is_empty() {
            return Ok(None);
        }
        // What comes back exists before what goes into it.
        self.store.write(&folders.iter().collect::<Vec<_>>())?;
        self.store.write(&tags.iter().collect::<Vec<_>>())?;
        self.store.write(&tasks.iter().collect::<Vec<_>>())?;
        self.store.write(&links.iter().collect::<Vec<_>>())?;
        self.reload()?;
        Ok(Some(self.describe(step)))
    }

    fn describe(&self, step: &Step) -> Undone {
        // Of tasks deleted or completed together, the topmost.
        let ids: HashSet<Uuid> = step.tasks.iter().map(|e| e.id).collect();
        let (edited, item) = match step.main() {
            Some((e, Item::Task(_))) => {
                let same = verb(e);
                let top = step.tasks.iter().find(|x| {
                    let parent = self.snap.tasks.get(&x.id).and_then(|t| t.parent_id);
                    verb(x) == same
                        && x.fields.len() == e.fields.len()
                        && !parent.is_some_and(|p| ids.contains(&p))
                });
                let e = top.unwrap_or(e);
                (Some(e), Some(Item::Task(e.id)))
            }
            Some((e, item)) => (Some(e), Some(item)),
            None => (None, None),
        };
        let (what, item) = match (edited, step.links.first()) {
            (Some(e), _) => (format!("{} “{}”", verb(e), e.name), item),
            (None, Some(l)) => {
                let task = self.snap.task_tags.get(&l.id).map(|l| l.task_id);
                let name = task
                    .and_then(|t| self.snap.task(t))
                    .map_or("", |t| t.title.as_str());
                (format!("Tags of “{name}”"), task.map(Item::Task))
            }
            (None, None) => (String::new(), None),
        };
        Undone { what, item }
    }

    /// Forget every step: the data was swapped for another set.
    pub fn forget_history(&mut self) {
        self.history = History::default();
    }
}
