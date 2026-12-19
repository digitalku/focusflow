//! The built-in perspectives (domain-model §8) as lists of rows, ready for any
//! UI. A perspective picks its **matches**; each match is shown with its
//! visible subtree under it, so a match whose ancestor also matches appears
//! once, under that ancestor.
//!
//! Recently deleted is not here: it comes from the store, which keeps
//! deleted rows (`Store::recently_deleted`).

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use chrono::NaiveDate;
use uuid::Uuid;

use crate::compute::{Computed, Kind, Status, TaskState};
use crate::model::{Energy, FolderStatus, ProjectStatus, TagStatus, Task, TaskStatus};
use crate::snapshot::{Snapshot, TreeIndex};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Perspective {
    Inbox,
    Projects,
    Tags,
    Forecast,
    Flagged,
    NoDate,
    Review,
    Completed,
}

impl Perspective {
    pub const ALL: [Perspective; 8] = [
        Perspective::Inbox,
        Perspective::Projects,
        Perspective::Tags,
        Perspective::Forecast,
        Perspective::Flagged,
        Perspective::NoDate,
        Perspective::Review,
        Perspective::Completed,
    ];

    /// Which view toggles make sense here. The rest are fixed.
    pub fn toggles(self) -> Toggles {
        match self {
            Perspective::Inbox
            | Perspective::Projects
            | Perspective::Tags
            | Perspective::Flagged => Toggles {
                show_deferred: true,
                show_completed: true,
                show_waiting: true,
            },
            Perspective::Forecast => Toggles {
                show_deferred: true,
                show_completed: false,
                show_waiting: true,
            },
            // Nothing in No Date can be deferred (§8).
            Perspective::NoDate => Toggles {
                show_deferred: false,
                show_completed: false,
                show_waiting: true,
            },
            Perspective::Review | Perspective::Completed => Toggles::default(),
        }
    }
}

