//! The inspector: the one place to edit a task or folder (domain-model §11).
//! Toggles and pickers save at once; text saves after a short pause.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use chrono::NaiveDate;
use focusflow_core::model::{
    Energy, FolderStatus, ProjectStatus, ProjectType, TagStatus, TaskStatus,
};
use gtk::{gdk, glib};
use uuid::Uuid;

use crate::openrow::{repeat_popover, repeat_summary};
use crate::rows::{short_date, valid_color};
use crate::tagfield::{TagField, Target};
use crate::window::{App, Selection};

mod bulk;

/// A status picked in the inspector's segment.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Want {
    Active,
    Waiting,
    Completed,
}

/// Bring the task to the status picked, as the web FocusFlow does: a done
/// or dropped task is reopened first; Waiting is an active task marked as
/// waiting on someone else. Picking the status it already has does nothing.
fn set_status(app: &Rc<App>, id: Uuid, want: Want) {
    let task = app
        .model
        .borrow()
        .snap
        .task(id)
        .map(|t| (t.status, t.waiting));
    let Some((status, waiting)) = task else {
        return;
    };
    let reopened = match status {
        TaskStatus::Completed if want != Want::Completed => app.act(|m| m.uncomplete(id)),
        TaskStatus::Dropped => app.act(|m| m.undrop(id)),
        _ => Some(()),
    };
    if reopened.is_none() {
        return;
    }
    match want {
        Want::Completed => {
            if status != TaskStatus::Completed {
                app.toggle_complete(id);
            }
        }
        Want::Active | Want::Waiting => {
            let on = want == Want::Waiting;
            if waiting != on {
                app.act(|m| m.set_waiting(id, on));
            }
        }
    }
}

/// What a control does to the selected task (or tag).
type TaskHandler = Rc<dyn Fn(&Rc<App>, Uuid)>;

/// The color a tag without one shows in the color button.
const NO_COLOR: &str = "#9ca3af";

/// Titles and names save this long after the last key.
const TEXT_DELAY: Duration = Duration::from_millis(500);
/// A note saves this long after its first unsaved change, or when the cursor
/// leaves it, whichever comes first.
const NOTE_DELAY: Duration = Duration::from_secs(60);

pub struct DateRow {
    pub(crate) row: adw::ActionRow,
    pub(crate) calendar: gtk::Calendar,
    pub(crate) menu: gtk::MenuButton,
    pub(crate) clear: gtk::Button,
}

impl DateRow {
    pub(crate) fn new(title: &str) -> Self {
        let row = adw::ActionRow::builder().title(title).build();
        let calendar = gtk::Calendar::new();
        let popover = gtk::Popover::builder()
            .child(&crate::openrow::date_body(&calendar))
            .build();
        let menu = gtk::MenuButton::builder()
            .icon_name("x-office-calendar-symbolic")
            .popover(&popover)
            .valign(gtk::Align::Center)
            .tooltip_text(format!("Choose {}", title.to_lowercase()))
            .build();
        menu.add_css_class("flat");
        let clear = gtk::Button::builder()
            .icon_name("edit-clear-symbolic")
            .valign(gtk::Align::Center)
            .tooltip_text("Clear")
            .build();
        clear.add_css_class("flat");
        row.add_suffix(&clear);
        row.add_suffix(&menu);
        Self {
            row,
            calendar,
            menu,
            clear,
        }
    }

    pub(crate) fn show(&self, date: Option<NaiveDate>, today: NaiveDate, follows: Option<&str>) {
        let text = match (date, follows) {
            (Some(d), _) => short_date(d, today),
            (None, _) => "None".into(),
        };
        let text = match follows {
            Some(from) => format!("{text} · follows “{from}”"),
            None => text,
        };
        self.row.set_subtitle(&glib::markup_escape_text(&text));
        let editable = follows.is_none();
        self.menu.set_sensitive(editable);
        self.clear.set_sensitive(editable && date.is_some());
        let d = date.unwrap_or(today);
        if let Ok(dt) = glib::DateTime::from_local(
            d.format("%Y").to_string().parse().unwrap_or(2026),
            d.format("%m").to_string().parse().unwrap_or(1),
            d.format("%d").to_string().parse().unwrap_or(1),
            0,
            0,
            0.0,
        ) {
            self.calendar.set_date(&dt);
        }
    }

    fn picked(&self) -> Option<NaiveDate> {
        let dt = self.calendar.date();
        NaiveDate::from_ymd_opt(dt.year(), dt.month() as u32, dt.day_of_month() as u32)
    }
}

/// The status row as in the web FocusFlow: "Status: Active" over one
/// segment (Active, Waiting, Completed) with the current one filled, then
/// Drop and Delete. Icons, so the row is as wide whatever the state.
struct StatusControls {
    root: gtk::Box,
    label: gtk::Label,
    active: gtk::ToggleButton,
    waiting: gtk::ToggleButton,
    complete: gtk::ToggleButton,
    drop: gtk::ToggleButton,
    delete: gtk::Button,
}

impl StatusControls {
    fn new() -> Self {
        let label = gtk::Label::new(None);
        label.set_xalign(0.0);
        label.add_css_class("caption");
        label.add_css_class("ff-status-label");
        let segment_button = |icon: &str, class: &str| {
            let b = gtk::ToggleButton::builder()
                .icon_name(icon)
                .width_request(48)
                .build();
            b.add_css_class(class);
            b
        };
        let active = segment_button("media-playback-start-symbolic", "ff-status-active");
        let waiting = segment_button("ff-waiting-symbolic", "ff-status-waiting");
        let complete = segment_button("object-select-symbolic", "ff-status-complete");
        let segment = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        segment.add_css_class("linked");
        segment.add_css_class("ff-status-segment");
        segment.append(&active);
        segment.append(&waiting);
        segment.append(&complete);
        let drop = gtk::ToggleButton::builder()
            .icon_name("action-unavailable-symbolic")
            .width_request(40)
            .build();
        drop.add_css_class("ff-status-drop");
        let delete = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Delete (kept 30 days in Recently deleted)")
            .width_request(40)
            .build();
        delete.add_css_class("ff-status-delete");
        let status_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        status_row.append(&segment);
        status_row.append(&drop);
        status_row.append(&delete);
        let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
        root.append(&label);
        root.append(&status_row);
        Self {
            root,
            label,
            active,
            waiting,
            complete,
            drop,
            delete,
        }
    }
}

