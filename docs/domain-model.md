# FocusFlow domain model

Status: **draft, 2026-12-18**. Nothing is implemented yet.

This document defines what FocusFlow stores and the rules that turn stored
data into what the user sees. It is a new design. The conceptual reference is
OmniFocus-style GTD: folders, projects, nested actions, sequential and
parallel work, nested tags, review, and custom perspectives.

The old Laravel FocusFlow is **not** the template for this model: its
structure and limits are not carried over. What worked well in daily use there
*is* carried over (§11), and its basic working rules are kept on purpose
because they are simpler than OmniFocus's: one start date and one due date per
piece of work, energy, and the repeat rules. Its data comes in once through an
importer (Appendix A). How the data moves between devices is in [`sync-design.md`](./sync-design.md).

---

## 1. Principles

1. **Store intent, derive state.** The database stores what the user decided
   (this task is due Friday, this project is sequential, this tag is on hold).
   Everything that follows from it — available, blocked, overdue, inherited due
   date, "next action" — is computed when reading, never stored. Stored
   derived state goes stale; computed state cannot.
2. **One tree for work.** Folders hold projects; projects and actions form one
   tree of tasks. Nesting depth is unlimited.
3. **Few entity types, rich rules.** A small set of entities, each with clear
   meaning, keeps sync and import simple.
4. **Sync-ready from the first line.** Every entity has a UUID, per-field
   clocks and tombstones (see sync-design). No integer IDs, no integer
   positions.
5. **Platform-neutral.** Nothing in the model depends on GTK, Android or any
   UI. All rules in this document live in the Rust core.

## 2. Vocabulary

| Term | Meaning |
|---|---|
| **Action** | A task: one thing to do. May contain other actions (then it is an *action group*). |
| **Project** | A task with a project role: a named outcome with its own type, status and review schedule. Lives in a folder or at top level. |
| **Folder** | A container for projects and other folders. Holds no actions directly. |
| **Inbox** | Actions not yet placed in a project. |
| **Tag** | A context or label (a place, a person, a tool, a mood). Tags nest. An action can have many. |
| **Perspective** | A saved way of looking at actions: which ones, grouped and sorted how. |
| **Top-level action** | An Inbox item or a direct child of a project. It carries the energy and repeat, and usually the dates; what is below it follows, unless it has dates of its own (§4). |
| **Start date** | The day a task becomes actionable. Before it, the task is *deferred* and hidden by default. |
| **Energy** | How much a task asks of you: low, medium or high. |
| **Available** | Can be worked on now (§5). |
| **Remaining** | Not completed and not dropped. |

## 3. Entities

All entities share these sync fields (defined in sync-design):

| Field | Type | Notes |
|---|---|---|
| `id` | UUIDv7 | Never reused. Deterministic UUIDv5 in the cases named below. |
| `clock` | map field → HLC | Per-field last-writer-wins. |
| `deleted` | bool | Tombstone. A deleted entity is gone for the user. |
| `created_at` | timestamp (UTC) | Informational only, never used for merging. |

Ordering among siblings uses an `order` field: a **fractional index** string
(e.g. `"a0"`, `"a0V"`, `"a1"`). Moving one item changes only that item's key.

### 3.1 Folder

| Field | Type | Notes |
|---|---|---|
| `name` | string | |
| `parent_id` | folder id \| null | null = top level. |
| `order` | order key | Among siblings: folders and projects share one ordering. |
| `status` | `active` \| `dropped` | A dropped folder hides everything inside it. |

### 3.2 Task (actions and projects)

One entity for both, because projects and actions share most of their
attributes (title, note, dates, flag, tags, repeat, completion).