/// The view toggles (domain-model §3.6). All off by default. As a return value
/// of [`Perspective::toggles`], `true` means the toggle is offered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Toggles {
    pub show_deferred: bool,
    pub show_completed: bool,
    pub show_waiting: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Item {
    Folder(Uuid),
    Tag(Uuid),
    Task(Uuid),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub item: Item,
    pub depth: u32,
    /// Whether rows follow at `depth + 1` (for an expander).
    pub has_children: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Group {
    Overdue,
    Today,
    AlreadyStarted,
    Upcoming,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// `None` for a perspective without groups.
    pub group: Option<Group>,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct View {
    pub sections: Vec<Section>,
}

impl View {
    pub fn rows(&self) -> impl Iterator<Item = &Row> {
        self.sections.iter().flat_map(|s| s.rows.iter())
    }

    pub fn is_empty(&self) -> bool {
        self.sections.iter().all(|s| s.rows.is_empty())
    }
}

/// Everything a perspective needs, computed once per data change.
pub struct Ctx<'a> {
    pub snap: &'a Snapshot,
    pub computed: &'a Computed,
    pub index: &'a TreeIndex,
    pub today: NaiveDate,
}

impl<'a> Ctx<'a> {
    pub fn new(
        snap: &'a Snapshot,
        computed: &'a Computed,
        index: &'a TreeIndex,
        today: NaiveDate,
    ) -> Self {
        Self {
            snap,
            computed,
            index,
            today,
        }
    }

    fn state(&self, id: Uuid) -> Option<&TaskState> {
        self.computed.get(id)
    }

    /// Present, live and not archived.
    fn listed(&self, id: Uuid) -> Option<(&Task, &TaskState)> {
        let t = self.snap.task(id)?;
        if t.archived_at.is_some() {
            return None;
        }
        Some((t, self.state(id)?))
    }

    /// Whether the toggles let this task show. Hiding a task hides its
    /// subtree, which the walk below takes care of.
    fn visible(&self, id: Uuid, toggles: Toggles) -> bool {
        let Some((_, s)) = self.listed(id) else {
            return false;
        };
        match s.status {
            Status::Completed | Status::Dropped => toggles.show_completed,
            Status::Deferred => toggles.show_deferred,
            Status::Waiting => toggles.show_waiting,
            _ => true,
        }
    }

    /// Visible children of a task.
    fn children(&self, id: Uuid, toggles: Toggles) -> Vec<Uuid> {
        self.index
            .children(id)
            .iter()
            .copied()
            .filter(|c| self.visible(*c, toggles))
            .collect()
    }

    fn push_subtree(&self, out: &mut Vec<Row>, id: Uuid, depth: u32, toggles: Toggles) {
        let kids = self.children(id, toggles);
        out.push(Row {
            item: Item::Task(id),
            depth,
            has_children: !kids.is_empty(),
        });
        for k in kids {
            self.push_subtree(out, k, depth + 1, toggles);
        }
    }

    /// Rows for matches (already visible and in display order): each with its
    /// subtree, skipping matches already shown under a matching ancestor.
    fn forest(&self, matches: &[Uuid], toggles: Toggles) -> Vec<Row> {
        let mut out = Vec::new();
        self.push_forest(&mut out, matches, 0, toggles);
        out
    }

    fn push_forest(&self, out: &mut Vec<Row>, matches: &[Uuid], depth: u32, toggles: Toggles) {
        let set: HashSet<Uuid> = matches.iter().copied().collect();
        for &m in matches {
            if self.has_ancestor_in(m, &set) {
                continue;
            }
            self.push_subtree(out, m, depth, toggles);
        }
    }

    fn has_ancestor_in(&self, id: Uuid, set: &HashSet<Uuid>) -> bool {
        let mut seen = HashSet::new();
        let mut cur = self.snap.task(id).and_then(|t| self.snap.parent_of(t));
        while let Some(p) = cur {
            if set.contains(&p.id) {
                return true;
            }
            if !seen.insert(p.id) {
                return false;
            }
            cur = self.snap.parent_of(p);
        }
        false
    }

    /// Position of every task in the Projects outline, then the Inbox, so
    /// flat lists follow the order the user arranged.
    fn outline(&self) -> HashMap<Uuid, usize> {
        let mut order = Vec::new();
        for row in self.projects_rows(Toggles {
            show_deferred: true,
            show_completed: true,
            show_waiting: true,
        }) {
            if let Item::Task(id) = row.item {
                order.push(id);
            }
        }
        fn walk(ctx: &Ctx<'_>, id: Uuid, order: &mut Vec<Uuid>) {
            order.push(id);
            for &c in ctx.index.children(id) {
                walk(ctx, c, order);
            }
        }
        for &r in self.index.roots() {
            if self.state(r).is_some_and(|s| s.kind == Kind::InboxItem) {
                walk(self, r, &mut order);
            }
        }
        order
            .into_iter()
            .enumerate()
            .map(|(i, id)| (id, i))
            .collect()
    }

    // -----------------------------------------------------------------------
    // Projects: folders, projects and their actions as one tree

    fn projects_rows(&self, toggles: Toggles) -> Vec<Row> {
        // Children of each folder (or of the top level): folders and projects
        // together, in the user's order.
        let mut kids: HashMap<Option<Uuid>, Vec<(Item, &crate::order::OrderKey)>> = HashMap::new();
        for f in self.snap.folders.values().filter(|f| !f.deleted) {
            let parent = f.parent_id.filter(|p| self.snap.folder(*p).is_some());
            kids.entry(parent)
                .or_default()
                .push((Item::Folder(f.id), &f.order));
        }
        for &r in self.index.roots() {
            let Some(t) = self.snap.task(r) else { continue };
            if !t.is_project() {
                continue;
            }
            let parent = t.folder_id.filter(|f| self.snap.folder(*f).is_some());
            kids.entry(parent)
                .or_default()
                .push((Item::Task(t.id), &t.order));
        }
        for list in kids.values_mut() {
            list.sort_by(|a, b| (a.1, item_id(a.0)).cmp(&(b.1, item_id(b.0))));
        }
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        self.push_folder_level(&mut out, &kids, None, 0, toggles, &mut seen);
        out
    }

    fn push_folder_level(
        &self,
        out: &mut Vec<Row>,
        kids: &HashMap<Option<Uuid>, Vec<(Item, &crate::order::OrderKey)>>,
        parent: Option<Uuid>,
        depth: u32,
        toggles: Toggles,
        seen: &mut HashSet<Uuid>,
    ) {
        for (item, _) in kids.get(&parent).map_or(&[][..], Vec::as_slice) {
            match *item {
                Item::Folder(f) => {
                    // A folder cycle is repaired after sync; until then show
                    // each folder once.
                    if !seen.insert(f) {
                        continue;
                    }
                    let dropped = self
                        .snap
                        .folder(f)
                        .is_some_and(|f| f.status == FolderStatus::Dropped);
                    if dropped && !toggles.show_completed {
                        continue;
                    }
                    let at = out.len();
                    out.push(Row {
                        item: Item::Folder(f),
                        depth,
                        has_children: false,
                    });
                    self.push_folder_level(out, kids, Some(f), depth + 1, toggles, seen);
                    out[at].has_children = out.len() > at + 1;
                }
                Item::Task(p) => {
                    if self.visible(p, toggles) {
                        self.push_subtree(out, p, depth, toggles);
                    }
                }
                Item::Tag(_) => {}
            }
        }
    }

    // -----------------------------------------------------------------------
    // Tags: the tag tree, each tag followed by its actions, then its child tags

    fn tags_rows(&self, toggles: Toggles) -> Vec<Row> {
        let outline = self.outline();
        let mut tagged: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
        for l in self.snap.task_tags.values().filter(|l| !l.deleted) {
            if self.visible(l.task_id, toggles) {
                tagged.entry(l.tag_id).or_default().push(l.task_id);
            }
        }
        for ids in tagged.values_mut() {
            ids.sort_by_key(|id| (outline.get(id).copied().unwrap_or(usize::MAX), *id));
            ids.dedup();
        }
        let mut out = Vec::new();
        for (tag, depth) in tag_tree(self.snap, toggles.show_completed) {
            out.push(Row {
                item: Item::Tag(tag),
                depth,
                has_children: false,
            });
            if let Some(ids) = tagged.get(&tag) {
                self.push_forest(&mut out, ids, depth + 1, toggles);
            }
        }
        set_has_children(&mut out);
        out
    }

    // -----------------------------------------------------------------------
    // Forecast (§8)

    fn forecast_group(&self, id: Uuid) -> Option<Group> {
        let s = self.state(id)?;
        let today = self.today;
        if s.effective_due.is_some_and(|d| d < today) {
            return Some(Group::Overdue);
        }
        match (s.effective_start, s.effective_due) {
            (Some(st), _) if st == today => Some(Group::Today),
            (None, Some(d)) if d == today => Some(Group::Today),
            (Some(st), _) if st < today => Some(Group::AlreadyStarted),
            (Some(st), _) if st > today => Some(Group::Upcoming),
            _ => None,
        }
    }
}

fn item_id(item: Item) -> Uuid {
    match item {
        Item::Folder(id) | Item::Tag(id) | Item::Task(id) => id,
    }
}

/// Recompute `has_children` from the depths: a row has children when the next
/// row is deeper.
fn set_has_children(rows: &mut [Row]) {
    for i in 0..rows.len() {
        rows[i].has_children = rows.get(i + 1).is_some_and(|n| n.depth > rows[i].depth);
    }
}

/// Live tags in outline order, each with its depth. Dropped tags, and the tags
/// under them, are left out unless `include_dropped`.
pub fn tag_tree(snap: &Snapshot, include_dropped: bool) -> Vec<(Uuid, u32)> {
    let mut kids: HashMap<Option<Uuid>, Vec<&crate::model::Tag>> = HashMap::new();
    for t in snap.tags.values().filter(|t| !t.deleted) {
        let parent = t.parent_id.filter(|p| snap.tag(*p).is_some());
        kids.entry(parent).or_default().push(t);
    }
    for list in kids.values_mut() {
        list.sort_by(|a, b| (&a.order, a.id).cmp(&(&b.order, b.id)));
    }
    fn walk(
        kids: &HashMap<Option<Uuid>, Vec<&crate::model::Tag>>,
        parent: Option<Uuid>,
        depth: u32,
        include_dropped: bool,
        seen: &mut HashSet<Uuid>,
        out: &mut Vec<(Uuid, u32)>,
    ) {
        for t in kids.get(&parent).map_or(&[][..], Vec::as_slice) {
            // A tag cycle is repaired after sync; until then show each tag once.
            if !seen.insert(t.id) || (t.status == TagStatus::Dropped && !include_dropped) {
                continue;
            }
            out.push((t.id, depth));
            walk(kids, Some(t.id), depth + 1, include_dropped, seen, out);
        }
    }
    let mut out = Vec::new();
    walk(
        &kids,
        None,
        0,
        include_dropped,
        &mut HashSet::new(),
        &mut out,
    );
    out
}

/// A tag and every live tag below it.
pub fn tag_with_descendants(snap: &Snapshot, tag: Uuid) -> HashSet<Uuid> {
    let mut out = HashSet::from([tag]);
    loop {
        let before = out.len();
        for t in snap.tags.values().filter(|t| !t.deleted) {
            if t.parent_id.is_some_and(|p| out.contains(&p)) {
                out.insert(t.id);
            }
        }
        if out.len() == before {
            return out;
        }
    }
}

/// Rows of a built-in perspective.
pub fn build(ctx: &Ctx<'_>, p: Perspective, toggles: Toggles) -> View {
    // A toggle the perspective does not offer stays off.
    let offered = p.toggles();
    let toggles = Toggles {
        show_deferred: toggles.show_deferred && offered.show_deferred,
        show_completed: toggles.show_completed && offered.show_completed,
        show_waiting: toggles.show_waiting && offered.show_waiting,
    };
    let single = |rows| View {
        sections: vec![Section { group: None, rows }],
    };
    match p {
        Perspective::Inbox => {
            let matches: Vec<Uuid> = ctx
                .index
                .roots()
                .iter()
                .copied()
                .filter(|r| ctx.state(*r).is_some_and(|s| s.kind == Kind::InboxItem))
                .filter(|r| ctx.visible(*r, toggles))
                .collect();
            single(ctx.forest(&matches, toggles))
        }
        Perspective::Projects => single(ctx.projects_rows(toggles)),
        Perspective::Tags => single(ctx.tags_rows(toggles)),
        Perspective::Flagged => {
            let matches = ctx.sorted_matches(toggles, |t, _| t.flagged && !t.is_project());
            single(ctx.forest(&matches, toggles))
        }
        Perspective::NoDate => {
            let matches = ctx.sorted_matches(toggles, |t, s| {
                !t.is_project()
                    && s.is_remaining()
                    && s.effective_start.is_none()
                    && s.effective_due.is_none()
            });
            single(ctx.forest(&matches, toggles))
        }
        Perspective::Review => {
            let today = ctx.today;
            let matches = ctx.sorted_matches(toggles, |t, s| {
                s.is_remaining()
                    && t.project
                        .as_ref()
                        .and_then(|p| p.next_review_at)
                        .is_some_and(|d| d <= today)
            });
            // Projects only; their actions are not part of a review list.
            single(
                matches
                    .into_iter()
                    .map(|id| Row {
                        item: Item::Task(id),
                        depth: 0,
                        has_children: false,
                    })
                    .collect(),
            )
        }
        Perspective::Completed => {
            let mut done: Vec<&Task> = ctx
                .snap
                .live_tasks()
                .filter(|t| t.status == TaskStatus::Completed && t.archived_at.is_none())
                .collect();
            done.sort_by(|a, b| b.completed_at.cmp(&a.completed_at).then(a.id.cmp(&b.id)));
            single(
                done.into_iter()
                    .map(|t| Row {
                        item: Item::Task(t.id),
                        depth: 0,
                        has_children: false,
                    })
                    .collect(),
            )
        }
        Perspective::Forecast => {
            let outline = ctx.outline();
            let mut groups: HashMap<Group, Vec<Uuid>> = HashMap::new();
            for t in ctx.snap.live_tasks() {
                let Some((_, s)) = ctx.listed(t.id) else {
                    continue;
                };
                // Dates are set on projects, top-level actions and Inbox items;
                // nested actions follow them and come along as their subtree.
                if s.kind == Kind::Nested || !s.is_remaining() {
                    continue;
                }
                let Some(g) = ctx.forecast_group(t.id) else {
                    continue;
                };
                if g == Group::Upcoming && !toggles.show_deferred {
                    continue;
                }
                // Upcoming tasks are deferred by definition; the group is the
                // toggle.
                if g != Group::Upcoming && !ctx.visible(t.id, toggles) {
                    continue;
                }
                if s.status == Status::Waiting && !toggles.show_waiting {
                    continue;
                }
                groups.entry(g).or_default().push(t.id);
            }
            let mut sections = Vec::new();
            for g in [
                Group::Overdue,
                Group::Today,
                Group::AlreadyStarted,
                Group::Upcoming,
            ] {
                let Some(mut ids) = groups.remove(&g) else {
                    continue;
                };
                ids.sort_by(|a, b| {
                    let (sa, sb) = (ctx.state(*a).unwrap(), ctx.state(*b).unwrap());
                    let key = |s: &TaskState| match g {
                        Group::Upcoming => s.effective_start,
                        _ => s.effective_due,
                    };
                    cmp_dates(key(sa), key(sb))
                        .then(outline.get(a).cmp(&outline.get(b)))
                        .then(a.cmp(b))
                });
                let mut t = toggles;
                t.show_deferred |= g == Group::Upcoming;
                let rows = ctx.forest(&ids, t);
                sections.push(Section {
                    group: Some(g),
                    rows,
                });
            }
            View { sections }
        }
    }
}

/// Dates ascending, missing ones last.
fn cmp_dates(a: Option<NaiveDate>, b: Option<NaiveDate>) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => a.cmp(&b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

impl Ctx<'_> {
    /// Visible tasks that pass `keep`, in outline order.
    fn sorted_matches(
        &self,
        toggles: Toggles,
        keep: impl Fn(&Task, &TaskState) -> bool,
    ) -> Vec<Uuid> {
        let outline = self.outline();
        let mut ids: Vec<Uuid> = self
            .snap
            .live_tasks()
            .filter(|t| self.visible(t.id, toggles))
            .filter(|t| self.state(t.id).is_some_and(|s| keep(t, s)))
            .map(|t| t.id)
            .collect();
        ids.sort_by_key(|id| (outline.get(id).copied().unwrap_or(usize::MAX), *id));
        ids
    }
}

/// Tasks whose title or note contains every word of `query`, ignoring case.
/// Completed and dropped tasks are included; archived ones are not.
pub fn search(ctx: &Ctx<'_>, query: &str) -> View {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return View::default();
    }
    let outline = ctx.outline();
    let mut ids: Vec<Uuid> = ctx
        .snap
        .live_tasks()
        .filter(|t| t.archived_at.is_none())
        .filter(|t| {
            let hay = format!("{}\n{}", t.title, t.note).to_lowercase();
            words.iter().all(|w| hay.contains(w.as_str()))
        })
        .map(|t| t.id)
        .collect();
    ids.sort_by_key(|id| (outline.get(id).copied().unwrap_or(usize::MAX), *id));
    View {
        sections: vec![Section {
            group: None,
            rows: ids
                .into_iter()
                .map(|id| Row {
                    item: Item::Task(id),
                    depth: 0,
                    has_children: false,
                })
                .collect(),
        }],
    }
}

