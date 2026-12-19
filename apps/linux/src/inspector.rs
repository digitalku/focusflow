//! The inspector: the one place to edit a task or folder (domain-model §11).
//! Toggles and pickers save at once; text saves after a short pause.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use chrono::NaiveDate;
use focusflow_core::model::{
    Energy, FolderStatus, ProjectStatus, ProjectType, TagStatus, TaskStatus,
};
use gtk::{gdk, glib};
use uuid::Uuid;

use crate::rows::{color_dot, short_date, valid_color};
use crate::window::{App, Selection};

/// What a control does to the selected task (or tag).
type TaskHandler = Rc<dyn Fn(&Rc<App>, Uuid)>;

/// What a chip's × does with its tag.
type TagHandler = Rc<dyn Fn(Uuid)>;

/// A line of the tag picker.
#[derive(Debug, Clone, PartialEq)]
enum TagChoice {
    Existing(Uuid),
    Create(String),
}

/// The color a tag without one shows in the color button.
const NO_COLOR: &str = "#9ca3af";

const TEXT_DELAY: Duration = Duration::from_millis(500);

pub struct DateRow {
    row: adw::ActionRow,
    calendar: gtk::Calendar,
    menu: gtk::MenuButton,
    clear: gtk::Button,
}

impl DateRow {
    fn new(title: &str) -> Self {
        let row = adw::ActionRow::builder().title(title).build();
        let calendar = gtk::Calendar::new();
        let popover = gtk::Popover::builder().child(&calendar).build();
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

    fn show(&self, date: Option<NaiveDate>, today: NaiveDate, follows: Option<&str>) {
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
    waiting: adw::SwitchRow,
    start: DateRow,
    due: DateRow,
    energy: adw::ComboRow,
    sequential: adw::SwitchRow,
    complete_with_children: adw::SwitchRow,

    tag_chips: gtk::FlowBox,
    /// What the chips show, to rebuild them only on a change.
    chip_state: RefCell<Vec<(Uuid, String, Option<String>)>>,
    /// What a chip's × does: take that tag off the selected task.
    untag: RefCell<Option<TagHandler>>,
    pub tag_add: gtk::MenuButton,
    tag_search: gtk::SearchEntry,
    tag_list: gtk::ListBox,
    tag_choices: RefCell<Vec<TagChoice>>,

    project_group: adw::PreferencesGroup,
    ptype: adw::ComboRow,
    pstatus: adw::ComboRow,
    review: adw::ActionRow,
    reviewed: gtk::Button,

    complete: gtk::Button,
    drop: gtk::Button,
    delete: gtk::Button,

    folder_name: adw::EntryRow,
    folder_dropped: adw::SwitchRow,
    folder_delete: gtk::Button,

    tag_box: gtk::Box,
    tag_name: adw::EntryRow,
    tag_parent: adw::ComboRow,
    tag_parent_ids: RefCell<Vec<Option<Uuid>>>,
    tag_parent_labels: RefCell<Vec<String>>,
    tag_status: adw::ComboRow,
    tag_color_row: adw::ActionRow,
    tag_color: gtk::ColorDialogButton,
    tag_color_clear: gtk::Button,
    tag_delete: gtk::Button,

    current: Cell<Option<Selection>>,
    loading: Cell<bool>,
    /// Bumped on every text change; a pending save runs only if it is still
    /// the latest.
    text_gen: Cell<u64>,
    text_dirty: Cell<bool>,
}

fn strings(items: &[&str]) -> gtk::StringList {
    gtk::StringList::new(items)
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
            .subtitle("Its steps become the project's actions")
            .build();
        let flagged = adw::SwitchRow::builder().title("Flagged").build();
        let waiting = adw::SwitchRow::builder()
            .title("Waiting")
            .subtitle("Waiting for someone else")
            .build();
        let start = DateRow::new("Start");
        let due = DateRow::new("Due");
        let energy = adw::ComboRow::builder()
            .title("Energy")
            .model(&strings(&["Not set", "Low", "Medium", "High"]))
            .build();
        let sequential = adw::SwitchRow::builder()
            .title("Steps in order")
            .subtitle("Only the first remaining step is available")
            .build();
        let complete_with_children = adw::SwitchRow::builder()
            .title("Complete with last step")
            .build();

        let main = adw::PreferencesGroup::new();
        main.add(&title);
        let details = adw::PreferencesGroup::builder().title("Details").build();
        for w in [
            place.upcast_ref::<gtk::Widget>(),
            project_switch.upcast_ref(),
            flagged.upcast_ref(),
            waiting.upcast_ref(),
            start.row.upcast_ref(),
            due.row.upcast_ref(),
            energy.upcast_ref(),
            sequential.upcast_ref(),
            complete_with_children.upcast_ref(),
        ] {
            details.add(w);
        }

        // Tags: chips, and a picker to add more.
        let tag_chips = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .column_spacing(6)
            .row_spacing(6)
            .max_children_per_line(20)
            .build();
        tag_chips.add_css_class("ff-chips");
        let tag_search = gtk::SearchEntry::builder()
            .placeholder_text("Find or create a tag")
            .build();
        let tag_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .activate_on_single_click(true)
            .build();
        tag_list.add_css_class("navigation-sidebar");
        let picker = gtk::Box::new(gtk::Orientation::Vertical, 6);
        picker.append(&tag_search);
        picker.append(
            &gtk::ScrolledWindow::builder()
                .child(&tag_list)
                .hscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_height(true)
                .max_content_height(320)
                .min_content_width(240)
                .build(),
        );
        let tag_add = gtk::MenuButton::builder()
            .icon_name("list-add-symbolic")
            .popover(&gtk::Popover::builder().child(&picker).build())
            .tooltip_text("Add a tag (t)")
            .valign(gtk::Align::Center)
            .build();
        tag_add.add_css_class("flat");
        let tags_group = adw::PreferencesGroup::builder().title("Tags").build();
        tags_group.set_header_suffix(Some(&tag_add));
        let chips_frame = gtk::Frame::builder().child(&tag_chips).build();
        chips_frame.add_css_class("view");
        tags_group.add(&chips_frame);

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

        let complete = gtk::Button::with_label("Complete");
        complete.add_css_class("suggested-action");
        let drop = gtk::Button::with_label("Drop");
        let delete = gtk::Button::with_label("Delete");
        delete.add_css_class("destructive-action");
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        buttons.set_homogeneous(true);
        buttons.append(&complete);
        buttons.append(&drop);
        buttons.append(&delete);

        let task_box = gtk::Box::new(gtk::Orientation::Vertical, 18);
        task_box.append(&main);
        task_box.append(&note_frame);
        task_box.append(&tags_group);
        task_box.append(&details);
        task_box.append(&project_group);
        task_box.append(&buttons);

        let folder_name = adw::EntryRow::builder().title("Folder name").build();
        let folder_dropped = adw::SwitchRow::builder()
            .title("Dropped")
            .subtitle("Hide this folder and its projects")
            .build();
        let folder_group = adw::PreferencesGroup::new();
        folder_group.add(&folder_name);
        folder_group.add(&folder_dropped);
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
            energy,
            sequential,
            complete_with_children,
            tag_chips,
            chip_state: RefCell::new(Vec::new()),
            untag: RefCell::new(None),
            tag_add,
            tag_search,
            tag_list,
            tag_choices: RefCell::new(Vec::new()),
            project_group,
            ptype,
            pstatus,
            review,
            reviewed,
            complete,
            drop,
            delete,
            folder_name,
            folder_dropped,
            folder_delete,
            tag_box,
            tag_name,
            tag_parent,
            tag_parent_ids: RefCell::new(Vec::new()),
            tag_parent_labels: RefCell::new(Vec::new()),
            tag_status,
            tag_color_row,
            tag_color,
            tag_color_clear,
            tag_delete,
            current: Cell::new(None),
            loading: Cell::new(false),
            text_gen: Cell::new(0),
            text_dirty: Cell::new(false),
        }
    }

