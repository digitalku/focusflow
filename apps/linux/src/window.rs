//! The main window: perspectives on the left, the list in the middle, the
//! inspector on the right. All state lives in [`App`]; every change goes
//! through [`App::act`], which saves, redraws and schedules a sync.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use adw::prelude::*;
use focusflow_core::compute::Kind;
use focusflow_core::model::Energy;
use focusflow_core::model::{Task, TaskStatus};
use focusflow_core::ops::Outcome;

use crate::model::BulkStatus;
use focusflow_core::views::{
    self, DeferredShow, DoneShow, EnergyFilter, Filter, Focus, Item, Perspective, Toggles, View,
    WaitingShow,
};
use focusflow_store::Store;
use focusflow_sync::{ConnectChoice, DeviceMeta, SyncOutcome};
use gtk::{gdk, gio, glib};
use uuid::Uuid;

use crate::inspector::Inspector;
use crate::model::{Model, ModelError, Place, Spot, Undone};
use crate::openrow::{Edit, Target};
use crate::paths::Paths;
use crate::rows::{self, RowAction, RowData};
use crate::sync::Sync;
use crate::viewstate;

mod backup;
mod draft;
mod dropbox;
mod laravel; // temporary: see window/laravel.rs
mod multi;
mod projcol;
mod quick;
mod rowctl;
mod tagpick;

