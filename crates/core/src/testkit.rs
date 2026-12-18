//! Builders for tests.

use std::collections::HashMap;

use chrono::{DateTime, NaiveDate, Utc};
use uuid::Uuid;

use crate::ids::task_tag_id;
use crate::model::{Folder, FolderStatus, ProjectRole, ProjectType, Tag, TagStatus, Task, TaskTag};
use crate::order::OrderKey;
use crate::snapshot::Snapshot;

pub fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}

pub fn ts(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s).unwrap().to_utc()
}

pub struct Kit {
    pub snap: Snapshot,
    next: u128,
    last_order: HashMap<Option<Uuid>, OrderKey>,
    pub now: DateTime<Utc>,
}

impl Default for Kit {
    fn default() -> Self {
        Self::new()
    }
}

impl Kit {
    pub fn new() -> Self {
        Self {
            snap: Snapshot::default(),
            next: 0x1000,
            last_order: HashMap::new(),
            now: ts("2026-12-18T09:00:00Z"),
        }
    }

    fn id(&mut self) -> Uuid {
        self.next += 1;
        Uuid::from_u128(self.next)
    }

    fn order_after(&mut self, parent: Option<Uuid>) -> OrderKey {
        let key = OrderKey::after(self.last_order.get(&parent));
        self.last_order.insert(parent, key.clone());
        key
    }

    pub fn project(&mut self, title: &str, kind: ProjectType) -> Uuid {
        let id = self.id();
        let order = self.order_after(None);
        let mut t = Task::new(id, title, order, self.now);
        t.project = Some(ProjectRole::new(kind, None));
        self.snap.insert_task(t);
        id
    }

    /// An action under `parent`, or an Inbox item when `parent` is `None`.
    pub fn action(&mut self, parent: Option<Uuid>, title: &str) -> Uuid {
        let id = self.id();
        let order = self.order_after(parent);
        let mut t = Task::new(id, title, order, self.now);
        t.parent_id = parent;
        self.snap.insert_task(t);
        id
    }

    pub fn folder(&mut self, name: &str, parent: Option<Uuid>, status: FolderStatus) -> Uuid {
        let id = self.id();
        let order = self.order_after(None);
        self.snap.insert_folder(Folder {
            id,
            deleted: false,
            created_at: self.now,
            name: name.into(),
            parent_id: parent,
            order,
            status,
        });
        id
    }

    pub fn tag(&mut self, name: &str, parent: Option<Uuid>, status: TagStatus) -> Uuid {
        let id = self.id();
        self.snap.insert_tag(Tag {
            id,
            deleted: false,
            created_at: self.now,
            name: name.into(),
            parent_id: parent,
            order: OrderKey::first(),
            status,
            color: None,
        });
        id
    }

    pub fn link(&mut self, task_id: Uuid, tag_id: Uuid) {
        let order = OrderKey::after(self.snap.links_of(task_id).last().map(|l| &l.order));
        self.snap.insert_task_tag(TaskTag {
            id: task_tag_id(task_id, tag_id),
            deleted: false,
            created_at: self.now,
            task_id,
            tag_id,
            order,
        });
    }

    pub fn t(&mut self, id: Uuid) -> &mut Task {
        self.snap.tasks.get_mut(&id).unwrap()
    }
}