    pub fn current(&self) -> Option<Selection> {
        self.current.get()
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
            || focus.is_ancestor(&self.tag_search)
    }

    /// Show `sel`. Text being edited keeps its content when `sel` is already
    /// shown, so a refresh never moves the cursor.
    pub fn load(&self, app: &Rc<App>, sel: Option<Selection>) {
        let same = self.current.get() == sel;
        if !same {
            self.flush(app);
        }
        self.current.set(sel);
        self.loading.set(true);
        let keep_text = same && self.text_has_focus();
        match sel {
            Some(Selection::Task(id)) => self.load_task(app, id, keep_text),
            Some(Selection::Folder(id)) => self.load_folder(app, id, keep_text),
            Some(Selection::Tag(id)) => self.load_tag(app, id, keep_text),
            None => {}
        }
        self.loading.set(false);
    }

    fn show_page(&self, page: &gtk::Box) {
        for b in [&self.task_box, &self.folder_box, &self.tag_box] {
            b.set_visible(b == page);
        }
    }

    fn load_task(&self, app: &App, id: Uuid, keep_text: bool) {
        let m = app.model.borrow();
        let (Some(t), Some(s)) = (m.snap.task(id), m.computed.get(id)) else {
            return;
        };
        self.show_page(&self.task_box);
        self.load_chips(&m, id);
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
        self.waiting.set_active(t.waiting);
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
        }

