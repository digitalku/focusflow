//! The main window: perspectives on the left, the list in the middle, the
//! inspector on the right. All state lives in [`App`]; every change goes
//! through [`App::act`], which saves, redraws and schedules a sync.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use focusflow_core::compute::Kind;
use focusflow_core::model::Energy;
use focusflow_core::model::{Task, TaskStatus};
use focusflow_core::ops::Outcome;
use focusflow_core::views::{EnergyFilter, Filter, Item, Perspective, Toggles, View};
use focusflow_store::Store;
use focusflow_sync::{ConnectChoice, DeviceMeta, SyncOutcome};
use gtk::{gdk, gio, glib};
use uuid::Uuid;

use crate::inspector::Inspector;
use crate::model::{Model, ModelError, Place};
use crate::paths::Paths;
use crate::rows::{self, RowAction, RowData};
use crate::sync::Sync;

/// After a local change, wait this long for more before syncing.
const SYNC_AFTER_CHANGE: Duration = Duration::from_secs(3);
/// Sync this often while the app runs.
const SYNC_EVERY: Duration = Duration::from_secs(60);
/// When the window comes back to the front, sync if the last one is older.
const SYNC_ON_FOCUS_AFTER: Duration = Duration::from_secs(15);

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

const NAV: [(Nav, &str, &str); 9] = [
    (
        Nav::Perspective(Perspective::Inbox),
        "Inbox",
        "mail-unread-symbolic",
    ),
    (
        Nav::Perspective(Perspective::Projects),
        "Projects",
        "folder-symbolic",
    ),
    (
        Nav::Perspective(Perspective::Tags),
        "Tags",
        "ff-tag-symbolic",
    ),
    (
        Nav::Perspective(Perspective::Forecast),
        "Forecast",
        "x-office-calendar-symbolic",
    ),
    (
        Nav::Perspective(Perspective::Flagged),
        "Flagged",
        "emoji-flags-symbolic",
    ),
    (
        Nav::Perspective(Perspective::NoDate),
        "No Date",
        "night-light-symbolic",
    ),
    (
        Nav::Perspective(Perspective::Review),
        "Review",
        "document-open-recent-symbolic",
    ),
    (
        Nav::Perspective(Perspective::Completed),
        "Completed",
        "object-select-symbolic",
    ),
    (
        Nav::RecentlyDeleted,
        "Recently deleted",
        "user-trash-symbolic",
    ),
];

