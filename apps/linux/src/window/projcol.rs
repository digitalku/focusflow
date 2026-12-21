//! The column beside the Projects list, as in OmniFocus: the folders and
//! projects still to do, with New Project and New Folder at its foot.
//! Picking one shows only what is inside it in the list, always open;
//! clicking it again shows every project again. It follows the focus.

use std::rc::Rc;

use focusflow_core::model::ProjectType;
use focusflow_core::views::{Focus, Item, Perspective};
use gtk::prelude::*;

use super::{App, Nav, rowctl};
use crate::model::TreeLine;
use crate::rows::RowData;

fn line_widget(icon: &str, class: &str, name: &str, depth: u32, dim: bool) -> gtk::ListBoxRow {
    let image = gtk::Image::from_icon_name(icon);
    image.add_css_class(class);
    let label = gtk::Label::new(Some(name));
    label.set_xalign(0.0);
    label.set_hexpand(true);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    if dim {
        label.add_css_class("dim-label");
    }
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    line.set_margin_start(4 + 16 * depth as i32);
    line.append(&image);
    line.append(&label);
    gtk::ListBoxRow::builder()
        .child(&line)
        .tooltip_text(name)
        .build()
}

fn icon_of(line: &TreeLine) -> (&'static str, &'static str) {
    match line.kind {
        None => ("folder-symbolic", "ff-pc-folder"),
        Some(ProjectType::Parallel) => ("ff-project-parallel-symbolic", "ff-pc-project"),
        Some(ProjectType::Sequential) => ("ff-project-sequential-symbolic", "ff-pc-project"),
        Some(ProjectType::SingleActions) => ("ff-project-single-symbolic", "ff-pc-project"),
    }
}

impl App {
    /// Show the column in Projects (not while searching) and bring it up
    /// to date. Called before the list is built, since a folder or project
    /// that is gone from it puts the list back to all projects.
    pub(super) fn update_project_column(&self, nav: Nav, searching: bool) {
        let show = nav == Nav::Perspective(Perspective::Projects) && !searching;
        self.ui.project_pane.set_visible(show);
        if !show {
            return;
        }
        let lines = self.model.borrow().project_tree(self.focus.get());
        if let Some(s) = self.project_scope.get()
            && !lines.iter().any(|l| l.item == s)
        {
            self.project_scope.set(None);
        }
        self.filling_column.set(true);
        if *self.project_lines.borrow() != lines {
            let list = &self.ui.project_list;
            list.remove_all();
            for l in &lines {
                let (icon, class) = icon_of(l);
                list.append(&line_widget(icon, class, &l.name, l.depth, l.on_hold));
            }
            self.project_lines.replace(lines);
        }
        let index = self
            .project_scope
            .get()
            .and_then(|s| self.project_lines.borrow().iter().position(|l| l.item == s));
        match index.and_then(|i| self.ui.project_list.row_at_index(i as i32)) {
            Some(row) => self.ui.project_list.select_row(Some(&row)),
            None => self.ui.project_list.unselect_all(),
        }
        self.filling_column.set(false);
    }

    /// A row of the column was picked.
    pub(super) fn project_row_selected(self: &Rc<Self>, index: i32) {
        if self.filling_column.get() {
            return;
        }
        let scope = self
            .project_lines
            .borrow()
            .get(index as usize)
            .map(|l| l.item);
        // The click that picked it also activates it: not a second click.
        self.column_just_picked.set(true);
        self.set_project_scope(scope);
    }

    /// A row was clicked (or Enter pressed on it). A second click on the
    /// picked row lets go of it: every project shows again.
    pub(super) fn project_row_activated(self: &Rc<Self>) {
        if self.column_just_picked.replace(false) {
            return;
        }
        self.set_project_scope(None);
    }

    fn set_project_scope(self: &Rc<Self>, scope: Option<Focus>) {
        if scope == self.project_scope.get() {
            return;
        }
        self.project_scope.set(scope);
        self.just_completed.borrow_mut().clear();
        self.refresh();
        if self.ui.list_store.n_items() > 0 {
            self.ui
                .list_view
                .scroll_to(0, gtk::ListScrollFlags::NONE, None);
        }
    }

