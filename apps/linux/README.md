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
- `backups/`: the database saved before "Use Folder's Data".

`FOCUSFLOW_DATA_DIR=/some/dir` uses another folder and runs as a separate
instance. Two instances with two data folders and one sync folder act as two
devices:

```bash
FOCUSFLOW_DATA_DIR=/tmp/ff-a cargo run -p focusflow-gtk
```

## Layout

| File | What it does |
|---|---|
| `model.rs` | The data and every edit, without GTK (tested). |
| `sync.rs` | The sync folder setting and one sync cycle, without GTK (tested). |
| `rows.rs` | What a list row shows, and the row widget. |
| `tagfield.rs` | Tag chips and picker, used for a task's tags and a project's default tags. |
| `inspector.rs` | The editing pane. Toggles and pickers save at once; text saves 0.5 s after typing stops. |
| `window.rs` | The window, the quick filter, the keyboard shortcuts and when to sync. |
| `data/` | Icons the app brings itself (tag, filter), compiled into the binary by `build.rs`. |

## Tags

- **Tags perspective** (Ctrl+3): the tag tree, each tag followed by its actions. Select a tag to rename it, nest it, set it On hold or Dropped, give it a color, or delete it.
- **On a task**: the Tags group in the inspector. Press `t` to open the picker; Enter takes the first match, or creates the tag when no tag has that name.
- **Quick entry**: `#name` puts an existing tag on the new task. Case, spaces, `-` and `_` do not matter, so `#deep-work` finds "Deep work". Other `#words` stay in the title. A task added while a tag is selected in Tags gets that tag.
- **Quick filter** (funnel button): tags (any of, child tags included) and energy. It narrows every perspective and stays set when you switch, until cleared. It lives only while the app runs.
- **Default tags** (inspector of a project): new actions in the project, or inside any of its actions, start with these tags, after the ones typed or given by the view. Only new actions get them; moving an action into the project leaves its tags alone. Dropped and deleted tags are skipped.
- **Deleting a tag** asks first. The tag comes off its tasks and the tasks stay. Tags inside it move up one level.

Sync runs in these cases:

- on start;
- 3 s after a local change;
- every 60 s;
- when the window comes back to the front;
- on close.

It runs on the main thread. That is fine for a local folder.

## Not done yet

- Keeping the quick filter and the view toggles after a restart.
- Repeat rules in the inspector.
- Estimates and attachments.
- Custom perspectives and Focus.
- Undo, other than the Undo button that appears after a delete.
- Drag and drop to reorder or move tasks.
- Quick Entry behind a global shortcut.
- Archive completed tasks.
- Import from the Laravel app.
- A `.desktop` file and an app icon.
