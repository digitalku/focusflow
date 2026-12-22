//! The open row, as in OmniFocus: the selected task, and the new-task row,
//! show their start and due dates, project, tags and flag under the title,
//! to change right there; a task also shows its note. Repeat is set in the
//! inspector, with the popover made here.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use chrono::{Datelike, NaiveDate};
use focusflow_core::model::{Repeat, RepeatFrom, Unit};
use gtk::glib;
use gtk::prelude::*;
use uuid::Uuid;

/// What the open row shows, for a task or for the new-task row.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenFields {
    /// The dates shown: the task's own, or those it follows.
    pub start: Option<(NaiveDate, String)>,
    pub due: Option<(NaiveDate, String)>,
    /// The dates come from the task it is inside, and are changed there.
    pub dates_follow: bool,
    /// Shown as an icon on the title line; set in the inspector. Only
    /// top-level actions repeat (domain-model §7).
    pub repeat: Option<Repeat>,
    /// Its project ("Inbox" for none), where it can be moved: a top-level
    /// action. `None` hides the picker.
    pub project: Option<String>,
    pub flagged: bool,
}

/// Which item the open row changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Task(Uuid),
    /// The new-task row: its changes wait for the task to be added.
    Draft,
}

/// A change asked for in the open row.
#[derive(Clone)]
pub enum Edit {
    Start(Option<NaiveDate>),
    Due(Option<NaiveDate>),
    Flag(bool),
    /// The project picker is opening: fill it with the projects to pick
    /// (its child is a scrolled window waiting for the list).
    Projects(gtk::Popover),
    /// The tag picker is opening: fill it (it has no child yet).
    Tags(gtk::Popover),
    /// The tag picker closed: save what was picked in it.
    TagsDone,
    Note(String),
}

/// Where the open row's changes go.
pub type Send = Rc<dyn Fn(Edit)>;

/// "Every week on Monday", "Every 2 days after completion": the rule in
/// words, as the Laravel app put it. The weekday and the day of the month
/// come from the start date, which anchors the series.
pub fn repeat_summary(rule: &Repeat, start: Option<NaiveDate>) -> String {
    let n = rule.interval.max(1);
    let unit = unit_name(rule.unit);
    let mut s = if n == 1 {
        format!("Every {unit}")
    } else {
        format!("Every {n} {unit}s")
    };
    if rule.from == RepeatFrom::Completion {
        return format!("{s} after completion");
    }
    if let Some(d) = start {
        match rule.unit {
            Unit::Week => s += &format!(" on {}", d.format("%A")),
            Unit::Month => s += &format!(" on day {}", d.day()),
            Unit::Day => {}
        }
    }
    s
}

fn unit_name(u: Unit) -> &'static str {
    match u {
        Unit::Day => "day",
        Unit::Week => "week",
        Unit::Month => "month",
    }
}

/// The controls line: Start, Due, Project, Tags (tasks only) and the flag.
pub fn controls(f: &OpenFields, target: Target, tags: Option<&str>, send: &Send) -> gtk::Box {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    let follows = f.dates_follow.then_some("Follows the task it is in");
    line.append(&date_button(f.start.as_ref(), false, follows, {
        let send = send.clone();
        move |d| send(Edit::Start(d))
    }));
    line.append(&date_button(f.due.as_ref(), true, follows, {
        let send = send.clone();
        move |d| send(Edit::Due(d))
    }));
    if let Some(name) = &f.project {
        line.append(&project_button(name, send));
    }
    if let (Target::Task(_), Some(tags)) = (target, tags) {
        line.append(&tags_button(tags, send));
    }
    let flag = gtk::ToggleButton::builder()
        .icon_name("emoji-flags-symbolic")
        .active(f.flagged)
        .focus_on_click(false)
        .tooltip_text(if f.flagged { "Unflag (f)" } else { "Flag (f)" })
        .build();
    flag.add_css_class("flat");
    flag.add_css_class("ff-detail");
    if f.flagged {
        flag.add_css_class("ff-flag");
    }
    let on = !f.flagged;
    let send = send.clone();
    flag.connect_toggled(move |_| send(Edit::Flag(on)));
    line.append(&flag);
    line
}

