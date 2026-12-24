//! Several rows selected at once: Ctrl+click, Shift+click, Shift+arrows and
//! Ctrl+A. Only tasks, and all actions or all projects. The inspector edits
//! them together, and Delete deletes them together with one Undo.

use crate::model::BulkStatus;

use super::*;

/// What selecting `row` shows in the inspector.
pub(super) fn selection_of(row: &RowData) -> Option<Selection> {
    match row {
        RowData::Task(t) => Some(Selection::Task(t.id)),
        RowData::Folder { id, .. } => Some(Selection::Folder(*id)),
        RowData::Tag { id, .. } => Some(Selection::Tag(*id)),
        _ => None,
    }
}

impl App {
    /// The selected rows, top to bottom.
    fn picked_rows(&self) -> Vec<u32> {
        let set = self.ui.selection.selection();
        (0..set.size()).map(|i| set.nth(i as u32)).collect()
    }

    /// The last selected row.
    pub(super) fn picked_last(&self) -> Option<u32> {
        let set = self.ui.selection.selection();
        (!set.is_empty()).then(|| set.maximum())
    }

    /// The first selected row, or `gtk::INVALID_LIST_POSITION`.
    pub(super) fn selected_index(&self) -> u32 {
        let set = self.ui.selection.selection();
        if set.is_empty() {
            gtk::INVALID_LIST_POSITION
        } else {
            set.minimum()
        }
    }

    pub(super) fn select_only(&self, i: u32) {
        self.ui.selection.select_item(i, true);
    }

    pub(super) fn select_none(&self) {
        self.ui.selection.unselect_all();
    }

    /// Whether several tasks are selected.
    pub(super) fn picking_several(&self) -> bool {
        !self.inspector.many().is_empty()
    }

    /// The selected tasks: the several, or the one in the inspector.
    pub fn selected_tasks(&self) -> Vec<Uuid> {
        let many = self.inspector.many();
        if many.is_empty() {
            self.selected_task().into_iter().collect()
        } else {
            many
        }
    }

    /// Mark exactly these rows as selected, without acting on it.
    fn mark_selected(&self, rows: &[usize], alone: bool) {
        let set = gtk::Bitset::new_empty();
        for &i in rows {
            set.add(i as u32);
        }
        let all = gtk::Bitset::new_range(0, self.ui.list_store.n_items());
        self.refreshing.set(true);
        self.ui.selection.set_selection(&set, &all);
        self.refreshing.set(false);
        self.ui.open_gate.set_open(alone);
    }

    /// After the list is rebuilt: the same items stay selected, and the
    /// inspector keeps showing them while they exist.
    pub(super) fn keep_selection(self: &Rc<Self>) {
        if self.nav.get() == Nav::RecentlyDeleted {
            return self.keep_deleted_selection();
        }
        let many = self.inspector.many();
        if many.is_empty() {
            let sel = self.inspector.current();
            let index: Vec<usize> = sel.and_then(|s| self.index_of(s)).into_iter().collect();
            self.mark_selected(&index, true);
            let still_there = sel.is_some_and(|s| self.exists(s));
            self.inspector
                .load(self, if still_there { sel } else { None });
            return;
        }
        let ids: Vec<Uuid> = many
            .into_iter()
            .filter(|&id| self.exists(Selection::Task(id)))
            .collect();
        let rows: Vec<usize> = ids
            .iter()
            .filter_map(|&id| self.index_of(Selection::Task(id)))
            .collect();
        self.mark_selected(&rows, ids.len() <= 1);
        self.show_tasks(ids);
    }

    /// Show tasks in the inspector: several, one, or nothing.
    fn show_tasks(self: &Rc<Self>, ids: Vec<Uuid>) {
        match ids.as_slice() {
            [] => self.inspector.load(self, None),
            [one] => self.inspector.load(self, Some(Selection::Task(*one))),
            _ => self.inspector.load_many(self, ids),
        }
    }

