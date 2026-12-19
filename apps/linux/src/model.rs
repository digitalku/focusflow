//! The app's data, without any GTK: the store, what the rules computed from
//! it, and the edits the UI makes. Every edit is one local change (one clock)
//! and is followed by a reload, so the UI always draws the stored state.

use chrono::{Local, NaiveDate, Utc};
use focusflow_core::compute::{Computed, Context, Kind, compute};
use focusflow_core::ids::new_id;
use focusflow_core::model::{
    Folder, FolderStatus, ProjectRole, ProjectType, Settings, Tag, TagStatus, Task,
};
use focusflow_core::ops::{self, Changes, OpContext, Outcome};
use focusflow_core::order::OrderKey;
use focusflow_core::snapshot::{Snapshot, TreeIndex};
use focusflow_core::views::{self, Ctx, Filter, Perspective, Toggles, View};
use focusflow_store::{DeletedTask, Store, StoreError};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Op(#[from] ops::OpError),
    #[error("an item cannot move into itself")]
    Cycle,
}

pub type Result<T> = std::result::Result<T, ModelError>;

/// Where a new task goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Inbox,
    /// The last child of a project or action.
    Under(Uuid),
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
        self.reload()
    }

    fn ctx(&self) -> Ctx<'_> {
        Ctx::new(&self.snap, &self.computed, &self.index, self.today)
    }

    pub fn view(&self, p: Perspective, toggles: Toggles) -> View {
        views::build(&self.ctx(), p, toggles)
    }

    pub fn search(&self, query: &str) -> View {
        views::search(&self.ctx(), query)
    }

    /// Apply the quick filter to a view.
    pub fn narrow(&self, view: View, filter: &Filter) -> View {
        views::narrow(&self.ctx(), view, filter)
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

    /// Add a task with tags, in one change.
    pub fn add_tagged_task(
        &mut self,
        title: &str,
        place: Place,
        flagged: bool,
        tags: &[Uuid],
    ) -> Result<Uuid> {
        let parent = match place {
            Place::Inbox => None,
            Place::Under(p) => Some(p),
        };
        let mut t = Task::new(
            new_id(),
            title.trim(),
            self.order_at_end(parent),
            Utc::now(),
        );
        t.parent_id = parent;
        t.flagged = flagged;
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

    /// Quick entry: `#name` words that name an existing tag put that tag on
    /// the task and leave the title. Other words, `#123` included, stay.
    pub fn add_from_text(
        &mut self,
        text: &str,
        place: Place,
        flagged: bool,
        tags: &[Uuid],
    ) -> Result<Uuid> {
        let (title, mut found) = self.split_tags(text);
        for t in tags {
            if !found.contains(t) {
                found.push(*t);
            }
        }
        self.add_tagged_task(&title, place, flagged, &found)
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

    /// Mark a project reviewed today; the next review follows its interval.
    pub fn mark_reviewed(&mut self, id: Uuid) -> Result<bool> {
        let today = self.today;
        self.edit_task(id, |t| {
            if let Some(p) = &mut t.project {
                p.last_reviewed_at = Some(today);
                p.next_review_at = p.review_every.map(|r| r.add_to(today));
            }
        })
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
        let all = Toggles {
            show_deferred: true,
            show_completed: true,
            show_waiting: true,
        };
        self.view(Perspective::Projects, all)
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

    /// Whether the task carries its own dates and energy (projects, top-level
    /// actions and Inbox items); nested actions follow theirs (§4).
    pub fn owns_dates(&self, id: Uuid) -> bool {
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

#[cfg(test)]
mod tests;