/// The note of an open task, saved when it loses the focus. Returns the
/// widget and a function that saves it now, for the other controls to call
/// first (their change rebuilds the row).
pub fn note(text: &str, send: Send) -> (gtk::Widget, Rc<dyn Fn()>) {
    let note = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .accepts_tab(false)
        .hexpand(true)
        .build();
    note.add_css_class("ff-row-note");
    note.buffer().set_text(text);
    // A text view expects a scrolled window: when its text grows or
    // shrinks (or wraps anew at the row's width) it only moves its scroll
    // range. Out of one, the row must be measured again then.
    if let Some(range) = note.vadjustment() {
        let weak = note.downgrade();
        range.connect_upper_notify(move |_| {
            // Not during the layout that changed it: asked then, it is lost.
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(note) = weak.upgrade() {
                    note.queue_resize();
                }
            });
        });
    }
    let saved = Rc::new(RefCell::new(text.to_string()));
    let save: Rc<dyn Fn()> = {
        let buffer = note.buffer();
        Rc::new(move || {
            let (a, b) = buffer.bounds();
            let text = buffer.text(&a, &b, false).to_string();
            if *saved.borrow() != text {
                saved.replace(text.clone());
                send(Edit::Note(text));
            }
        })
    };

    let hint = gtk::Label::new(Some("Add Note"));
    hint.add_css_class("dim-label");
    hint.set_halign(gtk::Align::Start);
    hint.set_valign(gtk::Align::Start);
    hint.set_can_target(false);
    hint.set_visible(text.is_empty());
    {
        let hint = hint.clone();
        note.buffer()
            .connect_changed(move |b| hint.set_visible(b.char_count() == 0));
    }
    let leave = gtk::EventControllerFocus::new();
    {
        let save = save.clone();
        leave.connect_leave(move |_| save());
    }
    note.add_controller(leave);
    // The list takes the focus back to its row when a click is released;
    // a click in the note means typing there.
    let click = gtk::GestureClick::new();
    let weak = note.downgrade();
    click.connect_released(move |_, _, _, _| {
        let weak = weak.clone();
        glib::idle_add_local_once(move || {
            if let Some(note) = weak.upgrade() {
                note.grab_focus();
            }
        });
    });
    note.add_controller(click);
    let overlay = gtk::Overlay::builder().child(&note).build();
    overlay.add_overlay(&hint);
    overlay.set_margin_start(6);
    overlay.set_margin_bottom(4);
    (overlay.upcast(), save)
}

/// An icon and a word for a button of the open row, dim when unset.
fn detail_content(icon: &str, label: &str, unset: bool) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    b.append(&gtk::Image::from_icon_name(icon));
    let l = gtk::Label::new(Some(label));
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    l.set_max_width_chars(28);
    b.append(&l);
    if unset {
        b.add_css_class("dim-label");
    }
    b
}

fn detail_menu(content: &gtk::Box, popover: &gtk::Popover, tip: &str) -> gtk::MenuButton {
    let button = gtk::MenuButton::builder()
        .child(content)
        .popover(popover)
        .tooltip_text(tip)
        .build();
    button.add_css_class("flat");
    button.add_css_class("ff-detail");
    button
}

/// The start or due date, with a calendar to pick one and Clear to take
/// it away. `follows` names where dates that are not the task's own come
/// from; they cannot be changed here then.
fn date_button(
    date: Option<&(NaiveDate, String)>,
    due: bool,
    follows: Option<&str>,
    picked: impl Fn(Option<NaiveDate>) + 'static,
) -> gtk::MenuButton {
    let (icon, word) = if due {
        ("x-office-calendar-symbolic", "Due")
    } else {
        ("media-playback-start-symbolic", "Start")
    };
    let label = match date {
        Some((_, s)) => format!("{word} {s}"),
        None => word.to_string(),
    };
    let content = detail_content(icon, &label, date.is_none());
    let calendar = gtk::Calendar::new();
    if let Some((d, _)) = date
        && let Ok(dt) =
            glib::DateTime::from_local(d.year(), d.month() as i32, d.day() as i32, 0, 0, 0.0)
    {
        calendar.set_date(&dt);
    }
    let body = date_body(&calendar);
    let clear = gtk::Button::with_label("Clear");
    clear.set_sensitive(date.is_some());
    body.append(&clear);
    let popover = gtk::Popover::builder().child(&body).build();
    let tip = match follows {
        Some(f) => f,
        None if due => "Due date",
        None => "Start date: the task is not available before it",
    };
    let button = detail_menu(&content, &popover, tip);
    button.set_sensitive(follows.is_none());
    let picked = Rc::new(picked);
    {
        let picked = picked.clone();
        let popover = popover.clone();
        on_day_picked(&calendar, move |d| {
            popover.popdown();
            picked(Some(d));
        });
    }
    clear.connect_clicked(move |_| {
        popover.popdown();
        picked(None);
    });
    button
}