    pub(super) fn selection_changed(self: &Rc<Self>) {
        if self.refreshing.get() {
            return;
        }
        let picked = self.picked_rows();
        if self.nav.get() == Nav::RecentlyDeleted {
            let ids = self.deleted_at(picked.iter().map(|&i| i as usize));
            self.inspector.load_deleted(self, ids);
            return;
        }
        if picked.len() <= 1 {
            self.ui.open_gate.set_open(true);
            let sel = picked
                .first()
                .and_then(|&i| self.rows.borrow().get(i as usize).and_then(selection_of));
            self.inspector.load(self, sel);
            return;
        }
        // Several: tasks only, and all actions or all projects, as the
        // task picked before (or the first one picked now).
        let (keep, others) = {
            let rows = self.rows.borrow();
            let m = self.model.borrow();
            let task_at = |i: u32| rows.get(i as usize).and_then(RowData::task_id);
            let is_project = |id: Uuid| m.snap.task(id).is_some_and(|t| t.is_project());
            let kind = self
                .selected_tasks()
                .into_iter()
                .find(|id| picked.iter().any(|&i| task_at(i) == Some(*id)))
                .or_else(|| picked.iter().find_map(|&i| task_at(i)))
                .map(is_project);
            let (keep, others): (Vec<u32>, Vec<u32>) = picked
                .iter()
                .partition(|&&i| task_at(i).is_some_and(|id| Some(is_project(id)) == kind));
            let keep: Vec<Uuid> = keep.into_iter().filter_map(task_at).collect();
            (keep, others)
        };
        if !others.is_empty() {
            self.refreshing.set(true);
            for i in others {
                self.ui.selection.unselect_item(i);
            }
            self.refreshing.set(false);
        }
        self.ui.open_gate.set_open(keep.len() <= 1);
        self.show_tasks(keep);
    }

    /// The deleted tasks on these rows of Recently deleted.
    fn deleted_at(&self, rows: impl Iterator<Item = usize>) -> Vec<Uuid> {
        let list = self.rows.borrow();
        rows.filter_map(|i| match list.get(i) {
            Some(RowData::Deleted { id, .. }) => Some(*id),
            _ => None,
        })
        .collect()
    }

    /// Recently deleted, rebuilt: the rows still there stay picked.
    fn keep_deleted_selection(self: &Rc<Self>) {
        let wanted = self.inspector.deleted();
        let rows: Vec<usize> = self
            .rows
            .borrow()
            .iter()
            .enumerate()
            .filter_map(|(i, r)| match r {
                RowData::Deleted { id, .. } if wanted.contains(id) => Some(i),
                _ => None,
            })
            .collect();
        self.mark_selected(&rows, true);
        let ids = self.deleted_at(rows.into_iter());
        self.inspector.load_deleted(self, ids);
    }

    /// Restore deleted tasks picked in Recently deleted.
    pub fn restore_deleted(self: &Rc<Self>, ids: Vec<Uuid>) {
        if let Some(n) = self.act(|m| m.restore_tasks(&ids)) {
            self.toast(&match n {
                1 => "Restored".to_string(),
                n => format!("Restored {n} items"),
            });
        }
    }

    /// Remove deleted tasks picked in Recently deleted for good, after
    /// asking: there is no undo.
    pub fn purge_deleted(self: &Rc<Self>, ids: Vec<Uuid>) {
        if ids.is_empty() {
            return;
        }
        let heading = match ids.len() {
            1 => "Delete this task now?".to_string(),
            n => format!("Delete {n} tasks now?"),
        };
        let body = "They are removed for good, with their subtasks, on every \
                    device that syncs. This cannot be undone.";
        let dialog = adw::AlertDialog::new(Some(&heading), Some(body));
        dialog.add_response("cancel", "Cancel");
        dialog.add_response("delete", "Delete Now");
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let me = self.clone();
        dialog.connect_response(None, move |_, response| {
            if response == "delete"
                && let Some(n) = me.act(|m| m.purge_deleted(&ids))
            {
                me.toast(&match n {
                    1 => "Deleted for good".to_string(),
                    n => format!("Deleted {n} items for good"),
                });
            }
        });
        dialog.present(Some(&self.ui.window));
    }