pub struct Inspector {
    pub root: gtk::ScrolledWindow,
    task_box: gtk::Box,
    folder_box: gtk::Box,

    title: adw::EntryRow,
    note: gtk::TextView,
    place: adw::ComboRow,
    place_ids: RefCell<Vec<Option<Uuid>>>,
    place_labels: RefCell<Vec<String>>,
    project_switch: adw::SwitchRow,
    flagged: adw::SwitchRow,
    waiting: gtk::ToggleButton,
    start: DateRow,
    due: DateRow,
    /// Repeat: its rule in words, and a popover made afresh as it opens.
    repeat: adw::ActionRow,
    repeat_menu: gtk::MenuButton,
    energy: adw::ComboRow,
    sequential: adw::SwitchRow,
    complete_with_children: adw::SwitchRow,

    tags: TagField,
    default_tags: TagField,

    project_group: adw::PreferencesGroup,
    ptype: adw::ComboRow,
    pstatus: adw::ComboRow,
    review: adw::ActionRow,
    reviewed: gtk::Button,
    project_focus: gtk::Button,

    status_label: gtk::Label,
    active: gtk::ToggleButton,
    complete: gtk::ToggleButton,
    drop: gtk::ToggleButton,
    delete: gtk::Button,

    folder_name: adw::EntryRow,
    folder_dropped: adw::SwitchRow,
    folder_delete: gtk::Button,
    folder_focus: gtk::Button,

    tag_box: gtk::Box,
    empty_box: gtk::Box,
    tag_name: adw::EntryRow,
    tag_parent: adw::ComboRow,
    tag_parent_ids: RefCell<Vec<Option<Uuid>>>,
    tag_parent_labels: RefCell<Vec<String>>,
    tag_status: adw::ComboRow,
    tag_color_row: adw::ActionRow,
    tag_color: gtk::ColorDialogButton,
    tag_color_clear: gtk::Button,
    tag_delete: gtk::Button,

    /// Several tasks selected: the page that edits them together.
    bulk: bulk::Bulk,
    many: RefCell<Vec<Uuid>>,
    /// Rows picked in Recently deleted: the page that restores them.
    restore_box: gtk::Box,
    restore_heading: gtk::Label,
    restore_button: gtk::Button,
    purge_button: gtk::Button,
    deleted: RefCell<Vec<Uuid>>,

    current: Cell<Option<Selection>>,
    loading: Cell<bool>,
    /// Bumped on every text change; a pending save runs only if it is still
    /// the latest.
    text_gen: Cell<u64>,
    text_dirty: Cell<bool>,
    /// When the pending save runs.
    text_due: Cell<Option<Instant>>,
}

fn strings(items: &[&str]) -> gtk::StringList {
    gtk::StringList::new(items)
}

/// A row with a button that focuses on the item (or unfocuses).
fn focus_row(subtitle: &str) -> (adw::ActionRow, gtk::Button) {
    let row = adw::ActionRow::builder()
        .title("Focus")
        .subtitle(subtitle)
        .build();
    let button = gtk::Button::builder()
        .label("Focus")
        .valign(gtk::Align::Center)
        .action_name("win.focus")
        .tooltip_text("Ctrl+Shift+F")
        .build();
    row.add_suffix(&button);
    (row, button)
}

fn show_focus(button: &gtk::Button, on: bool) {
    button.set_label(if on { "Unfocus" } else { "Focus" });
}

