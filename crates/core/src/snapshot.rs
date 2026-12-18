//! An in-memory view of the whole database, the input to every rule.
//!
//! Deleted (tombstoned) entities may be present; every accessor here skips
//! them, so rules never see a deleted item.

use std::collections::HashMap;

use uuid::Uuid;

use crate::model::{Folder, Tag, TagStatus, Task, TaskTag};

#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub folders: HashMap<Uuid, Folder>,
    pub tasks: HashMap<Uuid, Task>,
    pub tags: HashMap<Uuid, Tag>,
    pub task_tags: HashMap<Uuid, TaskTag>,
}

impl Snapshot {
    pub fn insert_folder(&mut self, f: Folder) {
        self.folders.insert(f.id, f);
    }

    pub fn insert_task(&mut self, t: Task) {
        self.tasks.insert(t.id, t);
    }

    pub fn insert_tag(&mut self, t: Tag) {
        self.tags.insert(t.id, t);
    }

    pub fn insert_task_tag(&mut self, l: TaskTag) {
        self.task_tags.insert(l.id, l);
    }

    pub fn task(&self, id: Uuid) -> Option<&Task> {
        self.tasks.get(&id).filter(|t| !t.deleted)
    }

    pub fn folder(&self, id: Uuid) -> Option<&Folder> {
        self.folders.get(&id).filter(|f| !f.deleted)
    }

    pub fn tag(&self, id: Uuid) -> Option<&Tag> {
        self.tags.get(&id).filter(|t| !t.deleted)
    }

    pub fn live_tasks(&self) -> impl Iterator<Item = &Task> {
        self.tasks.values().filter(|t| !t.deleted)
    }

    /// Live links of a task, in the task's tag order.
    pub fn links_of(&self, task_id: Uuid) -> Vec<&TaskTag> {
        let mut links: Vec<&TaskTag> = self
            .task_tags
            .values()
            .filter(|l| !l.deleted && l.task_id == task_id && self.tag(l.tag_id).is_some())
            .collect();
        links.sort_by(|a, b| (&a.order, a.id).cmp(&(&b.order, b.id)));
        links
    }

    /// The parent of a task, if it is live. A missing parent reads as none.
    pub fn parent_of(&self, task: &Task) -> Option<&Task> {
        task.parent_id.and_then(|p| self.task(p))
    }

    /// Whether a tag puts its actions on hold: it, or a tag above it, is on
    /// hold. A dropped tag never does (domain-model §3.4).
    pub fn tag_holds(&self, tag_id: Uuid) -> bool {
        let mut seen = Vec::new();
        let mut cur = self.tag(tag_id);
        if cur.is_some_and(|t| t.status == TagStatus::Dropped) {
            return false;
        }
        while let Some(t) = cur {
            if t.status == TagStatus::OnHold {
                return true;
            }
            if seen.contains(&t.id) {
                return false; // cycle; repaired after sync
            }
            seen.push(t.id);
            cur = t.parent_id.and_then(|p| self.tag(p));
        }
        false
    }

    /// Whether a folder or any folder above it is dropped.
    pub fn folder_dropped(&self, folder_id: Option<Uuid>) -> bool {
        let mut seen = Vec::new();
        let mut cur = folder_id.and_then(|f| self.folder(f));
        while let Some(f) = cur {
            if f.status == crate::model::FolderStatus::Dropped {
                return true;
            }
            if seen.contains(&f.id) {
                return false;
            }
            seen.push(f.id);
            cur = f.parent_id.and_then(|p| self.folder(p));
        }
        false
    }
}

/// Children of every task, sorted by `(order, id)` (domain-model §10: equal
/// keys sort by id). Built once per computation.
#[derive(Debug, Default)]
pub struct TreeIndex {
    children: HashMap<Uuid, Vec<Uuid>>,
    /// Tasks whose parent is missing or none: projects, Inbox items, orphans.
    roots: Vec<Uuid>,
}

impl TreeIndex {
    pub fn build(snap: &Snapshot) -> Self {
        let mut children: HashMap<Uuid, Vec<&Task>> = HashMap::new();
        let mut roots: Vec<&Task> = Vec::new();
        for t in snap.live_tasks() {
            match t.parent_id.filter(|p| snap.task(*p).is_some()) {
                Some(p) if !t.is_project() => children.entry(p).or_default().push(t),
                _ => roots.push(t),
            }
        }
        let by_order = |a: &&Task, b: &&Task| (&a.order, a.id).cmp(&(&b.order, b.id));
        roots.sort_by(by_order);
        Self {
            children: children
                .into_iter()
                .map(|(p, mut v)| {
                    v.sort_by(by_order);
                    (p, v.into_iter().map(|t| t.id).collect())
                })
                .collect(),
            roots: roots.into_iter().map(|t| t.id).collect(),
        }
    }

    pub fn children(&self, id: Uuid) -> &[Uuid] {
        self.children.get(&id).map_or(&[], Vec::as_slice)
    }

    pub fn roots(&self) -> &[Uuid] {
        &self.roots
    }
}
