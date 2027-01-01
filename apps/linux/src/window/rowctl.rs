//! What a list row does besides a click: its context menu (right click,
//! the Menu key) and dragging it to another place.

use focusflow_core::model::FolderStatus;
use gtk::graphene;

use super::*;

/// The item a row stands for, when it stands for one.
pub(super) fn item_of(row: &RowData) -> Option<Item> {
    match row {
        RowData::Task(t) => Some(Item::Task(t.id)),
        RowData::Folder { id, .. } => Some(Item::Folder(*id)),
        RowData::Tag { id, .. } => Some(Item::Tag(*id)),
        RowData::Header(_) | RowData::Deleted { .. } | RowData::Draft { .. } => None,
    }
}

/// Give a row's widget its menu and drag and drop.
pub(super) fn attach(app: &Rc<App>, widget: &gtk::Widget, item: &gtk::ListItem, row: &RowData) {
    let Some(what) = item_of(row) else {
        return;
    };

    // Right click: select the row, then show its menu at the pointer.
    let click = gtk::GestureClick::new();
    click.set_button(gdk::BUTTON_SECONDARY);
    let weak = Rc::downgrade(app);
    let list_item = item.downgrade();
    click.connect_pressed(move |gesture, _, x, y| {
        let (Some(me), Some(list_item)) = (weak.upgrade(), list_item.upgrade()) else {
            return;
        };
        gesture.set_state(gtk::EventSequenceState::Claimed);
        me.select_only(list_item.position());
        let Some(widget) = gesture.widget() else {
            return;
        };
        let at = widget
            .compute_point(&me.menu_host(), &graphene::Point::new(x as f32, y as f32))
            .unwrap_or(graphene::Point::new(0.0, 0.0));
        me.show_menu(what, at.x() as i32, at.y() as i32);
    });
    widget.add_controller(click);

    if matches!(what, Item::Tag(_)) {
        return;
    }

    // Drag: what moves, as text ("task:<id>" or "folder:<id>"). The
    // pointer carries only its name; the row itself stays, dimmed.
    let source = gtk::DragSource::new();
    source.set_actions(gdk::DragAction::MOVE);
    let weak = Rc::downgrade(app);
    source.connect_prepare(move |_, _, _| {
        let me = weak.upgrade()?;
        // One of several selected rows does not drag: it would move alone.
        let one_of_several = matches!(what, Item::Task(id) if me.inspector.many().contains(&id));
        if !me.can_drag() || one_of_several {
            return None;
        }
        Some(gdk::ContentProvider::for_value(&encode(what).to_value()))
    });
    let name = match row {
        RowData::Task(t) => t.title.clone(),
        RowData::Folder { name, .. } => name.clone(),
        _ => String::new(),
    };
    let w = widget.downgrade();
    source.connect_drag_begin(move |_, drag| {
        gtk::DragIcon::for_drag(drag).set_child(Some(&drag_chip(&name)));
        drag.set_hotspot(-12, -12);
        if let Some(w) = w.upgrade() {
            w.add_css_class("ff-dragging");
        }
    });
    let w = widget.downgrade();
    let weak = Rc::downgrade(app);
    source.connect_drag_end(move |_, _, _| {
        if let Some(w) = w.upgrade() {
            w.remove_css_class("ff-dragging");
        }
        if let Some(me) = weak.upgrade() {
            me.end_drop_marks();
        }
    });
    widget.add_controller(source);

    // Drop: between rows, at the level the pointer points at, or into
    // this row.
    let target = gtk::DropTarget::new(String::static_type(), gdk::DragAction::MOVE);
    // Read what is dragged while it is only hovering: without this the
    // value comes only on release, and every spot looks refused.
    target.set_preload(true);
    let weak = Rc::downgrade(app);
    let list_item = item.downgrade();
    target.connect_motion(move |target, x, y| {
        let (Some(me), Some(widget), Some(list_item)) =
            (weak.upgrade(), target.widget(), list_item.upgrade())
        else {
            return gdk::DragAction::empty();
        };
        let landing = dragged_value(target)
            .and_then(|d| me.landing(d, list_item.position() as usize, x, y, widget.height()));
        me.show_landing(&widget, landing);
        if landing.is_some() {
            gdk::DragAction::MOVE
        } else {
            gdk::DragAction::empty()
        }
    });
    let weak = Rc::downgrade(app);
    target.connect_leave(move |target| {
        if let (Some(me), Some(w)) = (weak.upgrade(), target.widget()) {
            me.show_landing(&w, None);
        }
    });
    let weak = Rc::downgrade(app);
    let list_item = item.downgrade();
    target.connect_drop(move |target, value, x, y| {
        let (Some(me), Some(widget), Some(list_item)) =
            (weak.upgrade(), target.widget(), list_item.upgrade())
        else {
            return false;
        };
        me.show_landing(&widget, None);
        let Some(dragged) = value.get::<String>().ok().and_then(|s| decode(&s)) else {
            return false;
        };
        let Some(landing) = me.landing(
            dragged,
            list_item.position() as usize,
            x,
            y,
            widget.height(),
        ) else {
            return false;
        };
        // After the drop returns: moving rebuilds the row being dropped on.
        glib::idle_add_local_once(move || me.move_item(dragged, landing.spot));
        true
    });
    widget.add_controller(target);
}