impl Inspector {
    pub fn new() -> Self {
        let title = adw::EntryRow::builder().title("Title").build();
        let note = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .top_margin(8)
            .bottom_margin(8)
            .left_margin(10)
            .right_margin(10)
            .height_request(96)
            .accepts_tab(false)
            .build();
        note.add_css_class("ff-note");
        let note_frame = gtk::Frame::builder().child(&note).build();
        note_frame.add_css_class("view");

        let place = adw::ComboRow::builder().title("Project").build();
        let project_switch = adw::SwitchRow::builder()
            .title("Use as project")
            .subtitle("Its subtasks become the project's actions")
            .build();
        let flagged = adw::SwitchRow::builder().title("Flagged").build();
        let start = DateRow::new("Start");
        let due = DateRow::new("Due");
        let repeat = adw::ActionRow::builder().title("Repeat").build();
        let repeat_menu = gtk::MenuButton::builder()
            .icon_name("media-playlist-repeat-symbolic")
            .valign(gtk::Align::Center)
            .tooltip_text("Change how it repeats")
            .build();
        repeat_menu.add_css_class("flat");
        repeat.add_suffix(&repeat_menu);
        repeat.set_activatable_widget(Some(&repeat_menu));
        let energy = adw::ComboRow::builder()
            .title("Energy")
            .model(&strings(&["Not set", "Low", "Medium", "High"]))
            .build();
        let sequential = adw::SwitchRow::builder()
            .title("Subtasks in order")
            .subtitle("Only the first remaining subtask is available")
            .build();
        let complete_with_children = adw::SwitchRow::builder()
            .title("Complete with last subtask")
            .build();

        let main = adw::PreferencesGroup::new();
        main.add(&title);
        let details = adw::PreferencesGroup::builder().title("Details").build();
        for w in [
            place.upcast_ref::<gtk::Widget>(),
            project_switch.upcast_ref(),
            flagged.upcast_ref(),
            start.row.upcast_ref(),
            due.row.upcast_ref(),
            repeat.upcast_ref(),
            energy.upcast_ref(),
            sequential.upcast_ref(),
            complete_with_children.upcast_ref(),
        ] {
            details.add(w);
        }

        let tags = TagField::new(Target::Task);
        let default_tags = TagField::new(Target::Defaults);

        let ptype = adw::ComboRow::builder()
            .title("Type")
            .model(&strings(&["Parallel", "Sequential", "Single actions"]))
            .build();
        let pstatus = adw::ComboRow::builder()
            .title("Status")
            .model(&strings(&["Active", "On hold"]))
            .build();
        let review = adw::ActionRow::builder().title("Next review").build();
        let reviewed = gtk::Button::builder()
            .label("Mark reviewed")
            .valign(gtk::Align::Center)
            .build();
        review.add_suffix(&reviewed);
        let project_group = adw::PreferencesGroup::builder().title("Project").build();
        project_group.add(&ptype);
        project_group.add(&pstatus);
        project_group.add(&review);
        let (focus_row_p, project_focus) = focus_row("Show only this project everywhere");
        project_group.add(&focus_row_p);

        let StatusControls {
            root: buttons,
            label: status_label,
            active,
            waiting,
            complete,
            drop,
            delete,
        } = StatusControls::new();
        let task_box = gtk::Box::new(gtk::Orientation::Vertical, 18);
        task_box.append(&buttons);
        task_box.append(&main);
        task_box.append(&note_frame);
        task_box.append(&tags.group);
        task_box.append(&details);
        task_box.append(&project_group);
        task_box.append(&default_tags.group);

        let folder_name = adw::EntryRow::builder().title("Folder name").build();
        let folder_dropped = adw::SwitchRow::builder()
            .title("Dropped")
            .subtitle("Hide this folder and its projects")
            .build();
        let folder_group = adw::PreferencesGroup::new();
        folder_group.add(&folder_name);
        folder_group.add(&folder_dropped);
        let (focus_row_f, folder_focus) = focus_row("Show only what is in this folder");
        folder_group.add(&focus_row_f);
        let folder_delete = gtk::Button::with_label("Delete folder");
        folder_delete.add_css_class("destructive-action");
        folder_delete.set_tooltip_text(Some("Its projects and folders move up one level"));
        let folder_box = gtk::Box::new(gtk::Orientation::Vertical, 18);
        folder_box.append(&folder_group);
        folder_box.append(&folder_delete);

        let tag_name = adw::EntryRow::builder().title("Tag name").build();
        let tag_parent = adw::ComboRow::builder().title("Inside").build();
        let tag_status = adw::ComboRow::builder()
            .title("Status")
            .model(&strings(&["Active", "On hold", "Dropped"]))
            .build();
        let tag_color = gtk::ColorDialogButton::new(Some(
            gtk::ColorDialog::builder()
                .with_alpha(false)
                .title("Tag color")
                .build(),
        ));
        tag_color.set_valign(gtk::Align::Center);
        let tag_color_clear = gtk::Button::builder()
            .icon_name("edit-clear-symbolic")
            .valign(gtk::Align::Center)
            .tooltip_text("No color")
            .build();
        tag_color_clear.add_css_class("flat");
        let tag_color_row = adw::ActionRow::builder().title("Color").build();
        tag_color_row.add_suffix(&tag_color_clear);
        tag_color_row.add_suffix(&tag_color);
        let tag_group = adw::PreferencesGroup::new();
        tag_group.add(&tag_name);
        tag_group.add(&tag_parent);
        tag_group.add(&tag_status);
        tag_group.add(&tag_color_row);
        let tag_hint = gtk::Label::builder()
            .label("On hold: its actions are not available. Dropped: the tag is retired and hidden, and stays on its actions.")
            .wrap(true)
            .xalign(0.0)
            .build();
        tag_hint.add_css_class("dim-label");
        tag_hint.add_css_class("caption");
        let tag_delete = gtk::Button::with_label("Delete tag");
        tag_delete.add_css_class("destructive-action");
        tag_delete.set_tooltip_text(Some("Its actions stay; tags inside it move up one level"));
        let tag_box = gtk::Box::new(gtk::Orientation::Vertical, 18);
        tag_box.append(&tag_group);
        tag_box.append(&tag_hint);
        tag_box.append(&tag_delete);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.set_margin_top(12);
        content.set_margin_bottom(24);
        content.set_margin_start(12);
        content.set_margin_end(12);
        content.append(&task_box);
        content.append(&folder_box);
        content.append(&tag_box);
        let bulk = bulk::Bulk::new();
        content.append(&bulk.root);
        let restore_heading = gtk::Label::new(None);
        restore_heading.set_xalign(0.0);
        restore_heading.add_css_class("title-3");
        let restore_hint = gtk::Label::builder()
            .label("Deleted tasks are kept 30 days, then removed for good. Restoring brings back their subtasks too, where they were. Delete Now removes them at once, with no undo.")
            .wrap(true)
            .xalign(0.0)
            .build();
        restore_hint.add_css_class("dim-label");
        let restore_button = gtk::Button::builder()
            .label("Restore")
            .halign(gtk::Align::Start)
            .build();
        restore_button.add_css_class("suggested-action");
        restore_button.add_css_class("pill");
        let purge_button = gtk::Button::builder()
            .label("Delete Now")
            .tooltip_text("Remove for good, on every device (Delete)")
            .build();
        purge_button.add_css_class("destructive-action");
        purge_button.add_css_class("pill");
        let restore_buttons = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        restore_buttons.append(&restore_button);
        restore_buttons.append(&purge_button);
        let restore_box = gtk::Box::new(gtk::Orientation::Vertical, 18);
        restore_box.append(&restore_heading);
        restore_box.append(&restore_hint);
        restore_box.append(&restore_buttons);
        restore_box.set_visible(false);
        content.append(&restore_box);
        // Shown when nothing is selected: the inspector stays open.
        let empty_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        empty_box.append(
            &adw::StatusPage::builder()
                .icon_name("sidebar-show-right-symbolic")
                .title("Nothing selected")
                .description("Select a task, project, folder or tag to see it here.")
                .build(),
        );
        empty_box.set_visible(false);
        content.append(&empty_box);
        let clamp = adw::Clamp::builder()
            .child(&content)
            .maximum_size(480)
            .build();
        let root = gtk::ScrolledWindow::builder()
            .child(&clamp)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .width_request(320)
            .build();

        Self {
            root,
            task_box,
            folder_box,
            title,
            note,
            place,
            place_ids: RefCell::new(Vec::new()),
            place_labels: RefCell::new(Vec::new()),
            project_switch,
            flagged,
            waiting,
            start,
            due,
            repeat,
            repeat_menu,
            energy,
            sequential,
            complete_with_children,
            tags,
            default_tags,
            project_group,
            ptype,
            pstatus,
            review,
            reviewed,
            project_focus,
            status_label,
            active,
            complete,
            drop,
            delete,
            folder_name,
            folder_dropped,
            folder_delete,
            folder_focus,
            tag_box,
            empty_box,
            tag_name,
            tag_parent,
            tag_parent_ids: RefCell::new(Vec::new()),
            tag_parent_labels: RefCell::new(Vec::new()),
            tag_status,
            tag_color_row,
            tag_color,
            tag_color_clear,
            tag_delete,
            bulk,
            many: RefCell::new(Vec::new()),
            restore_box,
            restore_heading,
            restore_button,
            purge_button,
            deleted: RefCell::new(Vec::new()),
            current: Cell::new(None),
            loading: Cell::new(false),
            text_gen: Cell::new(0),
            text_dirty: Cell::new(false),
            text_due: Cell::new(None),
        }
    }