/// The class of the field above a calendar where a date is typed.
const DATE_ENTRY: &str = "ff-date-entry";

/// A calendar under a field where the date can be typed in words, as in
/// OmniFocus ("tomorrow", "3 days", "fri", "25 dec"; see
/// `focusflow_core::when`), with the day it reads shown under the field.
/// Enter picks it, as a click on that day would (`on_day_picked`).
pub(crate) fn date_body(calendar: &gtk::Calendar) -> gtk::Box {
    let entry = gtk::Entry::builder()
        .placeholder_text("tomorrow, 3 days, fri, 25 dec…")
        .tooltip_text("Type a date and press Enter")
        .build();
    entry.add_css_class(DATE_ENTRY);
    let read = gtk::Label::new(None);
    read.add_css_class("caption");
    read.add_css_class("dim-label");
    read.set_xalign(0.0);
    read.set_visible(false);
    {
        let read = read.clone();
        entry.connect_changed(move |e| {
            let text = e.text();
            if text.trim().is_empty() {
                read.set_visible(false);
                e.remove_css_class("error");
                return;
            }
            match focusflow_core::when::parse_date(&text, today()) {
                Some(d) => {
                    read.set_text(&d.format("%A, %-d %B %Y").to_string());
                    e.remove_css_class("error");
                }
                None => {
                    read.set_text("Not a date yet");
                    e.add_css_class("error");
                }
            }
            read.set_visible(true);
        });
    }
    // Empty each time the picker opens.
    entry.connect_map(|e| e.set_text(""));
    let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
    body.append(&entry);
    body.append(&read);
    body.append(calendar);
    body
}

fn today() -> NaiveDate {
    chrono::Local::now().date_naive()
}

/// The typed-date field beside `calendar`, if it has one (`date_body`).
fn date_entry(calendar: &gtk::Calendar) -> Option<gtk::Entry> {
    let mut child = calendar.parent()?.first_child();
    while let Some(c) = child {
        if c.has_css_class(DATE_ENTRY) {
            return c.downcast().ok();
        }
        child = c.next_sibling();
    }
    None
}

