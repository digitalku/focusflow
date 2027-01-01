//! The column beside the Projects list, as in OmniFocus: the folders and
//! projects still to do, with New Project and New Folder at its foot.
//! Picking one shows only what is inside it in the list, always open; with
//! none picked the list is empty. It follows the focus.

use std::rc::Rc;

use focusflow_core::model::ProjectType;
use focusflow_core::views::{Focus, Item, Perspective};
use gtk::prelude::*;
use gtk::{gdk, gio, glib, graphene};

use super::{App, Nav, Selection, rowctl};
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
    /// that is gone from it leaves the list empty.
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

    /// Delete the project or folder picked in the column.
    pub(super) fn delete_picked(self: &Rc<Self>) {
        if self.nav.get() != Nav::Perspective(Perspective::Projects) {
            return;
        }
        match self.project_scope.get() {
            Some(Focus::Project(id)) => self.delete_task(id),
            Some(Focus::Folder(id)) => self.delete_folder(id),
            None => {}
        }
    }

    /// The context menu of a row of the column, at `x`, `y` in the column.
    /// Picks the row first, as a click would.
    pub(super) fn show_column_menu(self: &Rc<Self>, x: f64, y: f64) {
        let list = &self.ui.project_list;
        let Some(row) = list.row_at_y(y as i32) else {
            return;
        };
        list.select_row(Some(&row));
        let Some(scope) = self.project_scope.get() else {
            return;
        };
        // The menu acts on what is picked in the column, not on what was
        // selected in the list.
        self.inspector.load(self, None);
        self.select_none();
        let menu = gio::Menu::new();
        let item = |label: &str, action: &str, accel: Option<&str>| {
            let section = gio::Menu::new();
            let item = gio::MenuItem::new(Some(label), Some(action));
            if let Some(accel) = accel {
                item.set_attribute_value("accel", Some(&accel.to_variant()));
            }
            section.append_item(&item);
            menu.append_section(None, &section);
        };
        let focused = self.focus.get() == Some(scope);
        item(
            if focused { "Unfocus" } else { "Focus" },
            "win.focus",
            Some("<Control><Shift>f"),
        );
        let delete = match scope {
            Focus::Project(_) => "Delete Project",
            Focus::Folder(_) => "Delete Folder",
        };
        item(delete, "win.delete-picked", None);
        let popover = gtk::PopoverMenu::from_model(Some(&menu));
        popover.set_has_arrow(false);
        popover.set_halign(gtk::Align::Start);
        popover.set_parent(&self.ui.project_pane);
        let at = list
            .compute_point(
                &self.ui.project_pane,
                &graphene::Point::new(x as f32, y as f32),
            )
            .unwrap_or(graphene::Point::new(0.0, 0.0));
        popover.set_pointing_to(Some(&gdk::Rectangle::new(
            at.x() as i32,
            at.y() as i32,
            1,
            1,
        )));
        popover.connect_closed(|p| {
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });
        popover.popup();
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
        self.set_project_scope(scope);
    }

    fn set_project_scope(self: &Rc<Self>, scope: Option<Focus>) {
        if scope == self.project_scope.get() {
            return;
        }
        self.project_scope.set(scope);
        self.kept_in_view.borrow_mut().clear();
        self.shown_view.take();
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

    /// Whether the list is this project, picked in the column.
    pub(super) fn shows_project(&self, project: uuid::Uuid) -> bool {
        self.nav.get() == Nav::Perspective(Perspective::Projects)
            && self.search.borrow().trim().is_empty()
            && self.project_scope.get() == Some(Focus::Project(project))
    }

    /// Open the selected action's project in Projects, with the action
    /// selected there. A focus elsewhere ends, and so does a quick filter
    /// that leaves the action out.
    pub(super) fn go_to_project(self: &Rc<Self>) {
        // Text left in a new-task row is kept, as when leaving the row.
        self.end_draft();
        let Some(id) = self.selected_task() else {
            return self.toast("Select a task to go to it in its project");
        };
        let (project, around) = {
            let m = self.model.borrow();
            let Some(project) = m.project_of(id).map(|p| p.id) else {
                drop(m);
                return self.toast("This task is not in a project");
            };
            // The tasks it is inside, up to the project.
            let mut around = vec![id];
            let mut at = m.snap.task(id);
            while let Some(p) = at.and_then(|t| m.snap.parent_of(t)) {
                if around.contains(&p.id) {
                    break;
                }
                around.push(p.id);
                at = Some(p);
            }
            (project, around)
        };
        let scope = Focus::Project(project);
        let listed = |within: Option<Focus>| {
            let tree = self.model.borrow().project_tree(within);
            tree.iter().any(|l| l.item == scope)
        };
        if !listed(None) {
            return self.toast("Its project is completed or dropped");
        }
        if self.focus.get().is_some() && !listed(self.focus.get()) {
            self.set_focus(None);
        }
        self.go(Nav::Perspective(Perspective::Projects));
        self.pick_in_column(scope);
        // In sight: what it is inside is open, and the view options do not
        // hide any of it until the user leaves the list.
        {
            let mut collapsed = self.collapsed.borrow_mut();
            for t in &around[1..] {
                collapsed.remove(t);
            }
        }
        self.keep_in_view(around);
        self.refresh();
        let sel = Selection::Task(id);
        if self.index_of(sel).is_none() && !self.filter.borrow().is_empty() {
            self.clear_filter();
        }
        self.select(sel);
        // The keys go on from the task, not from the top of the list.
        if let Some(i) = self.index_of(sel) {
            self.ui
                .list_view
                .scroll_to(i as u32, gtk::ListScrollFlags::FOCUS, None);
        }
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