    pub fn current(&self) -> Option<Selection> {
        self.current.get()
    }

    /// The tasks shown together, when several are selected.
    pub fn many(&self) -> Vec<Uuid> {
        self.many.borrow().clone()
    }

    /// The deleted tasks picked in Recently deleted.
    pub fn deleted(&self) -> Vec<Uuid> {
        self.deleted.borrow().clone()
    }

    /// Show deleted tasks picked in Recently deleted, to restore.
    pub fn load_deleted(&self, app: &Rc<App>, ids: Vec<Uuid>) {
        if ids.is_empty() {
            return self.load(app, None);
        }
        self.many.borrow_mut().clear();
        self.current.set(None);
        self.restore_heading.set_label(&match ids.len() {
            1 => "1 deleted task".to_string(),
            n => format!("{n} deleted tasks"),
        });
        self.restore_button.set_label(&match ids.len() {
            1 => "Restore".to_string(),
            n => format!("Restore {n} tasks"),
        });
        self.purge_button.set_label(&match ids.len() {
            1 => "Delete Now".to_string(),
            n => format!("Delete {n} Now"),
        });
        *self.deleted.borrow_mut() = ids;
        self.show_page(&self.restore_box);
    }

    /// Show several tasks, to edit together.
    pub fn load_many(&self, app: &Rc<App>, ids: Vec<Uuid>) {
        if self.current.get().is_some() {
            self.flush(app);
        }
        self.deleted.borrow_mut().clear();
        self.current.set(None);
        self.loading.set(true);
        self.bulk.load(app, &ids);
        *self.many.borrow_mut() = ids;
        self.show_page(&self.bulk.root);
        self.loading.set(false);
    }

    fn text_has_focus(&self) -> bool {
        let Some(root) = self.root.root() else {
            return false;
        };
        let Some(focus) = root.focus() else {
            return false;
        };
        focus.is_ancestor(&self.title)
            || focus == *self.note.upcast_ref::<gtk::Widget>()
            || focus.is_ancestor(&self.folder_name)
            || focus.is_ancestor(&self.tag_name)
            || self.tags.holds(&focus)
            || self.default_tags.holds(&focus)
    }

    /// Show `sel`. Text being edited keeps its content when `sel` is already
    /// shown, so a refresh never moves the cursor.
    pub fn load(&self, app: &Rc<App>, sel: Option<Selection>) {
        let same = self.current.get() == sel;
        if !same {
            self.flush(app);
        }
        self.many.borrow_mut().clear();
        self.deleted.borrow_mut().clear();
        self.current.set(sel);
        self.loading.set(true);
        let keep_text = same && self.text_has_focus();
        match sel {
            Some(Selection::Task(id)) => self.load_task(app, id, keep_text),
            Some(Selection::Folder(id)) => self.load_folder(app, id, keep_text),
            Some(Selection::Tag(id)) => self.load_tag(app, id, keep_text),
            None => self.show_page(&self.empty_box),
        }
        self.loading.set(false);
    }

    fn show_page(&self, page: &gtk::Box) {
        for b in [
            &self.task_box,
            &self.folder_box,
            &self.tag_box,
            &self.empty_box,
            &self.bulk.root,
            &self.restore_box,
        ] {
            b.set_visible(b == page);
        }
    }