/// Call `f` when a day is picked in the calendar, the day already selected
/// included: the calendar tells only of a change, so clicking the day it
/// shows (today, when it has no date yet) would do nothing. A date typed
/// in the field above it (`date_body`) is picked with Enter: the calendar
/// moves to it, then `f` gets it.
pub(crate) fn on_day_picked(calendar: &gtk::Calendar, f: impl Fn(NaiveDate) + 'static) {
    let f = Rc::new(f);
    let date_of = |c: &gtk::Calendar| {
        let dt = c.date();
        NaiveDate::from_ymd_opt(dt.year(), dt.month() as u32, dt.day_of_month() as u32)
    };
    // Set while a typed date moves the calendar, which may report it.
    let typing = Rc::new(Cell::new(false));
    {
        let (f, typing) = (f.clone(), typing.clone());
        calendar.connect_day_selected(move |c| {
            if typing.get() {
                return;
            }
            if let Some(d) = date_of(c) {
                f(d);
            }
        });
    }
    if let Some(entry) = date_entry(calendar) {
        let (f, calendar) = (f.clone(), calendar.downgrade());
        entry.connect_activate(move |e| {
            let Some(d) = focusflow_core::when::parse_date(&e.text(), today()) else {
                e.error_bell();
                return;
            };
            if let Some(c) = calendar.upgrade()
                && let Ok(dt) = glib::DateTime::from_local(
                    d.year(),
                    d.month() as i32,
                    d.day() as i32,
                    0,
                    0,
                    0.0,
                )
            {
                typing.set(true);
                c.set_date(&dt);
                typing.set(false);
            }
            f(d);
        });
    }
    // Seen before the calendar acts on the press: when the press is on the
    // selected day, the date does not change and no day-selected follows.
    let click = gtk::GestureClick::new();
    click.set_propagation_phase(gtk::PropagationPhase::Capture);
    click.connect_pressed(move |g, _, x, y| {
        let Some(c) = g.widget().and_downcast::<gtk::Calendar>() else {
            return;
        };
        let on_selected_day = c
            .pick(x, y, gtk::PickFlags::DEFAULT)
            .and_downcast::<gtk::Label>()
            .is_some_and(|l| {
                l.has_css_class("day-number")
                    && !l.has_css_class("other-month")
                    && l.text().as_str() == c.day().to_string()
            });
        if !on_selected_day {
            return;
        }
        let Some(before) = date_of(&c) else {
            return;
        };
        let f = f.clone();
        glib::idle_add_local_once(move || {
            if date_of(&c) == Some(before) {
                f(before);
            }
        });
    });
    calendar.add_controller(click);
}

/// Repeat, as in the Laravel app: Never, or every N days, weeks or months,
/// counted from the schedule or from completion. `done` gets the rule when
/// the popover closes, if it changed, so changing it redraws nothing under it.
pub(crate) fn repeat_popover(
    rule: Option<Repeat>,
    start: Option<NaiveDate>,
    done: impl Fn(Option<Repeat>) + 'static,
) -> gtk::Popover {
    // Buttons side by side, not a drop-down: a popover opened inside this
    // one stops it closing when the user clicks outside.
    let units = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    units.add_css_class("linked");
    let choices: Vec<gtk::ToggleButton> = ["Never", "Day", "Week", "Month"]
        .into_iter()
        .map(gtk::ToggleButton::with_label)
        .collect();
    for b in &choices {
        if let Some(first) = choices.first()
            && first != b
        {
            b.set_group(Some(first));
        }
        units.append(b);
    }
    choices[match rule.map(|r| r.unit) {
        None => 0,
        Some(Unit::Day) => 1,
        Some(Unit::Week) => 2,
        Some(Unit::Month) => 3,
    }]
    .set_active(true);
    let every = gtk::Label::new(Some("every"));
    every.add_css_class("dim-label");
    let interval = gtk::SpinButton::with_range(1.0, 999.0, 1.0);
    interval.set_value(f64::from(rule.map_or(1, |r| r.interval.max(1))));
    let unit_word = gtk::Label::new(None);
    unit_word.add_css_class("dim-label");
    let from_completion = gtk::CheckButton::with_label("Count from completion date");
    from_completion.set_active(rule.is_some_and(|r| r.from == RepeatFrom::Completion));
    let summary = gtk::Label::new(None);
    summary.add_css_class("caption");
    summary.add_css_class("dim-label");
    summary.set_wrap(true);
    summary.set_max_width_chars(34);
    summary.set_xalign(0.0);

    let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    line.append(&every);
    line.append(&interval);
    line.append(&unit_word);
    let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
    body.set_margin_top(4);
    body.set_margin_bottom(4);
    body.set_margin_start(4);
    body.set_margin_end(4);
    body.append(&units);
    body.append(&line);
    body.append(&from_completion);
    body.append(&summary);

    // What the controls say now.
    let read: Rc<dyn Fn() -> Option<Repeat>> = {
        let (choices, interval, from_completion) =
            (choices.clone(), interval.clone(), from_completion.clone());
        Rc::new(move || {
            let u = match choices.iter().position(gtk::ToggleButton::is_active) {
                Some(1) => Unit::Day,
                Some(2) => Unit::Week,
                Some(3) => Unit::Month,
                _ => return None,
            };
            Some(Repeat {
                unit: u,
                interval: interval.value_as_int().max(1) as u32,
                from: if from_completion.is_active() {
                    RepeatFrom::Completion
                } else {
                    RepeatFrom::Schedule
                },
            })
        })
    };
    let show: Rc<dyn Fn()> = {
        let read = read.clone();
        let (line, unit_word, from_completion, summary) = (
            line.clone(),
            unit_word.clone(),
            from_completion.clone(),
            summary.clone(),
        );
        Rc::new(move || {
            let r = read();
            for w in [
                line.upcast_ref::<gtk::Widget>(),
                from_completion.upcast_ref(),
                summary.upcast_ref(),
            ] {
                w.set_visible(r.is_some());
            }
            if let Some(r) = r {
                let n = r.interval.max(1);
                let word = unit_name(r.unit);
                unit_word.set_text(&if n == 1 {
                    word.to_string()
                } else {
                    format!("{word}s")
                });
                let mut text = repeat_summary(&r, start);
                if r.from == RepeatFrom::Schedule && start.is_none() && r.unit != Unit::Day {
                    text += &format!(" — set a start date to anchor the {word}.");
                }
                summary.set_text(&text);
            }
        })
    };
    show();
    for b in &choices {
        let show = show.clone();
        b.connect_toggled(move |b| {
            if b.is_active() {
                show();
            }
        });
    }
    {
        let show = show.clone();
        interval.connect_value_changed(move |_| show());
    }
    from_completion.connect_toggled(move |_| show());

    let popover = gtk::Popover::builder().child(&body).build();
    popover.connect_closed(move |_| {
        // A number typed without Enter counts too.
        interval.update();
        let now = read();
        if now != rule {
            done(now);
        }
    });
    popover
}

