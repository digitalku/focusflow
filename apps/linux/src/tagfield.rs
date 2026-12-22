//! A list of tags shown as chips, with a picker to add more. The inspector
//! has two: the selected task's own tags, and a project's default tags
//! (domain-model §3.3).

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use focusflow_core::model::{Tag, TagStatus};
use gtk::{gdk, glib};
use uuid::Uuid;

use crate::model::{Model, ModelError};
use crate::rows::color_dot;
use crate::window::{App, Selection};

/// Which tags of the selected task a field edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// The task's own tags.
    Task,
    /// The tags new actions in the project start with.
    Defaults,
}

impl Target {
    fn tags(self, m: &Model, task: Uuid) -> Vec<&Tag> {
        match self {
            Target::Task => m.tags_of(task),
            Target::Defaults => m.default_tags_of(task),
        }
    }

    fn add(self, m: &mut Model, task: Uuid, tag: Uuid) -> Result<(), ModelError> {
        match self {
            Target::Task => m.tag_task(task, tag),
            Target::Defaults => m.add_default_tag(task, tag).map(|_| ()),
        }
    }

    fn remove(self, m: &mut Model, task: Uuid, tag: Uuid) -> Result<(), ModelError> {
        match self {
            Target::Task => m.untag_task(task, tag),
            Target::Defaults => m.remove_default_tag(task, tag).map(|_| ()),
        }
    }
}

/// A line of the picker.
#[derive(Debug, Clone, PartialEq)]
enum Choice {
    Existing(Uuid),
    Create(String),
}

/// What a chip's × does with its tag.
type RemoveHandler = Rc<dyn Fn(Uuid)>;

pub struct TagField {
    target: Target,
    pub group: adw::PreferencesGroup,
    chips: gtk::FlowBox,
    /// What the chips show, to rebuild them only on a change.
    chip_state: RefCell<Vec<(Uuid, String, Option<String>)>>,
    remove: RefCell<Option<RemoveHandler>>,
    add: gtk::MenuButton,
    search: gtk::SearchEntry,
    list: gtk::ListBox,
    choices: RefCell<Vec<Choice>>,
}

impl TagField {
    pub fn new(target: Target) -> Self {
        let chips = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .column_spacing(6)
            .row_spacing(6)
            .max_children_per_line(20)
            .build();
        chips.add_css_class("ff-chips");
        let search = gtk::SearchEntry::builder()
            .placeholder_text("Find or create a tag")
            .build();
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .activate_on_single_click(true)
            .build();
        list.add_css_class("navigation-sidebar");
        let picker = gtk::Box::new(gtk::Orientation::Vertical, 6);
        picker.append(&search);
        picker.append(
            &gtk::ScrolledWindow::builder()
                .child(&list)
                .hscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_height(true)
                .max_content_height(320)
                .min_content_width(240)
                .build(),
        );
        let add = gtk::MenuButton::builder()
            .icon_name("list-add-symbolic")
            .popover(&gtk::Popover::builder().child(&picker).build())
            .tooltip_text(match target {
                Target::Task => "Add a tag (t)",
                Target::Defaults => "Add a default tag",
            })
            .valign(gtk::Align::Center)
            .build();
        add.add_css_class("flat");
        let group = match target {
            Target::Task => adw::PreferencesGroup::builder().title("Tags").build(),
            Target::Defaults => adw::PreferencesGroup::builder()
                .title("Default tags")
                .description("New actions in this project start with these tags")
                .build(),
        };
        group.set_header_suffix(Some(&add));
        let frame = gtk::Frame::builder().child(&chips).build();
        frame.add_css_class("view");
        group.add(&frame);
        Self {
            target,
            group,
            chips,
            chip_state: RefCell::new(Vec::new()),
            remove: RefCell::new(None),
            add,
            search,
            list,
            choices: RefCell::new(Vec::new()),
        }
    }

    /// Whether `w` is this field's search entry (or inside it).
    pub fn holds(&self, w: &gtk::Widget) -> bool {
        w.is_ancestor(&self.search)
    }

    /// Open the picker.
    pub fn popup(&self) {
        self.add.popup();
    }

    /// The chips for `task`, rebuilt only when they changed.
    pub fn load(&self, m: &Model, task: Uuid) {
        let state: Vec<(Uuid, String, Option<String>)> = self
            .target
            .tags(m, task)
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
        if *self.chip_state.borrow() == state && self.chips.first_child().is_some() {
            return;
        }
        self.chips.remove_all();
        if state.is_empty() {
            let l = gtk::Label::new(Some(match self.target {
                Target::Task => "No tags",
                Target::Defaults => "None",
            }));
            l.add_css_class("dim-label");
            l.set_xalign(0.0);
            self.chips.append(&l);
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
            // A long name is cut, so it never widens the inspector.
            l.set_ellipsize(gtk::pango::EllipsizeMode::End);
            l.set_max_width_chars(28);
            l.set_tooltip_text(Some(name));
            chip.append(&l);
            let x = gtk::Button::from_icon_name("window-close-symbolic");
            x.add_css_class("flat");
            x.add_css_class("circular");
            x.add_css_class("ff-expander");
            x.set_tooltip_text(Some(&format!("Remove {name}")));
            if let Some(remove) = self.remove.borrow().clone() {
                let tag = *tag;
                x.connect_clicked(move |_| remove(tag));
            }
            chip.append(&x);
            self.chips.append(&chip);
        }
        self.chip_state.replace(state);
    }