    fn load_task(&self, app: &App, id: Uuid, keep_text: bool) {
        let m = app.model.borrow();
        let (Some(t), Some(s)) = (m.snap.task(id), m.computed.get(id)) else {
            return;
        };
        self.show_page(&self.task_box);
        self.tags.load(&m, id);
        if !keep_text {
            if self.title.text() != t.title {
                self.title.set_text(&t.title);
            }
            let buf = self.note.buffer();
            let (a, b) = buf.bounds();
            if buf.text(&a, &b, false) != t.note {
                buf.set_text(&t.note);
            }
            self.text_dirty.set(false);
        }

        // Project (for actions) or folder (for projects).
        let mut ids: Vec<Option<Uuid>> = Vec::new();
        let mut labels: Vec<String> = Vec::new();
        let selected = if t.is_project() {
            self.place.set_title("Folder");
            ids.push(None);
            labels.push("No folder".into());
            for (fid, name, depth) in m.folders() {
                ids.push(Some(fid));
                labels.push(format!("{}{}", "    ".repeat(depth as usize), name));
            }
            ids.iter().position(|x| *x == t.folder_id).unwrap_or(0)
        } else {
            self.place.set_title("Project");
            ids.push(None);
            labels.push("Inbox".into());
            let current = m.project_of(id).map(|p| p.id);
            for (pid, name) in m.projects() {
                ids.push(Some(pid));
                labels.push(name);
            }
            if let Some(c) = current
                && !ids.contains(&Some(c))
            {
                // A completed or dropped project still shows as current.
                ids.push(Some(c));
                labels.push(m.snap.task(c).map(|p| p.title.clone()).unwrap_or_default());
            }
            ids.iter().position(|x| *x == current).unwrap_or(0)
        };
        // Replacing the model of an open drop-down while it reports a choice
        // can wedge GTK: only replace it when the choices changed.
        if *self.place_labels.borrow() != labels {
            let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            self.place.set_model(Some(&strings(&label_refs)));
            *self.place_labels.borrow_mut() = labels;
        }
        if self.place.selected() != selected as u32 {
            self.place.set_selected(selected as u32);
        }
        *self.place_ids.borrow_mut() = ids;

        let at_root = t.parent_id.is_none();
        self.project_switch.set_visible(at_root);
        self.project_switch.set_active(t.is_project());
        self.flagged.set_active(t.flagged);
        self.waiting.set_visible(!t.is_project());

        let follows = (!m.owns_dates(id))
            .then(|| s.top_level_id.and_then(|tl| m.snap.task(tl)))
            .flatten()
            .map(|tl| tl.title.clone());
        let follows = follows.as_deref();
        let (start, due) = if follows.is_some() {
            (s.effective_start, s.effective_due)
        } else {
            (t.start_date, t.due_date)
        };
        self.start.show(start, m.today, follows);
        self.due.show(due, m.today, follows);
        let may_repeat = focusflow_core::repeat::may_repeat(&m.snap, t);
        self.repeat.set_visible(may_repeat);
        self.repeat
            .set_subtitle(&match t.repeat.filter(|_| may_repeat) {
                Some(r) => glib::markup_escape_text(&repeat_summary(&r, t.start_date)).to_string(),
                None => "Never".to_string(),
            });
        let energy = if follows.is_some() {
            s.effective_energy
        } else {
            t.energy
        };
        self.energy.set_selected(match energy {
            None => 0,
            Some(Energy::Low) => 1,
            Some(Energy::Medium) => 2,
            Some(Energy::High) => 3,
        });
        self.energy.set_sensitive(follows.is_none());
        self.energy.set_subtitle(&match follows {
            Some(f) => glib::markup_escape_text(&format!("Follows “{f}”")).to_string(),
            None => String::new(),
        });

        self.sequential.set_visible(!t.is_project());
        self.sequential.set_active(t.sequential);
        self.complete_with_children
            .set_active(t.complete_with_children);

        self.project_group.set_visible(t.is_project());
        self.default_tags.group.set_visible(t.is_project());
        if t.is_project() {
            self.default_tags.load(&m, id);
        }
        if let Some(p) = &t.project {
            self.ptype.set_selected(match p.kind {
                ProjectType::Parallel => 0,
                ProjectType::Sequential => 1,
                ProjectType::SingleActions => 2,
            });
            self.pstatus.set_selected(match p.status {
                ProjectStatus::Active => 0,
                ProjectStatus::OnHold => 1,
            });
            let next = p
                .next_review_at
                .map_or_else(|| "Not scheduled".to_string(), |d| short_date(d, m.today));
            let every = p
                .review_every
                .map_or_else(|| "never".to_string(), |r| format!("every {r}"));
            self.review
                .set_subtitle(&glib::markup_escape_text(&format!("{next} ({every})")));
            show_focus(&self.project_focus, app.focus_id() == Some(id));
        }

        self.show_status(t.status, t.waiting);
    }

    /// The status row: the segment shows Active, Waiting or Completed (none
    /// when dropped), Drop is pressed while dropped. Waiting counts only
    /// while the task is still to be done, as in the list.
    fn show_status(&self, status: TaskStatus, waiting: bool) {
        let loading = self.loading.replace(true);
        let done = status == TaskStatus::Completed;
        let dropped = status == TaskStatus::Dropped;
        let waiting = waiting && status == TaskStatus::Active;
        self.active
            .set_active(status == TaskStatus::Active && !waiting);
        self.waiting.set_active(waiting);
        self.complete.set_active(done);
        self.drop.set_active(dropped);
        let word = if dropped {
            "Dropped"
        } else if done {
            "Completed"
        } else if waiting {
            "Waiting"
        } else {
            "Active"
        };
        self.status_label
            .set_markup(&format!("Status: <b>{word}</b>"));
        self.active.set_tooltip_text(Some("Active"));
        self.waiting
            .set_tooltip_text(Some("Waiting: still to do, waiting on someone else (w)"));
        self.complete.set_tooltip_text(Some("Completed (x)"));
        self.drop.set_tooltip_text(Some(if dropped {
            "Dropped. Click to undrop"
        } else {
            "Drop: no longer to be done"
        }));
        self.loading.set(loading);
    }

