//! Adding tasks in the list itself, as in OmniFocus: + or n opens an empty
//! row where the new task will go, right under the selected one; Shift+N
//! opens it as a subtask of the selected task. Enter adds the task and opens
//! the next row under it; Tab and Shift+Tab move the row in and out.
//! Escape, or leaving the row, closes it, and text left in it is kept.
//! The row is open: start and due dates, repeat, project and flag can be
//! set before the task is added.
//!
//! Next to a selected task, the new task goes in that task's project (in
//! every view, not only the outline ones) and starts with its start and due
//! dates; the rows Enter opens after it keep them.

use std::rc::Rc;

use chrono::NaiveDate;
use focusflow_core::ids::new_id;
use focusflow_core::views::Item;
use gtk::glib;
use gtk::prelude::*;

use super::{App, Nav, rowctl};
use crate::model::{NewTask, Place};
use crate::openrow::{Edit, OpenFields};
use crate::rows::{RowData, short_date};

/// The open new-task row.
#[derive(Debug, Clone)]
pub(super) struct Draft {
    /// Where the task goes; its id is chosen now, so the next row can sit
    /// under it.
    new: NewTask,
    /// The row it shows under, after that row's own sub-rows; `None` is
    /// the end of the list.
    below: Option<Item>,
    depth: u32,
    /// What is typed so far, kept when the list redraws the row.
    text: String,
    /// Start and due taken from the selected task; the next row (after
    /// Enter) starts with them too.
    dates: (Option<NaiveDate>, Option<NaiveDate>),
}

/// How deep a row is drawn; `None` for rows outside the outline.
fn depth_of(row: &RowData) -> Option<u32> {
    match row {
        RowData::Task(t) => Some(t.depth),
        RowData::Folder { depth, .. } | RowData::Tag { depth, .. } => Some(*depth),
        RowData::Draft { depth, .. } => Some(*depth),
        RowData::Header(_) | RowData::Deleted { .. } => None,
    }
}

/// Where the row for a draft under `below` goes in `rows`: after `below`
/// and the rows under it, or at the end.
pub(super) fn draft_index(rows: &[RowData], below: Option<Item>) -> usize {
    let found = below.and_then(|item| {
        let i = rows.iter().position(|r| rowctl::item_of(r) == Some(item))?;
        let depth = depth_of(&rows[i])?;
        let under = rows[i + 1..]
            .iter()
            .take_while(|r| depth_of(r).is_some_and(|d| d > depth))
            .count();
        Some(i + 1 + under)
    });
    found.unwrap_or(rows.len())
}

impl App {
    /// Open the new-task row: next to the selected task, or as its step.
    pub(super) fn start_draft(self: &Rc<Self>, step: bool) {
        if self.nav.get() == Nav::RecentlyDeleted {
            return;
        }
        self.end_draft();
        let draft = if step {
            self.step_draft()
        } else {
            Some(self.sibling_draft())
        };
        let Some(draft) = draft else {
            return;
        };
        self.draft.replace(Some(draft));
        self.refresh();
        self.show_draft();
    }