/// After a local change, sync this long later; changes made meanwhile go
/// along in the same sync. Closing the window syncs at once.
const SYNC_AFTER_CHANGE: Duration = Duration::from_secs(60);
/// Sync when the last one is this old, while the app runs.
const SYNC_EVERY: Duration = Duration::from_secs(5 * 60);
/// How often to check whether [`SYNC_EVERY`] has passed.
const SYNC_CHECK: Duration = Duration::from_secs(30);
/// When the window comes back to the front, sync if the last one is older.
const SYNC_ON_FOCUS_AFTER: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Nav {
    Perspective(Perspective),
    RecentlyDeleted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selection {
    Task(Uuid),
    Folder(Uuid),
    Tag(Uuid),
}

/// The perspectives in the rail: what it opens, its title, icon, the
/// short label under the icon, and its color (CSS `ff-rail-<color>`).
const NAV: [(Nav, &str, &str, &str, &str); 8] = [
    (
        Nav::Perspective(Perspective::Inbox),
        "Inbox",
        "mail-unread-symbolic",
        "Inbox",
        "inbox",
    ),
    (
        Nav::Perspective(Perspective::Forecast),
        "Forecast",
        "x-office-calendar-symbolic",
        "Forecast",
        "forecast",
    ),
    (
        Nav::Perspective(Perspective::Projects),
        "Projects",
        "folder-symbolic",
        "Projects",
        "projects",
    ),
    (
        Nav::Perspective(Perspective::Tags),
        "Tags",
        "ff-tag-symbolic",
        "Tags",
        "tags",
    ),
    (
        Nav::Perspective(Perspective::Flagged),
        "Flagged",
        "emoji-flags-symbolic",
        "Flagged",
        "flagged",
    ),
    (
        Nav::Perspective(Perspective::NoDate),
        "No Date",
        "night-light-symbolic",
        "No Date",
        "nodate",
    ),
    (
        Nav::Perspective(Perspective::Completed),
        "Completed",
        "object-select-symbolic",
        "Completed",
        "completed",
    ),
    (
        Nav::RecentlyDeleted,
        "Recently deleted",
        "user-trash-symbolic",
        "Deleted",
        "deleted",
    ),
];

pub struct Ui {
    pub window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    nav_list: gtk::ListBox,
    nav_counts: Vec<gtk::Label>,
    add_menu: gio::Menu,
    /// The folder and project column beside the Projects list.
    project_pane: gtk::Box,
    project_list: gtk::ListBox,
    title: adw::WindowTitle,
    split: adw::OverlaySplitView,
    list_store: gio::ListStore,
    selection: gtk::MultiSelection,
    /// Whether a selected task row opens: only when it is selected alone.
    open_gate: rows::OpenGate,
    list_view: gtk::ListView,
    /// The list's row holders, which GTK makes as needed and reuses.
    list_items: Rc<RefCell<Vec<glib::WeakRef<gtk::ListItem>>>>,
    list_scroll: gtk::ScrolledWindow,
    /// Over the list: the line that shows where a dragged row will land.
    drop_overlay: gtk::Overlay,
    drop_line: gtk::Box,
    list_stack: gtk::Stack,
    empty: adw::StatusPage,
    search_bar: gtk::SearchBar,
    search_entry: gtk::SearchEntry,
    show_deferred: adw::ToggleGroup,
    show_completed: adw::ToggleGroup,
    show_waiting: adw::ToggleGroup,
    toggles_button: gtk::MenuButton,
    filter_button: gtk::MenuButton,
    filter_energy: gtk::DropDown,
    filter_tags: gtk::Box,
    filter_clear: gtk::Button,
    sync_button: gtk::Button,
    banner: adw::Banner,
    focus_banner: adw::Banner,
    focus_button: gtk::ToggleButton,
}

pub struct App {
    pub model: RefCell<Model>,
    sync: RefCell<Sync>,
    paths: Paths,
    meta: DeviceMeta,
    pub ui: Ui,
    pub inspector: Inspector,
    nav: Cell<Nav>,
    toggles: RefCell<HashMap<Perspective, Toggles>>,
    /// The quick filter (domain-model §3.6): stays while switching views.
    filter: RefCell<Filter>,
    /// Focus (§3.6): one folder or project, also kept while switching.
    focus: Cell<Option<Focus>>,
    search: RefCell<String>,
    collapsed: RefCell<HashSet<Uuid>>,
    /// What the open row's tag picker has picked so far.
    tag_edit: RefCell<Option<tagpick::TagEdit>>,
    /// Tasks checked off, given other dates or moved in the current view:
    /// they stay listed until the user goes to another view.
    kept_in_view: RefCell<HashSet<Uuid>>,
    /// The perspective's view as last shown, for putting kept tasks back
    /// where they were when they no longer belong.
    shown_view: RefCell<View>,
    rows: RefCell<Vec<RowData>>,
    /// Scrolling while a row is dragged near an edge: pixels per tick, and
    /// whether the tick runs.
    scroll_speed: Cell<f64>,
    scrolling: Cell<bool>,
    /// True while the list is being rebuilt (selection signals are ours).
    refreshing: Cell<bool>,
    sync_soon: RefCell<Option<glib::SourceId>>,
    /// When the scheduled sync runs.
    sync_due: Cell<Option<Instant>>,
    last_sync: Cell<Option<Instant>>,
    /// When the last sync succeeded, for the sync settings.
    synced_at: Cell<Option<chrono::DateTime<chrono::Local>>>,
    /// Redraws the open sync settings.
    prefs_refresh: RefCell<Option<Weak<dyn Fn()>>>,
    last_sync_error: RefCell<Option<String>>,
    /// Dropbox needs signing in again: the keyring has no sign-in, or
    /// Dropbox refused it.
    sign_in_lost: Cell<bool>,
    asking_choice: Cell<bool>,
    /// A Dropbox sync is running on a worker thread.
    syncing: Cell<bool>,
    /// Another sync was asked for meanwhile.
    sync_again: Cell<bool>,
    /// Keeps the app running after its window closed, until the last sync ends.
    closing_hold: RefCell<Option<gio::ApplicationHoldGuard>>,
    /// The open new-task row.
    draft: RefCell<Option<draft::Draft>>,
    /// The folder or project picked in the Projects column.
    project_scope: Cell<Option<Focus>>,
    project_lines: RefCell<Vec<crate::model::TreeLine>>,
    filling_column: Cell<bool>,
}

/// The list row with the focus.
struct FocusedRow {
    index: usize,
    /// Whether any of it shows.
    in_sight: bool,
    /// The row itself has the focus, not something in it.
    itself: bool,
    row: gtk::Widget,
}

/// Whether two rows show the same item, whatever changed about it. Other
/// rows (headers, the new-task row) must be equal.
fn same_row(a: &RowData, b: &RowData) -> bool {
    match (multi::selection_of(a), multi::selection_of(b)) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

impl App {
    pub fn build(app: &adw::Application) -> Result<Rc<Self>, String> {
        let paths = Paths::from_env();
        let device = paths
            .device_id()
            .map_err(|e| format!("Cannot use {}: {e}", paths.data_dir.display()))?;
        let store = Store::open(&paths.db(), device)
            .map_err(|e| format!("Cannot open {}: {e}", paths.db().display()))?;
        let model = Model::new(store).map_err(|e| e.to_string())?;
        let saved = viewstate::load(model.store());
        let focus = saved.focus.and_then(|id| Focus::of(&model.snap, id));
        let meta = DeviceMeta {
            name: glib::host_name().to_string(),
            platform: "linux".into(),
            app_version: env!("CARGO_PKG_VERSION").into(),
        };
        let sync = Sync::new(&model, meta.clone(), &paths.data_dir).map_err(|e| e.to_string())?;
        let ui = build_ui(app);
        let inspector = Inspector::new();
        ui.split.set_sidebar(Some(&inspector.root));

        let this = Rc::new(Self {
            model: RefCell::new(model),
            sync: RefCell::new(sync),
            paths,
            meta,
            ui,
            inspector,
            nav: Cell::new(Nav::Perspective(Perspective::Inbox)),
            toggles: RefCell::new(saved.toggles),
            filter: RefCell::new(saved.filter),
            focus: Cell::new(focus),
            search: RefCell::new(String::new()),
            collapsed: RefCell::new(HashSet::new()),
            kept_in_view: RefCell::new(HashSet::new()),
            shown_view: RefCell::new(View::default()),
            tag_edit: RefCell::new(None),
            rows: RefCell::new(Vec::new()),
            scroll_speed: Cell::new(0.0),
            scrolling: Cell::new(false),
            refreshing: Cell::new(false),
            sync_soon: RefCell::new(None),
            sync_due: Cell::new(None),
            last_sync: Cell::new(None),
            synced_at: Cell::new(None),
            prefs_refresh: RefCell::new(None),
            last_sync_error: RefCell::new(None),
            sign_in_lost: Cell::new(false),
            asking_choice: Cell::new(false),
            syncing: Cell::new(false),
            sync_again: Cell::new(false),
            closing_hold: RefCell::new(None),
            draft: RefCell::new(None),
            project_scope: Cell::new(None),
            project_lines: RefCell::new(Vec::new()),
            filling_column: Cell::new(false),
        });
        this.ui
            .split
            .set_show_sidebar(saved.inspector.unwrap_or(true));
        connect(&this);
        Inspector::connect(&this);
        this.ui
            .nav_list
            .select_row(this.ui.nav_list.row_at_index(0).as_ref());
        this.refresh();
        this.update_sync_button();
        this.load_dropbox_sign_in();
        Ok(this)
    }

    pub fn present(self: &Rc<Self>) {
        self.ui.window.present();
        let me = self.clone();
        glib::idle_add_local_once(move || me.sync_now());
    }

    fn toast(&self, text: &str) {
        self.ui.toasts.add_toast(adw::Toast::new(text));
    }

    // -----------------------------------------------------------------------
    // Changing data

    /// Run an edit. On success redraw and sync soon; on failure tell the user.
    pub fn act<T>(
        self: &Rc<Self>,
        f: impl FnOnce(&mut Model) -> Result<T, ModelError>,
    ) -> Option<T> {
        self.act_step(f).map(|(v, _)| v)
    }

    /// [`Self::act`], with the id of the undo step it made (none when
    /// nothing changed), for a toast's Undo button.
    pub fn act_step<T>(
        self: &Rc<Self>,
        f: impl FnOnce(&mut Model) -> Result<T, ModelError>,
    ) -> Option<(T, Option<u64>)> {
        let result = self.model.borrow_mut().recorded(f);
        self.finish(result)
    }

    /// After a change to the model: redraw, or tell what went wrong.
    fn finish<T>(self: &Rc<Self>, result: Result<T, ModelError>) -> Option<T> {
        match result {
            Ok(v) => {
                self.changed();
                Some(v)
            }
            Err(e) => {
                self.toast(&e.to_string());
                // The model may hold a half-applied snapshot; read it again.
                let _ = self.model.borrow_mut().reload();
                self.refresh();
                None
            }
        }
    }

    /// Ctrl+Z, and Ctrl+Shift+Z for redo.
    fn undo(self: &Rc<Self>, redo: bool) {
        if self.ui.window.visible_dialog().is_some() {
            return;
        }
        // A toast about an earlier change would hold this one's back.
        self.ui.toasts.dismiss_all();
        // Text not saved yet is the last edit.
        self.inspector.flush(self);
        let result = if redo {
            self.model.borrow_mut().redo()
        } else {
            self.model.borrow_mut().undo()
        };
        match self.finish(result) {
            Some(Some(done)) => {
                self.show_undone(&done);
                let word = if redo { "Redone" } else { "Undone" };
                self.toast_plain(&format!("{word}: {}", done.what));
            }
            Some(None) => self.toast(if redo {
                "Nothing to redo"
            } else {
                "Nothing to undo"
            }),
            None => {}
        }
    }

    /// A toast's Undo button: take back that edit, unless Ctrl+Z did.
    fn undo_step(self: &Rc<Self>, step: u64) {
        let result = self.model.borrow_mut().undo_step(step);
        if let Some(Some(done)) = self.finish(result) {
            self.show_undone(&done);
        }
    }

    /// Select what an undo brought back or changed, where the list shows it.
    fn show_undone(self: &Rc<Self>, done: &Undone) {
        let sel = match done.item {
            Some(Item::Task(id)) => Selection::Task(id),
            Some(Item::Folder(id)) => Selection::Folder(id),
            Some(Item::Tag(id)) => Selection::Tag(id),
            None => return,
        };
        if self.index_of(sel).is_some() {
            self.select(sel);
        } else if self.nav.get() == Nav::Perspective(Perspective::Projects)
            && let Some(Item::Task(id) | Item::Folder(id)) = done.item
        {
            // A project or folder of the column beside the list.
            let line = self
                .project_lines
                .borrow()
                .iter()
                .find(|l| l.item.id() == id)
                .map(|l| l.item);
            if let Some(scope) = line {
                self.pick_in_column(scope);
            }
        }
    }

    /// A toast with names in it, which are no markup.
    fn toast_plain(&self, text: &str) {
        self.toast(&glib::markup_escape_text(text));
    }

    /// Add an Undo button for `step` to a toast.
    fn offer_undo(self: &Rc<Self>, toast: &adw::Toast, step: Option<u64>) {
        if let Some(step) = step {
            toast.set_button_label(Some("Undo"));
            let me = self.clone();
            toast.connect_button_clicked(move |_| me.undo_step(step));
        }
    }

    /// Edit one task. One given other dates or flagged otherwise stays in
    /// the list until the user leaves the view, even if it no longer fits it.
    pub fn edit_task(self: &Rc<Self>, id: Uuid, edit: impl FnOnce(&mut Task)) {
        let dates = |m: &Model| {
            m.snap
                .task(id)
                .map(|t| (t.start_date, t.due_date, t.flagged))
        };
        self.act(|m| {
            let before = dates(m);
            let edited = m.edit_task(id, edit);
            if dates(m) != before {
                self.kept_in_view.borrow_mut().insert(id);
            }
            edited
        });
    }

    /// Keep these tasks listed until the user leaves the view, whatever
    /// the edit about to be made to them.
    pub fn keep_in_view(&self, ids: impl IntoIterator<Item = Uuid>) {
        self.kept_in_view.borrow_mut().extend(ids);
    }

    fn changed(self: &Rc<Self>) {
        self.refresh();
        self.schedule_sync(SYNC_AFTER_CHANGE);
    }

    pub fn toggle_complete(self: &Rc<Self>, id: Uuid) {
        let status = self.model.borrow().snap.task(id).map(|t| t.status);
        match status {
            Some(TaskStatus::Completed) => {
                self.act(|m| m.uncomplete(id));
            }
            Some(TaskStatus::Active) => {
                self.kept_in_view.borrow_mut().insert(id);
                if let Some(Outcome::NeedsConfirmation { remaining_children }) =
                    self.act(|m| m.complete(id, false))
                {
                    self.confirm_complete_all(id, remaining_children);
                }
            }
            _ => self.refresh(),
        }
    }

    fn confirm_complete_all(self: &Rc<Self>, id: Uuid, remaining: usize) {
        let body = if remaining == 1 {
            "1 subtask is not done yet. Complete it too?".to_string()
        } else {
            format!("{remaining} subtasks are not done yet. Complete them too?")
        };
        let dialog = adw::AlertDialog::new(Some("Complete all?"), Some(&body));
        dialog.add_response("cancel", "Cancel");
        dialog.add_response("all", "Complete All");
        dialog.set_response_appearance("all", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("all"));
        dialog.set_close_response("cancel");
        let me = self.clone();
        dialog.connect_response(None, move |_, response| {
            if response == "all" {
                me.act(|m| m.complete(id, true));
            } else {
                me.refresh(); // put the check box back
            }
        });
        dialog.present(Some(&self.ui.window));
    }

    /// Delete a task; a project only after asking.
    pub fn delete_task(self: &Rc<Self>, id: Uuid) {
        if self.any_project(&[id]) {
            self.confirm_delete_projects(vec![id]);
        } else {
            self.delete_task_now(id);
        }
    }

    /// Whether any of these tasks is a project.
    fn any_project(&self, ids: &[Uuid]) -> bool {
        let m = self.model.borrow();
        ids.iter()
            .any(|&id| m.snap.task(id).is_some_and(Task::is_project))
    }

    /// Ask before deleting projects: everything in them goes along.
    fn confirm_delete_projects(self: &Rc<Self>, ids: Vec<Uuid>) {
        let (heading, inside) = {
            let m = self.model.borrow();
            let heading = match ids.as_slice() {
                [one] => {
                    let name = m.snap.task(*one).map_or("", |t| t.title.as_str());
                    format!("Delete project “{name}”?")
                }
                _ => format!("Delete {} projects?", ids.len()),
            };
            (heading, m.count_inside(&ids))
        };
        let kept = "You can undo this, or restore it from Recently deleted for 30 days.";
        let body = match inside {
            0 => format!("There are no actions in it. {kept}"),
            1 => format!("The 1 action in it is deleted too. {kept}"),
            n => format!("The {n} actions in it are deleted too. {kept}"),
        };
        let dialog = adw::AlertDialog::new(Some(&heading), Some(&body));
        dialog.add_response("cancel", "Cancel");
        dialog.add_response("delete", "Delete");
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let me = self.clone();
        dialog.connect_response(None, move |_, response| {
            if response == "delete" {
                match ids.as_slice() {
                    [one] => me.delete_task_now(*one),
                    _ => me.delete_tasks_now(&ids),
                }
            }
        });
        dialog.present(Some(&self.ui.window));
    }

    fn delete_task_now(self: &Rc<Self>, id: Uuid) {
        let title = self
            .model
            .borrow()
            .snap
            .task(id)
            .map(|t| t.title.clone())
            .unwrap_or_default();
        let Some((_, step)) = self.act_step(|m| m.delete(id)) else {
            return;
        };
        let toast = adw::Toast::new(&glib::markup_escape_text(&format!("Deleted “{title}”")));
        self.offer_undo(&toast, step);
        self.ui.toasts.add_toast(toast);
    }

    /// Delete a folder, unless there are projects in it. Folders in it move
    /// up one level.
    pub fn delete_folder(self: &Rc<Self>, id: Uuid) {
        let (name, (open, done)) = {
            let m = self.model.borrow();
            let Some(f) = m.snap.folder(id) else { return };
            (f.name.clone(), m.projects_inside(id))
        };
        if open + done > 0 {
            let count = match open + done {
                1 => "There is still 1 project in it".to_string(),
                n => format!("There are still {n} projects in it"),
            };
            // The column does not list those, so say that they are there.
            let hidden = match done {
                0 => String::new(),
                n => format!(" ({n} completed or dropped; show them with the view options)"),
            };
            let dialog = adw::AlertDialog::new(
                Some(&format!("Cannot delete folder “{name}”")),
                Some(&format!(
                    "{count}{hidden}. Move or delete what is in the folder first."
                )),
            );
            dialog.add_response("ok", "OK");
            dialog.present(Some(&self.ui.window));
            return;
        }
        self.inspector.discard_text();
        let Some((_, step)) = self.act_step(|m| m.delete_folder(id)) else {
            return;
        };
        let toast = adw::Toast::new(&glib::markup_escape_text(&format!(
            "Deleted folder “{name}”"
        )));
        self.offer_undo(&toast, step);
        self.ui.toasts.add_toast(toast);
    }

    /// Delete a tag after asking: it comes off its tasks, and tags are not
    /// kept in Recently deleted.
    pub fn delete_tag(self: &Rc<Self>, id: Uuid) {
        let (name, uses) = {
            let m = self.model.borrow();
            let Some(t) = m.snap.tag(id) else { return };
            let uses = m
                .snap
                .task_tags
                .values()
                .filter(|l| !l.deleted && l.tag_id == id && m.snap.task(l.task_id).is_some())
                .count();
            (t.name.clone(), uses)
        };
        let body = match uses {
            0 => "No task has this tag.".to_string(),
            1 => "It comes off 1 task. The task stays.".to_string(),
            n => format!("It comes off {n} tasks. The tasks stay."),
        };
        let dialog = adw::AlertDialog::new(Some(&format!("Delete tag “{name}”?")), Some(&body));
        dialog.add_response("cancel", "Cancel");
        dialog.add_response("delete", "Delete");
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let me = self.clone();
        dialog.connect_response(None, move |_, response| {
            if response == "delete" {
                me.inspector.discard_text();
                me.act(|m| m.delete_tag(id));
            }
        });
        dialog.present(Some(&self.ui.window));
    }

    fn selected_task(&self) -> Option<Uuid> {
        match self.inspector.current() {
            Some(Selection::Task(id)) => Some(id),
            _ => None,
        }
    }

    /// Where a new task goes from the current view and selection, whether it
    /// is flagged, and its tags.
    fn place_for_new(&self) -> (Place, bool, Vec<Uuid>) {
        let (place, flagged) = self.place_and_flag();
        (place, flagged, self.tag_for_new().into_iter().collect())
    }

    /// In Tags, the selected tag or the tag the selected task is listed under.
    fn tag_for_new(&self) -> Option<Uuid> {
        if self.nav.get() != Nav::Perspective(Perspective::Tags) {
            return None;
        }
        let rows = self.rows.borrow();
        let i = self.selected_index() as usize;
        let depth = match rows.get(i)? {
            RowData::Tag { id, .. } => return Some(*id),
            RowData::Task(t) => t.depth,
            _ => return None,
        };
        rows[..i].iter().rev().find_map(|r| match r {
            RowData::Tag { id, depth: d, .. } if *d < depth => Some(*id),
            _ => None,
        })
    }

    fn place_and_flag(&self) -> (Place, bool) {
        let (place, flagged) = self.place_and_flag_unfocused();
        // Focused on a project: new tasks go there, not to the Inbox, so they
        // stay in sight. The Inbox itself still takes them.
        match (place, self.focus_in(self.nav.get())) {
            (Place::Inbox, Some(Focus::Project(p))) => (Place::Under(p), flagged),
            _ => (place, flagged),
        }
    }

    fn place_and_flag_unfocused(&self) -> (Place, bool) {
        match self.nav.get() {
            Nav::Perspective(Perspective::Projects) => {
                let m = self.model.borrow();
                let project = self.selected_task().and_then(|id| {
                    let s = m.computed.get(id)?;
                    if s.kind == Kind::Project {
                        Some(id)
                    } else {
                        s.project_id
                    }
                });
                let project = project.or_else(|| self.scoped_project());
                (project.map_or(Place::Inbox, Place::Under), false)
            }
            Nav::Perspective(Perspective::Flagged) => (Place::Inbox, true),
            _ => (Place::Inbox, false),
        }
    }

    /// Indent (`true`) or outdent the selected action.
    fn shift_selected(self: &Rc<Self>, indent: bool) {
        let Some(id) = self.selected_task() else {
            return;
        };
        let parent = self.model.borrow().snap.task(id).and_then(|t| t.parent_id);
        let moved = self.act(|m| if indent { m.indent(id) } else { m.outdent(id) });
        if moved == Some(true) {
            // The new parent shows its steps.
            if indent && let Some(p) = self.model.borrow().snap.task(id).and_then(|t| t.parent_id) {
                self.collapsed.borrow_mut().remove(&p);
            }
            let _ = parent;
            self.refresh();
            self.select(Selection::Task(id));
        }
    }

    /// Move an item from a drag and drop, or a menu.
    pub fn move_item(self: &Rc<Self>, what: Item, spot: Spot) {
        let Some((true, step)) = self.act_step(|m| m.move_item(what, spot)) else {
            return;
        };
        if let Spot::Into(Item::Task(p) | Item::Folder(p)) = spot {
            self.collapsed.borrow_mut().remove(&p);
            self.refresh();
        }
        self.select(match what {
            Item::Task(id) => Selection::Task(id),
            Item::Folder(id) => Selection::Folder(id),
            Item::Tag(id) => Selection::Tag(id),
        });
        self.toast_moved(what, step);
    }

    /// "Moved …", with Undo.
    fn toast_moved(self: &Rc<Self>, what: Item, step: Option<u64>) {
        let name = {
            let m = self.model.borrow();
            match what {
                Item::Task(id) => m.snap.task(id).map(|t| t.title.clone()),
                Item::Folder(id) => m.snap.folder(id).map(|f| f.name.clone()),
                Item::Tag(_) => None,
            }
            .unwrap_or_default()
        };
        let toast = adw::Toast::new(&glib::markup_escape_text(&format!("Moved “{name}”")));
        self.offer_undo(&toast, step);
        self.ui.toasts.add_toast(toast);
    }

    fn ask_name(self: &Rc<Self>, heading: &str, then: impl Fn(&Rc<Self>, String) + 'static) {
        let dialog = adw::AlertDialog::new(Some(heading), None);
        let entry = gtk::Entry::builder().activates_default(true).build();
        dialog.set_extra_child(Some(&entry));
        dialog.add_response("cancel", "Cancel");
        dialog.add_response("ok", "Create");
        dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("ok"));
        dialog.set_close_response("cancel");
        let me = self.clone();
        let field = entry.clone();
        dialog.connect_response(None, move |_, response| {
            let name = field.text().trim().to_string();
            if response == "ok" && !name.is_empty() {
                then(&me, name);
            }
        });
        dialog.present(Some(&self.ui.window));
        entry.grab_focus();
    }

    fn selected_folder(&self) -> Option<Uuid> {
        match self.inspector.current() {
            Some(Selection::Folder(id)) => Some(id),
            Some(Selection::Tag(_)) => None,
            Some(Selection::Task(id)) => {
                let m = self.model.borrow();
                let s = m.computed.get(id)?;
                let project = if s.kind == Kind::Project {
                    Some(id)
                } else {
                    s.project_id
                };
                project
                    .and_then(|p| m.snap.task(p))
                    .and_then(|p| p.folder_id)
            }
            None => None,
        }
    }

    /// A new project, in the selected folder or the one picked beside
    /// Projects; it is then picked there, ready for its first actions.
    fn new_project(self: &Rc<Self>) {
        let folder = self.selected_folder().or_else(|| self.scoped_folder());
        self.ask_name("New project", move |me, name| {
            me.go(Nav::Perspective(Perspective::Projects));
            if let Some(id) = me.act(|m| m.add_project(&name, folder)) {
                me.pick_in_column(Focus::Project(id));
                me.select(Selection::Task(id));
            }
        });
    }

    fn new_folder(self: &Rc<Self>) {
        let parent = self.selected_folder().or_else(|| self.scoped_folder());
        self.ask_name("New folder", move |me, name| {
            me.go(Nav::Perspective(Perspective::Projects));
            if let Some(id) = me.act(|m| m.add_folder(&name, parent)) {
                me.pick_in_column(Focus::Folder(id));
                me.select(Selection::Folder(id));
            }
        });
    }

    fn new_tag(self: &Rc<Self>) {
        let parent = match self.inspector.current() {
            Some(Selection::Tag(id)) => Some(id),
            _ => None,
        };
        self.ask_name("New tag", move |me, name| {
            me.go(Nav::Perspective(Perspective::Tags));
            if let Some(id) = me.act(|m| m.add_tag(&name, parent)) {
                me.select(Selection::Tag(id));
            }
        });
    }

    // -----------------------------------------------------------------------
    // Drawing

    /// A perspective as the list shows it: toggles, the quick filter,
    /// Focus, then the folder or project picked beside Projects.
    /// The perspective as listed, still listing `kept` when given.
    fn view_of(&self, m: &Model, p: Perspective, kept: Option<&HashSet<Uuid>>) -> View {
        let view = match kept {
            Some(kept) => m.view_keeping(p, self.toggles_for(p), kept),
            None => m.view(p, self.toggles_for(p)),
        };
        let mut view = m.narrow(view, &self.filter.borrow());
        if let Some(f) = self.focus_in(Nav::Perspective(p)) {
            view = m.focus(view, f);
        }
        // The folder or project picked in the column beside Projects; with
        // none picked the list is empty.
        if p == Perspective::Projects {
            match self.project_scope.get() {
                Some(s) => view = m.focus(view, s),
                None => return View::default(),
            }
        }
        view
    }

    /// The perspective with the tasks kept in view where they were shown,
    /// even those that no longer belong in it (moved to another project, for
    /// one), and the tasks that will go when the user leaves the view.
    fn view_keeping_in_place(&self, m: &Model, p: Perspective) -> (View, HashSet<Uuid>) {
        let kept = self.kept_in_view.borrow();
        let mut view = self.view_of(m, p, Some(&kept));
        let mut leaving = HashSet::new();
        if !kept.is_empty() {
            let shown = self.shown_view.borrow();
            view = views::hold(&shown, view, |id| {
                kept.contains(&id) && m.snap.task(id).is_some()
            });
            let plain: HashSet<Item> = self.view_of(m, p, None).rows().map(|r| r.item).collect();
            leaving = view
                .rows()
                .filter(|r| !plain.contains(&r.item))
                .filter_map(|r| match r.item {
                    Item::Task(id) => Some(id),
                    _ => None,
                })
                .collect();
        }
        self.shown_view.replace(view.clone());
        (view, leaving)
    }

    /// The focus where it applies: not in the Inbox (its items are in no
    /// project) or Recently deleted. Search looks everywhere.
    fn focus_in(&self, nav: Nav) -> Option<Focus> {
        match nav {
            Nav::Perspective(Perspective::Inbox) | Nav::RecentlyDeleted => None,
            Nav::Perspective(_) if !self.search.borrow().trim().is_empty() => None,
            Nav::Perspective(_) => self.focus.get(),
        }
    }

    /// The focused folder or project, for the inspector's Focus buttons.
    pub fn focus_id(&self) -> Option<Uuid> {
        self.focus.get().map(Focus::id)
    }

    /// What Focus would narrow to from the selection: a folder, a project,
    /// or the project of the selected action. In Projects with nothing
    /// selected in the list: what is picked in the column.
    fn focus_target(&self) -> Option<Focus> {
        let m = self.model.borrow();
        let Some(current) = self.inspector.current() else {
            let projects = self.nav.get() == Nav::Perspective(Perspective::Projects);
            return self.project_scope.get().filter(|_| projects);
        };
        match current {
            Selection::Folder(id) => Focus::of(&m.snap, id),
            Selection::Task(id) => {
                let s = m.computed.get(id)?;
                let project = if s.kind == Kind::Project {
                    id
                } else {
                    s.project_id?
                };
                Focus::of(&m.snap, project)
            }
            Selection::Tag(_) => None,
        }
    }

    /// Focus on the selection, or unfocus when it is already the focus.
    fn toggle_focus(self: &Rc<Self>) {
        match self.focus_target() {
            Some(t) if self.focus.get() != Some(t) => self.set_focus(Some(t)),
            _ if self.focus.get().is_some() => self.set_focus(None),
            _ => self.toast("Select a project or folder to focus on it"),
        }
    }

    /// The Focus button: unfocus while there is a focus, or focus on the
    /// selection.
    fn focus_button_clicked(self: &Rc<Self>) {
        if self.focus.get().is_some() {
            self.set_focus(None);
        } else {
            self.toggle_focus();
            // Lit only when there was something to focus on.
            self.update_focus_ui(self.nav.get());
        }
    }

    pub(crate) fn set_focus(self: &Rc<Self>, focus: Option<Focus>) {
        self.focus.set(focus);
        self.save_view_state(|s| viewstate::save_focus(s, focus.map(Focus::id)));
        self.refresh();
    }

    /// Save device view state. Failing to is not worth interrupting for.
    fn save_view_state(&self, f: impl FnOnce(&Store) -> Result<(), focusflow_store::StoreError>) {
        if let Err(e) = f(self.model.borrow().store()) {
            eprintln!("focusflow: cannot save the view state: {e}");
        }
    }

    fn save_filter(&self) {
        let filter = self.filter.borrow().clone();
        self.save_view_state(|s| viewstate::save_filter(s, &filter));
    }

    /// The Focus banner: what is focused, and whether this view uses it.
    /// A focus whose folder or project is gone ends.
    fn update_focus_ui(&self, nav: Nav) {
        let gone = {
            let m = self.model.borrow();
            self.focus.get().filter(|f| !f.exists(&m.snap))
        };
        if gone.is_some() {
            self.focus.set(None);
            self.save_view_state(|s| viewstate::save_focus(s, None));
        }
        let button = &self.ui.focus_button;
        button.set_active(self.focus.get().is_some());
        button.set_tooltip_text(Some(if self.focus.get().is_some() {
            "Unfocus: show everything again (Ctrl+Shift+F)"
        } else {
            "Focus: show only the selected project or folder (Ctrl+Shift+F)"
        }));
        let Some(focus) = self.focus.get() else {
            self.ui.focus_banner.set_revealed(false);
            return;
        };
        let name = {
            let m = self.model.borrow();
            match focus {
                Focus::Folder(id) => m.snap.folder(id).map(|f| f.name.clone()),
                Focus::Project(id) => m.snap.task(id).map(|t| t.title.clone()),
            }
            .unwrap_or_default()
        };
        let note = match nav {
            _ if self.focus_in(nav).is_some() => "",
            Nav::Perspective(Perspective::Inbox) => " · the Inbox shows everything",
            Nav::RecentlyDeleted => " · not used here",
            Nav::Perspective(_) => " · search looks everywhere",
        };
        self.ui
            .focus_banner
            .set_title(&glib::markup_escape_text(&format!("Focus: {name}{note}")));
        self.ui.focus_banner.set_revealed(true);
    }

    fn toggles_for(&self, p: Perspective) -> Toggles {
        // What the user chose for this perspective, kept until changed.
        self.toggles
            .borrow()
            .get(&p)
            .copied()
            .unwrap_or(Toggles::STARTING)
    }

    fn go(self: &Rc<Self>, nav: Nav) {
        if let Some(i) = NAV.iter().position(|(n, ..)| *n == nav)
            && let Some(row) = self.ui.nav_list.row_at_index(i as i32)
        {
            self.ui.nav_list.select_row(Some(&row));
        }
        // Picking the perspective already shown still ends a search.
        self.nav_changed(nav);
    }

    /// Ctrl+F: open the search bar, or go back to its text.
    fn open_search(&self) {
        if self.ui.window.visible_dialog().is_some() {
            return;
        }
        self.ui.search_bar.set_search_mode(true);
        self.ui.search_entry.grab_focus();
        self.ui.search_entry.select_region(0, -1);
    }

    /// Close the search bar and drop its query. Returns whether there was a
    /// search to close.
    fn close_search(&self) -> bool {
        let open = self.ui.search_bar.is_search_mode() || !self.search.borrow().is_empty();
        if open {
            self.search.replace(String::new());
            self.ui.search_bar.set_search_mode(false);
        }
        open
    }

    fn nav_changed(self: &Rc<Self>, nav: Nav) {
        // Going to a perspective leaves the search for it.
        let searched = self.close_search();
        if self.nav.get() == nav {
            if searched {
                self.refresh();
            }
            return;
        }
        self.nav.set(nav);
        self.draft.take();
        self.kept_in_view.borrow_mut().clear();
        self.shown_view.take();
        // Projects opens empty, until a folder or project is picked beside it.
        if nav == Nav::Perspective(Perspective::Projects) {
            self.project_scope.set(None);
        }
        fill_add_menu(&self.ui.add_menu, nav);
        // The inspector follows the list: close it when the selected item is
        // not in the new perspective.
        if let Some(sel) = self.inspector.current()
            && self.index_of_in(sel, nav).is_none()
        {
            self.inspector.load(self, None);
        }
        self.refresh();
        if self.ui.list_store.n_items() > 0 {
            self.ui
                .list_view
                .scroll_to(0, gtk::ListScrollFlags::NONE, None);
        }
    }

    /// Redraw the list, the counts and the inspector from the model.
    pub fn refresh(self: &Rc<Self>) {
        let nav = self.nav.get();
        let query = self.search.borrow().clone();
        let searching = !query.trim().is_empty();
        self.update_project_column(nav, searching);
        // The folder or project picked beside Projects stays open.
        let scope = match nav {
            Nav::Perspective(Perspective::Projects) if !searching => self.project_scope.get(),
            _ => None,
        };
        let (rows, title) = {
            let m = self.model.borrow();
            let mut collapsed = self.collapsed.borrow().clone();
            if let Some(s) = scope {
                collapsed.remove(&s.id());
            }
            if searching {
                (
                    rows::rows_for(&m, &m.search(&query), &collapsed, false),
                    "Search".to_string(),
                )
            } else {
                match nav {
                    Nav::Perspective(p) => {
                        let (view, leaving) = self.view_keeping_in_place(&m, p);
                        let mut rows = rows::rows_for(
                            &m,
                            &view,
                            &collapsed,
                            matches!(p, Perspective::Projects | Perspective::Inbox),
                        );
                        for r in &mut rows {
                            if let RowData::Task(t) = r {
                                // A checked-off row already shows it is done.
                                t.leaving = leaving.contains(&t.id) && !t.completed && !t.dropped;
                            }
                        }
                        (
                            match scope {
                                Some(s) => self.rows_in_scope(rows, s),
                                None => rows,
                            },
                            match p {
                                Perspective::Projects => self.project_scope_title(),
                                _ => None,
                            }
                            .or_else(|| {
                                NAV.iter()
                                    .find(|(n, ..)| *n == nav)
                                    .map(|(_, t, ..)| t.to_string())
                            })
                            .unwrap_or_default(),
                        )
                    }
                    Nav::RecentlyDeleted => (
                        rows::deleted_rows(&m.recently_deleted().unwrap_or_default()),
                        "Recently deleted".to_string(),
                    ),
                }
            }
        };
        self.update_focus_ui(nav);
        let filtered =
            !searching && nav != Nav::RecentlyDeleted && !self.filter.borrow().is_empty();
        let focused = self.focus_in(nav).is_some();
        let count = match rows.iter().filter(|r| r.task_id().is_some()).count() {
            0 => None,
            1 => Some("1 item".to_string()),
            n => Some(format!("{n} items")),
        };
        let subtitle: Vec<String> = [
            focused.then(|| "Focused".to_string()),
            filtered.then(|| "Filtered".to_string()),
            count,
        ]
        .into_iter()
        .flatten()
        .collect();
        self.ui.title.set_title(&title);
        self.ui.title.set_subtitle(&subtitle.join(" · "));
        self.update_filter_ui(nav, searching);
        self.update_toggles_ui(nav, searching);
        self.update_counts();
        let rows = self.with_draft(rows);
        self.set_rows(rows);

        let empty = self.rows.borrow().is_empty();
        self.ui
            .list_stack
            .set_visible_child_name(if empty { "empty" } else { "list" });
        if empty {
            let (t, d) = if let Some(s) = scope {
                match s {
                    Focus::Project(_) => ("No actions yet", "Press n or + to add one."),
                    Focus::Folder(_) => ("Empty folder", "Add a project with New Project below."),
                }
            } else if searching {
                ("No matches", "Nothing has that in its title or note.")
            } else if nav == Nav::Perspective(Perspective::Projects) {
                (
                    "Pick a project",
                    "Choose a folder or project in the column to see what is in it.",
                )
            } else if filtered {
                (
                    "Nothing matches the filter",
                    "Clear the filter to see everything.",
                )
            } else if focused {
                ("Nothing here in the focus", "Unfocus to see everything.")
            } else {
                match nav {
                    Nav::Perspective(Perspective::Inbox) => {
                        ("Inbox is empty", "Press n or + to add a task.")
                    }
                    Nav::RecentlyDeleted => {
                        ("Nothing deleted", "Deleted tasks stay here for 30 days.")
                    }
                    Nav::Perspective(Perspective::Tags) => (
                        "No tags yet",
                        "Create one with New Tag, or from a task's Tags in the inspector.",
                    ),
                    _ => ("Nothing here", "Use the view options to show more."),
                }
            };
            self.ui.empty.set_title(t);
            self.ui.empty.set_description(Some(d));
        }

        // Keep the selection on the same items, or close the inspector.
        self.keep_selection();
    }

    fn exists(&self, sel: Selection) -> bool {
        let m = self.model.borrow();
        match sel {
            Selection::Task(id) => m.snap.task(id).is_some(),
            Selection::Folder(id) => m.snap.folder(id).is_some(),
            Selection::Tag(id) => m.snap.tag(id).is_some(),
        }
    }

    /// Where `sel` would be in `nav`'s list, without drawing it.
    fn index_of_in(&self, sel: Selection, nav: Nav) -> Option<usize> {
        let Nav::Perspective(p) = nav else {
            return None;
        };
        let m = self.model.borrow();
        let view = self.view_of(&m, p, Some(&self.kept_in_view.borrow()));
        view.rows().position(|r| match (r.item, sel) {
            (Item::Task(a), Selection::Task(b))
            | (Item::Folder(a), Selection::Folder(b))
            | (Item::Tag(a), Selection::Tag(b)) => a == b,
            _ => false,
        })
    }

    fn index_of(&self, sel: Selection) -> Option<usize> {
        self.rows.borrow().iter().position(|r| match (r, sel) {
            (RowData::Task(t), Selection::Task(id)) => t.id == id,
            (RowData::Folder { id: f, .. }, Selection::Folder(id))
            | (RowData::Tag { id: f, .. }, Selection::Tag(id)) => *f == id,
            _ => false,
        })
    }

    /// Bring the list to `new`, so that it keeps its scroll position and
    /// focus: an item still in its place is drawn again in the row it has,
    /// and only rows that come or go are put in or taken out.
    fn set_rows(self: &Rc<Self>, new: Vec<RowData>) {
        let old = self.rows.replace(new);
        let new = self.rows.borrow().clone();
        let prefix = old
            .iter()
            .zip(new.iter())
            .take_while(|(a, b)| same_row(a, b))
            .count();
        let max_suffix = old.len().min(new.len()) - prefix;
        let suffix = old
            .iter()
            .rev()
            .zip(new.iter().rev())
            .take(max_suffix)
            .take_while(|(a, b)| same_row(a, b))
            .count();
        let removed = old.len() - prefix - suffix;
        let added: Vec<glib::BoxedAnyObject> = new[prefix..new.len() - suffix]
            .iter()
            .map(|r| glib::BoxedAnyObject::new(r.clone()))
            .collect();
        if removed > 0 || !added.is_empty() {
            self.splice_rows(&old, &new, prefix, removed, &added);
        }
        let tail = new.len() - suffix;
        let changed: Vec<usize> = (0..prefix)
            .filter(|&i| old[i] != new[i])
            .chain((tail..new.len()).filter(|&i| old[i + old.len() - new.len()] != new[i]))
            .collect();
        self.redraw_rows(&new, &changed);
    }

    fn splice_rows(
        &self,
        old: &[RowData],
        new: &[RowData],
        at: usize,
        removed: usize,
        added: &[glib::BoxedAnyObject],
    ) {
        // A row taken out while it has the focus hands it to the first row,
        // and the list scrolls there. So take the focus off it first, and
        // give it to the row that comes in its place.
        let focused = self
            .focused_row()
            .filter(|f| (at..at + removed).contains(&f.index));
        let back_to = focused.and_then(|f| {
            if matches!(old[f.index], RowData::Draft { .. }) {
                return None; // its entry takes the focus by itself
            }
            gtk::prelude::GtkWindowExt::set_focus(&self.ui.window, None::<&gtk::Widget>);
            let drafting = new.iter().any(|r| matches!(r, RowData::Draft { .. }));
            // Focusing a row scrolls to it: not when it was out of sight.
            if !f.in_sight || drafting {
                return None;
            }
            // The same item; when it is gone, the row now in its place.
            new.iter()
                .position(|r| same_row(r, &old[f.index]))
                .or_else(|| new.len().checked_sub(1).map(|last| f.index.min(last)))
        });
        self.refreshing.set(true);
        self.ui.list_store.splice(at as u32, removed as u32, added);
        self.refreshing.set(false);
        if let Some(i) = back_to {
            self.ui
                .list_view
                .scroll_to(i as u32, gtk::ListScrollFlags::FOCUS, None);
        }
    }

    /// Draw these rows again where they are.
    fn redraw_rows(self: &Rc<Self>, new: &[RowData], changed: &[usize]) {
        if changed.is_empty() {
            return;
        }
        for &i in changed {
            if let Some(obj) = self
                .ui
                .list_store
                .item(i as u32)
                .and_downcast::<glib::BoxedAnyObject>()
            {
                obj.replace(new[i].clone());
            }
        }
        // What has the focus inside such a row goes away: the row itself
        // takes it, or nothing when that would scroll to it.
        if let Some(f) = self.focused_row()
            && !f.itself
            && changed.contains(&f.index)
        {
            if f.in_sight {
                f.row.grab_focus();
            } else {
                gtk::prelude::GtkWindowExt::set_focus(&self.ui.window, None::<&gtk::Widget>);
            }
        }
        // Rows out of sight have no widget; they are drawn when they get one.
        for item in self.list_items() {
            if item.child().is_some() && changed.contains(&(item.position() as usize)) {
                self.draw_row(&item);
            }
        }
    }

    /// Put the widget for its row in a list item.
    fn draw_row(self: &Rc<Self>, item: &gtk::ListItem) {
        let Some(obj) = item.item().and_downcast::<glib::BoxedAnyObject>() else {
            return;
        };
        let row = obj.borrow::<RowData>();
        item.set_selectable(!matches!(*row, RowData::Header(_) | RowData::Draft { .. }));
        item.set_activatable(false);
        let weak = Rc::downgrade(self);
        let act: Rc<dyn Fn(RowAction)> = Rc::new(move |a| {
            if let Some(me) = weak.upgrade() {
                // Run after the click handler returns: the action rebuilds
                // the row that holds the button.
                glib::idle_add_local_once(move || me.row_action(a));
            }
        });
        let widget = rows::make_widget(&row, act, item, &self.ui.open_gate);
        // In a box as wide as the list: the row's indent is its margin,
        // and a drop is also caught over the indent, where the pointer
        // goes to take a row out of a group.
        widget.set_hexpand(true);
        let holder = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        holder.append(&widget);
        if matches!(*row, RowData::Draft { .. }) {
            self.attach_draft(&widget);
        }
        rowctl::attach(self, holder.upcast_ref(), item, &row);
        item.set_child(Some(&holder));
    }

    /// The list items GTK has made so far.
    fn list_items(&self) -> Vec<gtk::ListItem> {
        let items = self.ui.list_items.borrow();
        items.iter().filter_map(|i| i.upgrade()).collect()
    }

    /// The row of the list that has the focus, or holds what has it.
    fn focused_row(&self) -> Option<FocusedRow> {
        let focus = gtk::prelude::GtkWindowExt::focus(&self.ui.window)?;
        if !focus.is_ancestor(&self.ui.list_view) {
            return None;
        }
        self.list_items().into_iter().find_map(|item| {
            let row = item.child()?.parent()?;
            let itself = row == focus;
            if !itself && !focus.is_ancestor(&row) {
                return None;
            }
            let bounds = row.compute_bounds(&self.ui.list_scroll)?;
            let height = self.ui.list_scroll.height() as f32;
            Some(FocusedRow {
                index: item.position() as usize,
                in_sight: bounds.y() + bounds.height() > 0.0 && bounds.y() < height,
                itself,
                row,
            })
        })
    }

    fn update_counts(&self) {
        let m = self.model.borrow();
        for (i, (nav, ..)) in NAV.iter().enumerate() {
            let n = match nav {
                Nav::Perspective(
                    p @ (Perspective::Inbox | Perspective::Flagged | Perspective::Forecast),
                ) => {
                    let mut view = m.view(*p, Toggles::default());
                    if let Some(f) = self.focus_in(*nav) {
                        view = m.focus(view, f);
                    }
                    let sections = if *p == Perspective::Forecast {
                        // Overdue and Today: what needs attention now.
                        view.sections
                            .into_iter()
                            .take_while(|s| {
                                matches!(
                                    s.group,
                                    Some(
                                        focusflow_core::views::Group::Overdue
                                            | focusflow_core::views::Group::Today
                                    )
                                )
                            })
                            .collect()
                    } else {
                        view.sections
                    };
                    sections
                        .iter()
                        .flat_map(|s| s.rows.iter())
                        .filter(|r| r.depth == 0)
                        .count()
                }
                _ => 0,
            };
            let label = &self.ui.nav_counts[i];
            label.set_label(&n.to_string());
            label.set_visible(n > 0);
        }
    }

    fn update_toggles_ui(&self, nav: Nav, searching: bool) {
        let offered = match nav {
            Nav::Perspective(p) if !searching => p.offers(),
            _ => Default::default(),
        };
        let any = offered.deferred || offered.completed || offered.waiting;
        self.ui.toggles_button.set_sensitive(any);
        let current = match nav {
            Nav::Perspective(p) => self.toggles_for(p).within(offered),
            Nav::RecentlyDeleted => Toggles::default(),
        };
        self.refreshing.set(true);
        let deferred = match current.deferred {
            DeferredShow::Hide => 0,
            DeferredShow::Soon => 1,
            DeferredShow::All => 2,
        };
        let completed = match current.completed {
            DoneShow::Hide => 0,
            DoneShow::Recent => 1,
            DoneShow::All => 2,
        };
        let waiting = match current.waiting {
            WaitingShow::Hide => 0,
            WaitingShow::Show => 1,
            WaitingShow::Only => 2,
        };
        for (group, at, offered) in [
            (&self.ui.show_deferred, deferred, offered.deferred),
            (&self.ui.show_completed, completed, offered.completed),
            (&self.ui.show_waiting, waiting, offered.waiting),
        ] {
            if group.active() != at {
                group.set_active(at);
            }
            group.set_sensitive(offered);
        }
        self.refreshing.set(false);
    }

    fn toggles_changed(self: &Rc<Self>) {
        if self.refreshing.get() {
            return;
        }
        if let Nav::Perspective(p) = self.nav.get() {
            let t = Toggles {
                deferred: match self.ui.show_deferred.active() {
                    1 => DeferredShow::Soon,
                    2 => DeferredShow::All,
                    _ => DeferredShow::Hide,
                },
                completed: match self.ui.show_completed.active() {
                    1 => DoneShow::Recent,
                    2 => DoneShow::All,
                    _ => DoneShow::Hide,
                },
                waiting: match self.ui.show_waiting.active() {
                    1 => WaitingShow::Show,
                    2 => WaitingShow::Only,
                    _ => WaitingShow::Hide,
                },
            };
            self.toggles.borrow_mut().insert(p, t);
            self.save_view_state(|s| viewstate::save_toggles(s, p, t));
            self.refresh();
        }
    }

    /// The filter button: off where it does not apply, highlighted when set.
    /// Tags deleted since are dropped from the filter.
    fn update_filter_ui(&self, nav: Nav, searching: bool) {
        let dropped = {
            let m = self.model.borrow();
            let mut f = self.filter.borrow_mut();
            let before = f.tags.len();
            f.tags.retain(|t| m.snap.tag(*t).is_some());
            f.tags.len() != before
        };
        if dropped {
            self.save_filter();
        }
        let applies = !searching && nav != Nav::RecentlyDeleted;
        self.ui.filter_button.set_sensitive(applies);
        let on = !self.filter.borrow().is_empty();
        if on {
            self.ui.filter_button.add_css_class("suggested-action");
        } else {
            self.ui.filter_button.remove_css_class("suggested-action");
        }
        self.ui.filter_clear.set_sensitive(on);
    }

    /// Fill the filter popover from the model and the current filter.
    fn fill_filter(self: &Rc<Self>) {
        let filter = self.filter.borrow().clone();
        self.refreshing.set(true);
        self.ui.filter_energy.set_selected(match filter.energy {
            None => 0,
            Some(EnergyFilter::NotSet) => 1,
            Some(EnergyFilter::Is(Energy::Low)) => 2,
            Some(EnergyFilter::Is(Energy::Medium)) => 3,
            Some(EnergyFilter::Is(Energy::High)) => 4,
        });
        self.refreshing.set(false);
        let tags_box = &self.ui.filter_tags;
        while let Some(c) = tags_box.first_child() {
            tags_box.remove(&c);
        }
        let tags = self.model.borrow().tags();
        if tags.is_empty() {
            let l = gtk::Label::new(Some("No tags yet"));
            l.add_css_class("dim-label");
            l.set_xalign(0.0);
            tags_box.append(&l);
        }
        for (id, name, depth) in tags {
            let check = gtk::CheckButton::with_label(&name);
            check.set_margin_start(20 * depth as i32);
            check.set_active(filter.tags.contains(&id));
            let weak = Rc::downgrade(self);
            check.connect_toggled(move |c| {
                let Some(me) = weak.upgrade() else { return };
                {
                    let mut f = me.filter.borrow_mut();
                    f.tags.retain(|t| *t != id);
                    if c.is_active() {
                        f.tags.push(id);
                    }
                }
                me.save_filter();
                me.refresh();
            });
            tags_box.append(&check);
        }
    }

    fn filter_energy_changed(self: &Rc<Self>) {
        if self.refreshing.get() {
            return;
        }
        self.filter.borrow_mut().energy = match self.ui.filter_energy.selected() {
            1 => Some(EnergyFilter::NotSet),
            2 => Some(EnergyFilter::Is(Energy::Low)),
            3 => Some(EnergyFilter::Is(Energy::Medium)),
            4 => Some(EnergyFilter::Is(Energy::High)),
            _ => None,
        };
        self.save_filter();
        self.refresh();
    }

    fn clear_filter(self: &Rc<Self>) {
        self.filter.replace(Filter::default());
        self.save_filter();
        self.fill_filter();
        self.refresh();
    }

    fn select(self: &Rc<Self>, sel: Selection) {
        if let Some(i) = self.index_of(sel) {
            self.select_only(i as u32);
            self.ui
                .list_view
                .scroll_to(i as u32, gtk::ListScrollFlags::NONE, None);
        }
        self.inspector.load(self, Some(sel));
    }

    fn row_action(self: &Rc<Self>, action: RowAction) {
        match action {
            RowAction::Toggle(id) => self.toggle_complete(id),
            RowAction::Expand(id) => {
                {
                    let mut c = self.collapsed.borrow_mut();
                    if !c.remove(&id) {
                        c.insert(id);
                    }
                }
                self.refresh();
            }
            RowAction::Edit(Target::Task(id), e) => self.edit_from_row(id, e),
            RowAction::Edit(Target::Draft, e) => self.edit_draft(e),
            RowAction::Restore(id) => {
                if let Some(ids) = self.act(|m| m.restore(id)) {
                    self.toast(&match ids.len() {
                        1 => "Restored".to_string(),
                        n => format!("Restored {n} items"),
                    });
                }
            }
        }
    }

    /// A change from a task's open row.
    fn edit_from_row(self: &Rc<Self>, id: Uuid, e: Edit) {
        match e {
            Edit::Start(d) => self.edit_task(id, move |t| t.start_date = d),
            Edit::Due(d) => self.edit_task(id, move |t| t.due_date = d),
            Edit::Flag(on) => self.edit_task(id, move |t| t.flagged = on),
            Edit::Note(note) => self.edit_task(id, move |t| t.note = note),
            Edit::Tags(popover) => self.open_tag_picker(&popover, id),
            Edit::TagsDone => self.close_tag_picker(),
            Edit::Projects(popover) => {
                let current = self.model.borrow().project_of(id).map(|p| p.id);
                self.fill_project_picker(&popover, Some(current), move |me, to| {
                    me.keep_in_view([id]);
                    me.act(|m| m.move_task(id, to));
                });
            }
        }
    }

    /// Fill a project picker: the Inbox, then the projects still to do,
    /// with `current` marked (`Some(None)` is the Inbox; `None` marks none).
    /// Picking one closes it and calls `pick`.
    pub(crate) fn fill_project_picker(
        self: &Rc<Self>,
        popover: &gtk::Popover,
        current: Option<Option<Uuid>>,
        pick: impl Fn(&Rc<Self>, Option<Uuid>) + 'static,
    ) {
        let mut places: Vec<(Option<Uuid>, String)> = vec![(None, "Inbox".into())];
        places.extend(
            self.model
                .borrow()
                .projects()
                .into_iter()
                .map(|(id, name)| (Some(id), name)),
        );
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .activate_on_single_click(true)
            .build();
        list.add_css_class("navigation-sidebar");
        for (id, name) in &places {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            line.append(&gtk::Image::from_icon_name(match id {
                None => "mail-inbox-symbolic",
                Some(_) => "ff-project-parallel-symbolic",
            }));
            let l = gtk::Label::new(Some(name));
            l.set_xalign(0.0);
            l.set_hexpand(true);
            l.set_ellipsize(gtk::pango::EllipsizeMode::End);
            line.append(&l);
            if Some(*id) == current {
                line.append(&gtk::Image::from_icon_name("object-select-symbolic"));
            }
            list.append(&line);
        }
        match popover.child().and_downcast::<gtk::ScrolledWindow>() {
            Some(holder) => holder.set_child(Some(&list)),
            None => popover.set_child(Some(&list)),
        }
        let weak = Rc::downgrade(self);
        let popover = popover.downgrade();
        let pick = Rc::new(pick);
        list.connect_row_activated(move |_, row| {
            let Some(to) = places.get(row.index().max(0) as usize).map(|(id, _)| *id) else {
                return;
            };
            if let Some(p) = popover.upgrade() {
                p.popdown();
            }
            // After the picker has closed: the change rebuilds its row.
            let (weak, pick) = (weak.clone(), pick.clone());
            glib::idle_add_local_once(move || {
                if let Some(me) = weak.upgrade() {
                    pick(&me, to);
                }
            });
        });
    }

    fn move_selection(&self, by: i32) {
        let n = self.ui.list_store.n_items() as i32;
        if n == 0 {
            return;
        }
        // From the last selected row down, or the first one up.
        let cur = match (by > 0, self.picked_last()) {
            (true, Some(last)) => last,
            _ => self.selected_index(),
        };
        let mut i = if cur == gtk::INVALID_LIST_POSITION {
            if by > 0 { -1 } else { n }
        } else {
            cur as i32
        };
        // Skip section headers.
        loop {
            i += by;
            if i < 0 || i >= n {
                return;
            }
            if !matches!(self.rows.borrow().get(i as usize), Some(RowData::Header(_))) {
                break;
            }
        }
        self.select_only(i as u32);
        self.ui
            .list_view
            .scroll_to(i as u32, gtk::ListScrollFlags::FOCUS, None);
    }

    // -----------------------------------------------------------------------
    // Sync

    /// Sync `after` from now, unless a sync is already scheduled sooner.
    fn schedule_sync(self: &Rc<Self>, after: Duration) {
        if !self.sync.borrow().is_on() {
            return;
        }
        let due = Instant::now() + after;
        if self.sync_soon.borrow().is_some() && self.sync_due.get().is_some_and(|d| d <= due) {
            return;
        }
        if let Some(old) = self.sync_soon.borrow_mut().take() {
            old.remove();
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(after, move || {
            if let Some(me) = weak.upgrade() {
                me.sync_soon.borrow_mut().take();
                me.sync_due.set(None);
                me.sync_now();
            }
        });
        *self.sync_soon.borrow_mut() = Some(id);
        self.sync_due.set(Some(due));
    }

    pub fn sync_now(self: &Rc<Self>) {
        if self.asking_choice.get() {
            return;
        }
        if self.syncing.get() {
            self.sync_again.set(true);
            return;
        }
        // A new day changes what is due and available.
        if self.model.borrow().today != chrono::Local::now().date_naive() {
            let _ = self.model.borrow_mut().reload();
            self.refresh();
        }
        // Dropbox sync starts once the keyring has handed the sign-in over.
        if self.sync.borrow().waiting_for_sign_in() {
            return;
        }
        // This sync takes along what a scheduled one would have.
        if let Some(old) = self.sync_soon.borrow_mut().take() {
            old.remove();
            self.sync_due.set(None);
        }
        self.sync_round(None);
    }

    fn connect_sync(self: &Rc<Self>, choice: ConnectChoice) {
        self.sync_round(Some(choice));
    }

    /// One sync: with a folder, right here; with Dropbox, pull on a worker
    /// thread, run the engine here on the local copy, then push on a worker.
    fn sync_round(self: &Rc<Self>, choice: Option<ConnectChoice>) {
        self.inspector.flush(self);
        let run = |me: &Rc<Self>, choice: Option<ConnectChoice>| {
            let mut sync = me.sync.borrow_mut();
            let mut model = me.model.borrow_mut();
            match choice {
                Some(c) => {
                    // It may swap this computer's data for the synced data.
                    model.forget_history();
                    sync.connect(&mut model, c)
                }
                None => sync.run(&mut model),
            }
        };
        let Some(transfer) = self.sync.borrow().transfer() else {
            let result = run(self, choice);
            self.handle_sync_result(result);
            return;
        };
        self.syncing.set(true);
        self.update_sync_button();
        let me = self.clone();
        glib::spawn_future_local(async move {
            let (t, pulled) = gio::spawn_blocking(move || transfer.pull())
                .await
                .expect("the pull does not panic");
            me.sync.borrow_mut().take_back(t);
            let mut result = match pulled {
                Ok(_) => {
                    me.inspector.flush(&me);
                    run(&me, choice)
                }
                Err(e) => Err(e.into()),
            };
            let push = me.sync.borrow().transfer().filter(|t| t.has_pending());
            if let (Ok(_), Some(t)) = (&result, push) {
                let (t, pushed) = gio::spawn_blocking(move || t.push())
                    .await
                    .expect("the push does not panic");
                me.sync.borrow_mut().take_back(t);
                if let Err(e) = pushed {
                    result = Err(e.into());
                }
            }
            me.syncing.set(false);
            me.handle_sync_result(result);
            let closing = me.closing_hold.borrow().is_some();
            if me.sync_again.take() {
                if closing {
                    // The window closed meanwhile: send its last changes now.
                    me.sync_now();
                    return;
                }
                me.schedule_sync(Duration::from_secs(1));
            }
            me.closing_hold.replace(None);
        });
    }

    fn handle_sync_result(
        self: &Rc<Self>,
        result: Result<Option<SyncOutcome>, crate::sync::Error>,
    ) {
        self.last_sync.set(Some(Instant::now()));
        match result {
            Ok(None) => {}
            Ok(Some(SyncOutcome::Synced(report))) => {
                self.synced_at.set(Some(chrono::Local::now()));
                self.sign_in_lost.set(false);
                self.last_sync_error.replace(None);
                self.ui.banner.set_revealed(false);
                for (device, why) in &report.skipped_devices {
                    eprintln!("sync: skipped device {device}: {why}");
                }
                for what in &report.unreadable {
                    eprintln!("sync: could not read {what}");
                }
                if !report.conflicted_copies.is_empty() {
                    self.new_device_id();
                }
            }
            Ok(Some(SyncOutcome::NeedsChoice { .. })) => self.ask_connect_choice(),
            Ok(Some(SyncOutcome::UpdateRequired { file, found })) => {
                eprintln!("sync: {file} has format version {found}");
                self.ui.banner.set_title(
                    "The sync folder has data from a newer FocusFlow. Update this app to keep syncing.",
                );
                self.ui.banner.set_button_label(None);
                self.ui.banner.set_revealed(true);
            }
            Err(e) if e.needs_sign_in() => {
                self.sign_in_lost.set(true);
                self.last_sync_error
                    .replace(Some("Dropbox needs you to sign in again".into()));
                self.ui
                    .banner
                    .set_title("Dropbox needs you to sign in again to keep syncing.");
                self.ui.banner.set_button_label(Some("Sign In Again…"));
                self.ui.banner.set_revealed(true);
            }
            Err(e) => {
                let text = e.to_string();
                eprintln!("sync: {text}");
                let repeated = self.last_sync_error.borrow().as_deref() == Some(text.as_str());
                if !repeated {
                    self.toast(&format!("Sync failed: {text}"));
                }
                self.last_sync_error.replace(Some(text));
            }
        }
        self.refresh();
        self.update_sync_button();
    }

    /// Two apps wrote as one device (sync-design §8): take a new id.
    fn new_device_id(self: &Rc<Self>) {
        let reopened = self
            .paths
            .new_device_id()
            .map_err(|e| e.to_string())
            .and_then(|id| Store::open(&self.paths.db(), id).map_err(|e| e.to_string()));
        match reopened {
            Ok(store) => {
                if let Err(e) = self.model.borrow_mut().replace_store(store) {
                    self.toast(&e.to_string());
                    return;
                }
                self.sync.borrow_mut().restart();
                self.toast("Another copy of FocusFlow used this device's identity. This computer now syncs as a new device.");
                self.schedule_sync(Duration::from_secs(1));
            }
            Err(e) => self.toast(&format!("Could not change the device id: {e}")),
        }
    }

    fn ask_connect_choice(self: &Rc<Self>) {
        if self.asking_choice.replace(true) {
            return;
        }
        let dropbox = self.sync.borrow().is_dropbox();
        let (heading, use_cloud, backup_name) = if dropbox {
            (
                "Dropbox already has FocusFlow data",
                "Use Dropbox Data",
                "before-use-dropbox",
            )
        } else {
            (
                "This sync folder already has data",
                "Use Sync Folder's Data",
                "before-use-folder",
            )
        };
        let dialog = adw::AlertDialog::new(
            Some(heading),
            Some(
                "Merge combines it with the tasks on this computer. You can also keep only one side: \
                 the other side is kept as a backup.",
            ),
        );
        dialog.add_response("cancel", "Don't Sync");
        dialog.add_response("cloud", use_cloud);
        dialog.add_response("local", "Use This Computer's Data");
        dialog.add_response("merge", "Merge");
        dialog.set_response_appearance("merge", adw::ResponseAppearance::Suggested);
        dialog.set_response_appearance("local", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("merge"));
        dialog.set_close_response("cancel");
        let me = self.clone();
        dialog.connect_response(None, move |_, response| {
            me.asking_choice.set(false);
            match response {
                "merge" => me.connect_sync(ConnectChoice::Merge),
                "local" => me.connect_sync(ConnectChoice::UseLocal),
                "cloud" => {
                    let dir = me.paths.backups();
                    if let Err(e) = std::fs::create_dir_all(&dir) {
                        me.toast(&format!("Cannot create {}: {e}", dir.display()));
                        return;
                    }
                    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
                    let backup_path = dir.join(format!("{backup_name}-{stamp}.sqlite"));
                    me.connect_sync(ConnectChoice::UseCloud { backup_path });
                }
                _ => {
                    let result = {
                        let mut sync = me.sync.borrow_mut();
                        let mut model = me.model.borrow_mut();
                        sync.stop(&mut model, false)
                    };
                    if let Err(e) = result {
                        me.toast(&e.to_string());
                    }
                    me.toast("Sync is off");
                    me.update_sync_button();
                }
            }
        });
        dialog.present(Some(&self.ui.window));
    }

    /// When this device last synced, in words: this session's last good
    /// sync, else what its `device.json` in the sync root says.
    fn last_synced_text(&self) -> String {
        let at = self.synced_at.get().or_else(|| {
            let own = self.model.borrow().store().device_id();
            let devices = self.sync.borrow().devices().ok()?;
            let hlc = devices
                .into_iter()
                .find(|d| d.device_id == own)?
                .last_sync_hlc?;
            chrono::DateTime::from_timestamp_millis(hlc.ms as i64)
                .map(|t| t.with_timezone(&chrono::Local))
        });
        let Some(at) = at else {
            return "Never".into();
        };
        if at.date_naive() == chrono::Local::now().date_naive() {
            format!("Today at {}", at.format("%H:%M"))
        } else {
            at.format("%-d %b %Y, %H:%M").to_string()
        }
    }

    /// The sync state in words, for the sync settings.
    fn sync_status_text(&self) -> String {
        if !self.sync.borrow().is_on() {
            return "Sync is off".into();
        }
        if self.syncing.get() {
            return "Syncing…".into();
        }
        if self.sign_in_lost.get() {
            return format!(
                "Sign in to Dropbox again (last good sync: {})",
                self.last_synced_text()
            );
        }
        if self.sync.borrow().waiting_for_sign_in() {
            return "Waiting for the Dropbox sign-in".into();
        }
        let last = self.last_synced_text();
        match self.last_sync_error.borrow().as_ref() {
            Some(e) => format!("Failed: {e} (last good sync: {last})"),
            None => last,
        }
    }

    fn update_sync_button(&self) {
        if let Some(fill) = self.prefs_refresh.borrow().as_ref().and_then(Weak::upgrade) {
            fill();
        }
        let sync = self.sync.borrow();
        let b = &self.ui.sync_button;
        if !sync.is_on() {
            b.set_tooltip_text(Some(
                "Sync is off. Click to connect Dropbox or set a sync folder.",
            ));
            b.remove_css_class("error");
            b.add_css_class("dim-label");
            return;
        }
        b.remove_css_class("dim-label");
        if self.syncing.get() {
            b.set_tooltip_text(Some("Syncing…"));
            return;
        }
        let target = sync.describe(&self.model.borrow());
        drop(sync);
        if let Some(e) = self.last_sync_error.borrow().as_ref() {
            b.add_css_class("error");
            b.set_tooltip_text(Some(&format!(
                "Sync with {target} failed: {e}. Click for sync settings"
            )));
        } else {
            b.remove_css_class("error");
            let last = self.last_synced_text();
            b.set_tooltip_text(Some(&format!(
                "Syncing with {target}. Last sync: {last}. Click for sync settings; \
                 Ctrl+R syncs now"
            )));
        }
    }

    // -----------------------------------------------------------------------
    // Preferences

    fn show_preferences(self: &Rc<Self>) {
        let dialog = adw::PreferencesDialog::new();
        dialog.set_title("Preferences");
        let page = adw::PreferencesPage::builder()
            .title("Sync")
            .icon_name("mail-send-receive-symbolic")
            .build();

        let status = adw::PreferencesGroup::builder().title("Status").build();
        let where_row = adw::ActionRow::builder().title("Syncing with").build();
        where_row.set_subtitle_selectable(true);
        let last_row = adw::ActionRow::builder().title("Last sync").build();
        let sync_now = gtk::Button::builder()
            .label("Sync Now")
            .valign(gtk::Align::Center)
            .build();
        last_row.add_suffix(&sync_now);
        status.add(&where_row);
        status.add(&last_row);
        page.add(&status);

        let cloud = adw::PreferencesGroup::builder()
            .title("Dropbox")
            .description(
                "Sync with every device signed in to the same Dropbox. FocusFlow only sees \
                 its own folder, Apps/DigitalkuFocusFlow.",
            )
            .build();
        let dropbox_row = adw::ActionRow::builder().title("Dropbox").build();
        let sign_in_button = gtk::Button::builder()
            .label("Sign In Again…")
            .valign(gtk::Align::Center)
            .build();
        sign_in_button.add_css_class("suggested-action");
        dropbox_row.add_suffix(&sign_in_button);
        let dropbox_button = gtk::Button::builder().valign(gtk::Align::Center).build();
        dropbox_row.add_suffix(&dropbox_button);
        cloud.add(&dropbox_row);
        page.add(&cloud);

        let group = adw::PreferencesGroup::builder()
            .title("Sync folder")
            .description(
                "Or sync through a folder another tool keeps up to date (Syncthing, \
                 Nextcloud, a Dropbox client). Each device writes its own files there and \
                 reads the others'.",
            )
            .build();
        let folder_row = adw::ActionRow::builder().title("Folder").build();
        let choose = gtk::Button::builder()
            .label("Choose…")
            .valign(gtk::Align::Center)
            .build();
        folder_row.add_suffix(&choose);
        group.add(&folder_row);
        let stop_row = adw::ActionRow::builder()
            .title("Stop syncing")
            .subtitle("Tasks stay on this computer")
            .build();
        let stop = gtk::Button::builder()
            .label("Stop")
            .valign(gtk::Align::Center)
            .build();
        stop.add_css_class("destructive-action");
        stop_row.add_suffix(&stop);
        group.add(&stop_row);
        page.add(&group);

        let devices = adw::PreferencesGroup::builder()
            .title("Devices in this folder")
            .build();
        page.add(&devices);

        let this_device = adw::PreferencesGroup::builder()
            .title("This device")
            .build();
        let name_row = adw::ActionRow::builder()
            .title("Name")
            .subtitle(glib::markup_escape_text(&self.meta.name))
            .build();
        let id_row = adw::ActionRow::builder()
            .title("Device id")
            .subtitle(self.model.borrow().store().device_id().to_string())
            .subtitle_selectable(true)
            .build();
        let data_row = adw::ActionRow::builder()
            .title("Data folder")
            .subtitle(glib::markup_escape_text(
                &self.paths.data_dir.display().to_string(),
            ))
            .subtitle_selectable(true)
            .build();
        this_device.add(&name_row);
        this_device.add(&id_row);
        this_device.add(&data_row);
        page.add(&this_device);
        dialog.add(&page);

        let fill = {
            let me = Rc::downgrade(self);
            let folder_row = folder_row.clone();
            let stop_row = stop_row.clone();
            let devices = devices.clone();
            let dropbox_row = dropbox_row.clone();
            let dropbox_button = dropbox_button.clone();
            let sign_in_button = sign_in_button.clone();
            let where_row = where_row.clone();
            let last_row = last_row.clone();
            let sync_now = sync_now.clone();
            let shown: Rc<RefCell<Vec<adw::ActionRow>>> = Rc::default();
            move || {
                let Some(me) = me.upgrade() else { return };
                last_row.set_subtitle(&glib::markup_escape_text(&me.sync_status_text()));
                let sync = me.sync.borrow();
                where_row.set_subtitle(&glib::markup_escape_text(&if sync.is_on() {
                    sync.describe(&me.model.borrow())
                } else {
                    "Nothing: connect Dropbox or choose a sync folder below".into()
                }));
                sync_now.set_visible(sync.is_on());
                sync_now.set_sensitive(!me.syncing.get() && !sync.waiting_for_sign_in());
                let lost = sync.is_dropbox() && me.sign_in_lost.get();
                sign_in_button.set_visible(lost);
                if sync.is_dropbox() {
                    let mut who = sync
                        .dropbox_account(&me.model.borrow())
                        .unwrap_or_else(|| "Connected".into());
                    if lost {
                        who.push_str(" · sign-in needed");
                    }
                    dropbox_row.set_subtitle(&glib::markup_escape_text(&who));
                    dropbox_button.set_label("Disconnect");
                    dropbox_button.remove_css_class("suggested-action");
                    dropbox_button.add_css_class("destructive-action");
                } else {
                    dropbox_row.set_subtitle("Not connected");
                    dropbox_button.set_label("Connect…");
                    dropbox_button.remove_css_class("destructive-action");
                    dropbox_button.add_css_class("suggested-action");
                }
                let folder = sync.folder();
                folder_row.set_subtitle(&glib::markup_escape_text(
                    &folder
                        .as_ref()
                        .map_or_else(|| "Not used".to_string(), |p| p.display().to_string()),
                ));
                stop_row.set_visible(folder.is_some());
                for row in shown.borrow_mut().drain(..) {
                    devices.remove(&row);
                }
                let own = me.model.borrow().store().device_id();
                let list = sync.devices().unwrap_or_default();
                devices.set_visible(!list.is_empty());
                for d in list {
                    let last = d
                        .last_sync_hlc
                        .as_ref()
                        .and_then(|h| chrono::DateTime::from_timestamp_millis(h.ms as i64))
                        .map(|t: chrono::DateTime<chrono::Utc>| {
                            t.with_timezone(&chrono::Local)
                                .format("%-d %b %Y, %H:%M")
                                .to_string()
                        })
                        .unwrap_or_else(|| "never".into());
                    let mut title = d.name.clone();
                    if d.device_id == own {
                        title.push_str(" (this device)");
                    }
                    let row = adw::ActionRow::builder()
                        .title(glib::markup_escape_text(&title))
                        .subtitle(glib::markup_escape_text(&format!(
                            "{} · last sync {last}",
                            d.platform
                        )))
                        .build();
                    devices.add(&row);
                    shown.borrow_mut().push(row);
                }
            }
        };
        let fill: Rc<dyn Fn()> = Rc::new(fill);
        fill();
        self.prefs_refresh.replace(Some(Rc::downgrade(&fill)));
        {
            let me = Rc::downgrade(self);
            dialog.connect_closed(move |_| {
                if let Some(me) = me.upgrade() {
                    me.prefs_refresh.replace(None);
                }
            });
        }
        {
            let me = self.clone();
            sync_now.connect_clicked(move |_| me.sync_now());
        }
        {
            let me = self.clone();
            let fill = fill.clone();
            sign_in_button.connect_clicked(move |_| me.connect_dropbox(fill.clone()));
        }

        {
            let me = self.clone();
            let fill = fill.clone();
            dropbox_button.connect_clicked(move |_| {
                let after = fill.clone();
                if me.sync.borrow().is_dropbox() {
                    me.disconnect_dropbox(after);
                } else {
                    me.connect_dropbox(after);
                }
            });
        }

        {
            let me = self.clone();
            let fill = fill.clone();
            choose.connect_clicked(move |_| {
                let chooser = gtk::FileDialog::builder()
                    .title("Choose the sync folder")
                    .modal(true)
                    .build();
                if let Some(current) = me.sync.borrow().folder() {
                    chooser.set_initial_folder(Some(&gio::File::for_path(current)));
                }
                let me = me.clone();
                let fill = fill.clone();
                chooser.select_folder(
                    Some(&me.ui.window.clone()),
                    None::<&gio::Cancellable>,
                    move |res| {
                        let Ok(file) = res else { return };
                        let Some(path) = file.path() else { return };
                        let result = {
                            let mut sync = me.sync.borrow_mut();
                            let mut model = me.model.borrow_mut();
                            sync.set_folder(&mut model, &path)
                        };
                        if let Err(e) = result {
                            me.toast(&e.to_string());
                            return;
                        }
                        me.sync_now();
                        fill();
                    },
                );
            });
        }
        {
            let me = self.clone();
            let fill = fill.clone();
            stop.connect_clicked(move |_| {
                let result = {
                    let mut sync = me.sync.borrow_mut();
                    let mut model = me.model.borrow_mut();
                    sync.stop(&mut model, false)
                };
                match result {
                    Ok(()) => me.toast("Sync is off"),
                    Err(e) => me.toast(&e.to_string()),
                }
                me.update_sync_button();
                fill();
            });
        }
        dialog.present(Some(&self.ui.window));
    }

    fn show_about(&self) {
        let about = adw::AboutDialog::builder()
            .application_name("FocusFlow")
            .application_icon(crate::APP_ID)
            .version(env!("CARGO_PKG_VERSION"))
            .developer_name("Digitalku")
            .comments("A local-first task manager")
            .build();
        about.present(Some(&self.ui.window));
    }

    fn show_shortcuts(&self) {
        let rows = [
            (
                "n",
                "New action under the selected one, with its dates; next to a subtask, a subtask",
            ),
            (
                "Ctrl+N",
                "Quick Entry: a new task in the Inbox or a project",
            ),
            ("Ctrl+F", "Search"),
            ("j / k", "Next / previous item"),
            ("x or Space", "Complete or mark incomplete"),
            ("f", "Flag or unflag"),
            ("w", "Waiting or not"),
            ("t", "Add a tag"),
            ("g", "Go to the selected task in its project"),
            ("Shift+N", "New subtask in the selected task"),
            (
                "Tab / Shift+Tab in a new task",
                "Make it a subtask / move it out",
            ),
            ("Tab / Shift+Tab", "Indent / outdent the selected action"),
            ("i", "Show or hide the inspector"),
            (
                "Ctrl+Shift+F",
                "Focus on the selected project or folder, or unfocus",
            ),
            (
                "Delete",
                "Delete (kept 30 days in Recently deleted; there, delete now)",
            ),
            ("Ctrl+Z / Ctrl+Shift+Z", "Undo / redo the last change"),
            ("Ctrl+click / Shift+click", "Select several tasks"),
            ("Shift+↑ / Shift+↓", "Select more tasks"),
            ("Ctrl+A", "Select all the tasks shown"),
            ("Escape", "Close search, clear the selection"),
            ("Ctrl+1 … Ctrl+8", "Go to a perspective"),
            ("#name in a new task", "Put an existing tag on it"),
            ("Ctrl+R", "Sync now"),
            ("Ctrl+,", "Preferences"),
        ];
        let group = adw::PreferencesGroup::new();
        for (keys, what) in rows {
            let row = adw::ActionRow::builder().title(what).build();
            let k = gtk::Label::new(Some(keys));
            k.add_css_class("dim-label");
            row.add_suffix(&k);
            group.add(&row);
        }
        let page = adw::PreferencesPage::new();
        page.add(&group);
        let dialog = adw::Dialog::builder()
            .title("Keyboard shortcuts")
            .content_width(420)
            .content_height(520)
            .build();
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&page));
        dialog.set_child(Some(&view));
        dialog.present(Some(&self.ui.window));
    }

    // -----------------------------------------------------------------------
    // Keyboard

    /// Whether a text field has the focus: keys there are typing.
    fn typing(&self) -> bool {
        gtk::prelude::GtkWindowExt::focus(&self.ui.window)
            .is_some_and(|w| w.is::<gtk::Editable>() || w.is::<gtk::TextView>())
    }

    fn key_pressed(self: &Rc<Self>, key: gdk::Key, state: gdk::ModifierType) -> glib::Propagation {
        let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
        // Keys typed into a dialog belong to the dialog.
        if self.ui.window.visible_dialog().is_some() {
            return glib::Propagation::Proceed;
        }
        if ctrl {
            if let Some(n) = key.to_unicode().and_then(|c| c.to_digit(10))
                && (1..=NAV.len() as u32).contains(&n)
            {
                self.go(NAV[n as usize - 1].0);
                return glib::Propagation::Stop;
            }
            // Not an accelerator: in a text field these undo the typing.
            if matches!(key, gdk::Key::z | gdk::Key::Z) && !self.typing() {
                self.undo(state.contains(gdk::ModifierType::SHIFT_MASK));
                return glib::Propagation::Stop;
            }
            return glib::Propagation::Proceed;
        }
        if state.intersects(gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK) {
            return glib::Propagation::Proceed;
        }
        let typing = self.typing();
        if key == gdk::Key::Escape {
            if self.ui.search_bar.is_search_mode() {
                self.ui.search_bar.set_search_mode(false);
                return glib::Propagation::Stop;
            }
            if typing {
                if self.typing_in_draft() {
                    self.end_draft();
                }
                self.ui.list_view.grab_focus();
                return glib::Propagation::Stop;
            }
            self.inspector.load(self, None);
            self.select_none();
            return glib::Propagation::Stop;
        }
        if typing {
            return glib::Propagation::Proceed;
        }
        let task = self.selected_task();
        match key {
            gdk::Key::n => self.start_draft(false),
            gdk::Key::N => self.start_draft(true),
            gdk::Key::j => self.move_selection(1),
            gdk::Key::k => self.move_selection(-1),
            gdk::Key::x | gdk::Key::space => {
                if self.picking_several() {
                    self.toggle_status_of_several(BulkStatus::Completed);
                } else if let Some(id) = task {
                    self.toggle_complete(id);
                }
            }
            gdk::Key::f => self.toggle_flag(),
            gdk::Key::w => self.toggle_waiting(),
            gdk::Key::g => self.go_to_project(),
            gdk::Key::Menu => self.show_menu_for_selection(),
            gdk::Key::F10 if state.contains(gdk::ModifierType::SHIFT_MASK) => {
                self.show_menu_for_selection();
            }
            gdk::Key::i => {
                let shown = self.ui.split.shows_sidebar();
                self.ui.split.set_show_sidebar(!shown);
            }
            gdk::Key::t => {
                // The open row's picker; the inspector's when no row is open.
                if let Some(button) = self.open_row_tags_button() {
                    button.popup();
                } else if task.is_some() {
                    self.ui.split.set_show_sidebar(true);
                    self.inspector.pick_tag();
                }
            }
            gdk::Key::Delete | gdk::Key::KP_Delete if self.nav.get() == Nav::RecentlyDeleted => {
                self.purge_deleted(self.inspector.deleted());
            }
            gdk::Key::Delete | gdk::Key::KP_Delete => {
                let ids = self.selected_tasks();
                if !ids.is_empty() {
                    self.delete_tasks(ids);
                }
            }
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }
}

// ---------------------------------------------------------------------------
// Building

/// The + button's menu: new tasks everywhere; projects and folders only in
/// Projects, tags only in Tags. Each item shows its key.
fn fill_add_menu(menu: &gio::Menu, nav: Nav) {
    menu.remove_all();
    let mut items = vec![
        ("New _Task", "win.new-task", Some("n")),
        ("New _Subtask", "win.new-subtask", Some("<Shift>n")),
    ];
    match nav {
        Nav::Perspective(Perspective::Projects) => {
            items.push(("New _Project", "win.new-project", Some("<Control><Shift>n")));
            items.push(("New _Folder", "win.new-folder", None));
        }
        Nav::Perspective(Perspective::Tags) => items.push(("New Ta_g", "win.new-tag", None)),
        _ => {}
    }
    for (label, action, accel) in items {
        let item = gio::MenuItem::new(Some(label), Some(action));
        if let Some(accel) = accel {
            item.set_attribute_value("accel", Some(&accel.to_variant()));
        }
        menu.append_item(&item);
    }
}

fn build_ui(app: &adw::Application) -> Ui {
    // Sidebar: the perspectives, as a rail of icons with their names
    // under them, as in OmniFocus.
    let nav_list = gtk::ListBox::new();
    nav_list.add_css_class("navigation-sidebar");
    nav_list.add_css_class("ff-rail");
    let mut nav_counts = Vec::new();
    for (i, (_, title, icon, short, color)) in NAV.iter().enumerate() {
        let image = gtk::Image::from_icon_name(icon);
        image.set_pixel_size(24);
        image.add_css_class(&format!("ff-rail-{color}"));
        // The count sits on the icon's top right corner.
        let count = gtk::Label::new(None);
        count.add_css_class("ff-rail-badge");
        count.add_css_class("numeric");
        count.set_halign(gtk::Align::End);
        count.set_valign(gtk::Align::Start);
        count.set_visible(false);
        nav_counts.push(count.clone());
        let icon_box = gtk::Overlay::builder()
            .child(&image)
            .width_request(52)
            .height_request(30)
            .halign(gtk::Align::Center)
            .build();
        icon_box.add_overlay(&count);
        let l = gtk::Label::new(Some(short));
        l.add_css_class("caption");
        l.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let line = gtk::Box::new(gtk::Orientation::Vertical, 2);
        line.append(&icon_box);
        line.append(&l);
        let row = gtk::ListBoxRow::builder()
            .child(&line)
            .tooltip_text(format!("{title} (Ctrl+{})", i + 1))
            .build();
        if i == NAV.len() - 1 {
            // Recently deleted sits apart.
            row.set_margin_top(12);
        }
        nav_list.append(&row);
    }
    let sidebar_header = adw::HeaderBar::new();
    let menu = gio::Menu::new();
    let edits = gio::Menu::new();
    for (label, action, accel) in [
        ("_Undo", "win.undo", "<Control>z"),
        ("Re_do", "win.redo", "<Control><Shift>z"),
    ] {
        let item = gio::MenuItem::new(Some(label), Some(action));
        item.set_attribute_value("accel", Some(&accel.to_variant()));
        edits.append_item(&item);
    }
    menu.append_section(None, &edits);
    let data = gio::Menu::new();
    data.append(Some("_Back Up…"), Some("app.back-up"));
    let restore = gio::Menu::new();
    restore.append(Some("From a FocusFlow _Backup…"), Some("app.restore"));
    // Temporary: see window/laravel.rs.
    restore.append(
        Some("From FocusFlow _Laravel…"),
        Some("app.restore-laravel"),
    );
    data.append_submenu(Some("_Restore"), &restore);
    menu.append_section(None, &data);
    let general = gio::Menu::new();
    general.append(Some("_Preferences"), Some("app.preferences"));
    general.append(Some("_Keyboard Shortcuts"), Some("app.shortcuts"));
    general.append(Some("_About FocusFlow"), Some("app.about"));
    menu.append_section(None, &general);
    let menu_button = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .menu_model(&menu)
        .tooltip_text("Main menu")
        .primary(true)
        .build();
    // No room for a title in the rail: the menu takes its place.
    sidebar_header.set_title_widget(Some(&menu_button));
    let sidebar_view = adw::ToolbarView::new();
    sidebar_view.add_top_bar(&sidebar_header);
    sidebar_view.set_content(Some(
        &gtk::ScrolledWindow::builder()
            .child(&nav_list)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build(),
    ));

    // Content: header, search, list.
    let title = adw::WindowTitle::new("Inbox", "");
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&title));

    let add_menu = gio::Menu::new();
    fill_add_menu(&add_menu, Nav::Perspective(Perspective::Inbox));
    let quick_button = gtk::Button::builder()
        .icon_name("ff-quick-entry-symbolic")
        .tooltip_text("Quick Entry: a new task, in the Inbox or a project (Ctrl+N)")
        .action_name("win.quick-entry")
        .build();
    header.pack_start(&quick_button);
    let add_button = adw::SplitButton::builder()
        .icon_name("list-add-symbolic")
        .menu_model(&add_menu)
        .tooltip_text("New action under the selected one, in its project and with its dates (n)")
        .action_name("win.new-task")
        .build();
    header.pack_start(&add_button);
    let focus_button = gtk::ToggleButton::builder()
        .icon_name("ff-focus-symbolic")
        .build();
    header.pack_start(&focus_button);

    // View options: what to show of each kind of hidden task.
    let option = |title: &str, choices: [(&str, &str); 3]| {
        let group = adw::ToggleGroup::builder().homogeneous(true).build();
        for (label, tip) in choices {
            group.add(adw::Toggle::builder().label(label).tooltip(tip).build());
        }
        let heading = gtk::Label::new(Some(title));
        heading.add_css_class("heading");
        heading.set_xalign(0.0);
        let row = gtk::Box::new(gtk::Orientation::Vertical, 6);
        row.append(&heading);
        row.append(&group);
        (row, group)
    };
    let (completed_row, show_completed) = option(
        "Completed and dropped",
        [
            ("Hide", "Hide completed and dropped tasks"),
            ("Recent", "Done in the last 7 days"),
            ("All", "Every completed and dropped task"),
        ],
    );
    let (deferred_row, show_deferred) = option(
        "Deferred",
        [
            ("Hide", "Hide tasks that start later"),
            ("Soon", "Starting in the next 7 days"),
            ("All", "Every deferred task"),
        ],
    );
    let (waiting_row, show_waiting) = option(
        "Waiting",
        [
            ("Hide", "Hide tasks waiting for someone else"),
            ("Show", "Show them with the rest"),
            ("Only", "Only waiting tasks"),
        ],
    );
    let toggles_box = gtk::Box::new(gtk::Orientation::Vertical, 14);
    toggles_box.set_margin_top(6);
    toggles_box.set_margin_bottom(6);
    toggles_box.set_margin_start(6);
    toggles_box.set_margin_end(6);
    toggles_box.set_width_request(260);
    toggles_box.append(&completed_row);
    toggles_box.append(&deferred_row);
    toggles_box.append(&waiting_row);
    let toggles_button = gtk::MenuButton::builder()
        .icon_name("view-reveal-symbolic")
        .popover(&gtk::Popover::builder().child(&toggles_box).build())
        .tooltip_text("View options")
        .build();

    let filter_energy = gtk::DropDown::from_strings(&[
        "Any energy",
        "Energy not set",
        "Low energy",
        "Medium energy",
        "High energy",
    ]);
    let filter_tags = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let filter_clear = gtk::Button::with_label("Clear filter");
    let filter_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let tags_title = gtk::Label::new(Some("Tags (any of)"));
    tags_title.add_css_class("heading");
    tags_title.set_xalign(0.0);
    filter_box.append(&filter_energy);
    filter_box.append(&tags_title);
    filter_box.append(
        &gtk::ScrolledWindow::builder()
            .child(&filter_tags)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(360)
            .min_content_width(220)
            .build(),
    );
    filter_box.append(&filter_clear);
    let filter_button = gtk::MenuButton::builder()
        .icon_name("ff-filter-symbolic")
        .popover(&gtk::Popover::builder().child(&filter_box).build())
        .tooltip_text("Filter by tag and energy")
        .build();

    let search_button = gtk::ToggleButton::builder()
        .icon_name("edit-find-symbolic")
        .tooltip_text("Search (Ctrl+F)")
        .build();
    let sync_button = gtk::Button::builder()
        .icon_name("mail-send-receive-symbolic")
        .build();
    let inspector_button = gtk::ToggleButton::builder()
        .icon_name("sidebar-show-right-symbolic")
        .tooltip_text("Show or hide the inspector (i)")
        .build();
    header.pack_end(&inspector_button);
    header.pack_end(&sync_button);
    header.pack_end(&search_button);
    header.pack_end(&toggles_button);
    header.pack_end(&filter_button);

    let search_entry = gtk::SearchEntry::builder()
        .placeholder_text("Search titles and notes")
        .hexpand(true)
        .build();
    let search_bar = gtk::SearchBar::builder()
        .child(
            &adw::Clamp::builder()
                .child(&search_entry)
                .maximum_size(600)
                .build(),
        )
        .show_close_button(false)
        .build();
    search_bar.connect_entry(&search_entry);
    search_button
        .bind_property("active", &search_bar, "search-mode-enabled")
        .bidirectional()
        .build();

    let banner = adw::Banner::new("");
    let focus_banner = adw::Banner::builder().button_label("Unfocus").build();

    let list_store = gio::ListStore::new::<glib::BoxedAnyObject>();
    let selection = gtk::MultiSelection::new(Some(list_store.clone()));
    let list_view = gtk::ListView::builder()
        .model(&selection)
        .single_click_activate(false)
        .build();
    list_view.add_css_class("ff-list");
    let list_scroll = gtk::ScrolledWindow::builder()
        .child(&list_view)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let empty = adw::StatusPage::builder()
        .icon_name("object-select-symbolic")
        .vexpand(true)
        .build();
    empty.add_css_class("compact");
    let drop_line = gtk::Box::builder()
        .valign(gtk::Align::Start)
        .halign(gtk::Align::Fill)
        .margin_end(12)
        .visible(false)
        .can_target(false)
        .build();
    drop_line.add_css_class("ff-drop-line");
    let drop_overlay = gtk::Overlay::builder().child(&list_scroll).build();
    drop_overlay.add_overlay(&drop_line);
    let list_stack = gtk::Stack::new();
    list_stack.add_named(&drop_overlay, Some("list"));
    list_stack.add_named(&empty, Some("empty"));

    let list_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    list_box.append(&search_bar);
    list_box.append(&list_stack);
    list_box.set_hexpand(true);

    // Beside the list in Projects: the folders and projects.
    let project_list = gtk::ListBox::new();
    project_list.add_css_class("navigation-sidebar");
    let project_scroll = gtk::ScrolledWindow::builder()
        .child(&project_list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    // At its foot, as in OmniFocus: New Project, and New Folder.
    let new_project_button = gtk::Button::builder()
        .child(
            &adw::ButtonContent::builder()
                .icon_name("list-add-symbolic")
                .label("New Project")
                .build(),
        )
        .action_name("win.new-project")
        .tooltip_text("New project (Shift+Ctrl+N)")
        .hexpand(true)
        .build();
    new_project_button.add_css_class("flat");
    let new_folder_button = gtk::Button::builder()
        .icon_name("folder-new-symbolic")
        .action_name("win.new-folder")
        .tooltip_text("New folder")
        .build();
    new_folder_button.add_css_class("flat");
    let project_foot = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    project_foot.add_css_class("ff-project-foot");
    project_foot.append(&new_project_button);
    project_foot.append(&new_folder_button);
    let project_inner = gtk::Box::new(gtk::Orientation::Vertical, 0);
    project_inner.set_width_request(230);
    // New Project fills the foot, but the column keeps its width: a child
    // that expands would otherwise make the column expand too.
    project_inner.set_hexpand(false);
    project_inner.append(&project_scroll);
    project_inner.append(&project_foot);
    let project_pane = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    project_pane.add_css_class("ff-project-column");
    project_pane.append(&project_inner);
    project_pane.set_visible(false);
    let content_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    content_row.append(&project_pane);
    content_row.append(&list_box);

    let split = adw::OverlaySplitView::builder()
        .content(&content_row)
        .sidebar_position(gtk::PackType::End)
        .show_sidebar(false)
        .min_sidebar_width(320.0)
        .max_sidebar_width(420.0)
        .build();
    split
        .bind_property("show-sidebar", &inspector_button, "active")
        .bidirectional()
        .sync_create()
        .build();

    let content_view = adw::ToolbarView::new();
    content_view.add_top_bar(&header);
    content_view.add_top_bar(&banner);
    content_view.add_top_bar(&focus_banner);
    content_view.set_content(Some(&split));

    let nav_split = adw::NavigationSplitView::builder()
        .sidebar(&adw::NavigationPage::new(&sidebar_view, "FocusFlow"))
        .content(&adw::NavigationPage::new(&content_view, "Tasks"))
        .min_sidebar_width(84.0)
        .max_sidebar_width(92.0)
        .sidebar_width_fraction(0.0)
        .build();

    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&nav_split));
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("FocusFlow")
        .default_width(1180)
        .default_height(760)
        .content(&toasts)
        .build();

    // Narrow windows: the inspector floats over the list, then the sidebar
    // becomes its own page.
    let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        860.0,
        adw::LengthUnit::Sp,
    ));
    narrow.add_setter(&split, "collapsed", Some(&true.to_value()));
    window.add_breakpoint(narrow);
    let phone = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        560.0,
        adw::LengthUnit::Sp,
    ));
    phone.add_setter(&split, "collapsed", Some(&true.to_value()));
    phone.add_setter(&nav_split, "collapsed", Some(&true.to_value()));
    phone.add_setter(&project_inner, "visible", Some(&false.to_value()));
    window.add_breakpoint(phone);

    Ui {
        window,
        toasts,
        nav_list,
        nav_counts,
        add_menu,
        project_pane,
        project_list,
        title,
        split,
        list_store,
        selection,
        open_gate: rows::OpenGate::default(),
        list_view,
        list_items: Rc::default(),
        list_scroll,
        drop_overlay,
        drop_line,
        list_stack,
        empty,
        search_bar,
        search_entry,
        show_deferred,
        show_completed,
        show_waiting,
        toggles_button,
        filter_button,
        filter_energy,
        filter_tags,
        filter_clear,
        sync_button,
        banner,
        focus_banner,
        focus_button,
    }
}