    /// Put the buttons back as the task is: a click toggles them before the
    /// change is made, and a change can be cancelled.
    fn reset_status(&self, app: &App, id: Uuid) {
        let task = app
            .model
            .borrow()
            .snap
            .task(id)
            .map(|t| (t.status, t.waiting));
        if let Some((status, waiting)) = task {
            self.show_status(status, waiting);
        }
    }

    fn load_folder(&self, app: &App, id: Uuid, keep_text: bool) {
        let m = app.model.borrow();
        let Some(f) = m.snap.folder(id) else { return };
        self.show_page(&self.folder_box);
        if !keep_text && self.folder_name.text() != f.name {
            self.folder_name.set_text(&f.name);
        }
        self.folder_dropped
            .set_active(f.status == FolderStatus::Dropped);
        show_focus(&self.folder_focus, app.focus_id() == Some(id));
    }

    fn load_tag(&self, app: &App, id: Uuid, keep_text: bool) {
        let m = app.model.borrow();
        let Some(t) = m.snap.tag(id) else { return };
        self.show_page(&self.tag_box);
        if !keep_text && self.tag_name.text() != t.name {
            self.tag_name.set_text(&t.name);
        }
        // Any tag but this one and the ones inside it.
        let inside = focusflow_core::views::tag_with_descendants(&m.snap, id);
        let mut ids = vec![None];
        let mut labels = vec!["Top level".to_string()];
        for (tid, name, depth) in m.tags() {
            if !inside.contains(&tid) {
                ids.push(Some(tid));
                labels.push(format!("{}{}", "    ".repeat(depth as usize), name));
            }
        }
        if let Some(p) = t.parent_id
            && !ids.contains(&Some(p))
        {
            // A dropped parent still shows as current.
            ids.push(Some(p));
            labels.push(m.tag_path(p));
        }
        let selected = ids.iter().position(|x| *x == t.parent_id).unwrap_or(0);
        if *self.tag_parent_labels.borrow() != labels {
            let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            self.tag_parent.set_model(Some(&strings(&refs)));
            *self.tag_parent_labels.borrow_mut() = labels;
        }
        if self.tag_parent.selected() != selected as u32 {
            self.tag_parent.set_selected(selected as u32);
        }
        *self.tag_parent_ids.borrow_mut() = ids;
        let status = match t.status {
            TagStatus::Active => 0,
            TagStatus::OnHold => 1,
            TagStatus::Dropped => 2,
        };
        if self.tag_status.selected() != status {
            self.tag_status.set_selected(status);
        }
        let color = t.color.as_deref().filter(|c| valid_color(c));
        if let Ok(rgba) = gdk::RGBA::parse(color.unwrap_or(NO_COLOR)) {
            self.tag_color.set_rgba(&rgba);
        }
        self.tag_color_row
            .set_subtitle(if color.is_some() { "" } else { "None" });
        self.tag_color_clear.set_sensitive(color.is_some());
    }

    /// Open the tag picker for the selected task.
    pub fn pick_tag(&self) {
        if matches!(self.current.get(), Some(Selection::Task(_))) {
            self.tags.popup();
        }
    }

    /// Forget unsaved text (the item it belongs to is going away).
    pub fn discard_text(&self) {
        self.text_dirty.set(false);
        self.text_due.set(None);
    }

    /// Save pending text now.
    pub fn flush(&self, app: &Rc<App>) {
        self.text_due.set(None);
        if !self.text_dirty.replace(false) {
            return;
        }
        match self.current.get() {
            Some(Selection::Task(id)) => {
                let title = self.title.text().to_string();
                let buf = self.note.buffer();
                let (a, b) = buf.bounds();
                let note = buf.text(&a, &b, false).to_string();
                app.edit_task(id, move |t| {
                    t.title = title;
                    t.note = note;
                });
            }
            Some(Selection::Folder(id)) => {
                let name = self.folder_name.text().to_string();
                app.act(|m| m.edit_folder(id, move |f| f.name = name));
            }
            Some(Selection::Tag(id)) => {
                let name = self.tag_name.text().trim().to_string();
                if !name.is_empty() {
                    app.act(|m| m.edit_tag(id, move |t| t.name = name));
                }
            }
            None => {}
        }
    }

    /// A title or name changed: save shortly after the last key.
    fn text_changed(&self, app: &Rc<App>) {
        if self.loading.get() {
            return;
        }
        self.save_in(app, TEXT_DELAY);
    }

    /// The note changed: save a minute after the first unsaved change, so
    /// typing does not write (and sync) on every pause.
    fn note_changed(&self, app: &Rc<App>) {
        if self.loading.get() {
            return;
        }
        if self.text_dirty.get() && self.text_due.get().is_some() {
            // A save is already on its way, at most a minute from now.
            return;
        }
        self.save_in(app, NOTE_DELAY);
    }

    fn save_in(&self, app: &Rc<App>, delay: Duration) {
        self.text_dirty.set(true);
        self.text_due.set(Some(Instant::now() + delay));
        let generation = self.text_gen.get() + 1;
        self.text_gen.set(generation);
        let weak = Rc::downgrade(app);
        glib::timeout_add_local_once(delay, move || {
            if let Some(app) = weak.upgrade()
                && app.inspector.text_gen.get() == generation
            {
                app.inspector.flush(&app);
            }
        });
    }