        self.complete
            .set_label(if t.status == TaskStatus::Completed {
                "Mark incomplete"
            } else {
                "Complete"
            });
        self.complete.set_sensitive(t.status != TaskStatus::Dropped);
        self.drop.set_label(if t.status == TaskStatus::Dropped {
            "Undrop"
        } else {
            "Drop"
        });
        self.drop.set_sensitive(t.status != TaskStatus::Completed);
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

    /// The chips of the task's tags, rebuilt only when they changed.
    fn load_chips(&self, m: &crate::model::Model, id: Uuid) {
        let state: Vec<(Uuid, String, Option<String>)> = m
            .tags_of(id)
            .into_iter()
            .map(|t| {
                let name = if t.status == TagStatus::Dropped {
                    format!("{} (dropped)", m.tag_path(t.id))
                } else {
                    m.tag_path(t.id)
                };
                (t.id, name, t.color.clone())
            })
            .collect();
        if *self.chip_state.borrow() == state && self.tag_chips.first_child().is_some() {
            return;
        }
        self.tag_chips.remove_all();
        if state.is_empty() {
            let l = gtk::Label::new(Some("No tags"));
            l.add_css_class("dim-label");
            l.set_xalign(0.0);
            self.tag_chips.append(&l);
        }
        for (tag, name, color) in &state {
            let chip = gtk::Box::new(gtk::Orientation::Horizontal, 2);
            chip.add_css_class("ff-pill");
            chip.add_css_class("ff-tag");
            let l = gtk::Label::new(None);
            l.set_markup(&format!(
                "{}{}",
                color_dot(color.as_deref()),
                glib::markup_escape_text(name)
            ));
            chip.append(&l);
            let x = gtk::Button::from_icon_name("window-close-symbolic");
            x.add_css_class("flat");
            x.add_css_class("circular");
            x.add_css_class("ff-expander");
            x.set_tooltip_text(Some(&format!("Remove {name}")));
            if let Some(untag) = self.untag.borrow().clone() {
                let tag = *tag;
                x.connect_clicked(move |_| untag(tag));
            }
            chip.append(&x);
            self.tag_chips.append(&chip);
        }
        self.chip_state.replace(state);
    }

