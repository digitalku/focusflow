//! The app's data, without any GTK: the store, what the rules computed from
//! it, and the edits the UI makes. Every edit is one local change (one clock)
//! and is followed by a reload, so the UI always draws the stored state.

use std::collections::HashSet;

use chrono::{Local, NaiveDate, Utc};
use focusflow_core::compute::{Computed, Context, Kind, compute};
use focusflow_core::ids::new_id;
use focusflow_core::model::{
    Folder, FolderStatus, ProjectRole, ProjectStatus, ProjectType, Settings, Tag, TagStatus, Task,
    TaskStatus,
};
use focusflow_core::ops::{self, Changes, OpContext, Outcome};
use focusflow_core::order::OrderKey;
use focusflow_core::snapshot::{Snapshot, TreeIndex};
use focusflow_core::views::{self, Ctx, Filter, Focus, Item, Perspective, Toggles, View};
use focusflow_store::backup::Backup;
use focusflow_store::{DeletedTask, Replaced, Store, StoreError};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Op(#[from] ops::OpError),
    #[error("an item cannot move into itself")]
    Cycle,
    #[error("{0}")]
    NotThere(&'static str),
}

pub type Result<T> = std::result::Result<T, ModelError>;

/// Where a moved item lands, next to or inside the item of a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    Before(Item),
    After(Item),
    /// The last child.
    Into(Item),
}

/// Where a new task goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Inbox,
    /// A child of a project or action.
    Under(Uuid),
}

/// A line of the folder and project column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeLine {
    pub item: Focus,
    pub depth: u32,
    pub name: String,
    /// `None` for a folder.
    pub kind: Option<ProjectType>,
    pub on_hold: bool,
}

/// A task about to be added: its id, chosen up front so the list can
/// point at it, where it goes, and what it starts with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTask {
    pub id: Uuid,
    pub place: Place,
    /// The sibling it comes right after; `None` puts it last.
    pub after: Option<Uuid>,
    pub flagged: bool,
    pub tags: Vec<Uuid>,
    pub start: Option<NaiveDate>,
    pub due: Option<NaiveDate>,
    /// Kept only where the task may repeat: the Inbox, or right in a
    /// project (domain-model §7).
    pub repeat: Option<focusflow_core::model::Repeat>,
}

impl NewTask {
    pub fn new(place: Place) -> Self {
        Self {
            id: new_id(),
            place,
            after: None,
            flagged: false,
            tags: Vec::new(),
            start: None,
            due: None,
            repeat: None,
        }
    }
}

pub struct Model {
    store: Store,
    pub snap: Snapshot,
    pub computed: Computed,
    pub index: TreeIndex,
    pub today: NaiveDate,
    pub settings: Settings,
    /// Rows the store could not read (kept untouched).
    pub skipped: usize,
    /// Used instead of the local date (tests).
    fixed_today: Option<NaiveDate>,
    /// The session's edits, for undo and redo.
    history: undo::History,
}

/// A date as an editor shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShownDate {
    pub date: Option<NaiveDate>,
    /// It is the date of what the task is in; the task has none of its own.
    pub follows: bool,
}

impl Model {
    pub fn new(store: Store) -> Result<Self> {
        Self::build(store, None)
    }

    #[cfg(test)]
    pub fn with_today(store: Store, today: NaiveDate) -> Result<Self> {
        Self::build(store, Some(today))
    }

    fn build(store: Store, fixed_today: Option<NaiveDate>) -> Result<Self> {
        let mut m = Self {
            store,
            snap: Snapshot::default(),
            computed: Computed::default(),
            index: TreeIndex::default(),
            today: fixed_today.unwrap_or_else(|| Local::now().date_naive()),
            settings: Settings::default(),
            skipped: 0,
            fixed_today,
            history: undo::History::default(),
        };
        m.reload()?;
        Ok(m)
    }

    /// Read everything again and recompute.
    pub fn reload(&mut self) -> Result<()> {
        let loaded = self.store.load()?;
        self.today = self
            .fixed_today
            .unwrap_or_else(|| Local::now().date_naive());
        self.snap = loaded.snapshot;
        self.skipped = loaded.skipped.len();
        self.computed = compute(&self.snap, &Context::new(self.today, &self.settings));
        self.index = TreeIndex::build(&self.snap);
        Ok(())
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut Store {
        &mut self.store
    }

    /// Swap the store (a new device id), keeping nothing from the old one.
    pub fn replace_store(&mut self, store: Store) -> Result<()> {
        self.store = store;
        self.forget_history();
        self.reload()
    }

    fn ctx(&self) -> Ctx<'_> {
        Ctx::new(&self.snap, &self.computed, &self.index, self.today)
    }

    pub fn view(&self, p: Perspective, toggles: Toggles) -> View {
        views::build(&self.ctx(), p, toggles)
    }

    /// A perspective that still lists `kept` (and what is under them),
    /// whatever their status now.
    pub fn view_keeping(&self, p: Perspective, toggles: Toggles, kept: &HashSet<Uuid>) -> View {
        views::build(&self.ctx().keeping(kept), p, toggles)
    }

    pub fn search(&self, query: &str) -> View {
        views::search(&self.ctx(), query)
    }

    /// Apply the quick filter to a view.
    pub fn narrow(&self, view: View, filter: &Filter) -> View {
        views::narrow(&self.ctx(), view, filter)
    }