    /// A draft that is the selected task's next sibling. In the outline
    /// views that is its real place; in the others the row only shows
    /// there, and the task goes where the view puts new tasks.
    fn sibling_draft(&self) -> Draft {
        let (place, flagged, tags) = self.place_for_new();
        let mut draft = Draft {
            new: NewTask {
                flagged,
                tags: tags.clone(),
                ..NewTask::new(place)
            },
            below: None,
            depth: 0,
            text: String::new(),
            dates: (None, None),
        };
        // Same flag and tags as the view gives, wherever the task goes.
        let new = |place: Place, after: Option<uuid::Uuid>| NewTask {
            after,
            flagged,
            tags: tags.clone(),
            ..NewTask::new(place)
        };
        let selected = {
            let rows = self.rows.borrow();
            rows.get(self.selected_index() as usize)
                .and_then(|r| Some((rowctl::item_of(r)?, depth_of(r)?)))
        };
        let outline = self.can_drag();
        match selected {
            Some((Item::Task(id), depth)) => {
                let m = self.model.borrow();
                let Some(t) = m.snap.task(id) else {
                    return draft;
                };
                draft.below = Some(Item::Task(id));
                draft.depth = depth;
                if t.is_project() {
                    // A project: its last action.
                    draft.new = new(Place::Under(id), None);
                    if outline {
                        draft.depth = depth + 1;
                    }
                    return draft;
                }
                // Its dates are its top-level action's (an action inside
                // another follows it).
                let state = m.computed.get(id);
                let top = state.and_then(|s| s.top_level_id).unwrap_or(id);
                if let Some(top) = m.snap.task(top) {
                    draft.dates = (top.start_date, top.due_date);
                }
                draft.new = if outline {
                    // Right under it, at its level.
                    new(t.parent_id.map_or(Place::Inbox, Place::Under), Some(id))
                } else {
                    // Its project (or the Inbox), right after its action.
                    let project = state.and_then(|s| s.project_id);
                    new(project.map_or(Place::Inbox, Place::Under), Some(top))
                };
                draft.new.start = draft.dates.0;
                draft.new.due = draft.dates.1;
            }
            Some((item @ Item::Tag(_), depth)) => {
                draft.below = Some(item);
                draft.depth = depth + 1;
            }
            _ => {
                // Nothing selected: last in the project the view adds to,
                // when it is in sight; else the end of the list.
                if let (true, Place::Under(p)) = (outline, place) {
                    let rows = self.rows.borrow();
                    if let Some(d) = rows
                        .iter()
                        .find(|r| rowctl::item_of(r) == Some(Item::Task(p)))
                        .and_then(depth_of)
                    {
                        draft.below = Some(Item::Task(p));
                        draft.depth = d + 1;
                    }
                }
            }
        }
        draft
    }

    /// A draft that is the selected task's last step.
    fn step_draft(&self) -> Option<Draft> {
        let Some(parent) = self.selected_task() else {
            self.toast("Select a task to add a subtask to it");
            return None;
        };
        let depth = {
            let rows = self.rows.borrow();
            rows.get(self.selected_index() as usize)
                .and_then(depth_of)
                .unwrap_or(0)
        };
        // Its steps must be in sight.
        self.collapsed.borrow_mut().remove(&parent);
        Some(Draft {
            new: NewTask::new(Place::Under(parent)),
            below: Some(Item::Task(parent)),
            depth: depth + 1,
            text: String::new(),
            dates: (None, None),
        })
    }

    /// The rows with the draft's row put in.
    pub(super) fn with_draft(&self, mut rows: Vec<RowData>) -> Vec<RowData> {
        if let Some(d) = self.draft.borrow().as_ref() {
            let at = draft_index(&rows, d.below);
            rows.insert(
                at,
                RowData::Draft {
                    depth: d.depth,
                    open: self.draft_fields(&d.new),
                },
            );
        }
        rows
    }

    /// What the new-task row shows of what the task will be added with.
    fn draft_fields(&self, new: &NewTask) -> OpenFields {
        let m = self.model.borrow();
        // Right in the Inbox or a project it has its own dates and may
        // repeat; inside another task it follows that one.
        let project = match new.place {
            Place::Inbox => Some("Inbox".to_string()),
            Place::Under(p) => m
                .snap
                .task(p)
                .filter(|t| t.is_project())
                .map(|t| t.title.clone()),
        };
        let top = project.is_some();
        let shown =
            |d: Option<chrono::NaiveDate>| d.filter(|_| top).map(|d| (d, short_date(d, m.today)));
        OpenFields {
            start: shown(new.start),
            due: shown(new.due),
            dates_follow: !top,
            repeat: new.repeat.filter(|_| top),
            can_repeat: top,
            project,
            flagged: new.flagged,
        }
    }

    /// A change in the new-task row: kept for when the task is added.
    pub(super) fn edit_draft(self: &Rc<Self>, e: Edit) {
        if let Edit::Projects(popover) = &e {
            let current = match self.draft.borrow().as_ref().map(|d| d.new.place) {
                Some(Place::Under(p)) => Some(p),
                _ => None,
            };
            self.fill_project_picker(popover, Some(current), |me, to| me.draft_to_project(to));
            return;
        }
        {
            let mut d = self.draft.borrow_mut();
            let Some(d) = d.as_mut() else {
                return;
            };
            match e {
                Edit::Start(x) => d.new.start = x,
                Edit::Due(x) => d.new.due = x,
                Edit::Repeat(r) => d.new.repeat = r,
                Edit::Flag(on) => d.new.flagged = on,
                Edit::Projects(_) | Edit::Tags | Edit::Note(_) => return,
            }
        }
        self.refresh();
    }