pub struct Ui {
    pub window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    nav_list: gtk::ListBox,
    nav_counts: Vec<gtk::Label>,
    title: adw::WindowTitle,
    split: adw::OverlaySplitView,
    list_store: gio::ListStore,
    selection: gtk::SingleSelection,
    list_view: gtk::ListView,
    list_stack: gtk::Stack,
    empty: adw::StatusPage,
    quick_add: gtk::Entry,
    search_bar: gtk::SearchBar,
    search_entry: gtk::SearchEntry,
    show_deferred: gtk::CheckButton,
    show_completed: gtk::CheckButton,
    show_waiting: gtk::CheckButton,
    toggles_button: gtk::MenuButton,
    filter_button: gtk::MenuButton,
    filter_energy: gtk::DropDown,
    filter_tags: gtk::Box,
    filter_clear: gtk::Button,
    sync_button: gtk::Button,
    banner: adw::Banner,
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
    search: RefCell<String>,
    collapsed: RefCell<HashSet<Uuid>>,
    rows: RefCell<Vec<RowData>>,
    /// True while the list is being rebuilt (selection signals are ours).
    refreshing: Cell<bool>,
    sync_soon: RefCell<Option<glib::SourceId>>,
    last_sync: Cell<Option<Instant>>,
    last_sync_error: RefCell<Option<String>>,
    asking_choice: Cell<bool>,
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
        let meta = DeviceMeta {
            name: glib::host_name().to_string(),
            platform: "linux".into(),
            app_version: env!("CARGO_PKG_VERSION").into(),
        };
        let sync = Sync::new(&model, meta.clone()).map_err(|e| e.to_string())?;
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
            toggles: RefCell::new(HashMap::new()),
            filter: RefCell::new(Filter::default()),
            search: RefCell::new(String::new()),
            collapsed: RefCell::new(HashSet::new()),
            rows: RefCell::new(Vec::new()),
            refreshing: Cell::new(false),
            sync_soon: RefCell::new(None),
            last_sync: Cell::new(None),
            last_sync_error: RefCell::new(None),
            asking_choice: Cell::new(false),
        });
        connect(&this);
        Inspector::connect(&this);
        this.ui
            .nav_list
            .select_row(this.ui.nav_list.row_at_index(0).as_ref());
        this.refresh();
        this.update_sync_button();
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
        let result = f(&mut self.model.borrow_mut());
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

    pub fn edit_task(self: &Rc<Self>, id: Uuid, edit: impl FnOnce(&mut Task)) {
        self.act(|m| m.edit_task(id, edit));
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
            "1 step is not done yet. Complete it too?".to_string()
        } else {
            format!("{remaining} steps are not done yet. Complete them too?")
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

    pub fn delete_task(self: &Rc<Self>, id: Uuid) {
        let title = self
            .model
            .borrow()
            .snap
            .task(id)
            .map(|t| t.title.clone())
            .unwrap_or_default();
        if self.act(|m| m.delete(id)).is_none() {
            return;
        }
        let toast = adw::Toast::new(&format!("Deleted “{title}”"));
        toast.set_button_label(Some("Undo"));
        let me = self.clone();
        toast.connect_button_clicked(move |_| {
            me.act(|m| m.restore(id));
        });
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
        let i = self.ui.selection.selected() as usize;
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
                (project.map_or(Place::Inbox, Place::Under), false)
            }
            Nav::Perspective(Perspective::Flagged) => (Place::Inbox, true),
            _ => (Place::Inbox, false),
        }
    }

    fn add_from_quick_entry(self: &Rc<Self>) {
        let text = self.ui.quick_add.text().trim().to_string();
        if text.is_empty() {
            return;
        }
        let (place, flagged, tags) = self.place_for_new();
        if let Some(id) = self.act(|m| m.add_from_text(&text, place, flagged, &tags)) {
            self.ui.quick_add.set_text("");
            self.select(Selection::Task(id));
        }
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

    fn new_project(self: &Rc<Self>) {
        let folder = self.selected_folder();
        self.ask_name("New project", move |me, name| {
            me.go(Nav::Perspective(Perspective::Projects));
            if let Some(id) = me.act(|m| m.add_project(&name, folder)) {
                me.select(Selection::Task(id));
            }
        });
    }

    fn new_folder(self: &Rc<Self>) {
        let parent = self.selected_folder();
        self.ask_name("New folder", move |me, name| {
            me.go(Nav::Perspective(Perspective::Projects));
            if let Some(id) = me.act(|m| m.add_folder(&name, parent)) {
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

    /// A perspective as the list shows it: toggles, then the quick filter.
    fn view_of(&self, m: &Model, p: Perspective) -> View {
        m.narrow(m.view(p, self.toggles_for(p)), &self.filter.borrow())
    }

    fn toggles_for(&self, p: Perspective) -> Toggles {
        self.toggles.borrow().get(&p).copied().unwrap_or_default()
    }

    fn go(self: &Rc<Self>, nav: Nav) {
        if let Some(i) = NAV.iter().position(|(n, ..)| *n == nav)
            && let Some(row) = self.ui.nav_list.row_at_index(i as i32)
        {
            self.ui.nav_list.select_row(Some(&row));
        }
    }

    fn nav_changed(self: &Rc<Self>, nav: Nav) {
        if self.nav.get() == nav {
            return;
        }
        self.nav.set(nav);
        self.ui.quick_add.set_visible(nav != Nav::RecentlyDeleted);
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
        let (rows, title) = {
            let m = self.model.borrow();
            let collapsed = self.collapsed.borrow();
            if searching {
                (
                    rows::rows_for(&m, &m.search(&query), &collapsed, false),
                    "Search".to_string(),
                )
            } else {
                match nav {
                    Nav::Perspective(p) => {
                        let view = self.view_of(&m, p);
                        (
                            rows::rows_for(
                                &m,
                                &view,
                                &collapsed,
                                matches!(p, Perspective::Projects | Perspective::Inbox),
                            ),
                            NAV.iter()
                                .find(|(n, ..)| *n == nav)
                                .map(|(_, t, _)| t.to_string())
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
        let filtered =
            !searching && nav != Nav::RecentlyDeleted && !self.filter.borrow().is_empty();
        let count = match rows.iter().filter(|r| r.task_id().is_some()).count() {
            0 => String::new(),
            1 => "1 item".into(),
            n => format!("{n} items"),
        };
        self.ui.title.set_title(&title);
        self.ui
            .title
            .set_subtitle(&match (filtered, count.is_empty()) {
                (true, true) => "Filtered".to_string(),
                (true, false) => format!("Filtered · {count}"),
                (false, _) => count,
            });
        self.update_filter_ui(nav, searching);
        self.update_toggles_ui(nav, searching);
        self.update_counts();
        self.set_rows(rows);

        let empty = self.rows.borrow().is_empty();
        self.ui
            .list_stack
            .set_visible_child_name(if empty { "empty" } else { "list" });
        if empty {
            let (t, d) = if searching {
                ("No matches", "Nothing has that in its title or note.")
            } else if filtered {
                (
                    "Nothing matches the filter",
                    "Clear the filter to see everything.",
                )
            } else {
                match nav {
                    Nav::Perspective(Perspective::Inbox) => {
                        ("Inbox is empty", "Type a task above and press Enter.")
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

        // Keep the selection on the same item, or close the inspector.
        let sel = self.inspector.current();
        let index = sel.and_then(|s| self.index_of(s));
        self.refreshing.set(true);
        match index {
            Some(i) => self.ui.selection.set_selected(i as u32),
            None => self.ui.selection.set_selected(gtk::INVALID_LIST_POSITION),
        }
        self.refreshing.set(false);
        let still_there = sel.is_some_and(|s| self.exists(s));
        let shown = if still_there { sel } else { None };
        self.inspector.load(self, shown);
        self.ui.split.set_show_sidebar(shown.is_some());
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
        let view = self.view_of(&m, p);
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

    /// Replace only the rows that changed, so the list keeps its scroll
    /// position and focus.
    fn set_rows(&self, new: Vec<RowData>) {
        let old = self.rows.replace(new);
        let new = self.rows.borrow();
        let prefix = old
            .iter()
            .zip(new.iter())
            .take_while(|(a, b)| a == b)
            .count();
        let max_suffix = old.len().min(new.len()) - prefix;
        let suffix = old
            .iter()
            .rev()
            .zip(new.iter().rev())
            .take(max_suffix)
            .take_while(|(a, b)| a == b)
            .count();
        let removed = old.len() - prefix - suffix;
        let added: Vec<glib::BoxedAnyObject> = new[prefix..new.len() - suffix]
            .iter()
            .map(|r| glib::BoxedAnyObject::new(r.clone()))
            .collect();
        if removed == 0 && added.is_empty() {
            return;
        }
        self.refreshing.set(true);
        self.ui
            .list_store
            .splice(prefix as u32, removed as u32, &added);
        self.refreshing.set(false);
    }

    fn update_counts(&self) {
        let m = self.model.borrow();
        for (i, (nav, ..)) in NAV.iter().enumerate() {
            let n = match nav {
                Nav::Perspective(
                    p @ (Perspective::Inbox
                    | Perspective::Flagged
                    | Perspective::Review
                    | Perspective::Forecast),
                ) => {
                    let view = m.view(*p, Toggles::default());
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
            Nav::Perspective(p) if !searching => p.toggles(),
            _ => Toggles::default(),
        };
        let any = offered.show_deferred || offered.show_completed || offered.show_waiting;
        self.ui.toggles_button.set_sensitive(any);
        let current = match nav {
            Nav::Perspective(p) => self.toggles_for(p),
            Nav::RecentlyDeleted => Toggles::default(),
        };
        self.refreshing.set(true);
        for (button, on, offered) in [
            (
                &self.ui.show_deferred,
                current.show_deferred,
                offered.show_deferred,
            ),
            (
                &self.ui.show_completed,
                current.show_completed,
                offered.show_completed,
            ),
            (
                &self.ui.show_waiting,
                current.show_waiting,
                offered.show_waiting,
            ),
        ] {
            button.set_active(on && offered);
            button.set_sensitive(offered);
        }
        self.refreshing.set(false);
    }

    fn toggles_changed(self: &Rc<Self>) {
        if self.refreshing.get() {
            return;
        }
        if let Nav::Perspective(p) = self.nav.get() {
            self.toggles.borrow_mut().insert(
                p,
                Toggles {
                    show_deferred: self.ui.show_deferred.is_active(),
                    show_completed: self.ui.show_completed.is_active(),
                    show_waiting: self.ui.show_waiting.is_active(),
                },
            );
            self.refresh();
        }
    }

    /// The filter button: off where it does not apply, highlighted when set.
    /// Tags deleted since are dropped from the filter.
    fn update_filter_ui(&self, nav: Nav, searching: bool) {
        {
            let m = self.model.borrow();
            self.filter
                .borrow_mut()
                .tags
                .retain(|t| m.snap.tag(*t).is_some());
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
        self.refresh();
    }

    fn clear_filter(self: &Rc<Self>) {
        self.filter.replace(Filter::default());
        self.fill_filter();
        self.refresh();
    }

    fn select(self: &Rc<Self>, sel: Selection) {
        if let Some(i) = self.index_of(sel) {
            self.ui.selection.set_selected(i as u32);
            self.ui
                .list_view
                .scroll_to(i as u32, gtk::ListScrollFlags::NONE, None);
        }
        self.inspector.load(self, Some(sel));
        self.ui.split.set_show_sidebar(true);
    }

    fn selection_changed(self: &Rc<Self>) {
        if self.refreshing.get() {
            return;
        }
        let i = self.ui.selection.selected();
        let sel = self.rows.borrow().get(i as usize).and_then(|r| match r {
            RowData::Task(t) => Some(Selection::Task(t.id)),
            RowData::Folder { id, .. } => Some(Selection::Folder(*id)),
            RowData::Tag { id, .. } => Some(Selection::Tag(*id)),
            _ => None,
        });
        self.inspector.load(self, sel);
        self.ui.split.set_show_sidebar(sel.is_some());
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

    fn move_selection(&self, by: i32) {
        let n = self.ui.list_store.n_items() as i32;
        if n == 0 {
            return;
        }
        let cur = self.ui.selection.selected();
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
        self.ui.selection.set_selected(i as u32);
        self.ui
            .list_view
            .scroll_to(i as u32, gtk::ListScrollFlags::FOCUS, None);
    }

    // -----------------------------------------------------------------------
    // Sync

    fn schedule_sync(self: &Rc<Self>, after: Duration) {
        if !self.sync.borrow().is_on() {
            return;
        }
        if let Some(old) = self.sync_soon.borrow_mut().take() {
            old.remove();
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(after, move || {
            if let Some(me) = weak.upgrade() {
                me.sync_soon.borrow_mut().take();
                me.sync_now();
            }
        });
        *self.sync_soon.borrow_mut() = Some(id);
    }

    pub fn sync_now(self: &Rc<Self>) {
        if self.asking_choice.get() {
            return;
        }
        self.inspector.flush(self);
        // A new day changes what is due and available.
        if self.model.borrow().today != chrono::Local::now().date_naive() {
            let _ = self.model.borrow_mut().reload();
            self.refresh();
        }
        let result = {
            let mut sync = self.sync.borrow_mut();
            let mut model = self.model.borrow_mut();
            sync.run(&mut model)
        };
        self.handle_sync_result(result);
    }

    fn connect_sync(self: &Rc<Self>, choice: ConnectChoice) {
        let result = {
            let mut sync = self.sync.borrow_mut();
            let mut model = self.model.borrow_mut();
            sync.connect(&mut model, choice)
        };
        self.handle_sync_result(result);
    }

    fn handle_sync_result(
        self: &Rc<Self>,
        result: Result<Option<SyncOutcome>, crate::sync::Error>,
    ) {
        self.last_sync.set(Some(Instant::now()));
        match result {
            Ok(None) => {}
            Ok(Some(SyncOutcome::Synced(report))) => {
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
        let dialog = adw::AlertDialog::new(
            Some("This sync folder already has data"),
            Some(
                "Merge combines it with the tasks on this computer. You can also keep only one side: \
                 the other side is kept as a backup.",
            ),
        );
        dialog.add_response("cancel", "Don't Sync");
        dialog.add_response("cloud", "Use Folder's Data");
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
                    let backup_path = dir.join(format!("before-use-folder-{stamp}.sqlite"));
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

    fn update_sync_button(&self) {
        let sync = self.sync.borrow();
        let b = &self.ui.sync_button;
        if !sync.is_on() {
            b.set_tooltip_text(Some("Sync is off. Set a sync folder in Preferences."));
            b.remove_css_class("error");
            b.add_css_class("dim-label");
            return;
        }
        b.remove_css_class("dim-label");
        if let Some(e) = self.last_sync_error.borrow().as_ref() {
            b.add_css_class("error");
            b.set_tooltip_text(Some(&format!("Sync failed: {e}")));
        } else {
            b.remove_css_class("error");
            let when = chrono::Local::now().format("%H:%M");
            let folder = sync
                .folder()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            b.set_tooltip_text(Some(&format!(
                "Synced at {when} with {folder}. Sync now (Ctrl+R)"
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

        let group = adw::PreferencesGroup::builder()
            .title("Sync folder")
            .description(
                "Each device writes its own files into this folder and reads the others'. \
                 Use a folder your sync client keeps up to date, for example \
                 ~/Dropbox/Apps/DigitalkuFocusFlow.",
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
            let shown: Rc<RefCell<Vec<adw::ActionRow>>> = Rc::default();
            move || {
                let Some(me) = me.upgrade() else { return };
                let sync = me.sync.borrow();
                let folder = sync.folder();
                folder_row.set_subtitle(&glib::markup_escape_text(
                    &folder
                        .as_ref()
                        .map_or_else(|| "Not syncing".to_string(), |p| p.display().to_string()),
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
        let fill = Rc::new(fill);
        fill();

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
            .application_icon("x-office-calendar-symbolic")
            .version(env!("CARGO_PKG_VERSION"))
            .developer_name("Digitalku")
            .comments("A local-first task manager")
            .build();
        about.present(Some(&self.ui.window));
    }

    fn show_shortcuts(&self) {
        let rows = [
            ("n", "New task"),
            ("/", "Search"),
            ("j / k", "Next / previous item"),
            ("x or Space", "Complete or mark incomplete"),
            ("f", "Flag or unflag"),
            ("w", "Waiting or not"),
            ("t", "Add a tag"),
            ("Delete", "Delete (kept 30 days in Recently deleted)"),
            ("Escape", "Close search, clear the selection"),
            ("Ctrl+1 … Ctrl+9", "Go to a perspective"),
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
            return glib::Propagation::Proceed;
        }
        if state.intersects(gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK) {
            return glib::Propagation::Proceed;
        }
        // Typing in a text field is not a command.
        let typing = gtk::prelude::GtkWindowExt::focus(&self.ui.window)
            .is_some_and(|w| w.is::<gtk::Editable>() || w.is::<gtk::TextView>());
        if key == gdk::Key::Escape {
            if self.ui.search_bar.is_search_mode() {
                self.ui.search_bar.set_search_mode(false);
                return glib::Propagation::Stop;
            }
            if typing {
                self.ui.list_view.grab_focus();
                return glib::Propagation::Stop;
            }
            self.inspector.load(self, None);
            self.ui.selection.set_selected(gtk::INVALID_LIST_POSITION);
            self.ui.split.set_show_sidebar(false);
            return glib::Propagation::Stop;
        }
        if typing {
            return glib::Propagation::Proceed;
        }
        let task = self.selected_task();
        match key {
            gdk::Key::n => {
                self.ui.quick_add.grab_focus();
            }
            gdk::Key::slash => {
                self.ui.search_bar.set_search_mode(true);
                self.ui.search_entry.grab_focus();
            }
            gdk::Key::j => self.move_selection(1),
            gdk::Key::k => self.move_selection(-1),
            gdk::Key::x | gdk::Key::space => {
                if let Some(id) = task {
                    self.toggle_complete(id);
                }
            }
            gdk::Key::f => {
                if let Some(id) = task {
                    let on = self.model.borrow().snap.task(id).is_some_and(|t| t.flagged);
                    self.edit_task(id, move |t| t.flagged = !on);
                }
            }
            gdk::Key::w => {
                if let Some(id) = task {
                    let on = self.model.borrow().snap.task(id).is_some_and(|t| t.waiting);
                    self.act(|m| m.set_waiting(id, !on));
                }
            }
            gdk::Key::t => {
                if task.is_some() {
                    self.ui.split.set_show_sidebar(true);
                    self.inspector.pick_tag();
                }
            }
            gdk::Key::Delete | gdk::Key::KP_Delete => {
                if let Some(id) = task {
                    self.move_selection(1);
                    self.delete_task(id);
                }
            }
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }
}

// ---------------------------------------------------------------------------
// Building

fn build_ui(app: &adw::Application) -> Ui {
    // Sidebar: the perspectives.
    let nav_list = gtk::ListBox::new();
    nav_list.add_css_class("navigation-sidebar");
    let mut nav_counts = Vec::new();
    for (i, (_, label, icon)) in NAV.iter().enumerate() {
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        line.append(&gtk::Image::from_icon_name(icon));
        let l = gtk::Label::new(Some(label));
        l.set_xalign(0.0);
        l.set_hexpand(true);
        line.append(&l);
        let count = gtk::Label::new(None);
        count.add_css_class("dim-label");
        count.add_css_class("numeric");
        count.set_visible(false);
        line.append(&count);
        nav_counts.push(count);
        let row = gtk::ListBoxRow::builder().child(&line).build();
        if i == NAV.len() - 1 {
            // Recently deleted sits apart.
            row.set_margin_top(12);
        }
        nav_list.append(&row);
    }
    let sidebar_header = adw::HeaderBar::new();
    let menu = gio::Menu::new();
    menu.append(Some("_Preferences"), Some("app.preferences"));
    menu.append(Some("_Keyboard Shortcuts"), Some("app.shortcuts"));
    menu.append(Some("_About FocusFlow"), Some("app.about"));
    let menu_button = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .menu_model(&menu)
        .tooltip_text("Main menu")
        .primary(true)
        .build();
    sidebar_header.pack_end(&menu_button);
    let sidebar_view = adw::ToolbarView::new();
    sidebar_view.add_top_bar(&sidebar_header);
    sidebar_view.set_content(Some(
        &gtk::ScrolledWindow::builder()
            .child(&nav_list)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build(),
    ));

    // Content: header, search, quick add, list.
    let title = adw::WindowTitle::new("Inbox", "");
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&title));

    let add_menu = gio::Menu::new();
    add_menu.append(Some("New _Task"), Some("win.new-task"));
    add_menu.append(Some("New _Project"), Some("win.new-project"));
    add_menu.append(Some("New _Folder"), Some("win.new-folder"));
    add_menu.append(Some("New Ta_g"), Some("win.new-tag"));
    let add_button = adw::SplitButton::builder()
        .icon_name("list-add-symbolic")
        .menu_model(&add_menu)
        .tooltip_text("New task (n)")
        .action_name("win.new-task")
        .build();
    header.pack_start(&add_button);

    let show_deferred = gtk::CheckButton::with_label("Show deferred");
    let show_completed = gtk::CheckButton::with_label("Show completed and dropped");
    let show_waiting = gtk::CheckButton::with_label("Show waiting");
    let toggles_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
    toggles_box.append(&show_deferred);
    toggles_box.append(&show_completed);
    toggles_box.append(&show_waiting);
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
        .tooltip_text("Search (/)")
        .build();
    let sync_button = gtk::Button::builder()
        .icon_name("mail-send-receive-symbolic")
        .action_name("win.sync")
        .build();
    let inspector_button = gtk::ToggleButton::builder()
        .icon_name("sidebar-show-right-symbolic")
        .tooltip_text("Inspector")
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

    let quick_add = gtk::Entry::builder()
        .placeholder_text("New task — press n, type, Enter")
        .primary_icon_name("list-add-symbolic")
        .margin_top(8)
        .margin_bottom(4)
        .margin_start(12)
        .margin_end(12)
        .build();

    let list_store = gio::ListStore::new::<glib::BoxedAnyObject>();
    let selection = gtk::SingleSelection::builder()
        .model(&list_store)
        .autoselect(false)
        .can_unselect(true)
        .build();
    selection.set_selected(gtk::INVALID_LIST_POSITION);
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
    let list_stack = gtk::Stack::new();
    list_stack.add_named(&list_scroll, Some("list"));
    list_stack.add_named(&empty, Some("empty"));

    let list_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    list_box.append(&search_bar);
    list_box.append(&quick_add);
    list_box.append(&list_stack);

    let split = adw::OverlaySplitView::builder()
        .content(&list_box)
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
    content_view.set_content(Some(&split));

    let nav_split = adw::NavigationSplitView::builder()
        .sidebar(&adw::NavigationPage::new(&sidebar_view, "FocusFlow"))
        .content(&adw::NavigationPage::new(&content_view, "Tasks"))
        .min_sidebar_width(200.0)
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
    window.add_breakpoint(phone);

    Ui {
        window,
        toasts,
        nav_list,
        nav_counts,
        title,
        split,
        list_store,
        selection,
        list_view,
        list_stack,
        empty,
        quick_add,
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
    }
}

type AppAction = Box<dyn Fn(&Rc<App>)>;

fn connect(app: &Rc<App>) {
    let ui = &app.ui;

    // Rows
    let factory = gtk::SignalListItemFactory::new();
    {
        let weak = Rc::downgrade(app);
        let act: Rc<dyn Fn(RowAction)> = Rc::new(move |a| {
            if let Some(me) = weak.upgrade() {
                // Run after the click handler returns: the action rebuilds
                // the row that holds the button.
                glib::idle_add_local_once(move || me.row_action(a));
            }
        });
        factory.connect_bind(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let Some(obj) = item.item().and_downcast::<glib::BoxedAnyObject>() else {
                return;
            };
            let row = obj.borrow::<RowData>();
            item.set_selectable(!matches!(*row, RowData::Header(_)));
            item.set_activatable(false);
            item.set_child(Some(&rows::make_widget(&row, act.clone())));
        });
        factory.connect_unbind(|_, item| {
            if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
                item.set_child(None::<&gtk::Widget>);
            }
        });
    }
    ui.list_view.set_factory(Some(&factory));
    {
        let weak = Rc::downgrade(app);
        ui.selection.connect_selected_notify(move |_| {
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
    }

    // Toggles
    for b in [&ui.show_deferred, &ui.show_completed, &ui.show_waiting] {
        let weak = Rc::downgrade(app);
        b.connect_toggled(move |_| {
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

    // Quick add
    {
        let weak = Rc::downgrade(app);
        ui.quick_add.connect_activate(move |_| {
            if let Some(me) = weak.upgrade() {
                me.add_from_quick_entry();
            }
        });
    }

    // Window actions
    let actions: [(&str, AppAction); 5] = [
        (
            "new-task",
            Box::new(|me| {
                me.ui.quick_add.grab_focus_without_selecting();
            }),
        ),
        ("new-project", Box::new(|me| me.new_project())),
        ("new-folder", Box::new(|me| me.new_folder())),
        ("new-tag", Box::new(|me| me.new_tag())),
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
    let app_actions: [(&str, AppAction); 3] = [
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
        glib::timeout_add_local(SYNC_EVERY, move || match weak.upgrade() {
            Some(me) => {
                me.sync_now();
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
                me.sync_now();
            }
        });
        let weak = Rc::downgrade(app);
        ui.window.connect_close_request(move |_| {
            if let Some(me) = weak.upgrade() {
                me.inspector.flush(&me);
                if me.sync.borrow().is_on() {
                    me.sync_now();
                }
            }
            glib::Propagation::Proceed
        });
    }
}