    /// Apply Focus to a view.
    pub fn focus(&self, view: View, focus: Focus) -> View {
        views::focus(&self.ctx(), view, focus)
    }

    /// Every live item, for a backup file.
    pub fn backup(&self) -> Backup {
        Backup::of(&self.snap, Utc::now())
    }

    /// Make the stored items those of a restored backup (one local change);
    /// what it lacks goes to Recently deleted.
    pub fn replace_all(&mut self, with: &Snapshot) -> Result<Replaced> {
        let r = self.store.replace_all(with)?;
        self.reload()?;
        Ok(r)
    }

    pub fn recently_deleted(&self) -> Result<Vec<DeletedTask>> {
        Ok(self.store.recently_deleted()?)
    }

    fn op_ctx(&self) -> OpContext {
        OpContext {
            now: Utc::now(),
            today: self.today,
        }
    }

    // -----------------------------------------------------------------------
    // Creating

    /// The order key after the last live child of `parent` (or the last
    /// Inbox item / top-level project).
    fn order_at_end(&self, parent: Option<Uuid>) -> OrderKey {
        let siblings: Vec<&Task> = match parent {
            Some(p) => self
                .index
                .children(p)
                .iter()
                .filter_map(|c| self.snap.task(*c))
                .collect(),
            None => self
                .index
                .roots()
                .iter()
                .filter_map(|r| self.snap.task(*r))
                .filter(|t| !t.is_project())
                .collect(),
        };
        OrderKey::after(siblings.iter().map(|t| &t.order).max())
    }

    #[cfg(test)]
    pub fn add_task(&mut self, title: &str, place: Place, flagged: bool) -> Result<Uuid> {
        self.add_tagged_task(title, place, flagged, &[])
    }

    #[cfg(test)]
    pub fn add_tagged_task(
        &mut self,
        title: &str,
        place: Place,
        flagged: bool,
        tags: &[Uuid],
    ) -> Result<Uuid> {
        let new = NewTask {
            flagged,
            tags: tags.to_vec(),
            ..NewTask::new(place)
        };
        self.insert_task(&new, title, &new.tags)
    }

    /// Add a task with tags, in one change.
    fn insert_task(&mut self, new: &NewTask, title: &str, tags: &[Uuid]) -> Result<Uuid> {
        let parent = match new.place {
            Place::Inbox => None,
            Place::Under(p) => Some(p),
        };
        // Right after `after` when it is a sibling; last otherwise.
        let order = match new.after {
            Some(a) => {
                let level = self.task_level(parent);
                if level.iter().any(|(id, _)| *id == a) {
                    let (key, rekeyed) = Self::key_in(&level, new.id, Some((a, false)));
                    self.rekey(&rekeyed)?;
                    key
                } else {
                    self.order_at_end(parent)
                }
            }
            None => self.order_at_end(parent),
        };
        let mut t = Task::new(new.id, title.trim(), order, Utc::now());
        t.parent_id = parent;
        t.flagged = new.flagged;
        t.start_date = new.start;
        t.due_date = new.due;
        // Only top-level actions repeat (domain-model §7).
        let top_level = parent.is_none_or(|p| self.snap.task(p).is_some_and(Task::is_project));
        if top_level {
            t.repeat = new.repeat;
        }
        let id = t.id;
        self.snap.insert_task(t);
        let mut changes = Changes::default();
        changes.tasks.push(id);
        let ctx = self.op_ctx();
        // The tags asked for, then the project's default tags (§3.3).
        let defaults = ops::default_tags(&self.snap, parent);
        for &tag in tags.iter().chain(&defaults) {
            let c = ops::add_tag(&mut self.snap, id, tag, &ctx)?;
            changes.task_tags.extend(c.task_tags);
        }
        self.store.apply(&self.snap, &changes)?;
        self.reload()?;
        Ok(id)
    }

    #[cfg(test)]
    pub fn add_from_text(
        &mut self,
        text: &str,
        place: Place,
        flagged: bool,
        tags: &[Uuid],
    ) -> Result<Uuid> {
        let new = NewTask {
            flagged,
            tags: tags.to_vec(),
            ..NewTask::new(place)
        };
        self.add_new(&new, text)
    }

    /// A typed task: `#name` words that name an existing tag put that tag
    /// on it and leave the title. Other words, `#123` included, stay. The
    /// tags of `new` come after the typed ones.
    pub fn add_new(&mut self, new: &NewTask, text: &str) -> Result<Uuid> {
        let (title, mut found) = self.split_tags(text);
        for t in &new.tags {
            if !found.contains(t) {
                found.push(*t);
            }
        }
        self.insert_task(new, &title, &found)
    }

    /// The title without the `#tag` words that name a tag, and those tags.
    pub fn split_tags(&self, text: &str) -> (String, Vec<Uuid>) {
        let mut words = Vec::new();
        let mut tags = Vec::new();
        for w in text.split_whitespace() {
            let tag = w
                .strip_prefix('#')
                .filter(|n| n.chars().next().is_some_and(char::is_alphabetic))
                .and_then(|n| self.find_tag(n));
            match tag {
                Some(t) if !tags.contains(&t) => tags.push(t),
                Some(_) => {}
                None => words.push(w),
            }
        }
        (words.join(" "), tags)
    }