/// The column beside the Projects list takes drops too: an action onto a
/// project, a project or folder onto a folder, goes into it.
pub(super) fn attach_column(app: &Rc<App>) {
    let list = app.ui.project_list.clone();
    let target = gtk::DropTarget::new(String::static_type(), gdk::DragAction::MOVE);
    // Read what is dragged while it is only hovering: without this the
    // value comes only on release, and every spot looks refused.
    target.set_preload(true);
    // The project or folder of the column row at `y`, and that row.
    let row_at = |app: &App, list: &gtk::ListBox, y: f64| {
        let row = list.row_at_y(y as i32)?;
        let item = match app.project_lines.borrow().get(row.index() as usize)?.item {
            Focus::Project(id) => Item::Task(id),
            Focus::Folder(id) => Item::Folder(id),
        };
        Some((row, item))
    };
    let clear = |list: &gtk::ListBox| {
        let mut child = list.first_child();
        while let Some(c) = child {
            c.remove_css_class("ff-drop-into");
            child = c.next_sibling();
        }
    };
    let weak = Rc::downgrade(app);
    let l = list.clone();
    target.connect_motion(move |target, _, y| {
        clear(&l);
        let Some(me) = weak.upgrade() else {
            return gdk::DragAction::empty();
        };
        let hit = row_at(&me, &l, y).and_then(|(row, item)| {
            me.landing_in_column(dragged_value(target)?, item)
                .map(|_| row)
        });
        match hit {
            Some(row) => {
                row.add_css_class("ff-drop-into");
                gdk::DragAction::MOVE
            }
            None => gdk::DragAction::empty(),
        }
    });
    let l = list.clone();
    target.connect_leave(move |_| clear(&l));
    let weak = Rc::downgrade(app);
    let l = list.clone();
    target.connect_drop(move |_, value, _, y| {
        clear(&l);
        let Some(me) = weak.upgrade() else {
            return false;
        };
        let Some(dragged) = value.get::<String>().ok().and_then(|s| decode(&s)) else {
            return false;
        };
        let Some(spot) =
            row_at(&me, &l, y).and_then(|(_, item)| me.landing_in_column(dragged, item))
        else {
            return false;
        };
        glib::idle_add_local_once(move || me.move_item(dragged, spot));
        true
    });
    list.add_controller(target);

    // Right click: the menu of that folder or project.
    let click = gtk::GestureClick::new();
    click.set_button(gdk::BUTTON_SECONDARY);
    let weak = Rc::downgrade(app);
    click.connect_pressed(move |gesture, _, x, y| {
        if let Some(me) = weak.upgrade() {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            me.show_column_menu(x, y);
        }
    });
    list.add_controller(click);
}