    /// Put the new task in another project (or the Inbox), last there. In
    /// the outline views its row moves to the end of that project.
    fn draft_to_project(self: &Rc<Self>, to: Option<uuid::Uuid>) {
        let Some(mut d) = self.draft.borrow().clone() else {
            return;
        };
        d.new = NewTask {
            id: d.new.id,
            place: to.map_or(Place::Inbox, Place::Under),
            after: None,
            ..d.new
        };
        if let Some(p) = to
            && self.can_drag()
        {
            let rows = self.rows.borrow();
            if let Some(depth) = rows
                .iter()
                .find(|r| rowctl::item_of(r) == Some(Item::Task(p)))
                .and_then(depth_of)
            {
                d.below = Some(Item::Task(p));
                d.depth = depth + 1;
            }
        }
        self.draft.replace(Some(d));
        self.refresh();
        self.show_draft();
    }

    fn draft_row(&self) -> Option<u32> {
        self.rows
            .borrow()
            .iter()
            .position(|r| matches!(r, RowData::Draft { .. }))
            .map(|i| i as u32)
    }

    /// Bring the draft's row into sight; its entry takes the focus when
    /// it is drawn.
    fn show_draft(&self) {
        if let Some(i) = self.draft_row() {
            self.ui
                .list_view
                .scroll_to(i, gtk::ListScrollFlags::NONE, None);
        }
    }

    /// Close the row (Escape, or leaving it); text typed in it is added.
    pub(super) fn end_draft(self: &Rc<Self>) {
        let Some(d) = self.draft.take() else {
            return;
        };
        let text = d.text.trim();
        if !text.is_empty() {
            self.act(|m| m.add_new(&d.new, text));
        }
        self.refresh();
    }

    /// Close the row and drop what is typed in it.
    pub(super) fn cancel_draft(self: &Rc<Self>) {
        if self.draft.take().is_some() {
            self.refresh();
        }
    }

    /// Enter: add the task, then open the next row right under it.
    fn save_draft(self: &Rc<Self>, entry: &gtk::Entry) {
        let Some(d) = self.draft.borrow().clone() else {
            return;
        };
        let text = entry.text().trim().to_string();
        if text.is_empty() {
            self.cancel_draft();
            self.ui.list_view.grab_focus();
            return;
        }
        // The next row goes under the new task, so point there before the
        // list redraws: then only the new task's row is put in. Outside the
        // outline views the row stays where it is.
        // Same place, flag and tags, and the dates taken from the selected
        // task; dates set in this row and repeat start empty again.
        let next = Draft {
            new: NewTask {
                id: new_id(),
                after: Some(d.new.id),
                start: d.dates.0,
                due: d.dates.1,
                repeat: None,
                ..d.new.clone()
            },
            below: if self.can_drag() {
                Some(Item::Task(d.new.id))
            } else {
                d.below
            },
            text: String::new(),
            ..d.clone()
        };
        self.draft.replace(Some(next));
        entry.set_text("");
        if self.act(|m| m.add_new(&d.new, &text)).is_none() {
            // Not added: give the text back.
            self.draft.replace(Some(Draft {
                text: text.clone(),
                ..d
            }));
            entry.set_text(&text);
            self.refresh();
        }
        self.show_draft();
    }

    /// Tab and Shift+Tab in the row: a step of the task above it, or back
    /// out to its parent's level. Only in the outline views.
    pub(super) fn shift_draft(self: &Rc<Self>, indent: bool) {
        if !self.can_drag() {
            return;
        }
        let Some(mut d) = self.draft.borrow().clone() else {
            return;
        };
        let m = self.model.borrow();
        if indent {
            // Into the sibling above: last among its steps.
            let Some(above) = d.new.after else {
                return;
            };
            d.new = NewTask {
                id: d.new.id,
                start: d.new.start,
                due: d.new.due,
                ..NewTask::new(Place::Under(above))
            };
            d.below = Some(Item::Task(above));
            d.depth += 1;
            self.collapsed.borrow_mut().remove(&above);
        } else {
            // Out of its parent, right after it; never out of a project.
            let Place::Under(parent) = d.new.place else {
                return;
            };
            let Some(p) = m.snap.task(parent) else {
                return;
            };
            if p.is_project() {
                return;
            }
            d.new = NewTask {
                id: d.new.id,
                after: Some(parent),
                start: d.new.start,
                due: d.new.due,
                ..NewTask::new(p.parent_id.map_or(Place::Inbox, Place::Under))
            };
            d.below = Some(Item::Task(parent));
            d.depth = d.depth.saturating_sub(1);
        }
        drop(m);
        self.draft.replace(Some(d));
        self.refresh();
        self.show_draft();
    }