    pub fn add_project(&mut self, name: &str, folder: Option<Uuid>) -> Result<Uuid> {
        let order = {
            let last = self
                .snap
                .live_tasks()
                .filter(|t| t.is_project() && t.folder_id == folder)
                .map(|t| &t.order)
                .chain(
                    self.snap
                        .folders
                        .values()
                        .filter(|f| !f.deleted && f.parent_id == folder)
                        .map(|f| &f.order),
                )
                .max();
            OrderKey::after(last)
        };
        let mut t = Task::new(new_id(), name.trim(), order, Utc::now());
        let review = self.settings.default_review;
        let mut role = ProjectRole::new(ProjectType::Parallel, review);
        role.next_review_at = review.map(|r| r.add_to(self.today));
        t.project = Some(role);
        t.folder_id = folder;
        let id = t.id;
        self.store.write(&[&t])?;
        self.reload()?;
        Ok(id)
    }

    pub fn add_folder(&mut self, name: &str, parent: Option<Uuid>) -> Result<Uuid> {
        let last = self
            .snap
            .folders
            .values()
            .filter(|f| !f.deleted && f.parent_id == parent)
            .map(|f| &f.order)
            .chain(
                self.snap
                    .live_tasks()
                    .filter(|t| t.is_project() && t.folder_id == parent)
                    .map(|t| &t.order),
            )
            .max();
        let f = Folder {
            id: new_id(),
            deleted: false,
            created_at: Utc::now(),
            name: name.trim().into(),
            parent_id: parent,
            order: OrderKey::after(last),
            status: FolderStatus::Active,
        };
        let id = f.id;
        self.store.write(&[&f])?;
        self.reload()?;
        Ok(id)
    }

    // -----------------------------------------------------------------------
    // Editing

    /// Change a task's own fields. Writes only when something changed.
    pub fn edit_task(&mut self, id: Uuid, edit: impl FnOnce(&mut Task)) -> Result<bool> {
        let Some(before) = self.snap.task(id) else {
            return Err(ops::OpError::NotFound(id).into());
        };
        let mut t = before.clone();
        edit(&mut t);
        if &t == before {
            return Ok(false);
        }
        self.store.write(&[&t])?;
        self.reload()?;
        Ok(true)
    }

    pub fn edit_folder(&mut self, id: Uuid, edit: impl FnOnce(&mut Folder)) -> Result<bool> {
        let Some(before) = self.snap.folder(id) else {
            return Ok(false);
        };
        let mut f = before.clone();
        edit(&mut f);
        if &f == before {
            return Ok(false);
        }
        self.store.write(&[&f])?;
        self.reload()?;
        Ok(true)
    }

    /// Move an action to the end of a project (or another action), or to the
    /// Inbox with `None`.
    pub fn move_task(&mut self, id: Uuid, to: Option<Uuid>) -> Result<bool> {
        if let Some(target) = to {
            let mut cur = Some(target);
            while let Some(c) = cur {
                if c == id {
                    return Err(ModelError::Cycle);
                }
                cur = self.snap.task(c).and_then(|t| t.parent_id);
            }
        }
        if self.snap.task(id).is_some_and(|t| t.parent_id == to) {
            return Ok(false);
        }
        let order = self.order_at_end(to);
        self.edit_task(id, |t| {
            t.parent_id = to;
            t.folder_id = None;
            t.order = order;
        })
    }

    /// Actions under `parent` (the Inbox for `None`), in order, with keys.
    fn task_level(&self, parent: Option<Uuid>) -> Vec<(Uuid, OrderKey)> {
        let ids: Vec<Uuid> = match parent {
            Some(p) => self.index.children(p).to_vec(),
            None => self.index.roots().to_vec(),
        };
        let mut out: Vec<(Uuid, OrderKey)> = ids
            .into_iter()
            .filter_map(|id| self.snap.task(id))
            .filter(|t| !t.is_project())
            .map(|t| (t.id, t.order.clone()))
            .collect();
        out.sort_by(|a, b| (&a.1, a.0).cmp(&(&b.1, b.0)));
        out
    }

    /// Folders and projects in `folder` (the top level for `None`), in order.
    fn folder_level(&self, folder: Option<Uuid>) -> Vec<(Uuid, OrderKey)> {
        let live = |f: Option<Uuid>| f.filter(|f| self.snap.folder(*f).is_some());
        let mut out: Vec<(Uuid, OrderKey)> = self
            .snap
            .folders
            .values()
            .filter(|f| !f.deleted && live(f.parent_id) == folder)
            .map(|f| (f.id, f.order.clone()))
            .chain(
                self.snap
                    .live_tasks()
                    .filter(|t| t.is_project() && live(t.folder_id) == folder)
                    .map(|t| (t.id, t.order.clone())),
            )
            .collect();
        out.sort_by(|a, b| (&a.1, a.0).cmp(&(&b.1, b.0)));
        out
    }

    /// The folders and projects for the column beside the Projects list,
    /// in outline order: only what is still to do (no dropped folders, no
    /// completed or dropped projects). With `within`, only that folder and
    /// what is inside it, or only that project.
    pub fn project_tree(&self, within: Option<Focus>) -> Vec<TreeLine> {
        let mut out = Vec::new();
        match within {
            None => self.push_tree(&mut out, None, 0),
            Some(Focus::Folder(f)) => {
                if self.push_line(&mut out, f, 0) {
                    self.push_tree(&mut out, Some(f), 1);
                }
            }
            Some(Focus::Project(p)) => {
                self.push_line(&mut out, p, 0);
            }
        }
        out
    }