/// What follows the pointer while a row is dragged: its name.
fn drag_chip(name: &str) -> gtk::Widget {
    let label = gtk::Label::new(Some(name));
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_max_width_chars(36);
    label.add_css_class("ff-drag-chip");
    label.upcast()
}

/// The item being dragged over a drop target, once it is known.
fn dragged_value(target: &gtk::DropTarget) -> Option<Item> {
    target
        .value_as()
        .and_then(|v: glib::Value| v.get::<String>().ok())
        .and_then(|s| decode(&s))
}

/// How far each level of the outline is indented, and where a row's
/// content (past its expander) starts at the top level: as in rows.rs.
const LEVEL: f64 = 20.0;
const CONTENT: f64 = 30.0;

/// Where a drop lands, and how that is shown: a line between two rows at
/// the level the item will have (above or below the row under the
/// pointer), or the row itself lit up for "into".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Landing {
    pub spot: Spot,
    /// `(above the row, level)` for a line; `None` for into.
    pub line: Option<(bool, u32)>,
}

/// A row as a drop sees it: its item and level, if it is a task or folder.
fn slot(row: &RowData) -> Option<(Item, u32)> {
    match row {
        RowData::Task(t) => Some((Item::Task(t.id), t.depth)),
        RowData::Folder { id, depth, .. } => Some((Item::Folder(*id), *depth)),
        _ => None,
    }
}

/// Where a drop in the gap under row `above` (`None`: above the first
/// row) lands, and at which level. Right above a row's first child it
/// becomes the first child. Under the last row of a group it can stay in
/// the group or leave it, one level at a time out to the level of the row
/// below: the level nearest `want` (where the pointer is) wins. `fits`
/// says whether the dragged item may sit next to an item.
fn between(
    rows: &[Option<(Item, u32)>],
    above: Option<usize>,
    want: f64,
    fits: impl Fn(Item) -> bool,
) -> Option<(Spot, u32)> {
    let below_at = above.map_or(0, |i| i + 1);
    let a = above.and_then(|i| rows.get(i).copied().flatten());
    let b = rows.get(below_at).copied().flatten();
    match (a, b) {
        (None, None) => None,
        (None, Some((b, bd))) => fits(b).then_some((Spot::Before(b), bd)),
        (Some((_, ad)), Some((b, bd))) if bd > ad => fits(b).then_some((Spot::Before(b), bd)),
        (Some((a, ad)), b) => {
            let i = above?;
            let lo = b.map_or(0, |(_, d)| d).min(ad);
            let mut options = Vec::new();
            for d in lo..=ad {
                // The item at level d whose group ends at this gap: the
                // row above itself, or the nearest one above it at that
                // level (rows that are not items end the search).
                let anchor = if d == ad {
                    Some(a)
                } else {
                    rows[..i]
                        .iter()
                        .rev()
                        .map_while(|r| *r)
                        .find(|(_, x)| *x <= d)
                        .filter(|(_, x)| *x == d)
                        .map(|(item, _)| item)
                };
                match (anchor, b) {
                    (Some(x), _) if fits(x) => options.push((Spot::After(x), d)),
                    (None, Some((b, bd))) if bd == d && fits(b) => {
                        options.push((Spot::Before(b), d));
                    }
                    _ => {}
                }
            }
            // On a tie the deeper level: it changes less.
            options.into_iter().min_by(|x, y| {
                let dist = |d: u32| (f64::from(d) - want).abs();
                dist(x.1).total_cmp(&dist(y.1)).then(y.1.cmp(&x.1))
            })
        }
    }
}

fn encode(item: Item) -> String {
    match item {
        Item::Task(id) => format!("task:{id}"),
        Item::Folder(id) => format!("folder:{id}"),
        Item::Tag(id) => format!("tag:{id}"),
    }
}

fn decode(s: &str) -> Option<Item> {
    let (kind, id) = s.split_once(':')?;
    let id = Uuid::parse_str(id).ok()?;
    match kind {
        "task" => Some(Item::Task(id)),
        "folder" => Some(Item::Folder(id)),
        _ => None,
    }
}

