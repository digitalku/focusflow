# FocusFlow for Linux

GTK 4 + libadwaita app on top of `focusflow-core`, `focusflow-store` and
`focusflow-sync`. The UI is written in Rust code (no Blueprint, no Relm4).

## Build and run

Needs the GTK 4 (4.20+) and libadwaita (1.8+) development files and Rust 1.92+.

```bash
cargo run -p focusflow-gtk
```

Data lives in `~/.local/share/focusflow/`:

- `focusflow.sqlite`: the database;
- `device-id`: this device's id. It sits outside the database, so a copied database does not bring another device's id along (sync-design §8);
- `backups/`: the database saved before "Use Dropbox Data" or "Use Sync Folder's Data", and copies saved before a restore;
- `dropbox/`: with Dropbox sync, a copy of the app's Dropbox folder (`files/`) and what is still to send (`state.json`). The Dropbox sign-in itself is in the keyring (GNOME Keyring; the Secret portal under Flatpak), never in this folder.

`FOCUSFLOW_DATA_DIR=/some/dir` uses another folder and runs as a separate
instance. Two instances with two data folders and one sync folder act as two
devices:

```bash
FOCUSFLOW_DATA_DIR=/tmp/ff-a cargo run -p focusflow-gtk
```

### Release

Released as a Flatpak, `com.digitalku.focusflow`, on the Digitalku remote (`https://flatpak.digitalku.com`), through `~/Projects/software/Linux/digitalku-flatpak` and its `RELEASING.md`. The packaging is in `packaging/flatpak/` at the top of this repository:

- `build-local.sh` builds the working tree and installs it for the user from the remote `focusflow-local`;
- `build-release.sh` builds a tagged release (`v<version>`, the version in the top `Cargo.toml`) into `scratch/flatpak/repo`, for `publish.sh`.

Under Flatpak the data folder is `~/.var/app/com.digitalku.focusflow/data/focusflow`, not `~/.local/share/focusflow`, and the Dropbox sign-in goes to the keyring through the Secret portal. The app icon (`data/icons/com.digitalku.focusflow.svg`, from `FocusFlow-icons/`) is also built into the binary, so the window and About show it under `cargo run`.

## Layout

| File | What it does |
|---|---|
| `model.rs` | The data and every edit, without GTK (tested). |
| `model/undo.rs` | Undo and redo: the fields each edit changed (tested). |
| `sync.rs` | The sync target (a folder, or Dropbox through a local copy) and one sync cycle, without GTK (tested). |
| `secret.rs` | The Dropbox sign-in in the keyring. |
| `window/dropbox.rs` | Connect and Disconnect Dropbox in Preferences. |
| `window/backup.rs`, `window/laravel.rs` | Back Up and Restore; the temporary Laravel restore. |
| `rows.rs` | What a list row shows, and the row widget. |
| `tagfield.rs` | Tag chips and picker, used for a task's tags and a project's default tags. |
| `window/tagpick.rs` | The open row's tag picker. |
| `viewstate.rs` | Focus, the quick filter, the view options and whether the inspector is shown, kept as device settings (tested). |
| `window/rowctl.rs` | A row's context menu and drag and drop (the drop rule is tested). |
| `window/projcol.rs` | The folder and project column beside the Projects list. |
| `window/draft.rs` | The new-task row in the list: where it shows and where the task goes. |
| `inspector.rs` | The editing pane. Toggles and pickers save at once; text saves 0.5 s after typing stops. |
| `window.rs` | The window, the quick filter, the keyboard shortcuts and when to sync. |
| `data/` | Icons the app brings itself (tag, filter), compiled into the binary by `build.rs`. |

## Tags

- **Tags perspective** (Ctrl+4): the tag tree, each tag followed by its actions. Select a tag to rename it, nest it, set it On hold or Dropped, give it a color, or delete it.
- **On a task**: the Tags button of the open row (see above), or the Tags group in the inspector. Press `t` to open the open row's picker, or the inspector's when no row is open; Enter takes the first match, or creates the tag when no tag has that name.
- **New tasks**: `#name` typed in the new-task row puts an existing tag on the task. Case, spaces, `-` and `_` do not matter, so `#deep-work` finds "Deep work". Other `#words` stay in the title. A task added while a tag is selected in Tags gets that tag.
- **Quick filter** (funnel button): tags (any of, child tags included) and energy. It narrows every perspective and stays set when you switch, until cleared. It is kept after a restart, on this computer only.
- **Default tags** (inspector of a project): new actions in the project, or inside any of its actions, start with these tags, after the ones typed or given by the view. Only new actions get them; moving an action into the project leaves its tags alone. Dropped and deleted tags are skipped.
- **Deleting a tag** asks first. The tag comes off its tasks and the tasks stay. Tags inside it move up one level.