    fn task(app: &App) -> Option<Uuid> {
        match app.inspector.current() {
            Some(Selection::Task(id)) => Some(id),
            _ => None,
        }
    }

    /// Fill the picker for the selected task and the text typed so far.
    fn fill(&self, app: &App) {
        let Some(task) = Self::task(app) else { return };
        let m = app.model.borrow();
        let query = self.search.text().trim().to_string();
        let q = query.to_lowercase();
        let on: Vec<Uuid> = self.target.tags(&m, task).iter().map(|t| t.id).collect();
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
            choices.push(Choice::Existing(id));
        }
        if !query.is_empty() {
            match m.find_tag(&query) {
                None => {
                    choices.push(Choice::Create(query.clone()));
                    labels.push(format!("Create “{query}”"));
                }
                // A dropped tag is found by its exact name only. It would do
                // nothing as a default (§3.4), so it is offered for tasks.
                Some(t)
                    if self.target == Target::Task
                        && !on.contains(&t)
                        && !choices.contains(&Choice::Existing(t)) =>
                {
                    choices.push(Choice::Existing(t));
                    labels.push(format!("{} (dropped)", m.tag_path(t)));
                }
                Some(_) => {}
            }
        }
        self.list.remove_all();
        for (choice, label) in choices.iter().zip(&labels) {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let icon = match choice {
                Choice::Existing(_) => "ff-tag-symbolic",
                Choice::Create(_) => "list-add-symbolic",
            };
            line.append(&gtk::Image::from_icon_name(icon));
            let l = gtk::Label::new(Some(label));
            l.set_xalign(0.0);
            l.set_ellipsize(gtk::pango::EllipsizeMode::End);
            line.append(&l);
            self.list.append(&line);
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
            self.list.append(&l);
            if let Some(row) = self.list.row_at_index(0) {
                row.set_activatable(false);
            }
        }
        self.choices.replace(choices);
    }

    /// Add the picked tag, creating it if asked. The picker stays open for
    /// the next one.
    fn pick(&self, app: &Rc<App>, index: usize) {
        let Some(task) = Self::task(app) else { return };
        let Some(choice) = self.choices.borrow().get(index).cloned() else {
            return;
        };
        let target = self.target;
        // Out of the Tags view's reach or not, it stays until the user leaves.
        app.keep_in_view([task]);
        match choice {
            Choice::Existing(tag) => {
                app.act(|m| target.add(m, task, tag));
            }
            Choice::Create(name) => {
                app.act(|m| {
                    let tag = m.add_tag(&name, None)?;
                    target.add(m, task, tag)
                });
            }
        }
        self.search.set_text("");
        self.fill(app);
        self.search.grab_focus();
    }

    /// Wire the signals; `of` finds this field again from the app.
    pub fn connect(app: &Rc<App>, of: fn(&App) -> &TagField) {
        let me = of(app);
        let target = me.target;

        // Chips
        let w = Rc::downgrade(app);
        me.remove.replace(Some(Rc::new(move |tag| {
            let Some(app) = w.upgrade() else { return };
            if let Some(task) = Self::task(&app) {
                // After the click returns: the edit rebuilds the chips.
                glib::idle_add_local_full(glib::Priority::HIGH, move || {
                    app.keep_in_view([task]);
                    app.act(|m| target.remove(m, task, tag));
                    glib::ControlFlow::Break
                });
            }
        })));

        // Picker
        let w = Rc::downgrade(app);
        if let Some(popover) = me.add.popover() {
            popover.connect_show(move |_| {
                if let Some(app) = w.upgrade() {
                    let me = of(&app);
                    me.search.set_text("");
                    me.fill(&app);
                    me.search.grab_focus();
                }
            });
        }
        let w = Rc::downgrade(app);
        me.search.connect_search_changed(move |_| {
            if let Some(app) = w.upgrade() {
                of(&app).fill(&app);
            }
        });
        let w = Rc::downgrade(app);
        me.search.connect_activate(move |_| {
            if let Some(app) = w.upgrade() {
                glib::idle_add_local_full(glib::Priority::HIGH, move || {
                    // The list follows typing after a short delay: catch up
                    // first, so Enter picks what the text says now.
                    let me = of(&app);
                    me.fill(&app);
                    me.pick(&app, 0);
                    glib::ControlFlow::Break
                });
            }
        });
        let w = Rc::downgrade(app);
        me.list.connect_row_activated(move |_, row| {
            let Some(app) = w.upgrade() else { return };
            let i = row.index().max(0) as usize;
            glib::idle_add_local_full(glib::Priority::HIGH, move || {
                of(&app).pick(&app, i);
                glib::ControlFlow::Break
            });
        });
        // A search field eats Escape ("stop-search"): close the picker then.
        let w = Rc::downgrade(app);
        me.search.connect_stop_search(move |_| {
            if let Some(app) = w.upgrade() {
                of(&app).add.popdown();
            }
        });
        // Down from the search field goes to the list.
        let w = Rc::downgrade(app);
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Down
                && let Some(app) = w.upgrade()
                && let Some(row) = of(&app).list.row_at_index(0)
            {
                row.grab_focus();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        me.search.add_controller(keys);
    }
}