/// Where `dragged` lands on the row of `target`, by how far down the row
/// (`y` of `height` pixels) the pointer is; `None` where it cannot go.
fn zone(
    dragged: Item,
    target: Item,
    is_project: impl Fn(Uuid) -> bool,
    y: f64,
    height: i32,
) -> Option<Spot> {
    let h = f64::from(height.max(1));
    let edge = if y < h / 2.0 {
        Spot::Before(target)
    } else {
        Spot::After(target)
    };
    // The top and bottom quarters are "next to", the middle "into".
    let by_quarters = if y < h / 4.0 {
        Spot::Before(target)
    } else if y > h * 3.0 / 4.0 {
        Spot::After(target)
    } else {
        Spot::Into(target)
    };
    Some(match (dragged, target) {
        // An action: next to another action, or into any task.
        (Item::Task(d), Item::Task(t)) if !is_project(d) => {
            if is_project(t) {
                Spot::Into(target)
            } else {
                by_quarters
            }
        }
        // A project: next to another project, or into a folder.
        (Item::Task(_), Item::Task(t)) if is_project(t) => edge,
        (Item::Task(d), Item::Folder(_)) if is_project(d) => by_quarters,
        // A folder: next to a project or a folder, or into a folder.
        (Item::Folder(_), Item::Task(t)) if is_project(t) => edge,
        (Item::Folder(_), Item::Folder(_)) => by_quarters,
        _ => return None,
    })
}

impl App {
    /// Rows move by dragging where the list is in outline order.
    pub(super) fn can_drag(&self) -> bool {
        self.search.borrow().trim().is_empty()
            && matches!(
                self.nav.get(),
                Nav::Perspective(Perspective::Inbox | Perspective::Projects)
            )
    }

    /// Where `dragged` lands when dropped at `x`, `y` on row `index` of
    /// the list, `height` pixels tall; `None` where it cannot go.
    pub(super) fn landing(
        &self,
        dragged: Item,
        index: usize,
        x: f64,
        y: f64,
        height: i32,
    ) -> Option<Landing> {
        if !self.can_drag() {
            return None;
        }
        let rows = self.rows.borrow();
        let slots: Vec<Option<(Item, u32)>> = rows.iter().map(slot).collect();
        let (target, _) = slots.get(index).copied().flatten()?;
        if target == dragged {
            return None;
        }
        let m = self.model.borrow();
        let is_project = |id: Uuid| m.snap.task(id).is_some_and(|t| t.is_project());
        let action = |i: Item| matches!(i, Item::Task(id) if !is_project(id));
        // An action sits next to actions; a project or folder next to
        // projects and folders.
        let fits = |i: Item| {
            i != dragged
                && !matches!(i, Item::Tag(_))
                && if action(dragged) {
                    action(i)
                } else {
                    !action(i)
                }
        };
        let want = (x - CONTENT) / LEVEL;
        let landing = match zone(dragged, target, is_project, y, height)? {
            spot @ Spot::Into(_) => Landing { spot, line: None },
            Spot::Before(_) => {
                let (spot, d) = between(&slots, index.checked_sub(1), want, fits)?;
                Landing {
                    spot,
                    line: Some((true, d)),
                }
            }
            Spot::After(_) => {
                let (spot, d) = between(&slots, Some(index), want, fits)?;
                Landing {
                    spot,
                    line: Some((false, d)),
                }
            }
        };
        if lands_in_itself(&m, dragged, landing.spot) {
            return None;
        }
        Some(landing)
    }

