//! Edits to several selected tasks at once. Each is the same edit as for
//! one task, made for every task in turn.

use super::*;

/// A status picked for several tasks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Active,
    Waiting,
    Completed,
    Dropped,
}

impl Model {
    /// Of `ids`, those not inside another one of them: a picked task takes
    /// its subtasks along, so they are not moved or deleted twice.
    pub fn outermost(&self, ids: &[Uuid]) -> Vec<Uuid> {
        ids.iter()
            .copied()
            .filter(|&id| {
                let mut up = self.snap.task(id).and_then(|t| t.parent_id);
                while let Some(p) = up {
                    if ids.contains(&p) {
                        return false;
                    }
                    up = self.snap.task(p).and_then(|t| t.parent_id);
                }
                true
            })
            .collect()
    }

    /// Change the fields of several tasks in one write. Returns how many
    /// changed.
    pub fn edit_tasks(&mut self, ids: &[Uuid], edit: impl Fn(&mut Task)) -> Result<usize> {
        let changed: Vec<Task> = ids
            .iter()
            .filter_map(|&id| self.snap.task(id))
            .filter_map(|before| {
                let mut t = before.clone();
                edit(&mut t);
                (&t != before).then_some(t)
            })
            .collect();
        if changed.is_empty() {
            return Ok(0);
        }
        self.store.write(&changed.iter().collect::<Vec<_>>())?;
        self.reload()?;
        Ok(changed.len())
    }

    /// Delete several tasks with their subtasks. Returns the ones deleted,
    /// for `restore_tasks`.
    pub fn delete_tasks(&mut self, ids: &[Uuid]) -> Result<Vec<Uuid>> {
        let top = self.outermost(ids);
        for &id in &top {
            self.delete(id)?;
        }
        Ok(top)
    }

    /// Bring back what `delete_tasks` deleted. Returns how many came back,
    /// subtasks included.
    pub fn restore_tasks(&mut self, ids: &[Uuid]) -> Result<usize> {
        let mut n = 0;
        for &id in ids {
            n += self.restore(id)?.len();
        }
        Ok(n)
    }

    /// Move actions to the end of a project, one after the other in the
    /// order given, or to the Inbox. Projects stay, and so does an action
    /// that would land inside itself. Returns how many moved.
    pub fn move_tasks(&mut self, ids: &[Uuid], to: Option<Uuid>) -> Result<usize> {
        let mut n = 0;
        for id in self.outermost(ids) {
            if self.snap.task(id).is_none_or(|t| t.is_project()) {
                continue;
            }
            match self.move_task(id, to) {
                Ok(true) => n += 1,
                Ok(false) | Err(ModelError::Cycle) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(n)
    }

    /// Subtasks still to do that completing `ids` would complete too,
    /// leaving out the ones that are picked themselves.
    pub fn open_subtasks_besides(&self, ids: &[Uuid]) -> usize {
        let mut n = 0;
        let mut todo: Vec<Uuid> = self
            .outermost(ids)
            .into_iter()
            .filter(|&id| {
                self.snap
                    .task(id)
                    .is_some_and(|t| t.status != TaskStatus::Completed)
            })
            .collect();
        while let Some(id) = todo.pop() {
            for &c in self.index.children(id) {
                let Some(t) = self.snap.task(c) else { continue };
                if t.is_project() || t.status != TaskStatus::Active {
                    continue;
                }
                if !ids.contains(&c) {
                    n += 1;
                }
                todo.push(c);
            }
        }
        n
    }

    /// Bring every task to `want`: a done or dropped task is reopened
    /// first, as for one task. Completing completes the subtasks too.
    pub fn set_status(&mut self, ids: &[Uuid], want: Status) -> Result<()> {
        for &id in ids {
            let Some(t) = self.snap.task(id) else {
                continue;
            };
            let (status, waiting) = (t.status, t.waiting);
            match (status, want) {
                (TaskStatus::Completed, Status::Completed)
                | (TaskStatus::Dropped, Status::Dropped) => continue,
                (TaskStatus::Completed, _) => self.uncomplete(id)?,
                (TaskStatus::Dropped, _) => self.undrop(id)?,
                _ => {}
            }
            match want {
                Status::Completed => {
                    self.complete(id, true)?;
                }
                Status::Dropped => self.drop_task(id)?,
                Status::Active | Status::Waiting => {
                    let on = want == Status::Waiting;
                    if waiting != on {
                        self.set_waiting(id, on)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Put `tag` on every task that does not have it yet.
    pub fn tag_tasks(&mut self, ids: &[Uuid], tag: Uuid) -> Result<()> {
        for &id in ids {
            if !self.tags_of(id).iter().any(|t| t.id == tag) {
                self.tag_task(id, tag)?;
            }
        }
        Ok(())
    }

    /// Take `tag` off every task that has it.
    pub fn untag_tasks(&mut self, ids: &[Uuid], tag: Uuid) -> Result<()> {
        for &id in ids {
            if self.tags_of(id).iter().any(|t| t.id == tag) {
                self.untag_task(id, tag)?;
            }
        }
        Ok(())
    }
}
