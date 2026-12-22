//! The inspector for several selected tasks: only what they can share.
//! Each control shows the value they have in common, or "Mixed", and sets
//! it on all of them. Titles, notes, repeat and project settings stay one
//! task at a time.

use crate::model::BulkStatus;

use super::*;

/// What a control does to the selected tasks.
type ManyHandler = Rc<dyn Fn(&Rc<App>, Vec<Uuid>)>;

pub(super) struct Bulk {
    pub root: gtk::Box,
    heading: gtk::Label,
    status: StatusControls,
    flagged: adw::SwitchRow,
    start: DateRow,
    due: DateRow,
    energy: adw::ComboRow,
    project: adw::ActionRow,
    project_popover: gtk::Popover,
    add_tag: gtk::Popover,
    remove_tag: gtk::Popover,
    remove_row: adw::ActionRow,
    hint: gtk::Label,
}

/// A popover that holds a list, sized now: it is filled as it opens.
fn picker_popover() -> gtk::Popover {
    let holder = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(320)
        .width_request(240)
        .build();
    gtk::Popover::builder().child(&holder).build()
}

/// A row with a button that opens `popover`.
fn picker_row(title: &str, icon: &str, popover: &gtk::Popover) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(title).build();
    let button = gtk::MenuButton::builder()
        .icon_name(icon)
        .popover(popover)
        .valign(gtk::Align::Center)
        .build();
    button.add_css_class("flat");
    row.add_suffix(&button);
    row.set_activatable_widget(Some(&button));
    row
}

/// What the values share: `None` when there are none, `Some(None)` when
/// they differ.
fn common<T: PartialEq + Copy>(mut values: impl Iterator<Item = T>) -> Option<Option<T>> {
    let first = values.next()?;
    Some(values.all(|v| v == first).then_some(first))
}

impl Bulk {
    pub fn new() -> Self {
        let heading = gtk::Label::new(None);
        heading.set_xalign(0.0);
        heading.add_css_class("title-3");

        let status = StatusControls::new();
        status
            .delete
            .set_tooltip_text(Some("Delete them all (kept 30 days in Recently deleted)"));

        let flagged = adw::SwitchRow::builder().title("Flagged").build();
        let start = DateRow::new("Start");
        let due = DateRow::new("Due");
        let energy = adw::ComboRow::builder()
            .title("Energy")
            .model(&strings(&["Not set", "Low", "Medium", "High"]))
            .build();
        let project_popover = picker_popover();
        let project = picker_row("Project", "ff-project-parallel-symbolic", &project_popover);
        let details = adw::PreferencesGroup::builder().title("Details").build();
        details.add(&project);
        details.add(&flagged);
        details.add(&start.row);
        details.add(&due.row);
        details.add(&energy);

        let add_tag = picker_popover();
        let remove_tag = picker_popover();
        let add_row = picker_row("Add a tag to all", "list-add-symbolic", &add_tag);
        let remove_row = picker_row("Take a tag off all", "list-remove-symbolic", &remove_tag);
        let tags = adw::PreferencesGroup::builder().title("Tags").build();
        tags.add(&add_row);
        tags.add(&remove_row);

        let hint = gtk::Label::builder().wrap(true).xalign(0.0).build();
        hint.add_css_class("dim-label");
        hint.add_css_class("caption");

        let root = gtk::Box::new(gtk::Orientation::Vertical, 18);
        root.append(&heading);
        root.append(&status.root);
        root.append(&details);
        root.append(&hint);
        root.append(&tags);
        root.set_visible(false);

        Self {
            root,
            heading,
            status,
            flagged,
            start,
            due,
            energy,
            project,
            project_popover,
            add_tag,
            remove_tag,
            remove_row,
            hint,
        }
    }