    fn push_tree(&self, out: &mut Vec<TreeLine>, folder: Option<Uuid>, depth: u32) {
        for (id, _) in self.folder_level(folder) {
            if self.push_line(out, id, depth) && self.snap.folder(id).is_some() {
                self.push_tree(out, Some(id), depth + 1);
            }
        }
    }

    /// Add the line for a folder or project; whether it was added.
    fn push_line(&self, out: &mut Vec<TreeLine>, id: Uuid, depth: u32) -> bool {
        let line = if let Some(f) = self.snap.folder(id) {
            (!f.deleted && f.status == FolderStatus::Active).then(|| TreeLine {
                item: Focus::Folder(id),
                depth,
                name: f.name.clone(),
                kind: None,
                on_hold: false,
            })
        } else {
            self.snap.task(id).and_then(|t| {
                let role = t.project.as_ref()?;
                (!t.deleted && t.status == TaskStatus::Active).then(|| TreeLine {
                    item: Focus::Project(id),
                    depth,
                    name: t.title.clone(),
                    kind: Some(role.kind),
                    on_hold: role.status == ProjectStatus::OnHold,
                })
            })
        };
        line.map(|l| out.push(l)).is_some()
    }

    /// Where `moving` goes in `level`: just before `before` (at the end
    /// for `None`), or just after `after`. Its key, and new keys for the
    /// siblings right after that spot which share the key in front of it:
    /// two devices can hand out the same key, and nothing fits between
    /// equal keys.
    fn key_in(
        level: &[(Uuid, OrderKey)],
        moving: Uuid,
        anchor: Option<(Uuid, bool)>,
    ) -> (OrderKey, Vec<(Uuid, OrderKey)>) {
        let rest: Vec<&(Uuid, OrderKey)> = level.iter().filter(|(id, _)| *id != moving).collect();
        // Index of the first item that comes after the moved one.
        let at = match anchor {
            None => rest.len(),
            Some((id, before)) => match rest.iter().position(|(x, _)| *x == id) {
                Some(i) if before => i,
                Some(i) => i + 1,
                None => rest.len(),
            },
        };
        let prev = at.checked_sub(1).and_then(|i| rest.get(i)).map(|(_, k)| k);
        let tied = rest[at..]
            .iter()
            .take_while(|(_, k)| prev.is_some_and(|p| k <= p))
            .count();
        let bound = rest.get(at + tied).map(|(_, k)| k);
        let mut keys = Vec::with_capacity(tied + 1);
        let mut last = prev.cloned();
        for _ in 0..=tied {
            let k = OrderKey::between(last.as_ref(), bound)
                .unwrap_or_else(|_| OrderKey::after(last.as_ref()));
            last = Some(k.clone());
            keys.push(k);
        }
        let rekeyed = rest[at..at + tied]
            .iter()
            .map(|(id, _)| *id)
            .zip(keys.drain(1..))
            .collect();
        (keys.remove(0), rekeyed)
    }

    /// Give siblings the keys `key_in` asked for.
    fn rekey(&mut self, keys: &[(Uuid, OrderKey)]) -> Result<()> {
        if keys.is_empty() {
            return Ok(());
        }
        let mut tasks = Vec::new();
        let mut folders = Vec::new();
        for (id, k) in keys {
            if let Some(t) = self.snap.task(*id) {
                tasks.push(Task {
                    order: k.clone(),
                    ..t.clone()
                });
            } else if let Some(f) = self.snap.folder(*id) {
                folders.push(Folder {
                    order: k.clone(),
                    ..f.clone()
                });
            }
        }
        if !tasks.is_empty() {
            self.store.write(&tasks.iter().collect::<Vec<_>>())?;
        }
        if !folders.is_empty() {
            self.store.write(&folders.iter().collect::<Vec<_>>())?;
        }
        self.reload()?;
        Ok(())
    }

    /// Whether `id` is `target` or above it.
    fn task_holds(&self, id: Uuid, target: Uuid) -> bool {
        let mut cur = Some(target);
        let mut seen = Vec::new();
        while let Some(c) = cur {
            if c == id {
                return true;
            }
            if seen.contains(&c) {
                break;
            }
            seen.push(c);
            cur = self.snap.task(c).and_then(|t| t.parent_id);
        }
        false
    }

    fn folder_holds(&self, id: Uuid, target: Uuid) -> bool {
        let mut cur = Some(target);
        let mut seen = Vec::new();
        while let Some(c) = cur {
            if c == id {
                return true;
            }
            if seen.contains(&c) {
                break;
            }
            seen.push(c);
            cur = self.snap.folder(c).and_then(|f| f.parent_id);
        }
        false
    }

    /// Move a task, project or folder next to or into the item of a row
    /// (drag and drop, indent, outdent). Returns whether anything changed.
    pub fn move_item(&mut self, what: Item, spot: Spot) -> Result<bool> {
        let target = match spot {
            Spot::Before(t) | Spot::After(t) | Spot::Into(t) => t,
        };
        if target == what {
            return Ok(false);
        }
        match what {
            Item::Task(id) => {
                let Some(t) = self.snap.task(id) else {
                    return Err(ops::OpError::NotFound(id).into());
                };
                if t.is_project() {
                    self.move_project_to(id, spot)
                } else {
                    self.move_action_to(id, spot)
                }
            }
            Item::Folder(id) => self.move_folder_to(id, spot),
            Item::Tag(_) => Ok(false),
        }
    }