Sync runs in these cases:

- on start;
- 1 minute after a local change (later changes go along with it);
- when the last sync is 5 minutes old;
- when the window comes back to the front and the last sync is 5 minutes old;
- with Sync Now (or Ctrl+R);
- on close.

The sync button in the header opens the sync settings (Preferences → Sync),
which show where this device syncs, when it last synced, and a Sync Now button.

A task's note is saved a minute after its first unsaved change, or as soon as
the cursor leaves the note, another item is picked or the window closes.
Titles and names are saved half a second after the last key.

With a folder, it runs on the main thread. With Dropbox, the slow parts run on
worker threads: fetching what changed into the local copy, then sending what
this device wrote. The sync itself runs on the copy in between, which is fast.
Closing the window lets a running Dropbox sync finish before the app quits;
anything not sent yet is kept and sent on the next start.

## Dropbox

- **Connect** (Preferences → Sync → Dropbox): the browser opens Dropbox; after "Allow", Dropbox sends the browser back to `http://localhost:53682/dropbox`, where FocusFlow is listening, and syncing starts. The sign-in uses OAuth PKCE: no app secret ships with FocusFlow. The refresh token goes to the keyring.
- FocusFlow only sees its own folder in Dropbox, `Apps/DigitalkuFocusFlow`, with the same layout as a sync folder (sync-design §3). A computer with the Dropbox client could sync that folder as a sync folder instead; the files are the same.
- **Disconnect** stops syncing here, removes the sign-in from the keyring and ends it on Dropbox. Tasks stay on this computer.
- The Dropbox app (`DigitalkuFocusFlow`, App folder access) needs, in its App Console: the redirect URI `http://localhost:53682/dropbox`, and the permissions `files.content.read` and `files.content.write`. Its app key is `DROPBOX_APP_KEY` in `sync.rs`.

## Focus

- **Focus** narrows every perspective to one project, or one folder with everything inside it. Focus on the selected project or folder (or the project of the selected action, or what is picked in the Projects column) with the Focus button at the top, beside +, with Ctrl+Shift+F, or from its inspector or right-click menu. The top button stays lit while there is a focus; press it again, or Unfocus in the banner, to see everything.
- It stays while you switch perspectives. A banner names what is focused, and the subtitle says "Focused".
- The **Inbox** is not narrowed: its items are in no project yet. Search and Recently deleted look everywhere too. The counts in the rail follow the focus.
- Focused on a project, a new task added outside the Inbox, with nothing selected, goes into that project.
- Focus, the quick filter, the view options and the inspector's state are kept after a restart, in this computer's device settings (`viewstate.rs`). They never sync.

## Working with the list