    /// Show what `ids` have in common.
    pub fn load(&self, app: &App, ids: &[Uuid]) {
        let m = app.model.borrow();
        let tasks: Vec<_> = ids.iter().filter_map(|&id| m.snap.task(id)).collect();
        let projects = tasks.iter().all(|t| t.is_project());
        self.heading.set_label(&format!(
            "{} {} selected",
            tasks.len(),
            if projects { "projects" } else { "tasks" }
        ));

        // Status
        let status = common(tasks.iter().map(|t| match t.status {
            TaskStatus::Completed => BulkStatus::Completed,
            TaskStatus::Dropped => BulkStatus::Dropped,
            TaskStatus::Active if t.waiting => BulkStatus::Waiting,
            TaskStatus::Active => BulkStatus::Active,
        }))
        .flatten();
        let s = &self.status;
        s.active.set_active(status == Some(BulkStatus::Active));
        s.waiting.set_active(status == Some(BulkStatus::Waiting));
        s.complete.set_active(status == Some(BulkStatus::Completed));
        s.drop.set_active(status == Some(BulkStatus::Dropped));
        s.waiting.set_visible(!projects);
        let word = match status {
            Some(BulkStatus::Active) => "Active",
            Some(BulkStatus::Waiting) => "Waiting",
            Some(BulkStatus::Completed) => "Completed",
            Some(BulkStatus::Dropped) => "Dropped",
            None => "Mixed",
        };
        s.label.set_markup(&format!("Status: <b>{word}</b>"));
        s.active.set_tooltip_text(Some("All active"));
        s.waiting.set_tooltip_text(Some("All waiting (w)"));
        s.complete.set_tooltip_text(Some("Complete all (x)"));
        s.drop
            .set_tooltip_text(Some(if status == Some(BulkStatus::Dropped) {
                "All dropped. Click to undrop"
            } else {
                "Drop all"
            }));

        // Project: actions only; projects stay where they are.
        self.project.set_visible(!projects);
        if !projects {
            let name = |id: Uuid| {
                m.project_of(id)
                    .map_or_else(|| "Inbox".to_string(), |p| p.title.clone())
            };
            let here = common(ids.iter().map(|&id| m.project_of(id).map(|p| p.id))).flatten();
            let text = match here {
                Some(_) => name(ids[0]),
                None => "Mixed".into(),
            };
            self.project.set_subtitle(&glib::markup_escape_text(&text));
        }

        // Flag
        let flags: Vec<bool> = tasks.iter().map(|t| t.flagged).collect();
        let all_flagged = flags.iter().all(|&f| f);
        self.flagged.set_active(all_flagged);
        self.flagged
            .set_subtitle(if !all_flagged && flags.iter().any(|&f| f) {
                "Mixed"
            } else {
                ""
            });

        // Dates and energy: of the tasks that carry their own.
        let own: Vec<_> = tasks.iter().filter(|t| m.owns_dates(t.id)).collect();
        let nested = tasks.len() - own.len();
        for (row, dates) in [
            (
                &self.start,
                own.iter().map(|t| t.start_date).collect::<Vec<_>>(),
            ),
            (&self.due, own.iter().map(|t| t.due_date).collect()),
        ] {
            match common(dates.iter().copied()) {
                None => {
                    row.show(None, m.today, None);
                    row.row.set_subtitle("Follow their actions");
                    row.menu.set_sensitive(false);
                }
                Some(Some(d)) => row.show(d, m.today, None),
                Some(None) => {
                    row.show(None, m.today, None);
                    row.row.set_subtitle("Mixed");
                    row.clear.set_sensitive(true);
                }
            }
        }
        let energy = common(own.iter().map(|t| t.energy));
        self.energy.set_sensitive(energy.is_some());
        match energy {
            Some(Some(e)) => {
                self.energy.set_selected(match e {
                    None => 0,
                    Some(Energy::Low) => 1,
                    Some(Energy::Medium) => 2,
                    Some(Energy::High) => 3,
                });
                self.energy.set_subtitle("");
            }
            _ => {
                self.energy.set_selected(gtk::INVALID_LIST_POSITION);
                self.energy
                    .set_subtitle(if energy.is_some() { "Mixed" } else { "" });
            }
        }
        self.hint.set_visible(nested > 0);
        self.hint.set_label(&match nested {
            1 => "1 subtask keeps the dates and energy of its action.".to_string(),
            n => format!("{n} subtasks keep the dates and energy of their actions."),
        });

        // Tags on any of them, to take off.
        let mut on: Vec<(Uuid, String)> = Vec::new();
        for &id in ids {
            for t in m.tags_of(id) {
                if !on.iter().any(|(x, _)| *x == t.id) {
                    on.push((t.id, t.name.clone()));
                }
            }
        }
        self.remove_row.set_sensitive(!on.is_empty());
        let names: Vec<&str> = on.iter().map(|(_, n)| n.as_str()).collect();
        self.remove_row
            .set_subtitle(&glib::markup_escape_text(&names.join(", ")));
    }