    /// The rows inside the picked folder or project, at the top level:
    /// the picked item itself and the folders around it are left out.
    pub(super) fn rows_in_scope(&self, rows: Vec<RowData>, scope: Focus) -> Vec<RowData> {
        let item = match scope {
            Focus::Project(id) => Item::Task(id),
            Focus::Folder(id) => Item::Folder(id),
        };
        inside(rows, item)
    }

    /// The folder new projects and folders go into from the column: the
    /// picked folder, or the folder of the picked project.
    pub(super) fn scoped_folder(&self) -> Option<uuid::Uuid> {
        if self.nav.get() != Nav::Perspective(Perspective::Projects) {
            return None;
        }
        match self.project_scope.get()? {
            Focus::Folder(f) => Some(f),
            Focus::Project(p) => self.model.borrow().snap.task(p)?.folder_id,
        }
    }

    /// Pick a folder or project in the column, as a click would.
    pub(super) fn pick_in_column(self: &Rc<Self>, scope: Focus) {
        self.set_project_scope(Some(scope));
    }

    /// The title of the Projects list: the picked folder or project.
    pub(super) fn project_scope_title(&self) -> Option<String> {
        let s = self.project_scope.get()?;
        self.project_lines
            .borrow()
            .iter()
            .find(|l| l.item == s)
            .map(|l| l.name.clone())
    }

    /// The picked project, where a new task goes when nothing is selected.
    pub(super) fn scoped_project(&self) -> Option<uuid::Uuid> {
        match self.project_scope.get() {
            Some(Focus::Project(p)) => Some(p),
            _ => None,
        }
    }
}

/// The rows under `item`, moved up to the top level; nothing when `item`
/// is not there.
fn inside(rows: Vec<RowData>, item: Item) -> Vec<RowData> {
    let depth = |r: &RowData| match r {
        RowData::Task(t) => Some(t.depth),
        RowData::Folder { depth, .. } => Some(*depth),
        _ => None,
    };
    let Some(at) = rows.iter().position(|r| rowctl::item_of(r) == Some(item)) else {
        return Vec::new();
    };
    let Some(top) = depth(&rows[at]) else {
        return Vec::new();
    };
    let mut out: Vec<RowData> = rows
        .into_iter()
        .skip(at + 1)
        .take_while(|r| depth(r).is_some_and(|d| d > top))
        .collect();
    for r in &mut out {
        match r {
            RowData::Task(t) => t.depth -= top + 1,
            RowData::Folder { depth, .. } => *depth -= top + 1,
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn folder(n: u128, depth: u32) -> RowData {
        RowData::Folder {
            id: Uuid::from_u128(n),
            name: String::new(),
            depth,
            has_children: true,
            expanded: true,
            dropped: false,
        }
    }

    fn depths(rows: &[RowData]) -> Vec<(Option<Item>, u32)> {
        rows.iter()
            .map(|r| match r {
                RowData::Folder { depth, .. } => (rowctl::item_of(r), *depth),
                _ => (None, 0),
            })
            .collect()
    }

    #[test]
    fn the_list_shows_what_is_inside_the_picked_item() {
        let rows = vec![
            folder(1, 0),
            folder(2, 1),
            folder(3, 2),
            folder(5, 3),
            folder(4, 0),
        ];
        let f = |n| Some(Item::Folder(Uuid::from_u128(n)));
        assert_eq!(
            depths(&inside(rows.clone(), Item::Folder(Uuid::from_u128(2)))),
            [(f(3), 0), (f(5), 1)]
        );
        // Empty, or not there: nothing.
        assert!(inside(rows.clone(), Item::Folder(Uuid::from_u128(4))).is_empty());
        assert!(inside(rows, Item::Folder(Uuid::nil())).is_empty());
    }
}