| Field | Type | Notes |
|---|---|---|
| `title` | string | |
| `note` | string | Plain text with light Markdown (links, lists). |
| `parent_id` | task id \| null | The containing action or project. null for projects and for Inbox items. |
| `folder_id` | folder id \| null | Only for projects; null = top level. |
| `order` | order key | Among siblings. |
| `project` | object \| null | Present = this task is a project (§3.3). |
| `sequential` | bool | For action groups: children must be done in order. Projects use `project.type` instead. |
| `complete_with_children` | bool | Group/project completes itself when its last child is completed. |
| `status` | `active` \| `completed` \| `dropped` | `on_hold` lives in `project.status`, not here. |
| `completed_at` | timestamp \| null | |
| `dropped_at` | timestamp \| null | |
| `archived_at` | timestamp \| null | Set by "Archive completed before <date>" on completed or dropped items. Archived items leave the normal views (only Completed can show them) and move to the sync archive files (sync-design §3). |
| `flagged` | bool | The task's own; not inherited. |
| `waiting` | bool | Waiting for someone else: a sub-state of `active`, not a completion state (§5). The task's own, at any level; not inherited. Kept when completing or un-completing. |
| `start_date` | date \| null | When the task becomes actionable. A start date after today means **deferred**. Any task; a nested action without one follows the action it is in (§4). |
| `due_date` | date \| null | Deadline. Any task; a nested action without one follows the action it is in (§4). |
| `energy` | `low` \| `medium` \| `high` \| null | How much the task asks of you. null = not set. Top-level actions only. |
| `estimate_min` | integer \| null | Estimated duration in minutes. |
| `repeat` | object \| null | §7. Top-level actions only. |
| `series_id` | UUID \| null | Shared by every occurrence of a repeating task. |
| `attachments` | list | References to content-addressed files (sync-design §10). |

**Where a task lives** follows from its fields, so it cannot be ambiguous:

| `project` | `parent_id` | Meaning |
|---|---|---|
| set | null | A project, in `folder_id` (or top level). |
| null | set | An action inside a project or action group. |
| null | null | An Inbox item. |

A project never has a `parent_id`, and only projects have a `folder_id`.
Projects do not nest inside other projects; use folders or action groups.

A **top-level action** is an Inbox item or a direct child of a project. Only
top-level actions carry `energy` and `repeat`. Everything nested below one
**follows** its dates (§4), so you can schedule the piece of work and not each
of its steps; a step that needs its own `start_date` or `due_date` can have it.

A **project** may also carry `start_date` and `due_date` (not energy, not
repeat). They are a shortcut for "everything in this project starts on X and
must be done by Y", so its actions need no dates of their own. They never
complete the project: a project whose due date has passed is overdue, not done.

**Dates are calendar dates** (`2026-12-18`), with no time of day and no time
zone. "Today" is the device's local date. A task starts or is due *on a day*.

### 3.3 Project role (`task.project`)

| Field | Type | Notes |
|---|---|---|
| `type` | `parallel` \| `sequential` \| `single_actions` | §6. |
| `status` | `active` \| `on_hold` | Completed/dropped use the task's own `status`. |
| `review_every` | duration \| null | e.g. `7d`, `1m`. null = never reviewed. A new project starts with the synced setting *default review interval* (§3.7). |
| `last_reviewed_at` | date \| null | |
| `next_review_at` | date \| null | Not used by the Linux app since the Review perspective was removed; the review fields stay in the data. Set to last review + `review_every` when the user marks it reviewed. |
| `default_tag_ids` | list of tag ids | Optional: tags new actions in this project start with. They apply when an action is created anywhere under the project (the nearest project above it), after any tags given at creation. Moving an action in does not add them. Dropped and deleted tags are skipped; deleting a tag takes it out of every list. |

A **single-actions** project is a list of unrelated actions (e.g. "Errands",
"Home maintenance"). It is never complete and never has a next action.

### 3.4 Tag

| Field | Type | Notes |
|---|---|---|
| `name` | string | |
| `parent_id` | tag id \| null | Tags nest: `Places › Office`, `People › Budi`. |
| `order` | order key | |
| `status` | `active` \| `on_hold` \| `dropped` | On hold: its actions are not available. Dropped: the tag is retired, hidden from tag lists and pickers, still kept on actions, and has **no effect on availability** (§5). To pause work, use on hold. |
| `color` | string \| null | Optional accent. |

### 3.5 Task tag (link)

Tag membership is its own entity, not a list inside the task, so that adding
tag A on one device and tag B on another keeps both.

| Field | Type | Notes |
|---|---|---|
| `id` | UUIDv5(task_id, tag_id) | Deterministic: the same pair always has the same id. |
| `task_id` | task id | |
| `tag_id` | tag id | |
| `order` | order key | Order of tags on the task; the first is its primary tag. |

Removing a tag sets `deleted: true`; adding it again clears it.

### 3.6 Perspective

