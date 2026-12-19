//! What one line of the task list shows, computed from the model, and the
//! widget that draws it.

use chrono::NaiveDate;
use focusflow_core::compute::{Kind, Status};
use focusflow_core::model::{TagStatus, TaskStatus};
use focusflow_core::views::{self, Group, Item, View};
use focusflow_store::DeletedTask;
use gtk::glib;
use gtk::prelude::*;
use uuid::Uuid;

use crate::model::Model;

#[derive(Debug, Clone, PartialEq)]
pub enum RowData {
    Header(String),
    Folder {
        id: Uuid,
        name: String,
        depth: u32,
        has_children: bool,
        expanded: bool,
        dropped: bool,
    },
    Tag {
        id: Uuid,
        name: String,
        depth: u32,
        has_children: bool,
        expanded: bool,
        status: TagStatus,
        color: Option<String>,
    },
    Task(TaskRow),
    Deleted {
        id: Uuid,
        title: String,
        when: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct TaskRow {
    pub id: Uuid,
    pub depth: u32,
    pub has_children: bool,
    pub expanded: bool,
    pub title: String,
    pub is_project: bool,
    pub completed: bool,
    pub dropped: bool,
    /// Deferred, blocked, or on hold: shown dimmed.
    pub dim: bool,
    pub flagged: bool,
    pub waiting: bool,
    pub on_hold: bool,
    pub has_note: bool,
    /// The project, in lists that are not the project tree.
    pub context: Option<String>,
    pub due: Option<(String, DueClass)>,
    /// Shown while the task is deferred.
    pub starts: Option<String>,
    /// Name and color of each tag, in the task's order.
    pub tags: Vec<(String, Option<String>)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DueClass {
    Overdue,
    Soon,
    Later,
}

impl RowData {
    pub fn task_id(&self) -> Option<Uuid> {
        match self {
            RowData::Task(t) => Some(t.id),
            _ => None,
        }
    }
}

/// "Today", "Tomorrow", "Yesterday", "20 Dec", or "20 Dec 2027".
pub fn short_date(d: NaiveDate, today: NaiveDate) -> String {
    match (d - today).num_days() {
        0 => "Today".into(),
        1 => "Tomorrow".into(),
        -1 => "Yesterday".into(),
        _ if d.format("%Y").to_string() == today.format("%Y").to_string() => {
            d.format("%-d %b").to_string()
        }
        _ => d.format("%-d %b %Y").to_string(),
    }
}

fn group_title(g: Group) -> &'static str {
    match g {
        Group::Overdue => "Overdue",
        Group::Today => "Today",
        Group::AlreadyStarted => "Already started",
        Group::Upcoming => "Upcoming",
    }
}

/// Rows for a view. Children of collapsed rows are left out. `no_context`
/// leaves out the project name, for views where it is plain to see.
pub fn rows_for(
    m: &Model,
    view: &View,
    collapsed: &std::collections::HashSet<Uuid>,
    no_context: bool,
) -> Vec<RowData> {
    let mut out = Vec::new();
    for section in &view.sections {
        if section.rows.is_empty() {
            continue;
        }
        if let Some(g) = section.group {
            out.push(RowData::Header(group_title(g).into()));
        }
        // Depth below which rows are hidden by a collapsed ancestor.
        let mut hide_below: Option<u32> = None;
        for r in &section.rows {
            if let Some(d) = hide_below {
                if r.depth > d {
                    continue;
                }
                hide_below = None;
            }
            let id = match r.item {
                Item::Folder(id) | Item::Tag(id) | Item::Task(id) => id,
            };
            let expanded = !collapsed.contains(&id);
            if r.has_children && !expanded {
                hide_below = Some(r.depth);
            }
            match r.item {
                Item::Folder(id) => {
                    let Some(f) = m.snap.folder(id) else { continue };
                    out.push(RowData::Folder {
                        id,
                        name: f.name.clone(),
                        depth: r.depth,
                        has_children: r.has_children,
                        expanded,
                        dropped: f.status == focusflow_core::model::FolderStatus::Dropped,
                    });
                }
                Item::Tag(id) => {
                    let Some(t) = m.snap.tag(id) else { continue };
                    out.push(RowData::Tag {
                        id,
                        name: t.name.clone(),
                        depth: r.depth,
                        has_children: r.has_children,
                        expanded,
                        status: t.status,
                        color: t.color.clone(),
                    });
                }
                Item::Task(id) => {
                    if let Some(row) =
                        task_row(m, id, r.depth, r.has_children, expanded, no_context)
                    {
                        out.push(RowData::Task(row));
                    }
                }
            }
        }
    }
    out
}

pub fn task_row(
    m: &Model,
    id: Uuid,
    depth: u32,
    has_children: bool,
    expanded: bool,
    no_context: bool,
) -> Option<TaskRow> {
    let t = m.snap.task(id)?;
    let s = m.computed.get(id)?;
    let today = m.today;
    // Dates show where they are set; nested rows under a dated row would only
    // repeat them.
    let own_dates = s.kind != Kind::Nested || depth == 0;
    let due = s
        .effective_due
        .filter(|_| own_dates && s.is_remaining())
        .map(|d| {
            let class = if s.overdue {
                DueClass::Overdue
            } else if s.due_soon {
                DueClass::Soon
            } else {
                DueClass::Later
            };
            (short_date(d, today), class)
        });
    let starts = s
        .effective_start
        .filter(|_| own_dates && s.status == Status::Deferred)
        .map(|d| short_date(d, today));
    let context = if no_context || depth > 0 || s.kind == Kind::Project {
        None
    } else {
        Some(
            m.project_of(id)
                .map_or_else(|| "Inbox".to_string(), |p| p.title.clone()),
        )
    };
    Some(TaskRow {
        id,
        depth,
        has_children,
        expanded,
        title: if t.title.is_empty() {
            "Untitled".into()
        } else {
            t.title.clone()
        },
        is_project: t.is_project(),
        completed: s.status == Status::Completed,
        dropped: s.status == Status::Dropped,
        dim: matches!(
            s.status,
            Status::Deferred | Status::Blocked | Status::OnHold
        ),
        flagged: t.flagged,
        waiting: t.waiting && t.status == TaskStatus::Active,
        on_hold: views::project_on_hold(t),
        has_note: !t.note.trim().is_empty(),
        context,
        due,
        starts,
        tags: m
            .tags_of(id)
            .into_iter()
            .map(|t| (t.name.clone(), t.color.clone()))
            .collect(),
    })
}

pub fn deleted_rows(items: &[DeletedTask]) -> Vec<RowData> {
    items
        .iter()
        .map(|d| {
            let when = chrono::DateTime::from_timestamp_millis(d.deleted.ms as i64)
                .map(|t| {
                    t.with_timezone(&chrono::Local)
                        .format("Deleted %-d %b, %H:%M")
                        .to_string()
                })
                .unwrap_or_default();
            RowData::Deleted {
                id: d.id,
                title: if d.title.is_empty() {
                    "Untitled".into()
                } else {
                    d.title.clone()
                },
                when,
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Widgets

/// What a row's buttons ask the window to do.
pub enum RowAction {
    Toggle(Uuid),
    Expand(Uuid),
    Restore(Uuid),
}

/// `#rrggbb`, the only color form stored (the Laravel app used it too).
pub fn valid_color(c: &str) -> bool {
    c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|h| h.is_ascii_hexdigit())
}

/// A dot in the tag's color, as Pango markup, or nothing.
pub fn color_dot(color: Option<&str>) -> String {
    match color.filter(|c| valid_color(c)) {
        Some(c) => format!("<span foreground=\"{c}\">●</span> "),
        None => String::new(),
    }
}

/// How many tags a row shows before "+N".
const TAGS_SHOWN: usize = 3;

fn pill(text: &str, class: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.add_css_class("ff-pill");
    l.add_css_class(class);
    l.set_valign(gtk::Align::Center);
    l
}

pub fn make_widget(row: &RowData, act: std::rc::Rc<dyn Fn(RowAction)>) -> gtk::Widget {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    line.set_margin_top(3);
    line.set_margin_bottom(3);
    line.set_margin_end(12);
    match row {
        RowData::Header(text) => {
            let l = gtk::Label::new(Some(text));
            l.add_css_class("heading");
            l.add_css_class("ff-section");
            l.set_xalign(0.0);
            l.set_margin_top(12);
            l.set_margin_start(12);
            line.append(&l);
        }
        RowData::Folder {
            id,
            name,
            depth,
            has_children,
            expanded,
            dropped,
        } => {
            line.set_margin_start(6 + 20 * *depth as i32);
            line.append(&expander_button(*id, *has_children, *expanded, &act));
            let icon = gtk::Image::from_icon_name("folder-symbolic");
            line.append(&icon);
            let l = gtk::Label::new(Some(name));
            l.set_xalign(0.0);
            l.set_hexpand(true);
            l.set_ellipsize(gtk::pango::EllipsizeMode::End);
            l.add_css_class("heading");
            if *dropped {
                l.add_css_class("dim-label");
                line.append(&l);
                line.append(&pill("Dropped", "ff-muted"));
            } else {
                line.append(&l);
            }
        }
        RowData::Tag {
            id,
            name,
            depth,
            has_children,
            expanded,
            status,
            color,
        } => {
            line.set_margin_start(6 + 20 * *depth as i32);
            line.append(&expander_button(*id, *has_children, *expanded, &act));
            line.append(&gtk::Image::from_icon_name("ff-tag-symbolic"));
            let l = gtk::Label::new(None);
            l.set_markup(&format!(
                "{}{}",
                color_dot(color.as_deref()),
                glib::markup_escape_text(name)
            ));
            l.set_xalign(0.0);
            l.set_hexpand(true);
            l.set_ellipsize(gtk::pango::EllipsizeMode::End);
            l.add_css_class("heading");
            if *status != TagStatus::Active {
                l.add_css_class("dim-label");
            }
            line.append(&l);
            match status {
                TagStatus::OnHold => line.append(&pill("On hold", "ff-muted")),
                TagStatus::Dropped => line.append(&pill("Dropped", "ff-muted")),
                TagStatus::Active => {}
            }
        }
        RowData::Task(t) => {
            line.set_margin_start(6 + 20 * t.depth as i32);
            line.append(&expander_button(t.id, t.has_children, t.expanded, &act));
            let check = gtk::CheckButton::new();
            check.set_active(t.completed);
            check.set_valign(gtk::Align::Center);
            check.set_focus_on_click(false);
            check.set_tooltip_text(Some(if t.completed {
                "Mark incomplete"
            } else {
                "Complete"
            }));
            if t.is_project {
                check.add_css_class("ff-project-check");
            }
            {
                let act = act.clone();
                let id = t.id;
                let was = t.completed;
                check.connect_toggled(move |c| {
                    if c.is_active() != was {
                        act(RowAction::Toggle(id));
                    }
                });
            }
            line.append(&check);

            let text = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            text.set_hexpand(true);
            let title = gtk::Label::new(Some(&t.title));
            title.set_xalign(0.0);
            title.set_ellipsize(gtk::pango::EllipsizeMode::End);
            if t.is_project {
                title.add_css_class("heading");
            }
            if t.completed || t.dropped {
                title.add_css_class("ff-done");
            } else if t.dim {
                title.add_css_class("dim-label");
            }
            text.append(&title);
            if t.has_note {
                let n = gtk::Image::from_icon_name("document-edit-symbolic");
                n.add_css_class("dim-label");
                n.set_tooltip_text(Some("Has a note"));
                text.append(&n);
            }
            if let Some(ctx) = &t.context {
                let c = gtk::Label::new(Some(ctx));
                c.add_css_class("caption");
                c.add_css_class("dim-label");
                c.set_ellipsize(gtk::pango::EllipsizeMode::End);
                text.append(&c);
            }
            line.append(&text);

            for (name, color) in t.tags.iter().take(TAGS_SHOWN) {
                let p = pill("", "ff-tag");
                p.set_markup(&format!(
                    "{}{}",
                    color_dot(color.as_deref()),
                    glib::markup_escape_text(name)
                ));
                line.append(&p);
            }
            if t.tags.len() > TAGS_SHOWN {
                let more = pill(&format!("+{}", t.tags.len() - TAGS_SHOWN), "ff-tag");
                let names: Vec<&str> = t.tags.iter().map(|(n, _)| n.as_str()).collect();
                more.set_tooltip_text(Some(&names.join(", ")));
                line.append(&more);
            }
            if t.on_hold {
                line.append(&pill("On hold", "ff-muted"));
            }
            if t.waiting {
                line.append(&pill("Waiting", "ff-waiting"));
            }
            if t.dropped {
                line.append(&pill("Dropped", "ff-muted"));
            }
            if let Some(s) = &t.starts {
                line.append(&pill(&format!("Starts {s}"), "ff-muted"));
            }
            if let Some((d, class)) = &t.due {
                let class = match class {
                    DueClass::Overdue => "ff-overdue",
                    DueClass::Soon => "ff-soon",
                    DueClass::Later => "ff-muted",
                };
                line.append(&pill(&format!("Due {d}"), class));
            }
            if t.flagged {
                let f = gtk::Image::from_icon_name("emoji-flags-symbolic");
                f.add_css_class("ff-flag");
                f.set_tooltip_text(Some("Flagged"));
                line.append(&f);
            }
        }
        RowData::Deleted { id, title, when } => {
            line.set_margin_start(12);
            let l = gtk::Label::new(Some(title));
            l.set_xalign(0.0);
            l.set_hexpand(true);
            l.set_ellipsize(gtk::pango::EllipsizeMode::End);
            line.append(&l);
            let w = gtk::Label::new(Some(when));
            w.add_css_class("caption");
            w.add_css_class("dim-label");
            line.append(&w);
            let b = gtk::Button::with_label("Restore");
            b.add_css_class("flat");
            let id = *id;
            b.connect_clicked(move |_| act(RowAction::Restore(id)));
            line.append(&b);
        }
    }
    line.upcast()
}

fn expander_button(
    id: Uuid,
    has_children: bool,
    expanded: bool,
    act: &std::rc::Rc<dyn Fn(RowAction)>,
) -> gtk::Widget {
    if !has_children {
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_size_request(24, -1);
        return spacer.upcast();
    }
    let b = gtk::Button::from_icon_name(if expanded {
        "pan-down-symbolic"
    } else {
        "pan-end-symbolic"
    });
    b.add_css_class("flat");
    b.add_css_class("ff-expander");
    b.set_valign(gtk::Align::Center);
    b.set_tooltip_text(Some(if expanded { "Collapse" } else { "Expand" }));
    b.set_focus_on_click(false);
    let act = act.clone();
    b.connect_clicked(move |_| act(RowAction::Expand(id)));
    b.upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_dates() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 18).unwrap();
        let d = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        assert_eq!(short_date(today, today), "Today");
        assert_eq!(short_date(d(2026, 12, 19), today), "Tomorrow");
        assert_eq!(short_date(d(2026, 12, 17), today), "Yesterday");
        assert_eq!(short_date(d(2026, 12, 25), today), "25 Dec");
        assert_eq!(short_date(d(2027, 1, 2), today), "2 Jan 2027");
    }

    #[test]
    fn colors() {
        assert!(valid_color("#6366f1"));
        assert!(!valid_color("6366f1"));
        assert!(!valid_color("#63\"/><b>"));
        assert_eq!(color_dot(None), "");
        assert_eq!(color_dot(Some("red")), "");
        assert_eq!(
            color_dot(Some("#ABCDEF")),
            "<span foreground=\"#ABCDEF\">●</span> "
        );
    }
}