// ---------------------------------------------------------------------------
// Quick filter (§3.6)

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnergyFilter {
    NotSet,
    Is(Energy),
}

/// Narrows any perspective: tags match any (with their child tags), energy is
/// the effective energy. Device state, never synced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    pub tags: Vec<Uuid>,
    pub energy: Option<EnergyFilter>,
}

impl Filter {
    pub fn is_empty(&self) -> bool {
        self.tags.is_empty() && self.energy.is_none()
    }
}

/// Keep the tasks that pass `filter`, each with its subtree, and the rows
/// above them as context (folders, tags, projects, parent actions). Sections
/// left empty are dropped.
pub fn narrow(ctx: &Ctx<'_>, view: View, filter: &Filter) -> View {
    if filter.is_empty() {
        return view;
    }
    let tags: HashSet<Uuid> = filter
        .tags
        .iter()
        .flat_map(|t| tag_with_descendants(ctx.snap, *t))
        .collect();
    let passes = |id: Uuid| {
        let tag_ok = tags.is_empty()
            || ctx
                .snap
                .links_of(id)
                .iter()
                .any(|l| tags.contains(&l.tag_id));
        let energy = ctx.state(id).and_then(|s| s.effective_energy);
        let energy_ok = match filter.energy {
            None => true,
            Some(EnergyFilter::NotSet) => energy.is_none(),
            Some(EnergyFilter::Is(e)) => energy == Some(e),
        };
        tag_ok && energy_ok
    };
    let sections = view
        .sections
        .into_iter()
        .filter_map(|s| {
            let rows = narrow_rows(s.rows, |item| match item {
                Item::Task(id) => passes(id),
                Item::Folder(_) | Item::Tag(_) => false,
            });
            (!rows.is_empty()).then_some(Section {
                group: s.group,
                rows,
            })
        })
        .collect();
    View { sections }
}

/// Keep a row when it passes, sits below a row that passes, or has a kept row
/// below it.
fn narrow_rows(rows: Vec<Row>, passes: impl Fn(Item) -> bool) -> Vec<Row> {
    let mut keep = vec![false; rows.len()];
    // Rows above the current one, by index: (index, whether it passes or sits
    // under one that does).
    let mut stack: Vec<(usize, bool)> = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        while stack.last().is_some_and(|(j, _)| rows[*j].depth >= r.depth) {
            stack.pop();
        }
        let here = stack.last().is_some_and(|(_, p)| *p) || passes(r.item);
        if here {
            keep[i] = true;
            for (j, _) in &stack {
                keep[*j] = true;
            }
        }
        stack.push((i, here));
    }
    let mut out: Vec<Row> = rows
        .into_iter()
        .zip(keep)
        .filter_map(|(r, k)| k.then_some(r))
        .collect();
    set_has_children(&mut out);
    out
}

/// Whether a project is on hold by its own status (for a badge).
pub fn project_on_hold(t: &Task) -> bool {
    t.project
        .as_ref()
        .is_some_and(|p| p.status == ProjectStatus::OnHold)
}

#[cfg(test)]
mod tests;