    fn move_action_to(&mut self, id: Uuid, spot: Spot) -> Result<bool> {
        let (target, anchor) = match spot {
            Spot::Into(Item::Task(r)) => (r, None),
            Spot::Before(Item::Task(r)) => (r, Some(true)),
            Spot::After(Item::Task(r)) => (r, Some(false)),
            _ => {
                return Err(ModelError::NotThere(
                    "An action goes into a project or next to another action",
                ));
            }
        };
        let Some(r) = self.snap.task(target) else {
            return Err(ops::OpError::NotFound(target).into());
        };
        let (parent, anchor) = match anchor {
            None => (Some(target), None),
            Some(_) if r.is_project() => {
                return Err(ModelError::NotThere("Drop the action onto the project"));
            }
            Some(before) => (r.parent_id, Some((target, before))),
        };
        if let Some(p) = parent
            && self.task_holds(id, p)
        {
            return Err(ModelError::Cycle);
        }
        let (order, rekeyed) = Self::key_in(&self.task_level(parent), id, anchor);
        self.rekey(&rekeyed)?;
        self.edit_task(id, |t| {
            t.parent_id = parent;
            t.folder_id = None;
            t.order = order;
        })
    }

    fn move_project_to(&mut self, id: Uuid, spot: Spot) -> Result<bool> {
        let (folder, anchor) = match spot {
            Spot::Into(Item::Folder(f)) => (Some(f), None),
            Spot::Before(Item::Folder(f)) | Spot::After(Item::Folder(f)) => {
                let parent = self.snap.folder(f).and_then(|x| x.parent_id);
                (parent, Some((f, matches!(spot, Spot::Before(_)))))
            }
            Spot::Before(Item::Task(p)) | Spot::After(Item::Task(p))
                if self.snap.task(p).is_some_and(|t| t.is_project()) =>
            {
                let folder = self.snap.task(p).and_then(|t| t.folder_id);
                (folder, Some((p, matches!(spot, Spot::Before(_)))))
            }
            _ => {
                return Err(ModelError::NotThere(
                    "A project goes into a folder or next to another project",
                ));
            }
        };
        let (order, rekeyed) = Self::key_in(&self.folder_level(folder), id, anchor);
        self.rekey(&rekeyed)?;
        self.edit_task(id, |t| {
            t.folder_id = folder;
            t.order = order;
        })
    }

    fn move_folder_to(&mut self, id: Uuid, spot: Spot) -> Result<bool> {
        let (parent, anchor) = match spot {
            Spot::Into(Item::Folder(f)) => (Some(f), None),
            Spot::Before(Item::Folder(f)) | Spot::After(Item::Folder(f)) => {
                let parent = self.snap.folder(f).and_then(|x| x.parent_id);
                (parent, Some((f, matches!(spot, Spot::Before(_)))))
            }
            Spot::Before(Item::Task(p)) | Spot::After(Item::Task(p))
                if self.snap.task(p).is_some_and(|t| t.is_project()) =>
            {
                let folder = self.snap.task(p).and_then(|t| t.folder_id);
                (folder, Some((p, matches!(spot, Spot::Before(_)))))
            }
            _ => {
                return Err(ModelError::NotThere(
                    "A folder goes into another folder or next to one",
                ));
            }
        };
        if let Some(p) = parent
            && self.folder_holds(id, p)
        {
            return Err(ModelError::Cycle);
        }
        let (order, rekeyed) = Self::key_in(&self.folder_level(parent), id, anchor);
        self.rekey(&rekeyed)?;
        self.edit_folder(id, |f| {
            f.parent_id = parent;
            f.order = order;
        })
    }

    /// Make an action the last step of the action above it.
    pub fn indent(&mut self, id: Uuid) -> Result<bool> {
        let Some(t) = self.snap.task(id) else {
            return Ok(false);
        };
        if t.is_project() {
            return Ok(false);
        }
        let level = self.task_level(t.parent_id);
        let Some(at) = level.iter().position(|(x, _)| *x == id) else {
            return Ok(false);
        };
        // The nearest one above that is still to be done: a done one is
        // usually hidden, and the action would vanish into it.
        let above = level[..at].iter().rev().find(|(x, _)| {
            self.snap
                .task(*x)
                .is_some_and(|t| t.status == focusflow_core::model::TaskStatus::Active)
        });
        match above {
            Some((p, _)) => self.move_item(Item::Task(id), Spot::Into(Item::Task(*p))),
            None => Ok(false),
        }
    }

    /// Make a step an action of its own, right after the action it was in.
    /// A project's actions stay in it.
    pub fn outdent(&mut self, id: Uuid) -> Result<bool> {
        let Some(parent) = self.snap.task(id).and_then(|t| self.snap.parent_of(t)) else {
            return Ok(false);
        };
        if parent.is_project() {
            return Ok(false);
        }
        let parent = parent.id;
        self.move_item(Item::Task(id), Spot::After(Item::Task(parent)))
    }

    /// Move a project into a folder (`None`: the top level).
    pub fn move_project(&mut self, id: Uuid, folder: Option<Uuid>) -> Result<bool> {
        self.edit_task(id, |t| t.folder_id = folder)
    }

    /// Complete, or ask first when children remain (domain-model §4).
    pub fn complete(&mut self, id: Uuid, confirmed: bool) -> Result<Outcome> {
        let ctx = self.op_ctx();
        let outcome = ops::complete(&mut self.snap, id, confirmed, &ctx)?;
        if let Outcome::Done(changes) = &outcome {
            self.store.apply(&self.snap, changes)?;
        }
        self.reload()?;
        Ok(outcome)
    }