    /// Wire the entry of a freshly drawn draft row.
    pub(super) fn attach_draft(self: &Rc<Self>, widget: &gtk::Widget) {
        let Some(entry) = find_entry(widget) else {
            return;
        };
        if let Some(d) = self.draft.borrow().as_ref() {
            entry.set_text(&d.text);
        }
        let weak = Rc::downgrade(self);
        entry.connect_changed(move |e| {
            if let Some(me) = weak.upgrade()
                && let Some(d) = me.draft.borrow_mut().as_mut()
            {
                d.text = e.text().to_string();
            }
        });
        let weak = Rc::downgrade(self);
        entry.connect_activate(move |e| {
            if let Some(me) = weak.upgrade() {
                me.save_draft(e);
            }
        });
        // Leaving the row closes it, unless the focus only moved to the
        // row as it is drawn again, or into one of its pickers.
        let focus = gtk::EventControllerFocus::new();
        let weak = Rc::downgrade(self);
        focus.connect_leave(move |_| {
            let weak = weak.clone();
            glib::idle_add_local_full(glib::Priority::LOW, move || {
                if let Some(me) = weak.upgrade()
                    && !me.in_draft_row()
                {
                    me.end_draft();
                }
                glib::ControlFlow::Break
            });
        });
        widget.add_controller(focus);
        let entry = entry.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(e) = entry.upgrade() {
                e.grab_focus_without_selecting();
                e.set_position(-1);
            }
        });
    }

    /// Whether the focus is in the draft's row, or in a picker opened from
    /// it (a popover's parent is its button).
    fn in_draft_row(&self) -> bool {
        let mut w = gtk::prelude::GtkWindowExt::focus(&self.ui.window);
        while let Some(x) = w {
            if x.has_css_class("ff-draft-row") {
                return true;
            }
            w = x.parent();
        }
        false
    }

    /// Whether the focus is in the draft's entry.
    pub(super) fn typing_in_draft(&self) -> bool {
        gtk::prelude::GtkWindowExt::focus(&self.ui.window).is_some_and(|w| {
            w.ancestor(gtk::Entry::static_type())
                .is_some_and(|e| e.has_css_class("ff-draft"))
        })
    }
}

/// The title entry of a draft row.
fn find_entry(w: &gtk::Widget) -> Option<gtk::Entry> {
    if let Some(e) = w.downcast_ref::<gtk::Entry>()
        && e.has_css_class("ff-draft")
    {
        return Some(e.clone());
    }
    let mut child = w.first_child();
    while let Some(c) = child {
        if let Some(e) = find_entry(&c) {
            return Some(e);
        }
        child = c.next_sibling();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn task(id: Uuid, depth: u32) -> RowData {
        RowData::Task(crate::rows::TaskRow {
            id,
            depth,
            has_children: false,
            expanded: true,
            title: String::new(),
            is_project: false,
            completed: false,
            dropped: false,
            dim: false,
            flagged: false,
            waiting: false,
            on_hold: false,
            has_note: false,
            context: None,
            due: None,
            starts: None,
            tags: Vec::new(),
            open: OpenFields {
                start: None,
                due: None,
                dates_follow: false,
                repeat: None,
                can_repeat: true,
                project: None,
                flagged: false,
            },
            note: String::new(),
        })
    }

    #[test]
    fn the_draft_row_goes_after_the_rows_under_its_anchor() {
        let (a, b, c, d) = (
            Uuid::from_u128(1),
            Uuid::from_u128(2),
            Uuid::from_u128(3),
            Uuid::from_u128(4),
        );
        let rows = [task(a, 0), task(b, 1), task(c, 2), task(d, 0)];
        assert_eq!(draft_index(&rows, Some(Item::Task(a))), 3);
        assert_eq!(draft_index(&rows, Some(Item::Task(b))), 3);
        assert_eq!(draft_index(&rows, Some(Item::Task(d))), 4);
        // Not in sight, or nothing: the end.
        assert_eq!(draft_index(&rows, Some(Item::Task(Uuid::nil()))), 4);
        assert_eq!(draft_index(&rows, None), 4);
        // A header ends a group.
        let grouped = [task(a, 0), RowData::Header("Later".into()), task(b, 0)];
        assert_eq!(draft_index(&grouped, Some(Item::Task(a))), 1);
    }
}