    /// Where `dragged` goes when dropped on a project or folder of the
    /// column: into it, if it may.
    pub(super) fn landing_in_column(&self, dragged: Item, target: Item) -> Option<Spot> {
        if dragged == target || !self.can_drag() {
            return None;
        }
        let m = self.model.borrow();
        let is_project = |id: Uuid| m.snap.task(id).is_some_and(|t| t.is_project());
        let fits = match (dragged, target) {
            // An action into a project.
            (Item::Task(d), Item::Task(t)) => !is_project(d) && is_project(t),
            // A project or folder into a folder.
            (Item::Task(d), Item::Folder(_)) => is_project(d),
            (Item::Folder(_), Item::Folder(_)) => true,
            _ => false,
        };
        let spot = Spot::Into(target);
        (fits && !lands_in_itself(&m, dragged, spot)).then_some(spot)
    }

    /// Show where a drop on `row` lands: the line at its level, or the row
    /// lit up for into; nothing for `None`.
    pub(super) fn show_landing(&self, row: &gtk::Widget, landing: Option<Landing>) {
        let line = &self.ui.drop_line;
        row.remove_css_class("ff-drop-into");
        match landing {
            None => line.set_visible(false),
            Some(Landing { line: None, .. }) => {
                line.set_visible(false);
                row.add_css_class("ff-drop-into");
            }
            Some(Landing {
                line: Some((above, level)),
                ..
            }) => {
                let y = if above { 0.0 } else { row.height() as f32 };
                let Some(at) =
                    row.compute_point(&self.ui.drop_overlay, &graphene::Point::new(0.0, y))
                else {
                    return;
                };
                line.set_margin_start(
                    (f64::from(at.x()) + CONTENT + LEVEL * f64::from(level)) as i32,
                );
                line.set_margin_top((at.y() - 1.0).max(0.0) as i32);
                line.set_visible(true);
            }
        }
    }

    /// The drag is over: no line, no scrolling.
    pub(super) fn end_drop_marks(&self) {
        self.ui.drop_line.set_visible(false);
        self.scroll_speed.set(0.0);
    }