    /// Wire the signals; called once the app exists.
    pub fn connect(app: &Rc<App>) {
        let me = &app.inspector;
        let weak = Rc::downgrade(app);
        // Each handler gets the app back, skips while loading, and works on
        // the selected task.
        let with_task = move |f: TaskHandler| {
            let weak = weak.clone();
            move || {
                let Some(app) = weak.upgrade() else { return };
                if app.inspector.loading.get() {
                    return;
                }
                if let Some(Selection::Task(id)) = app.inspector.current.get() {
                    // Act once the widget has finished reporting the change:
                    // the edit redraws this very widget. High priority runs it
                    // before the next input event.
                    let f = f.clone();
                    glib::idle_add_local_full(glib::Priority::HIGH, move || {
                        f(&app, id);
                        glib::ControlFlow::Break
                    });
                }
            }
        };

        {
            let w = Rc::downgrade(app);
            me.title.connect_changed(move |_| {
                if let Some(app) = w.upgrade() {
                    app.inspector.text_changed(&app);
                }
            });
            let w = Rc::downgrade(app);
            me.title.connect_entry_activated(move |_| {
                if let Some(app) = w.upgrade() {
                    app.inspector.flush(&app);
                }
            });
            let w = Rc::downgrade(app);
            me.note.buffer().connect_changed(move |_| {
                if let Some(app) = w.upgrade() {
                    app.inspector.note_changed(&app);
                }
            });
            // Leaving the note saves it, once the focus has moved: saving
            // redraws rows, and redrawing the row the focus is going to
            // while GTK moves it there hangs GTK.
            let leave = gtk::EventControllerFocus::new();
            let w = Rc::downgrade(app);
            leave.connect_leave(move |_| {
                let w = w.clone();
                glib::idle_add_local_full(glib::Priority::HIGH, move || {
                    if let Some(app) = w.upgrade() {
                        app.inspector.flush(&app);
                    }
                    glib::ControlFlow::Break
                });
            });
            me.note.add_controller(leave);
            for entry in [&me.folder_name, &me.tag_name] {
                let w = Rc::downgrade(app);
                entry.connect_changed(move |_| {
                    if let Some(app) = w.upgrade() {
                        app.inspector.text_changed(&app);
                    }
                });
            }
        }

        let f = with_task(Rc::new(|app, id| {
            let idx = app.inspector.place.selected() as usize;
            let Some(target) = app.inspector.place_ids.borrow().get(idx).copied() else {
                return;
            };
            let is_project = app
                .model
                .borrow()
                .snap
                .task(id)
                .is_some_and(|t| t.is_project());
            // Moved elsewhere, it stays in the list until the user leaves it.
            app.keep_in_view([id]);
            if is_project {
                app.act(|m| m.move_project(id, target));
            } else {
                app.act(|m| m.move_task(id, target));
            }
        }));
        me.place.connect_selected_notify(move |_| f());

        let f = with_task(Rc::new(|app, id| {
            let on = app.inspector.project_switch.is_active();
            app.keep_in_view([id]);
            app.act(|m| m.set_project(id, on));
        }));
        me.project_switch.connect_active_notify(move |_| f());

        let f = with_task(Rc::new(|app, id| {
            let on = app.inspector.flagged.is_active();
            app.edit_task(id, move |t| t.flagged = on);
        }));
        me.flagged.connect_active_notify(move |_| f());

        for (button, want) in [
            (&me.active, Want::Active),
            (&me.waiting, Want::Waiting),
            (&me.complete, Want::Completed),
        ] {
            let f = with_task(Rc::new(move |app, id| {
                app.inspector.reset_status(app, id);
                set_status(app, id, want);
            }));
            button.connect_clicked(move |_| f());
        }

        for (which, row) in [(0, &me.start), (1, &me.due)] {
            let f = with_task(Rc::new(move |app, id| {
                let row = if which == 0 {
                    &app.inspector.start
                } else {
                    &app.inspector.due
                };
                let d = row.picked();
                row.menu.popdown();
                app.edit_task(id, move |t| {
                    if which == 0 {
                        t.start_date = d;
                    } else {
                        t.due_date = d;
                    }
                });
            }));
            crate::openrow::on_day_picked(&row.calendar, move |_| f());
            let f = with_task(Rc::new(move |app, id| {
                app.edit_task(id, move |t| {
                    if which == 0 {
                        t.start_date = None;
                    } else {
                        t.due_date = None;
                    }
                });
            }));
            row.clear.connect_clicked(move |_| f());
        }

        // The repeat popover is made as it opens, from the task as it is
        // then; closing it saves a changed rule.
        {
            let w = Rc::downgrade(app);
            me.repeat_menu.set_create_popup_func(move |menu| {
                let Some(app) = w.upgrade() else { return };
                let Some(Selection::Task(id)) = app.inspector.current.get() else {
                    return;
                };
                let (rule, start) = {
                    let m = app.model.borrow();
                    let Some(t) = m.snap.task(id) else { return };
                    (t.repeat, t.start_date)
                };
                let w = Rc::downgrade(&app);
                menu.set_popover(Some(&repeat_popover(rule, start, move |r| {
                    let Some(app) = w.upgrade() else { return };
                    glib::idle_add_local_full(glib::Priority::HIGH, move || {
                        app.edit_task(id, move |t| t.repeat = r);
                        glib::ControlFlow::Break
                    });
                })));
            });
        }

        let f = with_task(Rc::new(|app, id| {
            let e = match app.inspector.energy.selected() {
                1 => Some(Energy::Low),
                2 => Some(Energy::Medium),
                3 => Some(Energy::High),
                _ => None,
            };
            app.edit_task(id, move |t| t.energy = e);
        }));
        me.energy.connect_selected_notify(move |_| f());

        let f = with_task(Rc::new(|app, id| {
            let on = app.inspector.sequential.is_active();
            app.edit_task(id, move |t| t.sequential = on);
        }));
        me.sequential.connect_active_notify(move |_| f());

        let f = with_task(Rc::new(|app, id| {
            let on = app.inspector.complete_with_children.is_active();
            app.edit_task(id, move |t| t.complete_with_children = on);
        }));
        me.complete_with_children
            .connect_active_notify(move |_| f());

        let f = with_task(Rc::new(|app, id| {
            let kind = match app.inspector.ptype.selected() {
                1 => ProjectType::Sequential,
                2 => ProjectType::SingleActions,
                _ => ProjectType::Parallel,
            };
            app.edit_task(id, move |t| {
                if let Some(p) = &mut t.project {
                    p.kind = kind;
                }
            });
        }));
        me.ptype.connect_selected_notify(move |_| f());

        let f = with_task(Rc::new(|app, id| {
            let status = match app.inspector.pstatus.selected() {
                1 => ProjectStatus::OnHold,
                _ => ProjectStatus::Active,
            };
            app.edit_task(id, move |t| {
                if let Some(p) = &mut t.project {
                    p.status = status;
                }
            });
        }));
        me.pstatus.connect_selected_notify(move |_| f());

        let f = with_task(Rc::new(|app, id| {
            app.act(|m| m.mark_reviewed(id));
        }));
        me.reviewed.connect_clicked(move |_| f());

        let f = with_task(Rc::new(|app, id| {
            app.inspector.reset_status(app, id);
            let status = app.model.borrow().snap.task(id).map(|t| t.status);
            match status {
                Some(TaskStatus::Dropped) => {
                    app.act(|m| m.undrop(id));
                }
                Some(TaskStatus::Completed) => {
                    if app.act(|m| m.uncomplete(id)).is_some() {
                        app.act(|m| m.drop_task(id));
                    }
                }
                _ => {
                    app.act(|m| m.drop_task(id));
                }
            }
        }));
        me.drop.connect_clicked(move |_| f());
        let f = with_task(Rc::new(|app, id| app.delete_task(id)));
        me.delete.connect_clicked(move |_| f());

        // Folder
        let w = Rc::downgrade(app);
        me.folder_dropped.connect_active_notify(move |sw| {
            let Some(app) = w.upgrade() else { return };
            if app.inspector.loading.get() {
                return;
            }
            if let Some(Selection::Folder(id)) = app.inspector.current.get() {
                let status = if sw.is_active() {
                    FolderStatus::Dropped
                } else {
                    FolderStatus::Active
                };
                app.act(|m| m.edit_folder(id, |f| f.status = status));
            }
        });
        let w = Rc::downgrade(app);
        me.folder_delete.connect_clicked(move |_| {
            let Some(app) = w.upgrade() else { return };
            if let Some(Selection::Folder(id)) = app.inspector.current.get() {
                app.inspector.text_dirty.set(false);
                app.act(|m| m.delete_folder(id));
            }
        });

        Self::connect_tags(app);
        bulk::Bulk::connect(app);
        let w = Rc::downgrade(app);
        me.restore_button.connect_clicked(move |_| {
            if let Some(app) = w.upgrade() {
                let ids = app.inspector.deleted();
                app.restore_deleted(ids);
            }
        });
        let w = Rc::downgrade(app);
        me.purge_button.connect_clicked(move |_| {
            if let Some(app) = w.upgrade() {
                let ids = app.inspector.deleted();
                app.purge_deleted(ids);
            }
        });
    }