- **Sidebar**: a narrow rail, as in OmniFocus: each perspective is a colored icon with its name under it, and its count on the icon. Forecast comes right under the Inbox. Ctrl+1 to Ctrl+8 open them in order (Inbox, Forecast, Projects, Tags, Flagged, No Date, Completed, Deleted); the main menu sits at the top of the rail.
- **Projects column**: in Projects, a column beside the list holds the folders and the projects still to do, in order, each project with the icon of its type (parallel, sequential, single actions). Pick one to see only what is inside it in the list (the project's actions, or the folder's projects), always open, with its name as the title; the project itself is not repeated as a row. New tasks typed with nothing selected go into the picked project. New Project and New Folder sit at the foot of the column; they go into the picked folder (or the picked project's folder) and the new one is then picked. Right click a row of the column for Focus and Delete. A folder can be deleted only when no project is in it or in its subfolders, completed and dropped ones included; its subfolders move up one level. Deleting a project, from anywhere, asks first and says how many actions go with it; Undo brings it back. Projects opens with the list empty until a folder or project is picked; there is no list of every project. The column follows the focus, and hides while searching and on narrow windows.
- **Search**: Ctrl+F or the magnifier button; Escape closes it.
- **Undo and redo**: Ctrl+Z takes back the last change and Ctrl+Shift+Z does it again, also in the main menu: moves, deletes, completing, dates, tags, new items and so on, up to 100 steps, until the app closes. Text typed in one go is one step; in a text field Ctrl+Z undoes the typing there. An undo is a new change that syncs like any other, and leaves alone a field that a sync has changed since. Delete Now cannot be undone.
- **View options** (eye button): for each perspective, choose what to show of completed and dropped tasks (Hide, Recent: the last 7 days, All), deferred tasks (Hide, Soon: starting in the next 7 days, All) and waiting tasks (Hide, Show, Only). Each perspective starts at Recent, Soon and Show; a change is kept in this computer's database until you change it again.
- **Inspector**: shown or hidden with the header button or `i`, and it stays that way; selecting a task no longer opens or closes it. With nothing selected it says so. Its top, as in the web FocusFlow: "Status: Active" (or Waiting, Completed, Dropped) over one segment of Active, Waiting (hourglass) and Completed, with the current one filled, then Drop and Delete. Picking a status reopens a done or dropped task first; Waiting is an active task waiting on someone else. Drop is lit while the task is dropped; click it again to undrop.
- **+ menu** (the arrow beside +): New Task (`n`) and New Subtask (Shift+N) everywhere, each with its key; New Project (Shift+Ctrl+N) and New Folder only in Projects; New Tag only in Tags.
- **New tasks**, as in OmniFocus: `n` or the + button opens an empty row in the list itself, right under the selected task and at its level (under a selected project: its last action; nothing selected: the end of the list). Type the title and press Enter; the task is added there and the next empty row opens under it. Tab and Shift+Tab in the row make it a subtask of the task above or move it back out. Escape, or clicking elsewhere, closes the row and keeps what was typed. The row is open from the start: Start, Due, the project (or Inbox) and the flag can be set before Enter, and the task is added with them; the next empty row keeps the project and flag but starts without the dates set in the row. Picking another project moves the row to the end of that project. Next to a selected task, the new task starts with that task's start and due dates (a subtask without its own follows the task it is in, and so does the new one), and the next rows Enter opens keep them. Next to a subtask, the new task is a subtask of the same task, right after it, in every view, Flagged, Forecast and search included (only when that parent is completed or dropped does it go into the project instead, in the lists that are not an outline). In those lists, with nothing selected, it goes where that view puts new tasks (Flagged: the Inbox, flagged).
- **Quick Entry** (the tray button left of +, or Ctrl+N): a small window for one task, whatever the list shows. It goes to the Inbox unless another project is picked; start, due, flag and a note can be set too, and `#tag` words in the title work as in the new-task row. Enter or Add adds it; Escape or Cancel closes the window.
- **Subtasks**: Shift+N, or New Subtask in the + menu or the right-click menu, opens the new-task row as the last subtask of the selected task (on a project the right-click menu says New Action). Tab and Shift+Tab (or Ctrl+] and Ctrl+[) indent the selected action into the one above it and outdent it again. Indent skips completed and dropped actions above; outdent never takes an action out of its project.
- **Open row**, as in OmniFocus: the selected task opens in the list itself. Under its title: Start and Due (each with a calendar and Clear), the project, its tags, the flag, and its note ("Add Note" when it has none). A task inside another task follows that task's dates, shown dimmed, until you pick a date for it; Clear makes it follow again. Its own dates only narrow the other task's: it never starts earlier or is due later. Start is when the task becomes available; until then it is hidden like a deferred task, and the title line shows "Start {date}".
- **Typed dates**, as in OmniFocus: every calendar (open row, inspector, several tasks, Quick Entry) has a field above it. Type `today`, `tomorrow`, `3 days` (`3d`), `2 weeks` (`2w`), `1 month`, `1 year` (`1y`), `-2d`, `next week`, a weekday (`fri`: the next one after today), `25 dec`, `25/12`, `25` (the next 25th) or `2027-01-05`, and Enter picks it; the day it reads shows under the field. Indonesian works too: `besok`, `lusa`, `3 hari`, `2 minggu`, `1 bulan`, `jumat`, `25 desember` (`crates/core/src/when.rs`).
- **Tags** in the open row: the button opens a picker right there, every tag with a check by those on the task. Click to check or uncheck; type to narrow the list, or to create a tag with that name (Enter picks the first line). The picks are saved when the picker closes. `t` opens it while a row is open; otherwise it opens the inspector's.
- **Changed, still shown**: a task checked off, given other start or due dates, flagged or unflagged, tagged or untagged, or moved to another project (or the Inbox, or another folder) stays in the list where it was until you go to another view (or pick another folder or project beside Projects), even when the view options or the view itself would now leave it out. A row that will go then is shown faded and slightly blurred; a checked-off row keeps its own struck-through look.
- **Repeat**, in the inspector, as in the web FocusFlow: Never, Day, Week or Month, every N of them, and "Count from completion date". The Repeat row reads the rule back ("Every week on Monday", "Every 2 days after completion"); without a start date it asks for one to anchor the week or month. The rule is saved when its popover closes, by Escape or a click outside. Completing or dropping a repeating task adds the next one. A repeating task shows a repeat icon on its title line.
- **Project** in the open row: a list of the Inbox and the projects still to do, the current one checked. Picking one moves the task there, at the end. The note saves when you leave it, or before another of these controls acts. While the row is open, the tags, dates and flag it shows are not repeated on the title line.
- **Right click** a task, project, folder or tag (or press the Menu key or Shift+F10) for its menu: Complete, Flag, Waiting, New Subtask, Indent, Outdent, Go to Task in Project, Focus, Drop, Delete.
- **Go to Task in Project**, in the right-click menu of a task in a project (or `g`), from any view or search: opens Projects with that project picked and the task selected in it. The tasks it is inside open up, and the view options do not hide it until you leave the list. A focus elsewhere ends, and a quick filter that leaves the task out is cleared. The menu leaves it out when the list already is that project.
- **Drag and drop** in the Inbox and Projects. The pointer carries the row's name, and the row stays in place, dimmed. Drop on the middle of a row to put it inside (as its last subtask); between rows a line shows where it lands, starting at the level it will have. Right above a row's first subtask it becomes the first subtask. Under the last subtask of a group, move the pointer left or right to choose: it stays in the group, or leaves it one level at a time. Near the top or bottom of the list, the list scrolls. In Projects, drop an action onto a project in the column to move it there, or a project or folder onto a folder. After a drop, "Moved …" offers Undo. An action goes next to another action or into any task or project; a project goes next to another project or into a folder; a folder goes next to or into another folder. Nothing moves into itself. Drag only changes where something is; flags, dates and status stay with buttons.
- **Several tasks at once**: Ctrl+click adds or removes a row, Shift+click selects a range, Shift+↑/↓ widens it, Ctrl+A selects every task shown, Escape clears it. Only tasks go together, and all actions or all projects (the kind of the first one picked); folders, tags and headers drop out of the selection. Rows stay closed while several are selected. The inspector then shows "3 tasks selected" and edits what they can share: status (Active, Waiting, Completed, Drop), Delete, project (actions only), Flagged, Start, Due, energy, and adding or taking off one tag (other tags stay). Each shows the shared value or "Mixed". Dates go on every selected task, subtasks included; energy only on the tasks that carry their own, subtasks keep their action's. Completing asks first when it would also complete subtasks that are not selected. Titles, notes, repeat and project settings stay one task at a time. The keys x, f, w and Delete work on all of them; Delete removes them together, with one Undo in "Deleted 3 tasks". A selected subtask goes with its selected parent, so nothing moves or is deleted twice. Several selected rows do not drag; drag one row at a time. In Recently deleted, pick several rows the same way (or Ctrl+A) and restore them together with the inspector's Restore button, or remove them for good with Delete Now (or the Delete key). Delete Now asks first and has no undo; the tasks go with the subtasks deleted together with them, on every device that syncs.

## Back Up and Restore

- **Back Up** (main menu): saves every task, project, folder, tag and tag link to one JSON file you choose. Recently deleted and this computer's settings are not in it.
- **Restore → From a FocusFlow Backup** (main menu): shows what the file holds and asks first. Restoring makes FocusFlow hold exactly what the backup holds, as one change that syncs out to other devices. Tasks that are not in the backup go to Recently deleted, and before anything changes a copy of what was there is saved as `backups/before-restore-….json` in the data folder; restore that file to go back.
- **Restore → From FocusFlow Laravel** (temporary): reads the JSON export of the old web app (Settings → Backup → Export) and restores it the same way, mapped as in domain-model Appendix A. Tasks in the web app's Trash are left out. It goes away once the old data has moved over: delete `src/window/laravel.rs`, its menu item and action in `src/window.rs`, and `crates/store/src/laravel.rs`.

## Not done yet

- Estimates and attachments.
- Custom perspectives.
- Drag and drop in Tags and Forecast, and onto the sidebar: left out on purpose (drag only moves things; see above).
- Quick Entry behind a global shortcut.
- Archive completed tasks.
- Automatic daily local backups.