    /// While dragging near the top or bottom of the list, scroll it: the
    /// closer to the edge, the faster.
    pub(super) fn scroll_while_dragging(self: &Rc<Self>, y: f64) {
        const EDGE: f64 = 48.0;
        const FASTEST: f64 = 16.0;
        let h = f64::from(self.ui.drop_overlay.height());
        let speed = if y < EDGE {
            -(EDGE - y.max(0.0)) / EDGE
        } else if y > h - EDGE {
            (y.min(h) - (h - EDGE)) / EDGE
        } else {
            0.0
        };
        self.scroll_speed.set(speed * FASTEST);
        if speed == 0.0 || self.scrolling.get() {
            return;
        }
        self.scrolling.set(true);
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
            let Some(me) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let step = me.scroll_speed.get();
            if step == 0.0 {
                me.scrolling.set(false);
                return glib::ControlFlow::Break;
            }
            let adj = me.ui.list_scroll.vadjustment();
            let to = (adj.value() + step).clamp(adj.lower(), adj.upper() - adj.page_size());
            if to != adj.value() {
                adj.set_value(to);
                // The rows moved under the line; the next motion draws it.
                me.ui.drop_line.set_visible(false);
            }
            glib::ControlFlow::Continue
        });
    }

    /// The context menu of the selected row, at `x`, `y` in the list.
    pub(super) fn show_menu(self: &Rc<Self>, what: Item, x: i32, y: i32) {
        let menu = self.menu_for(what);
        if menu.n_items() == 0 {
            return;
        }
        let popover = gtk::PopoverMenu::from_model(Some(&menu));
        popover.set_has_arrow(false);
        popover.set_halign(gtk::Align::Start);
        popover.set_parent(&self.menu_host());
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x, y, 1, 1)));
        popover.connect_closed(|p| {
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });
        popover.popup();
    }

    /// What the row menu hangs on: the box around the list. Not a row,
    /// which acting on the menu rebuilds; and not the list itself, which
    /// has no layout manager, so a popover on it never gets its full size
    /// and the menu scrolls.
    pub(super) fn menu_host(&self) -> gtk::Widget {
        self.ui
            .list_stack
            .parent()
            .unwrap_or_else(|| self.ui.list_stack.clone().upcast())
    }

    /// The Menu key and Shift+F10: the selected row's menu, at its start.
    pub(super) fn show_menu_for_selection(self: &Rc<Self>) {
        let i = self.selected_index();
        let Some(what) = self.rows.borrow().get(i as usize).and_then(item_of) else {
            return;
        };
        // The selected row is the focused one, when the list has the focus.
        let y = gtk::prelude::GtkWindowExt::focus(&self.ui.window)
            .and_then(|w| {
                w.compute_point(&self.menu_host(), &graphene::Point::new(24.0, 0.0))
                    .map(|p| (p.y() as i32) + w.height())
            })
            .unwrap_or(0);
        self.show_menu(what, 48, y);
    }

    fn menu_for(&self, what: Item) -> gio::Menu {
        let m = self.model.borrow();
        let menu = gio::Menu::new();
        let section = |items: &[(&str, &str, Option<&str>)]| {
            let s = gio::Menu::new();
            for (label, action, accel) in items {
                let item = gio::MenuItem::new(Some(label), Some(action));
                if let Some(accel) = accel {
                    item.set_attribute_value("accel", Some(&accel.to_variant()));
                }
                s.append_item(&item);
            }
            menu.append_section(None, &s);
        };
        let focused = |id: Uuid| self.focus_id() == Some(id);
        match what {
            Item::Task(id) => {
                let Some(t) = m.snap.task(id) else {
                    return menu;
                };
                let project = t.is_project();
                let done = t.status == TaskStatus::Completed;
                let dropped = t.status == TaskStatus::Dropped;
                let mut first = vec![
                    (
                        if done { "Mark Incomplete" } else { "Complete" },
                        "win.complete",
                        Some("x"),
                    ),
                    (
                        if t.flagged { "Unflag" } else { "Flag" },
                        "win.flag",
                        Some("f"),
                    ),
                ];
                if !project && t.status == TaskStatus::Active {
                    first.push((
                        if t.waiting {
                            "Not Waiting"
                        } else {
                            "Waiting for Someone"
                        },
                        "win.waiting",
                        Some("w"),
                    ));
                }
                section(&first);
                let step = if project { "New Action" } else { "New Subtask" };
                let mut second = vec![(step, "win.new-subtask", Some("<Shift>n"))];
                if !project {
                    second.push(("Indent", "win.indent", Some("<Control>bracketright")));
                    second.push(("Outdent", "win.outdent", Some("<Control>bracketleft")));
                }
                section(&second);
                let project_id = if project {
                    Some(id)
                } else {
                    m.computed.get(id).and_then(|s| s.project_id)
                };
                if let Some(p) = project_id {
                    let label = match (focused(p), project) {
                        (true, _) => "Unfocus",
                        (false, true) => "Focus",
                        (false, false) => "Focus on Its Project",
                    };
                    let mut third = vec![(label, "win.focus", Some("<Control><Shift>f"))];
                    if !project && !self.shows_project(p) {
                        third.insert(0, ("Go to Task in Project", "win.go-to-project", Some("g")));
                    }
                    section(&third);
                }
                section(&[
                    (if dropped { "Undrop" } else { "Drop" }, "win.drop", None),
                    ("Delete", "win.delete", Some("Delete")),
                ]);
            }
            Item::Folder(id) => {
                let Some(f) = m.snap.folder(id) else {
                    return menu;
                };
                section(&[
                    ("New Project in Folder", "win.new-project", None),
                    ("New Folder Inside", "win.new-folder", None),
                ]);
                section(&[(
                    if focused(id) { "Unfocus" } else { "Focus" },
                    "win.focus",
                    Some("<Control><Shift>f"),
                )]);
                section(&[
                    (
                        if f.status == FolderStatus::Dropped {
                            "Make Active"
                        } else {
                            "Drop"
                        },
                        "win.drop",
                        None,
                    ),
                    ("Delete", "win.delete", Some("Delete")),
                ]);
            }
            Item::Tag(_) => {
                section(&[("New Tag", "win.new-tag", None)]);
                section(&[("Delete", "win.delete", Some("Delete"))]);
            }
        }
        menu
    }

    /// Flag or unflag the selected task.
    pub(super) fn toggle_flag(self: &Rc<Self>) {
        if self.picking_several() {
            return self.toggle_flag_of_several();
        }
        if let Some(id) = self.selected_task() {
            let on = self.model.borrow().snap.task(id).is_some_and(|t| t.flagged);
            self.edit_task(id, move |t| t.flagged = !on);
        }
    }

    pub(super) fn toggle_waiting(self: &Rc<Self>) {
        if self.picking_several() {
            return self.toggle_status_of_several(crate::model::BulkStatus::Waiting);
        }
        if let Some(id) = self.selected_task() {
            // Only a task still to be done waits, as the inspector shows.
            let on = match self.model.borrow().snap.task(id) {
                Some(t) if t.status == TaskStatus::Active => t.waiting,
                _ => return,
            };
            self.act(|m| m.set_waiting(id, !on));
        }
    }

    /// Drop or undrop the selected task or folder.
    pub(super) fn toggle_drop(self: &Rc<Self>) {
        if self.picking_several() {
            return self.toggle_status_of_several(crate::model::BulkStatus::Dropped);
        }
        match self.inspector.current() {
            Some(Selection::Task(id)) => {
                let dropped = self
                    .model
                    .borrow()
                    .snap
                    .task(id)
                    .is_some_and(|t| t.status == TaskStatus::Dropped);
                if dropped {
                    self.act(|m| m.undrop(id));
                } else {
                    self.act(|m| m.drop_task(id));
                }
            }
            Some(Selection::Folder(id)) => {
                let dropped = self
                    .model
                    .borrow()
                    .snap
                    .folder(id)
                    .is_some_and(|f| f.status == FolderStatus::Dropped);
                let status = if dropped {
                    FolderStatus::Active
                } else {
                    FolderStatus::Dropped
                };
                self.act(|m| m.edit_folder(id, |f| f.status = status));
            }
            _ => {}
        }
    }

    pub(super) fn delete_selected(self: &Rc<Self>) {
        if self.picking_several() {
            return self.delete_tasks(self.inspector.many());
        }
        match self.inspector.current() {
            Some(Selection::Task(id)) => {
                self.delete_tasks(vec![id]);
            }
            Some(Selection::Folder(id)) => self.delete_folder(id),
            Some(Selection::Tag(id)) => self.delete_tag(id),
            None => {}
        }
    }
}