type AppAction = Box<dyn Fn(&Rc<App>)>;

fn connect(app: &Rc<App>) {
    let ui = &app.ui;

    {
        let weak = Rc::downgrade(app);
        ui.banner.connect_button_clicked(move |_| {
            if let Some(me) = weak.upgrade()
                && me.sign_in_lost.get()
            {
                me.connect_dropbox(Rc::new(|| {}));
            }
        });
    }

    {
        let weak = Rc::downgrade(app);
        ui.sync_button.connect_clicked(move |_| {
            if let Some(me) = weak.upgrade() {
                me.show_preferences();
            }
        });
    }

    // Rows
    let factory = gtk::SignalListItemFactory::new();
    {
        let items = ui.list_items.clone();
        factory.connect_setup(move |_, item| {
            if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
                let mut items = items.borrow_mut();
                items.retain(|i| i.upgrade().is_some());
                items.push(item.downgrade());
            }
        });
    }
    {
        let weak = Rc::downgrade(app);
        factory.connect_bind(move |_, item| {
            if let (Some(me), Some(item)) = (weak.upgrade(), item.downcast_ref::<gtk::ListItem>()) {
                me.draw_row(item);
            }
        });
        factory.connect_unbind(|_, item| {
            if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
                item.set_child(None::<&gtk::Widget>);
            }
        });
    }
    ui.list_view.set_factory(Some(&factory));
    {
        // Near the top or bottom of the list while dragging: scroll.
        let motion = gtk::DropControllerMotion::new();
        let weak = Rc::downgrade(app);
        motion.connect_motion(move |_, _, y| {
            if let Some(me) = weak.upgrade() {
                me.scroll_while_dragging(y);
            }
        });
        let weak = Rc::downgrade(app);
        motion.connect_leave(move |_| {
            if let Some(me) = weak.upgrade() {
                me.end_drop_marks();
            }
        });
        ui.drop_overlay.add_controller(motion);
    }
    {
        let weak = Rc::downgrade(app);
        ui.selection.connect_selection_changed(move |_, _, _| {
            if let Some(me) = weak.upgrade() {
                me.selection_changed();
            }
        });
    }

    // Sidebar
    {
        let weak = Rc::downgrade(app);
        ui.nav_list.connect_row_selected(move |_, row| {
            if let (Some(me), Some(row)) = (weak.upgrade(), row) {
                me.nav_changed(NAV[row.index() as usize].0);
            }
        });
        // A click on the perspective already shown is no selection change,
        // but it still ends a search.
        let weak = Rc::downgrade(app);
        ui.nav_list.connect_row_activated(move |_, row| {
            if let Some(me) = weak.upgrade() {
                me.nav_changed(NAV[row.index() as usize].0);
            }
        });
    }

    // The Projects column
    {
        let weak = Rc::downgrade(app);
        ui.project_list.connect_row_selected(move |_, row| {
            if let (Some(me), Some(row)) = (weak.upgrade(), row) {
                me.project_row_selected(row.index());
            }
        });
        rowctl::attach_column(app);
    }

    // Toggles
    for b in [&ui.show_deferred, &ui.show_completed, &ui.show_waiting] {
        let weak = Rc::downgrade(app);
        b.connect_active_notify(move |_| {
            if let Some(me) = weak.upgrade() {
                me.toggles_changed();
            }
        });
    }

    // Quick filter
    {
        if let Some(popover) = ui.filter_button.popover() {
            let weak = Rc::downgrade(app);
            popover.connect_show(move |_| {
                if let Some(me) = weak.upgrade() {
                    me.fill_filter();
                }
            });
        }
        let weak = Rc::downgrade(app);
        ui.filter_energy.connect_selected_notify(move |_| {
            if let Some(me) = weak.upgrade() {
                me.filter_energy_changed();
            }
        });
        let weak = Rc::downgrade(app);
        ui.filter_clear.connect_clicked(move |_| {
            if let Some(me) = weak.upgrade() {
                me.clear_filter();
            }
        });
    }

    // Search
    {
        let weak = Rc::downgrade(app);
        ui.search_entry.connect_search_changed(move |e| {
            if let Some(me) = weak.upgrade() {
                me.search.replace(e.text().to_string());
                me.refresh();
            }
        });
        let weak = Rc::downgrade(app);
        ui.search_bar
            .connect_search_mode_enabled_notify(move |bar| {
                if let Some(me) = weak.upgrade()
                    && !bar.is_search_mode()
                {
                    me.ui.search_entry.set_text("");
                    me.ui.list_view.grab_focus();
                }
            });
    }

    // Window actions
    let actions: [(&str, AppAction); 21] = [
        ("undo", Box::new(|me| me.undo(false))),
        ("redo", Box::new(|me| me.undo(true))),
        ("search", Box::new(|me| me.open_search())),
        ("delete-picked", Box::new(|me| me.delete_picked())),
        ("new-task", Box::new(|me| me.start_draft(false))),
        ("quick-entry", Box::new(|me| me.quick_entry())),
        ("new-project", Box::new(|me| me.new_project())),
        ("new-folder", Box::new(|me| me.new_folder())),
        ("new-tag", Box::new(|me| me.new_tag())),
        ("focus", Box::new(|me| me.toggle_focus())),
        ("go-to-project", Box::new(|me| me.go_to_project())),
        ("new-subtask", Box::new(|me| me.start_draft(true))),
        ("indent", Box::new(|me| me.shift_selected(true))),
        ("outdent", Box::new(|me| me.shift_selected(false))),
        (
            "complete",
            Box::new(|me| {
                if me.picking_several() {
                    me.toggle_status_of_several(BulkStatus::Completed);
                } else if let Some(id) = me.selected_task() {
                    me.toggle_complete(id);
                }
            }),
        ),
        ("flag", Box::new(|me| me.toggle_flag())),
        ("waiting", Box::new(|me| me.toggle_waiting())),
        ("drop", Box::new(|me| me.toggle_drop())),
        ("delete", Box::new(|me| me.delete_selected())),
        ("context-menu", Box::new(|me| me.show_menu_for_selection())),
        (
            "sync",
            Box::new(|me| {
                if me.sync.borrow().is_on() {
                    me.sync_now();
                } else {
                    me.show_preferences();
                }
            }),
        ),
    ];
    for (name, f) in actions {
        let action = gio::SimpleAction::new(name, None);
        let weak = Rc::downgrade(app);
        action.connect_activate(move |_, _| {
            if let Some(me) = weak.upgrade() {
                f(&me);
            }
        });
        ui.window.add_action(&action);
    }
    let gapp = ui.window.application().expect("window has an application");
    let app_actions: [(&str, AppAction); 6] = [
        ("back-up", Box::new(|me| me.back_up())),
        ("restore", Box::new(|me| me.restore_backup())),
        ("restore-laravel", Box::new(|me| me.restore_laravel())), // temporary
        ("preferences", Box::new(|me| me.show_preferences())),
        ("shortcuts", Box::new(|me| me.show_shortcuts())),
        ("about", Box::new(|me| me.show_about())),
    ];
    for (name, f) in app_actions {
        let action = gio::SimpleAction::new(name, None);
        let weak = Rc::downgrade(app);
        action.connect_activate(move |_, _| {
            if let Some(me) = weak.upgrade() {
                f(&me);
            }
        });
        gapp.add_action(&action);
    }
    gapp.set_accels_for_action("app.preferences", &["<Control>comma"]);
    gapp.set_accels_for_action("app.shortcuts", &["<Control>question"]);
    gapp.set_accels_for_action("win.sync", &["<Control>r"]);
    gapp.set_accels_for_action("win.new-project", &["<Control><Shift>n"]);
    gapp.set_accels_for_action("win.quick-entry", &["<Control>n"]);
    gapp.set_accels_for_action("win.search", &["<Control>f"]);
    gapp.set_accels_for_action("win.focus", &["<Control><Shift>f"]);
    gapp.set_accels_for_action("win.indent", &["<Control>bracketright"]);
    gapp.set_accels_for_action("win.outdent", &["<Control>bracketleft"]);
    {
        let weak = Rc::downgrade(app);
        ui.focus_button.connect_clicked(move |_| {
            if let Some(me) = weak.upgrade() {
                me.focus_button_clicked();
            }
        });
    }
    {
        let weak = Rc::downgrade(app);
        ui.focus_banner.connect_button_clicked(move |_| {
            if let Some(me) = weak.upgrade() {
                me.set_focus(None);
            }
        });
    }

    // The inspector stays as the user leaves it. A narrow window hides it
    // by itself; that is not the user's choice, so it is not saved.
    {
        let weak = Rc::downgrade(app);
        ui.split.connect_show_sidebar_notify(move |split| {
            if let Some(me) = weak.upgrade()
                && !split.is_collapsed()
            {
                let shown = split.shows_sidebar();
                me.save_view_state(|s| viewstate::save_inspector(s, shown));
            }
        });
    }

    // Tab and Shift+Tab in the list indent and outdent, before GTK moves
    // the focus with them.
    {
        let tab = gtk::EventControllerKey::new();
        tab.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(app);
        tab.connect_key_pressed(move |_, key, _, state| {
            let Some(me) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let plain = !state.intersects(
                gdk::ModifierType::CONTROL_MASK
                    | gdk::ModifierType::ALT_MASK
                    | gdk::ModifierType::SUPER_MASK,
            );
            if !plain || !matches!(key, gdk::Key::Tab | gdk::Key::ISO_Left_Tab) {
                return glib::Propagation::Proceed;
            }
            // Shift+Tab comes as ISO_Left_Tab, or as Tab with Shift held.
            let indent = key == gdk::Key::Tab && !state.contains(gdk::ModifierType::SHIFT_MASK);
            if me.typing_in_draft() {
                me.shift_draft(indent);
                glib::Propagation::Stop
            } else if me.selected_task().is_some() {
                me.shift_selected(indent);
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        ui.list_view.add_controller(tab);
    }

    // Ctrl+A selects the tasks in the list wherever the focus is (the
    // sidebar would take it for itself), except in a text field or dialog.
    {
        let all = gtk::EventControllerKey::new();
        all.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(app);
        all.connect_key_pressed(move |_, key, _, state| {
            let Some(me) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let ctrl_only = state
                & (gdk::ModifierType::CONTROL_MASK
                    | gdk::ModifierType::SHIFT_MASK
                    | gdk::ModifierType::ALT_MASK
                    | gdk::ModifierType::SUPER_MASK)
                == gdk::ModifierType::CONTROL_MASK;
            if ctrl_only
                && key == gdk::Key::a
                && me.ui.window.visible_dialog().is_none()
                && !me.typing()
            {
                me.select_all();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        ui.window.add_controller(all);
    }

    // Keys
    let keys = gtk::EventControllerKey::new();
    {
        let weak = Rc::downgrade(app);
        keys.connect_key_pressed(move |_, key, _, state| match weak.upgrade() {
            Some(me) => me.key_pressed(key, state),
            None => glib::Propagation::Proceed,
        });
    }
    ui.window.add_controller(keys);

    // Sync triggers: a timer, the window coming to the front, closing.
    {
        let weak = Rc::downgrade(app);
        glib::timeout_add_local(SYNC_CHECK, move || match weak.upgrade() {
            Some(me) => {
                let due = me.last_sync.get().is_none_or(|t| t.elapsed() >= SYNC_EVERY);
                if due {
                    me.sync_now();
                }
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        let weak = Rc::downgrade(app);
        ui.window.connect_is_active_notify(move |w| {
            let Some(me) = weak.upgrade() else { return };
            let stale = me
                .last_sync
                .get()
                .is_none_or(|t| t.elapsed() > SYNC_ON_FOCUS_AFTER);
            if w.is_active() && stale {
                // After the window has taken the focus: a sync saves pending
                // text and redraws rows.
                glib::idle_add_local_once(move || me.sync_now());
            }
        });
        let weak = Rc::downgrade(app);
        ui.window.connect_close_request(move |_| {
            if let Some(me) = weak.upgrade() {
                me.inspector.flush(&me);
                if me.sync.borrow().is_on() {
                    // A Dropbox sync finishes on worker threads: keep the
                    // app running until it is done.
                    let hold = me.ui.window.application().map(|a| a.hold());
                    me.closing_hold.replace(hold);
                    me.sync_now();
                    if !me.syncing.get() {
                        me.closing_hold.replace(None);
                    }
                }
            }
            glib::Propagation::Proceed
        });
    }
}