    pub fn uncomplete(&mut self, id: Uuid) -> Result<()> {
        let c = ops::uncomplete(&mut self.snap, id)?;
        self.store.apply(&self.snap, &c)?;
        self.reload()
    }

    pub fn drop_task(&mut self, id: Uuid) -> Result<()> {
        let ctx = self.op_ctx();
        let c = ops::drop_task(&mut self.snap, id, &ctx)?;
        self.store.apply(&self.snap, &c)?;
        self.reload()
    }

    pub fn undrop(&mut self, id: Uuid) -> Result<()> {
        let c = ops::undrop(&mut self.snap, id)?;
        self.store.apply(&self.snap, &c)?;
        self.reload()
    }

    pub fn set_waiting(&mut self, id: Uuid, waiting: bool) -> Result<()> {
        let c = ops::set_waiting(&mut self.snap, id, waiting)?;
        self.store.apply(&self.snap, &c)?;
        self.reload()
    }

    /// How many projects are in a folder or the folders in it: those still
    /// to do, and those completed or dropped.
    pub fn projects_inside(&self, folder: Uuid) -> (usize, usize) {
        let mut folders = vec![folder];
        let mut i = 0;
        while i < folders.len() {
            let parent = folders[i];
            let inner: Vec<Uuid> = self
                .snap
                .folders
                .values()
                .filter(|f| !f.deleted && f.parent_id == Some(parent) && !folders.contains(&f.id))
                .map(|f| f.id)
                .collect();
            folders.extend(inner);
            i += 1;
        }
        let (open, done): (Vec<&Task>, Vec<&Task>) = self
            .snap
            .live_tasks()
            .filter(|t| t.is_project() && t.folder_id.is_some_and(|f| folders.contains(&f)))
            .partition(|t| t.is_open());
        (open.len(), done.len())
    }

    /// How many live tasks are inside these, at any depth.
    pub fn count_inside(&self, ids: &[Uuid]) -> usize {
        let mut seen: HashSet<Uuid> = ids.iter().copied().collect();
        let mut todo = ids.to_vec();
        while let Some(id) = todo.pop() {
            for &c in self.index.children(id) {
                if seen.insert(c) {
                    todo.push(c);
                }
            }
        }
        seen.len() - ids.len()
    }

    /// Delete a task and its subtree (to Recently deleted).
    pub fn delete(&mut self, id: Uuid) -> Result<()> {
        let c = ops::delete_task(&mut self.snap, id)?;
        self.store.apply(&self.snap, &c)?;
        self.reload()
    }

    /// Restore what one delete removed. Returns the restored ids.
    pub fn restore(&mut self, id: Uuid) -> Result<Vec<Uuid>> {
        let ids = self.store.restore_group(id)?;
        if ids.is_empty() {
            return Ok(ids);
        }
        let c = ops::restore_tasks(&mut self.snap, &ids)?;
        self.store.apply(&self.snap, &c)?;
        self.reload()?;
        Ok(ids)
    }

    /// Remove deleted tasks for good, with the subtasks deleted together
    /// with them, without waiting 30 days. Every device drops them when it
    /// syncs. Returns how many were removed, subtasks included.
    pub fn purge_deleted(&mut self, ids: &[Uuid]) -> Result<usize> {
        let mut all = Vec::new();
        for &id in ids {
            all.extend(self.store.restore_group(id)?);
        }
        let n = self.store.purge_now(&all)?;
        self.reload()?;
        Ok(n)
    }

    /// Delete a folder. Its projects and subfolders move to its parent, so
    /// nothing disappears with it.
    pub fn delete_folder(&mut self, id: Uuid) -> Result<()> {
        let Some(folder) = self.snap.folder(id).cloned() else {
            return Ok(());
        };
        let mut projects: Vec<Task> = self
            .snap
            .live_tasks()
            .filter(|t| t.is_project() && t.folder_id == Some(id))
            .cloned()
            .collect();
        for p in &mut projects {
            p.folder_id = folder.parent_id;
        }
        let mut folders: Vec<Folder> = self
            .snap
            .folders
            .values()
            .filter(|f| !f.deleted && f.parent_id == Some(id))
            .cloned()
            .collect();
        for f in &mut folders {
            f.parent_id = folder.parent_id;
        }
        let mut gone = folder;
        gone.deleted = true;
        folders.push(gone);
        // Two writes, two clocks: the moves land before the delete either way.
        self.store.write(&projects.iter().collect::<Vec<_>>())?;
        self.store.write(&folders.iter().collect::<Vec<_>>())?;
        self.reload()
    }

    /// Turn an action into a project or back. Only a task at the top level
    /// (an Inbox item or a project) can switch.
    pub fn set_project(&mut self, id: Uuid, project: bool) -> Result<bool> {
        let review = self.settings.default_review;
        let today = self.today;
        self.edit_task(id, |t| {
            if project && t.project.is_none() && t.parent_id.is_none() {
                let mut role = ProjectRole::new(
                    if t.sequential {
                        ProjectType::Sequential
                    } else {
                        ProjectType::Parallel
                    },
                    review,
                );
                role.next_review_at = review.map(|r| r.add_to(today));
                t.project = Some(role);
            } else if !project && let Some(role) = t.project.take() {
                t.sequential = role.kind == ProjectType::Sequential;
            }
        })
    }