    /// The energy picked, when one is.
    fn picked_energy(&self) -> Option<Option<Energy>> {
        match self.energy.selected() {
            0 => Some(None),
            1 => Some(Some(Energy::Low)),
            2 => Some(Some(Energy::Medium)),
            3 => Some(Some(Energy::High)),
            _ => None,
        }
    }

    /// Wire the signals; called once the app exists.
    pub fn connect(app: &Rc<App>) {
        let me = &app.inspector.bulk;
        let weak = Rc::downgrade(app);
        // Each handler gets the app back and the selected tasks, and runs
        // once the widget has finished reporting the change.
        let with_many = move |f: ManyHandler| {
            let weak = weak.clone();
            move || {
                let Some(app) = weak.upgrade() else { return };
                if app.inspector.loading.get() {
                    return;
                }
                let ids = app.inspector.many();
                if ids.is_empty() {
                    return;
                }
                let f = f.clone();
                glib::idle_add_local_full(glib::Priority::HIGH, move || {
                    f(&app, ids.clone());
                    glib::ControlFlow::Break
                });
            }
        };

        let s = &me.status;
        for (button, want) in [
            (&s.active, BulkStatus::Active),
            (&s.waiting, BulkStatus::Waiting),
            (&s.complete, BulkStatus::Completed),
        ] {
            let f = with_many(Rc::new(move |app, ids| app.set_status_of(ids, want)));
            button.connect_clicked(move |_| f());
        }
        let f = with_many(Rc::new(|app, _| {
            app.toggle_status_of_several(BulkStatus::Dropped);
        }));
        s.drop.connect_clicked(move |_| f());
        let f = with_many(Rc::new(|app, ids| app.delete_tasks(ids)));
        s.delete.connect_clicked(move |_| f());

        let f = with_many(Rc::new(|app, ids| {
            let on = app.inspector.bulk.flagged.is_active();
            app.keep_in_view(ids.iter().copied());
            app.act(|m| m.edit_tasks(&ids, |t| t.flagged = on));
        }));
        me.flagged.connect_active_notify(move |_| f());

        for start in [true, false] {
            let row = if start { &me.start } else { &me.due };
            let set = move |app: &Rc<App>, ids: Vec<Uuid>, d: Option<NaiveDate>| {
                app.keep_in_view(ids.iter().copied());
                app.act(|m| {
                    let own: Vec<Uuid> = ids.into_iter().filter(|&id| m.owns_dates(id)).collect();
                    m.edit_tasks(&own, |t| {
                        if start {
                            t.start_date = d;
                        } else {
                            t.due_date = d;
                        }
                    })
                });
            };
            let f = with_many(Rc::new(move |app, ids| {
                let row = if start {
                    &app.inspector.bulk.start
                } else {
                    &app.inspector.bulk.due
                };
                let d = row.picked();
                row.menu.popdown();
                set(app, ids, d);
            }));
            crate::openrow::on_day_picked(&row.calendar, move |_| f());
            let f = with_many(Rc::new(move |app, ids| set(app, ids, None)));
            row.clear.connect_clicked(move |_| f());
        }

        let f = with_many(Rc::new(|app, ids| {
            let Some(e) = app.inspector.bulk.picked_energy() else {
                return;
            };
            app.act(|m| {
                let own: Vec<Uuid> = ids.into_iter().filter(|&id| m.owns_dates(id)).collect();
                m.edit_tasks(&own, |t| t.energy = e)
            });
        }));
        me.energy.connect_selected_notify(move |_| f());

        // The pickers fill as they open.
        let w = Rc::downgrade(app);
        me.project_popover.connect_show(move |p| {
            let Some(app) = w.upgrade() else { return };
            let ids = app.inspector.many();
            let current = {
                let m = app.model.borrow();
                common(ids.iter().map(|&id| m.project_of(id).map(|p| p.id))).flatten()
            };
            app.fill_project_picker(p, current, move |app, to| {
                let ids = app.inspector.many();
                app.keep_in_view(ids.iter().copied());
                app.act(|m| m.move_tasks(&ids, to));
            });
        });
        let w = Rc::downgrade(app);
        me.add_tag.connect_show(move |p| {
            let Some(app) = w.upgrade() else { return };
            let tags = app
                .model
                .borrow()
                .tags()
                .into_iter()
                .map(|(id, name, depth)| (id, format!("{}{name}", "    ".repeat(depth as usize))))
                .collect();
            fill_tag_picker(&app, p, tags, |app, tag| {
                let ids = app.inspector.many();
                app.keep_in_view(ids.iter().copied());
                app.act(|m| m.tag_tasks(&ids, tag));
            });
        });
        let w = Rc::downgrade(app);
        me.remove_tag.connect_show(move |p| {
            let Some(app) = w.upgrade() else { return };
            let ids = app.inspector.many();
            let mut on: Vec<(Uuid, String)> = Vec::new();
            {
                let m = app.model.borrow();
                for &id in &ids {
                    for t in m.tags_of(id) {
                        if !on.iter().any(|(x, _)| *x == t.id) {
                            on.push((t.id, m.tag_path(t.id)));
                        }
                    }
                }
            }
            fill_tag_picker(&app, p, on, |app, tag| {
                let ids = app.inspector.many();
                app.keep_in_view(ids.iter().copied());
                app.act(|m| m.untag_tasks(&ids, tag));
            });
        });
    }
}

