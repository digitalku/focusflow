//! The inspector: the one place to edit a task or folder (domain-model §11).
//! Toggles and pickers save at once; text saves after a short pause.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use chrono::NaiveDate;
use focusflow_core::model::{Energy, FolderStatus, ProjectStatus, ProjectType, TaskStatus};
use gtk::glib;
use uuid::Uuid;

use crate::rows::short_date;
use crate::window::{App, Selection};

/// What a control does to the selected task.
type TaskHandler = Rc<dyn Fn(&Rc<App>, Uuid)>;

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

        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.set_margin_top(12);
        content.set_margin_bottom(24);
        content.set_margin_start(12);
        content.set_margin_end(12);
        content.append(&task_box);
        content.append(&folder_box);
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
            None => {}
        }
        self.loading.set(false);
    }

    fn load_task(&self, app: &App, id: Uuid, keep_text: bool) {
        let m = app.model.borrow();
        let (Some(t), Some(s)) = (m.snap.task(id), m.computed.get(id)) else {
            return;
        };
        self.task_box.set_visible(true);
        self.folder_box.set_visible(false);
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
        self.task_box.set_visible(false);
        self.folder_box.set_visible(true);
        if !keep_text && self.folder_name.text() != f.name {
            self.folder_name.set_text(&f.name);
        }
        self.folder_dropped
            .set_active(f.status == FolderStatus::Dropped);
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
            let w = Rc::downgrade(app);
            me.folder_name.connect_changed(move |_| {
                if let Some(app) = w.upgrade() {
                    app.inspector.text_changed(&app);
                }
            });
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
    }
}