    /// Fill the tag picker for the selected task and the text typed so far.
    fn fill_picker(&self, app: &App) {
        let Some(Selection::Task(task)) = self.current.get() else {
            return;
        };
        let m = app.model.borrow();
        let query = self.tag_search.text().trim().to_string();
        let q = query.to_lowercase();
        let on: Vec<Uuid> = m.tags_of(task).iter().map(|t| t.id).collect();
        let mut choices = Vec::new();
        let mut labels = Vec::new();
        for (id, name, depth) in m.tags() {
            if on.contains(&id) {
                continue;
            }
            if q.is_empty() {
                labels.push(format!("{}{}", "    ".repeat(depth as usize), name));
            } else {
                let path = m.tag_path(id);
                if !path.to_lowercase().contains(&q) {
                    continue;
                }
                labels.push(path);
            }
            choices.push(TagChoice::Existing(id));
        }
        if !query.is_empty() {
            match m.find_tag(&query) {
                None => {
                    choices.push(TagChoice::Create(query.clone()));
                    labels.push(format!("Create “{query}”"));
                }
                // A dropped tag is found by its exact name only.
                Some(t) if !on.contains(&t) && !choices.contains(&TagChoice::Existing(t)) => {
                    choices.push(TagChoice::Existing(t));
                    labels.push(format!("{} (dropped)", m.tag_path(t)));
                }
                Some(_) => {}
            }
        }
        self.tag_list.remove_all();
        for (choice, label) in choices.iter().zip(&labels) {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let icon = match choice {
                TagChoice::Existing(_) => "ff-tag-symbolic",
                TagChoice::Create(_) => "list-add-symbolic",
            };
            line.append(&gtk::Image::from_icon_name(icon));
            let l = gtk::Label::new(Some(label));
            l.set_xalign(0.0);
            l.set_ellipsize(gtk::pango::EllipsizeMode::End);
            line.append(&l);
            self.tag_list.append(&line);
        }
        if choices.is_empty() {
            let l = gtk::Label::new(Some(if on.is_empty() {
                "Type a name to create a tag"
            } else {
                "No other tags"
            }));
            l.add_css_class("dim-label");
            l.set_margin_top(6);
            l.set_margin_bottom(6);
            self.tag_list.append(&l);
            if let Some(row) = self.tag_list.row_at_index(0) {
                row.set_activatable(false);
            }
        }
        self.tag_choices.replace(choices);
    }

    /// Put the picked tag on the selected task, creating it if asked.
    fn pick(&self, app: &Rc<App>, index: usize) {
        let Some(Selection::Task(task)) = self.current.get() else {
            return;
        };
        let Some(choice) = self.tag_choices.borrow().get(index).cloned() else {
            return;
        };
        match choice {
            TagChoice::Existing(tag) => {
                app.act(|m| m.tag_task(task, tag));
            }
            TagChoice::Create(name) => {
                app.act(|m| {
                    let tag = m.add_tag(&name, None)?;
                    m.tag_task(task, tag)
                });
            }
        }
        self.tag_search.set_text("");
        self.fill_picker(app);
        self.tag_search.grab_focus();
    }

    /// Open the tag picker for the selected task.
    pub fn pick_tag(&self) {
        if matches!(self.current.get(), Some(Selection::Task(_))) {
            self.tag_add.popup();
        }
    }

    /// Forget unsaved text (the item it belongs to is going away).
    pub fn discard_text(&self) {
        self.text_dirty.set(false);
    }