/// Fill a tag picker: picking a tag closes it and calls `pick`.
fn fill_tag_picker(
    app: &Rc<App>,
    popover: &gtk::Popover,
    tags: Vec<(Uuid, String)>,
    pick: impl Fn(&Rc<App>, Uuid) + 'static,
) {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .activate_on_single_click(true)
        .build();
    list.add_css_class("navigation-sidebar");
    if tags.is_empty() {
        let l = gtk::Label::new(Some("No tags yet"));
        l.add_css_class("dim-label");
        l.set_margin_top(12);
        l.set_margin_bottom(12);
        list.append(&l);
    }
    for (_, name) in &tags {
        let l = gtk::Label::new(Some(name));
        l.set_xalign(0.0);
        l.set_ellipsize(gtk::pango::EllipsizeMode::End);
        list.append(&l);
    }
    if let Some(holder) = popover.child().and_downcast::<gtk::ScrolledWindow>() {
        holder.set_child(Some(&list));
    }
    let weak = Rc::downgrade(app);
    let popover = popover.downgrade();
    let pick = Rc::new(pick);
    list.connect_row_activated(move |_, row| {
        let Some(tag) = tags.get(row.index().max(0) as usize).map(|(id, _)| *id) else {
            return;
        };
        if let Some(p) = popover.upgrade() {
            p.popdown();
        }
        // After the picker has closed: the change reloads the inspector.
        let (weak, pick) = (weak.clone(), pick.clone());
        glib::idle_add_local_once(move || {
            if let Some(app) = weak.upgrade() {
                pick(&app, tag);
            }
        });
    });
}
