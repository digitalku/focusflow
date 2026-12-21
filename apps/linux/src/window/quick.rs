//! Quick Entry: a task added from a small window, wherever the list is.
//! It goes to the Inbox unless another project is picked, with optional
//! start and due dates, flag and note. `#tag` words in the title work as in
//! the new-task row.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use chrono::NaiveDate;
use gtk::glib;
use uuid::Uuid;

use super::App;
use crate::inspector::DateRow;
use crate::model::{NewTask, Place};

type Dates = Rc<Cell<(Option<NaiveDate>, Option<NaiveDate>)>>;

impl App {
    pub(super) fn quick_entry(self: &Rc<Self>) {
        let today = self.model.borrow().today;
        let mut places: Vec<(Option<Uuid>, String)> = vec![(None, "Inbox".into())];
        places.extend(
            self.model
                .borrow()
                .projects()
                .into_iter()
                .map(|(id, name)| (Some(id), name)),
        );

        let dialog = adw::Dialog::builder()
            .title("Quick Entry")
            .content_width(460)
            .build();
        let header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .show_end_title_buttons(false)
            .build();
        let cancel = gtk::Button::with_label("Cancel");
        let add = gtk::Button::with_label("Add");
        add.add_css_class("suggested-action");
        add.set_sensitive(false);
        header.pack_start(&cancel);
        header.pack_end(&add);

        let title = adw::EntryRow::builder()
            .title("New task (#tag adds a tag)")
            .build();
        let main = adw::PreferencesGroup::new();
        main.add(&title);

        let names: Vec<&str> = places.iter().map(|(_, n)| n.as_str()).collect();
        let project = adw::ComboRow::builder()
            .title("Project")
            .model(&gtk::StringList::new(&names))
            .enable_search(true)
            .expression(gtk::PropertyExpression::new(
                gtk::StringObject::static_type(),
                None::<&gtk::Expression>,
                "string",
            ))
            .selected(0)
            .build();
        let start = Rc::new(DateRow::new("Start"));
        let due = Rc::new(DateRow::new("Due"));
        start.show(None, today, None);
        due.show(None, today, None);
        let flagged = adw::SwitchRow::builder().title("Flagged").build();
        let details = adw::PreferencesGroup::new();
        details.add(&project);
        details.add(&start.row);
        details.add(&due.row);
        details.add(&flagged);

        let note = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .top_margin(8)
            .bottom_margin(8)
            .left_margin(10)
            .right_margin(10)
            .height_request(72)
            .accepts_tab(false)
            .build();
        note.add_css_class("ff-note");
        let note_frame = gtk::Frame::builder().child(&note).build();
        note_frame.add_css_class("view");
        let note_group = adw::PreferencesGroup::builder().title("Note").build();
        note_group.add(&note_frame);

        let body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .margin_top(12)
            .margin_bottom(18)
            .margin_start(18)
            .margin_end(18)
            .build();
        body.append(&main);
        body.append(&details);
        body.append(&note_group);
        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.set_content(Some(&body));
        dialog.set_child(Some(&view));

        // Dates: picked in the calendars, kept here until the task is added.
        let dates: Dates = Rc::new(Cell::new((None, None)));
        for (which, row) in [(0, start.clone()), (1, due.clone())] {
            let set = {
                let (dates, row) = (dates.clone(), row.clone());
                move |d: Option<NaiveDate>| {
                    let (mut s, mut u) = dates.get();
                    if which == 0 {
                        s = d;
                    } else {
                        u = d;
                    }
                    dates.set((s, u));
                    row.show(d, today, None);
                }
            };
            let set = Rc::new(set);
            {
                let (set, row2) = (set.clone(), row.clone());
                crate::openrow::on_day_picked(&row.calendar, move |d| {
                    row2.menu.popdown();
                    set(Some(d));
                });
            }
            row.clear.connect_clicked(move |_| set(None));
        }

        {
            let add = add.clone();
            title.connect_changed(move |t| add.set_sensitive(!t.text().trim().is_empty()));
        }
        {
            let dialog = dialog.clone();
            cancel.connect_clicked(move |_| {
                dialog.close();
            });
        }
        let submit = {
            let me = self.clone();
            let (dialog, title, project, flagged) = (
                dialog.clone(),
                title.clone(),
                project.clone(),
                flagged.clone(),
            );
            let note = note.clone();
            move || {
                let text = title.text().trim().to_string();
                if text.is_empty() {
                    return;
                }
                let (to, name) = places
                    .get(project.selected() as usize)
                    .cloned()
                    .unwrap_or((None, "Inbox".into()));
                let place = to.map_or(Place::Inbox, Place::Under);
                let (s, u) = dates.get();
                let new = NewTask {
                    flagged: flagged.is_active(),
                    start: s,
                    due: u,
                    ..NewTask::new(place)
                };
                let buf = note.buffer();
                let (a, b) = buf.bounds();
                let note = buf.text(&a, &b, false).trim().to_string();
                let added = me.act(|m| {
                    let id = m.add_new(&new, &text)?;
                    if !note.is_empty() {
                        m.edit_task(id, move |t| t.note = note)?;
                    }
                    Ok(id)
                });
                if added.is_some() {
                    me.toast(&format!("Added to {name}"));
                    dialog.close();
                }
            }
        };
        let submit = Rc::new(submit);
        {
            let submit = submit.clone();
            add.connect_clicked(move |_| submit());
        }
        title.connect_entry_activated(move |_| submit());

        dialog.present(Some(&self.ui.window));
        let title = title.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(t) = title.upgrade() {
                t.grab_focus();
            }
        });
    }
}