/// The tags, picked from a list the window fills as the picker opens; what
/// is picked is saved as it closes.
fn tags_button(tags: &str, send: &Send) -> gtk::MenuButton {
    let content = detail_content(
        "ff-tag-symbolic",
        if tags.is_empty() { "Tags" } else { tags },
        tags.is_empty(),
    );
    let popover = gtk::Popover::new();
    {
        let send = send.clone();
        popover.connect_show(move |p| send(Edit::Tags(p.clone())));
    }
    let send = send.clone();
    popover.connect_closed(move |_| send(Edit::TagsDone));
    let button = detail_menu(&content, &popover, "Add or remove tags (t)");
    button.add_css_class(TAGS_BUTTON);
    button
}

/// The class of the open row's Tags button, for t to find it.
pub const TAGS_BUTTON: &str = "ff-row-tags";

/// The project, picked from a list the window fills as the picker opens.
fn project_button(name: &str, send: &Send) -> gtk::MenuButton {
    let content = detail_content("ff-project-parallel-symbolic", name, false);
    // Sized now: it is filled only as it opens.
    let holder = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(320)
        .width_request(240)
        .build();
    let popover = gtk::Popover::builder().child(&holder).build();
    let send = send.clone();
    popover.connect_show(move |p| send(Edit::Projects(p.clone())));
    detail_menu(&content, &popover, "Move to another project")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(unit: Unit, interval: u32, from: RepeatFrom) -> Repeat {
        Repeat {
            unit,
            interval,
            from,
        }
    }

    #[test]
    fn repeat_reads_as_the_laravel_app_put_it() {
        // Monday 21 December 2026.
        let monday = NaiveDate::from_ymd_opt(2026, 12, 21);
        let s = RepeatFrom::Schedule;
        assert_eq!(
            repeat_summary(&rule(Unit::Week, 1, s), monday),
            "Every week on Monday"
        );
        assert_eq!(
            repeat_summary(&rule(Unit::Month, 2, s), monday),
            "Every 2 months on day 21"
        );
        assert_eq!(
            repeat_summary(&rule(Unit::Day, 3, s), monday),
            "Every 3 days"
        );
        assert_eq!(repeat_summary(&rule(Unit::Week, 1, s), None), "Every week");
        assert_eq!(
            repeat_summary(&rule(Unit::Week, 2, RepeatFrom::Completion), monday),
            "Every 2 weeks after completion"
        );
        // Zero is read as one, as the core does.
        assert_eq!(repeat_summary(&rule(Unit::Day, 0, s), None), "Every day");
    }
}