    /// Save pending text now.
    pub fn flush(&self, app: &Rc<App>) {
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

    fn text_changed(&self, app: &Rc<App>) {
        if self.loading.get() {
            return;
        }
        self.text_dirty.set(true);
        let generation = self.text_gen.get() + 1;
        self.text_gen.set(generation);
        let weak = Rc::downgrade(app);
        glib::timeout_add_local_once(TEXT_DELAY, move || {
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
                    app.inspector.text_changed(&app);
                }
            });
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
            if is_project {
                app.act(|m| m.move_project(id, target));
            } else {
                app.act(|m| m.move_task(id, target));
            }
        }));
        me.place.connect_selected_notify(move |_| f());

        let f = with_task(Rc::new(|app, id| {
            let on = app.inspector.project_switch.is_active();
            app.act(|m| m.set_project(id, on));
        }));
        me.project_switch.connect_active_notify(move |_| f());

        let f = with_task(Rc::new(|app, id| {
            let on = app.inspector.flagged.is_active();
            app.edit_task(id, move |t| t.flagged = on);
        }));
        me.flagged.connect_active_notify(move |_| f());

        let f = with_task(Rc::new(|app, id| {
            let on = app.inspector.waiting.is_active();
            app.act(|m| m.set_waiting(id, on));
        }));
        me.waiting.connect_active_notify(move |_| f());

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
            row.calendar.connect_day_selected(move |_| f());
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

        let f = with_task(Rc::new(|app, id| app.toggle_complete(id)));
        me.complete.connect_clicked(move |_| f());
        let f = with_task(Rc::new(|app, id| {
            let dropped = app
                .model
                .borrow()
                .snap
                .task(id)
                .is_some_and(|t| t.status == TaskStatus::Dropped);
            if dropped {
                app.act(|m| m.undrop(id));
            } else {
                app.act(|m| m.drop_task(id));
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
    }

    fn connect_tags(app: &Rc<App>) {
        let me = &app.inspector;

        // Chips
        let w = Rc::downgrade(app);
        me.untag.replace(Some(Rc::new(move |tag| {
            let Some(app) = w.upgrade() else { return };
            if let Some(Selection::Task(task)) = app.inspector.current.get() {
                // After the click returns: the edit rebuilds the chips.
                glib::idle_add_local_full(glib::Priority::HIGH, move || {
                    app.act(|m| m.untag_task(task, tag));
                    glib::ControlFlow::Break
                });
            }
        })));

        // Picker
        let w = Rc::downgrade(app);
        if let Some(popover) = me.tag_add.popover() {
            popover.connect_show(move |_| {
                if let Some(app) = w.upgrade() {
                    app.inspector.tag_search.set_text("");
                    app.inspector.fill_picker(&app);
                    app.inspector.tag_search.grab_focus();
                }
            });
        }
        let w = Rc::downgrade(app);
        me.tag_search.connect_search_changed(move |_| {
            if let Some(app) = w.upgrade() {
                app.inspector.fill_picker(&app);
            }
        });
        let w = Rc::downgrade(app);
        me.tag_search.connect_activate(move |_| {
            if let Some(app) = w.upgrade() {
                glib::idle_add_local_full(glib::Priority::HIGH, move || {
                    // The list follows typing after a short delay: catch up
                    // first, so Enter picks what the text says now.
                    app.inspector.fill_picker(&app);
                    app.inspector.pick(&app, 0);
                    glib::ControlFlow::Break
                });
            }
        });
        let w = Rc::downgrade(app);
        me.tag_list.connect_row_activated(move |_, row| {
            let Some(app) = w.upgrade() else { return };
            let i = row.index().max(0) as usize;
            glib::idle_add_local_full(glib::Priority::HIGH, move || {
                app.inspector.pick(&app, i);
                glib::ControlFlow::Break
            });
        });
        // A search field eats Escape ("stop-search"): close the picker then.
        let w = Rc::downgrade(app);
        me.tag_search.connect_stop_search(move |_| {
            if let Some(app) = w.upgrade() {
                app.inspector.tag_add.popdown();
            }
        });
        // Down from the search field goes to the list.
        let w = Rc::downgrade(app);
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Down
                && let Some(app) = w.upgrade()
                && let Some(row) = app.inspector.tag_list.row_at_index(0)
            {
                row.grab_focus();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        me.tag_search.add_controller(keys);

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