    /// Ctrl+A: every task in the list, as many as can go together.
    pub(super) fn select_all(self: &Rc<Self>) {
        self.ui.selection.select_all();
    }

    /// Delete the selected tasks. One goes as before; several go together,
    /// with one Undo for all of them.
    pub fn delete_tasks(self: &Rc<Self>, ids: Vec<Uuid>) {
        if let [one] = ids.as_slice() {
            if !self.any_project(&ids) {
                self.move_selection(1);
            }
            self.delete_task(*one);
            return;
        }
        if self.any_project(&ids) {
            self.confirm_delete_projects(ids);
        } else {
            self.delete_tasks_now(&ids);
        }
    }

    pub(super) fn delete_tasks_now(self: &Rc<Self>, ids: &[Uuid]) {
        let Some((_, step)) = self.act_step(|m| m.delete_tasks(ids)) else {
            return;
        };
        let toast = adw::Toast::new(&format!("Deleted {} tasks", ids.len()));
        self.offer_undo(&toast, step);
        self.ui.toasts.add_toast(toast);
    }

    /// Give every selected task one status. Completing asks first when it
    /// would also complete subtasks that are not selected.
    pub fn set_status_of(self: &Rc<Self>, ids: Vec<Uuid>, want: BulkStatus) {
        let open = match want {
            BulkStatus::Completed => self.model.borrow().open_subtasks_besides(&ids),
            _ => 0,
        };
        if open == 0 {
            self.act(|m| m.set_status(&ids, want));
            return;
        }
        let body = match open {
            1 => "1 subtask is not done yet. It is completed too.".to_string(),
            n => format!("{n} subtasks are not done yet. They are completed too."),
        };
        let heading = format!("Complete {} tasks?", ids.len());
        let dialog = adw::AlertDialog::new(Some(&heading), Some(&body));
        dialog.add_response("cancel", "Cancel");
        dialog.add_response("complete", "Complete");
        dialog.set_response_appearance("complete", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("complete"));
        dialog.set_close_response("cancel");
        let me = self.clone();
        dialog.connect_response(None, move |_, response| {
            if response == "complete" {
                me.act(|m| m.set_status(&ids, want));
            } else {
                me.refresh(); // put the status buttons back
            }
        });
        dialog.present(Some(&self.ui.window));
    }

    /// The keys x, w and Drop for several tasks: when all of them already
    /// have the status, back to Active; else all to it.
    pub fn toggle_status_of_several(self: &Rc<Self>, want: BulkStatus) {
        let ids = self.inspector.many();
        let all = {
            let m = self.model.borrow();
            ids.iter()
                .filter_map(|&id| m.snap.task(id))
                .all(|t| match want {
                    BulkStatus::Completed => t.status == TaskStatus::Completed,
                    BulkStatus::Dropped => t.status == TaskStatus::Dropped,
                    BulkStatus::Waiting => t.status == TaskStatus::Active && t.waiting,
                    BulkStatus::Active => t.status == TaskStatus::Active && !t.waiting,
                })
        };
        let to = if all { BulkStatus::Active } else { want };
        if to == BulkStatus::Completed {
            self.keep_in_view(ids.iter().copied());
        }
        self.set_status_of(ids, to);
    }

    /// The key f for several tasks: flag them all, or unflag them when all
    /// are flagged.
    pub(super) fn toggle_flag_of_several(self: &Rc<Self>) {
        let ids = self.inspector.many();
        let all = {
            let m = self.model.borrow();
            ids.iter()
                .filter_map(|&id| m.snap.task(id))
                .all(|t| t.flagged)
        };
        self.keep_in_view(ids.iter().copied());
        self.act(|m| m.edit_tasks(&ids, |t| t.flagged = !all));
    }
}