    // -----------------------------------------------------------------------
    // Tags (domain-model §3.4, §3.5)

    /// The order key after the last live tag under `parent`.
    fn tag_order_at_end(&self, parent: Option<Uuid>) -> OrderKey {
        OrderKey::after(
            self.snap
                .tags
                .values()
                .filter(|t| !t.deleted && t.parent_id == parent)
                .map(|t| &t.order)
                .max(),
        )
    }

    pub fn add_tag(&mut self, name: &str, parent: Option<Uuid>) -> Result<Uuid> {
        let t = Tag {
            id: new_id(),
            deleted: false,
            created_at: Utc::now(),
            name: name.trim().into(),
            parent_id: parent,
            order: self.tag_order_at_end(parent),
            status: TagStatus::Active,
            color: None,
        };
        let id = t.id;
        self.store.write(&[&t])?;
        self.reload()?;
        Ok(id)
    }

    pub fn edit_tag(&mut self, id: Uuid, edit: impl FnOnce(&mut Tag)) -> Result<bool> {
        let Some(before) = self.snap.tag(id) else {
            return Ok(false);
        };
        let mut t = before.clone();
        edit(&mut t);
        if &t == before {
            return Ok(false);
        }
        self.store.write(&[&t])?;
        self.reload()?;
        Ok(true)
    }

    /// Move a tag under another one (`None`: the top level), last there.
    pub fn move_tag(&mut self, id: Uuid, parent: Option<Uuid>) -> Result<bool> {
        let mut cur = parent;
        let mut seen = Vec::new();
        while let Some(c) = cur {
            if c == id {
                return Err(ModelError::Cycle);
            }
            if seen.contains(&c) {
                break;
            }
            seen.push(c);
            cur = self.snap.tag(c).and_then(|t| t.parent_id);
        }
        if self.snap.tag(id).is_some_and(|t| t.parent_id == parent) {
            return Ok(false);
        }
        let order = self.tag_order_at_end(parent);
        self.edit_tag(id, |t| {
            t.parent_id = parent;
            t.order = order;
        })
    }

    /// Delete a tag: its links go, the tasks stay; its child tags move up.
    pub fn delete_tag(&mut self, id: Uuid) -> Result<()> {
        let Some(tag) = self.snap.tag(id).cloned() else {
            return Ok(());
        };
        let mut tags: Vec<Tag> = self
            .snap
            .tags
            .values()
            .filter(|t| !t.deleted && t.parent_id == Some(id))
            .cloned()
            .collect();
        for t in &mut tags {
            t.parent_id = tag.parent_id;
        }
        let mut gone = tag;
        gone.deleted = true;
        tags.push(gone);
        let links = ops::unlink_tag(&mut self.snap, id);
        self.store.apply(&self.snap, &links)?;
        self.store.write(&tags.iter().collect::<Vec<_>>())?;
        self.reload()
    }

    pub fn tag_task(&mut self, task: Uuid, tag: Uuid) -> Result<()> {
        let ctx = self.op_ctx();
        let c = ops::add_tag(&mut self.snap, task, tag, &ctx)?;
        self.store.apply(&self.snap, &c)?;
        self.reload()
    }

    pub fn untag_task(&mut self, task: Uuid, tag: Uuid) -> Result<()> {
        let c = ops::remove_tag(&mut self.snap, task, tag);
        self.store.apply(&self.snap, &c)?;
        self.reload()
    }

    /// A project's default tags (dropped ones too, so they can be taken off).
    pub fn default_tags_of(&self, project: Uuid) -> Vec<&Tag> {
        let Some(p) = self.snap.task(project).and_then(|t| t.project.as_ref()) else {
            return Vec::new();
        };
        let mut out: Vec<&Tag> = Vec::new();
        for &id in &p.default_tag_ids {
            if let Some(t) = self.snap.tag(id)
                && !out.iter().any(|o| o.id == id)
            {
                out.push(t);
            }
        }
        out
    }

    /// Give new actions in `project` this tag too, after the others.
    pub fn add_default_tag(&mut self, project: Uuid, tag: Uuid) -> Result<bool> {
        if self.snap.tag(tag).is_none() {
            return Err(ops::OpError::NotFound(tag).into());
        }
        self.edit_task(project, |t| {
            if let Some(p) = &mut t.project
                && !p.default_tag_ids.contains(&tag)
            {
                p.default_tag_ids.push(tag);
            }
        })
    }

    pub fn remove_default_tag(&mut self, project: Uuid, tag: Uuid) -> Result<bool> {
        self.edit_task(project, |t| {
            if let Some(p) = &mut t.project {
                p.default_tag_ids.retain(|&x| x != tag);
            }
        })
    }

    /// Tags for pickers and the quick filter, in outline order with depth.
    /// Dropped tags are left out (§3.4).
    pub fn tags(&self) -> Vec<(Uuid, String, u32)> {
        views::tag_tree(&self.snap, false)
            .into_iter()
            .filter_map(|(id, depth)| self.snap.tag(id).map(|t| (id, t.name.clone(), depth)))
            .collect()
    }

    /// "Places › Office": the tag's name after the names above it.
    pub fn tag_path(&self, id: Uuid) -> String {
        let mut names = Vec::new();
        let mut seen = Vec::new();
        let mut cur = self.snap.tag(id);
        while let Some(t) = cur {
            if seen.contains(&t.id) {
                break;
            }
            seen.push(t.id);
            names.push(t.name.as_str());
            cur = t.parent_id.and_then(|p| self.snap.tag(p));
        }
        names.reverse();
        names.join(" › ")
    }