    fn connect_tags(app: &Rc<App>) {
        let me = &app.inspector;

        TagField::connect(app, |app| &app.inspector.tags);
        TagField::connect(app, |app| &app.inspector.default_tags);

        // Tag page
        let with_tag = |f: TaskHandler| {
            let w = Rc::downgrade(app);
            move || {
                let Some(app) = w.upgrade() else { return };
                if app.inspector.loading.get() {
                    return;
                }
                if let Some(Selection::Tag(id)) = app.inspector.current.get() {
                    let f = f.clone();
                    glib::idle_add_local_full(glib::Priority::HIGH, move || {
                        f(&app, id);
                        glib::ControlFlow::Break
                    });
                }
            }
        };
        let f = with_tag(Rc::new(|app, id| {
            let i = app.inspector.tag_parent.selected() as usize;
            let Some(parent) = app.inspector.tag_parent_ids.borrow().get(i).copied() else {
                return;
            };
            app.act(|m| m.move_tag(id, parent));
        }));
        me.tag_parent.connect_selected_notify(move |_| f());
        let f = with_tag(Rc::new(|app, id| {
            let status = match app.inspector.tag_status.selected() {
                1 => TagStatus::OnHold,
                2 => TagStatus::Dropped,
                _ => TagStatus::Active,
            };
            app.act(|m| m.edit_tag(id, |t| t.status = status));
        }));
        me.tag_status.connect_selected_notify(move |_| f());
        let f = with_tag(Rc::new(|app, id| {
            let c = app.inspector.tag_color.rgba();
            let hex = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            let color = format!(
                "#{:02x}{:02x}{:02x}",
                hex(c.red()),
                hex(c.green()),
                hex(c.blue())
            );
            app.act(|m| m.edit_tag(id, |t| t.color = Some(color)));
        }));
        me.tag_color.connect_rgba_notify(move |_| f());
        let f = with_tag(Rc::new(|app, id| {
            app.act(|m| m.edit_tag(id, |t| t.color = None));
        }));
        me.tag_color_clear.connect_clicked(move |_| f());
        let f = with_tag(Rc::new(|app, id| app.delete_tag(id)));
        me.tag_delete.connect_clicked(move |_| f());
    }
}