| Field | Type | Notes |
|---|---|---|
| `name` | string | |
| `icon` | string \| null | A symbolic icon name. |
| `order` | order key | Position in the sidebar. |
| `rules` | rule tree | §8. |
| `layout` | `tree` \| `flat` | Show the project/action hierarchy or a flat list. |
| `group_by` | enum | none, project, folder, tag, start, due, energy, flagged. |
| `sort_by` | list | e.g. `[due asc, order]`. |
| `scope` | folder/project/tag ids | Optional: limit to part of the database. |
| `view_defaults` | object | Default view options: deferred (hide / soon / all), completed (hide / recent / all), waiting (hide / show / only). Soon, recent and show unless set. |

Built-in perspectives are code, not stored rows, and their rules are fixed,
so an app update can still correct them. The user can hide or reorder them,
change their `view_defaults` (settings), and **duplicate** one into a custom
perspective whose rules can then be edited freely. Custom perspectives are
stored and synced.

**View options and quick filter.** A list perspective starts by showing
deferred tasks that start **soon**, tasks completed or dropped **recently**,
and waiting tasks; older and later ones are hidden. The view options start
from the perspective's `view_defaults`, and each has three choices:

- **Completed and dropped**: Hide, **Recent** (completed or dropped today or
  in the 6 days before; a task whose parent was completed or dropped follows
  the parent's date), All.
- **Deferred**: Hide, **Soon** (starting within the next 7 days), All.
- **Waiting**: Hide, Show, **Only** (only waiting tasks, each with its
  subtree and the rows above it as context).

Shown deferred tasks are dimmed, shown waiting tasks carry a waiting badge.
Hiding a task hides its whole subtree. A change to the options is kept for
that perspective (device state, like the quick filter) until changed again. On top of the
perspective's rules sits a **quick filter**: tags (match any) and energy
(all / not set / low / medium / high). The quick filter and **Focus** (narrowing everything
to one folder or project) stay set while the user switches perspectives, until
cleared. Both are device state, not synced, and kept across restarts.

**Focus** keeps the tasks of the focused project, or of every project in the
focused folder and the folders inside it, each with its subtree, and the rows
above them as context. Inbox items are in no project, so the Inbox perspective
is not narrowed by Focus; search and Recently deleted are not either. While
focused on a project, a task added outside the Inbox goes into that project.

### 3.7 Settings

Two kinds, kept apart:

- **Synced settings** — one entity per key (`key`, `value`): "due soon" window (`2` days), first day of week, sidebar order of built-in perspectives, default review interval for new projects (`7d` unless changed; "never" allowed).
- **Device settings** — local only, never synced: sync target and interval,
  window size, theme, whether to download attachments eagerly.

## 4. Inheritance (computed)

| Effective value | Rule |
|---|---|
| Start | A top-level action: the **later** of its own and its project's start. A nested action: the **later** of its own and its parent's effective start; the parent's when it has none. |
| Due | A top-level action: the **earlier** of its own and its project's due. A nested action: the **earlier** of its own and its parent's effective due; the parent's when it has none. |
| Energy | A top-level action uses its own. A nested action uses its top-level action's, read-only. |
| Repeat | Only top-level actions repeat; their subtree is copied with them (§7). |
| Flagged | The task's own. |
| Status | Completed or dropped if **any ancestor** is; the nearest one decides which. |
| Tags | The task's own tags, at every level. Tags do not inherit. |

Nested actions do not use energy or repeat of their own; in the Inspector
energy shows the followed value, read-only. Start and due show the followed
date, marked as such, until the nested action is given its own; clearing it
follows again. A task keeps its own dates when it is moved in or out.

A nested action follows the action it is in **for visibility too**: when that
one is deferred, everything under it is deferred, and it is hidden or shown
dimmed together with it. A nested action can start later than that, not
earlier. In the same way a project with a
start date after today is deferred together with everything in it.

Example: project "Tax return" has start 1 March and due 31 March. Its actions
have no dates. Until 1 March the project and its actions are deferred
(hidden by default); from 1 March they are available; their effective due date
is 31 March. An action inside it with its own due date 25 March uses 25 March
(the earlier one).

Completing or dropping a project or group does not rewrite its children; they
are effectively completed or dropped through it. Completing a task that still
has remaining children asks first ("Complete all" / "Cancel").

## 5. Statuses (computed, for display and filtering)

An action is in exactly one of these, checked in order:

1. **Dropped** — effective status dropped, or its folder is dropped.
2. **Completed** — effective status completed.
3. **On hold** — its project is on hold, or one of its own tags is on hold
   (directly or through a parent tag), or an action above it is on hold. A
   dropped tag does not count (§3.4).
4. **Waiting** — `waiting` is set on the task itself or on an action above it:
   a waiting action's subtree waits with it, and is hidden and shown together
   with it.
5. **Deferred** — effective start date is after today.
6. **Blocked** — waits for an earlier sibling in a sequential container (§6),
   or sits below an action that does; or is an action group with remaining
   children (its children are the work, §6).
7. **Available** — none of the above.

In the Inspector the status is one three-way choice: **Active / Waiting /
Completed**. Choosing Active clears `waiting`; choosing Waiting un-completes
the task first if needed. Drop is a separate action (§9).

Independent of these, a remaining action can also be **overdue** (effective due
date before today), **due today**, **due soon** (due today or within the "due
soon" window, 2 days by default), and **flagged**.

## 6. Sequential and parallel work

- In a **parallel** container every remaining child may be available.
- In a **sequential** container only the **first remaining child** (by
  `order`) may be available; the others are blocked.
- An **action group** with remaining children is not itself available: its
  children are. When its last child is completed it becomes available itself,
  or completes itself if `complete_with_children` is set.
- The **next action** of a project is its first available action found
  depth-first in order. Single-actions projects have none.
- Containers nest: a sequential group inside a parallel project behaves
  sequentially inside itself, and the group as a whole is one parallel child.

## 7. Repeating tasks

```json
"repeat": { "unit": "week", "interval": 1, "from": "schedule" }
```

- `unit`: `day`, `week` or `month`; `interval`: every N units (at least 1).
- The series is **anchored on the start date**: the weekday or day of the
  month comes from it.
- `from: schedule` — the next start is the previous start plus one period. If
  that is still before today (completed late), it keeps adding periods until it
  reaches today or later, so the cadence is kept and no backlog piles up.
- `from: completion` — the next start is today plus one period.
- With no start date, `schedule` counts from the due date (or today if there
  is none). The next occurrence always gets a start date.
- The **due date keeps its distance** from the start date (due 2 days after
  start stays 2 days after). With a due date but no start date, the due date
  advances by one period, but never to before the new start date.
- Months add without overflow: 31 January + 1 month is 28 (or 29) February.

**Completing** an occurrence leaves it completed in the log and creates the
next one:

- The next occurrence is a fresh copy with the new dates. The `repeat` rule
  **moves** to it, so completing the old one again cannot create a duplicate.
- Its subtree is copied, dates of its own moved by as many days as the start
  (or, without one, the due date) moved, with every status reset (`completed`, `waiting`
  cleared): the next occurrence always starts Active. Tags are copied.
- It goes at the end of its sibling group.
- Its id is **UUIDv5(completed occurrence id)**, and every copied child gets
  UUIDv5(new parent id, original child id). Two devices that complete the same
  occurrence offline create the same items, and sync folds them into one
  (sync-design §7).
- **Dropping** an occurrence skips to the next one; clearing `repeat` ends the
  series.

## 8. Perspectives: rules

A rule tree combines conditions with `all`, `any` and `none`:

```json
{ "all": [
    { "status": ["available"] },
    { "tag": "0193…", "include_children": true },
    { "any": [ { "flagged": true }, { "due_within": "2d" } ] },
    { "none": [ { "project_status": ["on_hold"] } ] }
] }
```

Conditions (v1): status, flagged, waiting, tag (with or without child tags), untagged,
project / folder, in Inbox, start / due within or before, has no date,
energy (is, or not set), estimate up to, text contains, completed or changed
within.

Rules are evaluated in the core against computed state (§4–§5), so every
platform shows the same result.

In the **tree** layout an action that matches is shown with its subtree under
it, and with its ancestors above it as context (not counted as matches). So a
tag filter for `Office` shows the `Office` action together with its steps,
whatever tags the steps carry.

### Built-in perspectives

| Perspective | Shows |
|---|---|
| **Inbox** | Inbox items. An item given a project here stays in the list, marked "→ project name", until the user leaves the Inbox or presses **Clean Up**. This is view state only: the data moves at once. |
| **Projects** | Folders and projects as a tree, with their actions. |
| **Tags** | The tag tree; selecting a tag shows its actions. |
| **Forecast** | Remaining dated actions in groups: **Overdue** (due before today), **Today** (starts today, or no start and due today), **Already started** (start before today, not overdue), **Upcoming** (start after today; only with "show deferred" on). Projects with a start or due date appear in the same groups, and so do nested actions with a date of their own; other nested actions come along under their action. Flagging does not add to Forecast. |
| **Flagged** | Remaining flagged actions. |
| **No Date** | Remaining actions with no effective start and no effective due date: the "someday" pile. Nothing here can be deferred, so it has no "show deferred" toggle. |
| **Completed** | Completed items, newest first, with "Archive completed before <date>" (§11). |
| **Recently deleted** | Tasks deleted in the last 30 days, one row per delete, with **Restore** (§9). |
| **Search** | Title and note matches across the database (not a stored perspective; opened with Ctrl+F). |

## 9. Deleting, dropping, undo

- **Drop** means "I will not do this"; the item stays, can be shown, and can be
  made active again. It is the normal way to get rid of work.
- **Delete** removes the item together with its subtree: each gets a tombstone
  (`deleted: true`, sync-design §4) that keeps its fields. Mistakes are covered
  by an in-app **undo** stack for the session, by **Recently deleted**, and by
  local automatic backups.
- **Recently deleted** (a built-in perspective, §8) lists tasks deleted in the
  last 30 days, one row per delete: the deleted item whose parent was not
  deleted together with it. It covers mistakes noticed later or on another
  device, which the undo stack cannot.
- **Restore** brings back the item and the descendants deleted in the same
  operation (their `deleted` clock equals its own); descendants deleted
  earlier stay deleted. If the parent is gone, the item moves as for a missing
  parent (§10). A restore is an explicit undelete, so it wins over the delete
  on every device.
- **Purge**: 30 days after the delete, counted from the time in the `deleted`
  clock so that every device purges the same items, a tombstone loses its
  content and keeps only `id`, `deleted` and that clock (sync-design §4).
- **Delete now**: rows picked in Recently deleted can be purged at once, after
  a confirmation and with no undo. It purges what Restore would bring back
  (the item and the descendants deleted with it), on every device
  (sync-design §4). There is no "empty trash" for everything at once.
- Folders, tags and perspectives are not in Recently deleted; undo and backups
  cover them.
- Deleting a tag removes its links, never the tasks. A folder with
  projects in it, or in its subfolders, cannot be deleted: move or delete them
  first. Its subfolders move to the parent folder or top level.

## 10. Integrity rules

Two devices can make edits that are each valid but invalid together. The core
repairs them the same way on every device after a merge:

- **Cycles** (task A moved under B on one device, B under A on another; same
  for folders and tags): break the cycle at the member whose `parent_id` has the
  **lowest** clock, moving it to the root of its kind (Inbox for actions, top
  level for folders and tags).
- **Missing parent** (parent deleted): the child moves to the nearest remaining
  ancestor, else to the root of its kind.
- **A project with a `parent_id`**, or an action with a `folder_id`: drop the
  field that does not belong.
- **Equal `order` keys** among siblings: sorted by `(order, id)` when reading;
  nothing is written.

Repairs that change stored data are written as ordinary local changes so they
sync out; because the rules are deterministic, all devices reach the same
result.

## 11. Carried over from the Laravel FocusFlow

These worked well in daily use. They come over as ideas, fitted to this model;
UI details belong in the UI documents.

| Idea in the Laravel app | Where it lives now |
|---|---|
| Quick Entry: capture title, note, project, dates, flag and tags in one shot | Quick Entry window on both platforms; on Linux also behind a global shortcut, on Android a share target and a home-screen shortcut. |
| Inspector as the one editing surface, autosaving (debounced text, immediate for the rest) | Same principle in the GTK and Android UIs. Every autosave is one local change. |
| Keyboard-first: `n`, `/`, `j`/`k`, `x`, `f`, `s`, `e`, `?` | Kept as the desktop default keymap. |
| "Show deferred" / "Show completed" toggles with per-view defaults | `view_defaults` on perspectives (§3.6). |
| Tag/energy filters that ride along when switching views | Quick filter (§3.6). |
| Focus on one project | Focus on a folder or project (§3.6). |
| Forecast groups Overdue / Today / Already started / Upcoming | Forecast list (§8). |
| No Date ("someday") view | Built-in No Date perspective (§8). |
| Trash with Restore | Recently deleted with Restore, kept 30 days, then purged (§9). |
| Completed log with "Clear before <date>" | "Archive completed before <date>": archived items leave the normal views and the active sync file (sync-design §3, `archive/`). |
| Start date = defer; due date; both calendar dates, set on the top-level action and followed by everything under it that has none of its own | §3.2, §4. |
| Energy (low / medium / high), followed like the dates | `energy` field (§3.2) and the quick filter (§3.6). |
| Waiting for someone: a sub-state of active with a badge, a "show waiting" toggle (off by default), reset on repeat | `waiting` field (§3.2, §5), same rules. |
| Repeat `{unit, interval, from}` anchored on the start date; spawn the next occurrence, the rule moves to it, tags and subtasks copied and reset | §7, same rules. |
| Completing a parent with remaining children asks "Complete all" first | §4. |
| Move with a cycle guard | Enforced locally, and repaired after sync (§10). |
| JSON backup export/import | Kept: manual export plus automatic local backups. |
| Dark mode applied before first paint | Follows the system style (libadwaita / Material), with an override. |

## 12. Out of scope for v1 (room left in the model)

- Notifications/alarms per task (start and due reminders): a field can be
  added later without changing anything else.
- Times of day on start and due dates, and a separate planned date.
- Richer repeat rules (weekdays only, last Friday of the month, end after N).
- Repeating projects and energy on projects.
- Calendar events shown in Forecast.
- Locations on tags.
- Rich text notes.
- Sharing a project with another person.

## 13. Open questions

None at the moment. Questions settled earlier and where the answer lives:

- Inbox items given a project: the data moves at once; the Inbox keeps showing
  them until Clean Up (§8).
- Dropped tags: retired and hidden, no effect on availability (§3.4, §5).
- Default review interval: a synced setting, 7 days (§3.3, §3.7).
- Trash: replaced by Recently deleted for 30 days, then purge (§9).
- Built-in perspectives: fixed rules, can be duplicated into custom ones (§3.6).

---

## Appendix A. Import from the Laravel FocusFlow

A one-time import from the Laravel app's JSON backup (Settings → Backup →
Export, `version: 1`, keys `settings`, `tags`, `projects`, `tasks`). The
Laravel data is mapped **onto this model**; nothing in this model exists to
fit the old data.

| Laravel export | FocusFlow |
|---|---|
| `projects[]`: `name`, `notes`, `status` (active / on-hold / done / dropped) | Task with `project` role, `type: parallel`; status → `active` / `on_hold` / `completed` / `dropped`. Top level, no folder. `review_every` from the default review interval (Laravel had no review). |
| `projects[].position` | `order` keys in the same order. |
| `tasks[]` with `parent_id` | Actions; `parent_id` mapped through new UUIDs. Tasks with no `project_id` and no parent stay Inbox items. |
| `start_date`, `due_date` | Same fields, same meaning, on top-level actions (Laravel subtasks never had their own). Laravel projects had no dates, so imported projects have none. |
| `completed_at` | `status: completed`, `completed_at`. |
| `title`, `notes`, `flagged` | `title`, `note`, `flagged`. |
| `position` within siblings | `order` keys in the same order. |
| `tags[]` (`name`, `color`, `position`) and `tasks[].tag_ids` | Top-level tags with `color`; task-tag links. Subtasks had no tags of their own and get none; the tree layout still shows them under their tagged parent (§8). |
| `energy` low / medium / high | Same field. |
| `waiting` | Same field. |
| `repeat` `{unit, interval, from}` | Same format and rules; a new `series_id` per repeating task. |
| `deleted_at` set (Trash) | Skipped by default; optionally imported as dropped. |
| `settings`, user, 2FA | Not imported. |

Every imported item gets a new UUIDv7. The import is one local change set, so
on a synced device it syncs out like any other edit.

In the Linux app this is Restore → From FocusFlow Laravel, and it works like
restoring a backup: what FocusFlow holds becomes the export's data, and tasks
not in it go to Recently deleted. It is temporary and is removed once the old
data has moved over (`crates/store/src/laravel.rs`).