/// Whether dropping `dragged` at `spot` would put it inside itself or one
/// of its own subtasks or subfolders.
fn lands_in_itself(m: &Model, dragged: Item, spot: Spot) -> bool {
    let landing = match spot {
        Spot::Into(Item::Task(t) | Item::Folder(t)) => Some(t),
        Spot::Before(Item::Task(t)) | Spot::After(Item::Task(t)) => {
            m.snap.task(t).and_then(|t| t.parent_id.or(t.folder_id))
        }
        Spot::Before(Item::Folder(f)) | Spot::After(Item::Folder(f)) => {
            m.snap.folder(f).and_then(|f| f.parent_id)
        }
        _ => None,
    };
    let Some(into) = landing else {
        return false;
    };
    let mut cur = Some(into);
    while let Some(c) = cur {
        if Item::Task(c) == dragged || Item::Folder(c) == dragged {
            return true;
        }
        cur = match dragged {
            Item::Task(_) => m.snap.task(c).and_then(|t| t.parent_id),
            _ => m
                .snap
                .folder(c)
                .and_then(|f| f.parent_id)
                .or_else(|| m.snap.task(c).and_then(|t| t.folder_id)),
        };
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_a_drop_lands_on_a_row() {
        let (a, b, p, q, f, g) = (
            Uuid::from_u128(1),
            Uuid::from_u128(2),
            Uuid::from_u128(3),
            Uuid::from_u128(4),
            Uuid::from_u128(5),
            Uuid::from_u128(6),
        );
        let is_project = |id: Uuid| id == p || id == q;
        let at = |d: Item, t: Item, y: f64| zone(d, t, is_project, y, 40);
        let (ta, tb, tp, tq) = (Item::Task(a), Item::Task(b), Item::Task(p), Item::Task(q));
        let (ff, fg) = (Item::Folder(f), Item::Folder(g));

        // An action on an action: top quarter, middle, bottom quarter.
        assert_eq!(at(ta, tb, 5.0), Some(Spot::Before(tb)));
        assert_eq!(at(ta, tb, 20.0), Some(Spot::Into(tb)));
        assert_eq!(at(ta, tb, 35.0), Some(Spot::After(tb)));
        // An action on a project goes into it, wherever it is dropped.
        assert_eq!(at(ta, tp, 2.0), Some(Spot::Into(tp)));
        // Not onto a folder.
        assert_eq!(at(ta, ff, 20.0), None);
        // A project: next to a project by halves, into a folder by quarters.
        assert_eq!(at(tp, tq, 15.0), Some(Spot::Before(tq)));
        assert_eq!(at(tp, tq, 25.0), Some(Spot::After(tq)));
        assert_eq!(at(tp, ff, 20.0), Some(Spot::Into(ff)));
        assert_eq!(at(tp, ta, 20.0), None);
        // A folder: next to projects, next to or into folders.
        assert_eq!(at(fg, tp, 30.0), Some(Spot::After(tp)));
        assert_eq!(at(fg, ff, 5.0), Some(Spot::Before(ff)));
        assert_eq!(at(fg, ff, 20.0), Some(Spot::Into(ff)));
        assert_eq!(at(fg, ta, 20.0), None);
    }

    #[test]
    fn a_drop_between_rows_lands_at_the_level_pointed_at() {
        let id = Uuid::from_u128;
        let (a, a1, a2, a2x, b) = (
            Item::Task(id(1)),
            Item::Task(id(2)),
            Item::Task(id(3)),
            Item::Task(id(4)),
            Item::Task(id(5)),
        );
        let moving = Item::Task(id(9));
        //   a
        //     a1
        //     a2
        //       a2x
        //   b
        let rows = [
            Some((a, 0)),
            Some((a1, 1)),
            Some((a2, 1)),
            Some((a2x, 2)),
            Some((b, 0)),
        ];
        let fits = |i: Item| i != moving;
        let at = |above: Option<usize>, want: f64| between(&rows, above, want, fits);

        // At the very top: before the first row.
        assert_eq!(at(None, 0.0), Some((Spot::Before(a), 0)));
        // Right under a, above its first child: the first child of a,
        // wherever the pointer is.
        assert_eq!(at(Some(0), 0.0), Some((Spot::Before(a1), 1)));
        assert_eq!(at(Some(0), 3.0), Some((Spot::Before(a1), 1)));
        // Between two siblings: that level only.
        assert_eq!(at(Some(1), 0.0), Some((Spot::After(a1), 1)));
        // Under a2x, the last row of two groups: in a2, in a, or out of a.
        assert_eq!(at(Some(3), 2.0), Some((Spot::After(a2x), 2)));
        assert_eq!(at(Some(3), 1.2), Some((Spot::After(a2), 1)));
        assert_eq!(at(Some(3), -0.5), Some((Spot::After(a), 0)));
        // Under the last row: out to the top level too.
        assert_eq!(at(Some(4), 0.0), Some((Spot::After(b), 0)));

        // Where the dragged item may not sit, the next level that fits.
        let not_a2 = |i: Item| i != a2;
        assert_eq!(
            between(&rows, Some(3), 1.0, not_a2),
            Some((Spot::After(a2x), 2))
        );
        // Dragging a2x itself: not next to itself, but out of a2.
        let not_self = |i: Item| i != a2x;
        assert_eq!(
            between(&rows, Some(3), 2.0, not_self),
            Some((Spot::After(a2), 1))
        );
    }
}
