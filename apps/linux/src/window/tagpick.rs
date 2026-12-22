//! The tag picker of the open row: every tag, checked when it is on the
//! task, with a search that narrows the list or offers to create a tag.
//! Picks are kept while it is open and saved when it closes, since saving
//! redraws the row, and the picker with it.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use focusflow_core::model::TagStatus;
use gtk::prelude::*;
use gtk::{gdk, glib};
use uuid::Uuid;

use super::App;

/// What the open picker has changed so far.
pub(super) struct TagEdit {
    task: Uuid,
    before: HashSet<Uuid>,
    on: HashSet<Uuid>,
    /// Names of tags to create and put on the task.
    create: Vec<String>,
}

/// A line of the picker.
#[derive(Clone)]
enum Choice {
    Tag(Uuid),
    /// A tag to be created, already picked: picking it again drops it.
    New(String),
    /// Create a tag with the text typed.
    Create(String),
}

impl App {
    /// Fill the open row's tag picker for `task` as it opens.
    pub(super) fn open_tag_picker(self: &Rc<Self>, popover: &gtk::Popover, task: Uuid) {
        let on: HashSet<Uuid> = self
            .model
            .borrow()
            .tags_of(task)
            .iter()
            .map(|t| t.id)
            .collect();
        self.tag_edit.replace(Some(TagEdit {
            task,
            before: on.clone(),
            on,
            create: Vec::new(),
        }));

        let search = gtk::SearchEntry::builder()
            .placeholder_text("Find or create a tag")
            .build();
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .activate_on_single_click(true)
            .build();
        list.add_css_class("navigation-sidebar");
        let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
        body.append(&search);
        body.append(
            &gtk::ScrolledWindow::builder()
                .child(&list)
                .hscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_height(true)
                .max_content_height(320)
                .min_content_width(240)
                .build(),
        );
        popover.set_child(Some(&body));

        let choices: Rc<RefCell<Vec<Choice>>> = Rc::default();
        let fill: Rc<dyn Fn()> = {
            let (me, search, list, choices) = (
                Rc::downgrade(self),
                search.clone(),
                list.clone(),
                choices.clone(),
            );
            Rc::new(move || {
                let Some(me) = me.upgrade() else { return };
                let lines = me.tag_choices(search.text().trim());
                list.remove_all();
                for (_, label, checked) in &lines {
                    list.append(&choice_line(label, *checked));
                }
                if lines.is_empty() {
                    let l = gtk::Label::new(Some("Type a name to create a tag"));
                    l.add_css_class("dim-label");
                    l.set_margin_top(6);
                    l.set_margin_bottom(6);
                    list.append(&l);
                    if let Some(row) = list.row_at_index(0) {
                        row.set_activatable(false);
                    }
                }
                choices.replace(lines.into_iter().map(|(c, ..)| c).collect());
            })
        };
        let pick: Rc<dyn Fn(usize)> = {
            let (me, search, choices, fill) = (
                Rc::downgrade(self),
                search.clone(),
                choices.clone(),
                fill.clone(),
            );
            Rc::new(move |i| {
                let Some(me) = me.upgrade() else { return };
                let Some(choice) = choices.borrow().get(i).cloned() else {
                    return;
                };
                if let Some(e) = me.tag_edit.borrow_mut().as_mut() {
                    match choice {
                        Choice::Tag(t) => {
                            if !e.on.remove(&t) {
                                e.on.insert(t);
                            }
                        }
                        Choice::New(name) => e.create.retain(|n| *n != name),
                        Choice::Create(name) => e.create.push(name),
                    }
                }
                // Typing a name and picking it starts the next search afresh.
                if !search.text().is_empty() {
                    search.set_text("");
                }
                fill();
                search.grab_focus();
            })
        };

        {
            let fill = fill.clone();
            search.connect_search_changed(move |_| fill());
        }
        {
            let (fill, pick) = (fill.clone(), pick.clone());
            search.connect_activate(move |_| {
                // The list follows typing after a short delay: catch up
                // first, so Enter picks what the text says now.
                fill();
                pick(0);
            });
        }
        list.connect_row_activated(move |_, row| pick(row.index().max(0) as usize));
        {
            // A search field eats Escape ("stop-search"): close the picker.
            let popover = popover.clone();
            search.connect_stop_search(move |_| popover.popdown());
        }
        // Down from the search field goes to the list.
        let keys = gtk::EventControllerKey::new();
        {
            let list = list.clone();
            keys.connect_key_pressed(move |_, key, _, _| {
                if key == gdk::Key::Down
                    && let Some(row) = list.row_at_index(0)
                {
                    row.grab_focus();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }
        search.add_controller(keys);
        fill();
        search.grab_focus();
    }

    /// The picker's lines for the text typed: each with its label and
    /// whether it is checked.
    fn tag_choices(&self, query: &str) -> Vec<(Choice, String, bool)> {
        let edit = self.tag_edit.borrow();
        let Some(e) = edit.as_ref() else {
            return Vec::new();
        };
        let m = self.model.borrow();
        let q = query.to_lowercase();
        let mut out = Vec::new();
        for name in &e.create {
            if name.to_lowercase().contains(&q) {
                out.push((Choice::New(name.clone()), format!("{name} (new)"), true));
            }
        }
        let mut shown = HashSet::new();
        for (id, name, depth) in m.tags() {
            let label = if q.is_empty() {
                format!("{}{}", "    ".repeat(depth as usize), name)
            } else {
                let path = m.tag_path(id);
                if !path.to_lowercase().contains(&q) {
                    continue;
                }
                path
            };
            shown.insert(id);
            out.push((Choice::Tag(id), label, e.on.contains(&id)));
        }
        // Dropped tags are left out of the tree: show those on the task, so
        // they can come off, and the one the text names (as find_tag reads
        // it, which ignores spaces and dashes).
        let found = (!query.is_empty()).then(|| m.find_tag(query)).flatten();
        let dropped = e.before.iter().chain(found.iter()).copied();
        for id in dropped.collect::<HashSet<_>>() {
            if shown.contains(&id) {
                continue;
            }
            let Some(t) = m.snap.tag(id) else { continue };
            let path = m.tag_path(id);
            if !path.to_lowercase().contains(&q) && Some(id) != found {
                continue;
            }
            let label = if t.status == TagStatus::Dropped {
                format!("{path} (dropped)")
            } else {
                path
            };
            out.push((Choice::Tag(id), label, e.on.contains(&id)));
        }
        let typed_new = e.create.iter().any(|n| n.eq_ignore_ascii_case(query));
        if !query.is_empty() && found.is_none() && !typed_new {
            out.push((
                Choice::Create(query.to_string()),
                format!("Create “{query}”"),
                false,
            ));
        }
        out
    }

    /// The Tags button of the open row, if a row is open and showing.
    pub(super) fn open_row_tags_button(&self) -> Option<gtk::MenuButton> {
        fn find(w: &gtk::Widget) -> Option<gtk::MenuButton> {
            if w.has_css_class(crate::openrow::TAGS_BUTTON) {
                return w.clone().downcast().ok();
            }
            let mut child = w.first_child();
            while let Some(c) = child {
                if c.is_mapped()
                    && let Some(b) = find(&c)
                {
                    return Some(b);
                }
                child = c.next_sibling();
            }
            None
        }
        find(self.ui.list_view.upcast_ref())
    }

    /// The picker closed: save what changed in one edit.
    pub(super) fn close_tag_picker(self: &Rc<Self>) {
        let Some(e) = self.tag_edit.take() else {
            return;
        };
        let add: Vec<Uuid> = e.on.difference(&e.before).copied().collect();
        let remove: Vec<Uuid> = e.before.difference(&e.on).copied().collect();
        if add.is_empty() && remove.is_empty() && e.create.is_empty() {
            return;
        }
        let task = e.task;
        self.keep_in_view([task]);
        self.act(|m| {
            for name in &e.create {
                let tag = match m.find_tag(name) {
                    Some(t) => t,
                    None => m.add_tag(name, None)?,
                };
                m.tag_task(task, tag)?;
            }
            for &tag in &add {
                m.tag_task(task, tag)?;
            }
            for &tag in &remove {
                m.untag_task(task, tag)?;
            }
            Ok(())
        });
    }
}

fn choice_line(label: &str, checked: bool) -> gtk::Box {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let check = gtk::Image::from_icon_name("object-select-symbolic");
    check.set_opacity(if checked { 1.0 } else { 0.0 });
    line.append(&check);
    let l = gtk::Label::new(Some(label));
    l.set_xalign(0.0);
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    line.append(&l);
    line
}