    /// A task's tags, in its order.
    pub fn tags_of(&self, task: Uuid) -> Vec<&Tag> {
        self.snap
            .links_of(task)
            .iter()
            .filter_map(|l| self.snap.tag(l.tag_id))
            .collect()
    }

    /// The tag with this name, ignoring case, spaces, `-` and `_`, so
    /// `deep-work` finds "Deep work". Dropped tags only when nothing else has
    /// the name.
    pub fn find_tag(&self, name: &str) -> Option<Uuid> {
        fn norm(s: &str) -> String {
            s.chars()
                .filter(|c| !c.is_whitespace() && *c != '-' && *c != '_')
                .flat_map(char::to_lowercase)
                .collect()
        }
        let want = norm(name);
        if want.is_empty() {
            return None;
        }
        let tree = views::tag_tree(&self.snap, true);
        let named = |dropped: bool| {
            tree.iter().map(|(id, _)| *id).find(|id| {
                self.snap.tag(*id).is_some_and(|t| {
                    (t.status == TagStatus::Dropped) == dropped && norm(&t.name) == want
                })
            })
        };
        named(false).or_else(|| named(true))
    }

    // -----------------------------------------------------------------------
    // Reading helpers for the UI

    /// Remaining projects in outline order, for pickers.
    pub fn projects(&self) -> Vec<(Uuid, String)> {
        let view = self.view(Perspective::Projects, Toggles::default());
        view.rows()
            .filter_map(|r| match r.item {
                views::Item::Task(id) => self.snap.task(id),
                views::Item::Folder(_) | views::Item::Tag(_) => None,
            })
            .filter(|t| t.is_project())
            .map(|t| (t.id, t.title.clone()))
            .collect()
    }

    /// Folders in outline order, each with its depth.
    pub fn folders(&self) -> Vec<(Uuid, String, u32)> {
        self.view(Perspective::Projects, Toggles::ALL)
            .rows()
            .filter_map(|r| match r.item {
                views::Item::Folder(id) => {
                    self.snap.folder(id).map(|f| (id, f.name.clone(), r.depth))
                }
                views::Item::Task(_) | views::Item::Tag(_) => None,
            })
            .collect()
    }

    /// The project a task belongs to, if any.
    pub fn project_of(&self, id: Uuid) -> Option<&Task> {
        let s = self.computed.get(id)?;
        if s.kind == Kind::Project {
            return None;
        }
        s.project_id.and_then(|p| self.snap.task(p))
    }

    /// Where a task added next to the action `id` goes: its parent (`None`
    /// for the Inbox) and the task it comes right after. It is a sibling of
    /// `id` in every view, so next to a subtask it is a subtask too. Only
    /// where the list is not the `outline`, a parent that is done or dropped
    /// takes no new subtask there: it goes in the project (or the Inbox),
    /// after the top-level action.
    pub fn place_beside(&self, id: Uuid, outline: bool) -> (Option<Uuid>, Uuid) {
        let parent = self
            .snap
            .task(id)
            .and_then(|t| self.snap.parent_of(t))
            .map(|p| p.id);
        let open = parent
            .and_then(|p| self.computed.get(p))
            .is_none_or(|s| s.is_remaining());
        if outline || open {
            return (parent, id);
        }
        let state = self.computed.get(id);
        (
            state.and_then(|s| s.project_id),
            state.and_then(|s| s.top_level_id).unwrap_or(id),
        )
    }

    /// The start and due dates to show for editing: the task's own, or for
    /// a nested action without one, the date it follows.
    pub fn dates(&self, id: Uuid) -> Option<(ShownDate, ShownDate)> {
        let t = self.snap.task(id)?;
        let s = self.computed.get(id)?;
        let nested = s.kind == Kind::Nested;
        let shown = |own: Option<NaiveDate>, effective: Option<NaiveDate>| {
            let followed = effective.filter(|_| nested && own.is_none());
            ShownDate {
                date: own.or(followed),
                follows: followed.is_some(),
            }
        };
        Some((
            shown(t.start_date, s.effective_start),
            shown(t.due_date, s.effective_due),
        ))
    }

    /// Whether a list row `depth` deep shows the task's start and due dates.
    /// Dates show where they are set; other nested rows under a dated row
    /// would only repeat them.
    pub fn row_shows_dates(&self, id: Uuid, depth: u32) -> (bool, bool) {
        let top = depth == 0 || self.owns_energy(id);
        let own = |f: fn(&Task) -> Option<NaiveDate>| self.snap.task(id).and_then(f).is_some();
        (top || own(|t| t.start_date), top || own(|t| t.due_date))
    }

    /// Whether the task carries its own energy (top-level actions and Inbox
    /// items; projects have none to follow); nested actions follow theirs
    /// (§4).
    pub fn owns_energy(&self, id: Uuid) -> bool {
        self.computed
            .get(id)
            .is_some_and(|s| s.kind != Kind::Nested)
    }

    #[cfg(test)]
    pub fn is_done(&self, id: Uuid) -> bool {
        self.snap
            .task(id)
            .is_some_and(|t| t.status == focusflow_core::model::TaskStatus::Completed)
    }
}

mod bulk;
mod undo;
pub use bulk::Status as BulkStatus;
pub use undo::Undone;

#[cfg(test)]
mod tests;
