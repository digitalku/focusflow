//! Back Up and Restore (main menu): a backup is one JSON file with every live
//! item. Restoring replaces what FocusFlow holds with it, as one change that
//! syncs out; what was there before goes to Recently deleted, and a copy of
//! it is saved in the backups folder first.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use focusflow_core::snapshot::Snapshot;
use focusflow_store::backup::{Backup, Counts};
use gtk::gio;

use super::App;

/// A file chooser for JSON files.
pub(super) fn json_chooser(title: &str) -> gtk::FileDialog {
    let json = gtk::FileFilter::new();
    json.set_name(Some("JSON files"));
    json.add_mime_type("application/json");
    json.add_suffix("json");
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&json);
    gtk::FileDialog::builder()
        .title(title)
        .modal(true)
        .filters(&filters)
        .default_filter(&json)
        .build()
}

/// "12 projects, 380 tasks and 7 tags".
pub(super) fn describe(c: Counts) -> String {
    let one = |n: usize, word: &str| match n {
        1 => format!("1 {word}"),
        n => format!("{n} {word}s"),
    };
    let mut parts = Vec::new();
    if c.folders > 0 {
        parts.push(one(c.folders, "folder"));
    }
    parts.push(one(c.projects, "project"));
    parts.push(one(c.tasks, "task"));
    parts.push(one(c.tags, "tag"));
    let last = parts.pop().expect("at least one part");
    format!("{} and {last}", parts.join(", "))
}

/// Write `text` next to `path` first, then move it there, so a failed write
/// never leaves half a file.
fn write_file(path: &Path, text: &str) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".part");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

impl App {
    /// Main menu → Back Up: save every live item to a file the user picks.
    pub(super) fn back_up(self: &Rc<Self>) {
        self.inspector.flush(self);
        let chooser = json_chooser("Back Up FocusFlow");
        let day = chrono::Local::now().format("%Y-%m-%d");
        chooser.set_initial_name(Some(&format!("FocusFlow backup {day}.json")));
        let me = self.clone();
        chooser.save(
            Some(&self.ui.window.clone()),
            None::<&gio::Cancellable>,
            move |res| {
                let Ok(file) = res else { return };
                let Some(path) = file.path() else {
                    me.toast("Choose a folder on this computer");
                    return;
                };
                let backup = me.model.borrow().backup();
                match write_file(&path, &backup.to_json()) {
                    Ok(()) => {
                        let c = Counts::of(&backup.into_snapshot());
                        me.toast(&format!("Backed up {}", describe(c)));
                    }
                    Err(e) => me.toast(&format!("Could not save the backup: {e}")),
                }
            },
        );
    }

    /// Main menu → Restore → From a FocusFlow Backup.
    pub(super) fn restore_backup(self: &Rc<Self>) {
        let me = self.clone();
        self.open_json("Restore from a Backup", move |text| {
            match Backup::parse(&text) {
                Ok(b) => me.confirm_restore("Restore this backup?", b.into_snapshot(), None),
                Err(e) => me.toast(&format!("Cannot restore: {e}")),
            }
        });
    }

    /// Pick a JSON file and hand its text to `then`.
    pub(super) fn open_json(self: &Rc<Self>, title: &str, then: impl Fn(String) + 'static) {
        let chooser = json_chooser(title);
        let me = self.clone();
        chooser.open(
            Some(&self.ui.window.clone()),
            None::<&gio::Cancellable>,
            move |res| {
                let Ok(file) = res else { return };
                let Some(path) = file.path() else {
                    me.toast("Choose a file on this computer");
                    return;
                };
                match std::fs::read_to_string(&path) {
                    Ok(text) => then(text),
                    Err(e) => me.toast(&format!("Cannot read {}: {e}", path.display())),
                }
            },
        );
    }

    /// Ask, then make `with` what FocusFlow holds. `note` adds a sentence
    /// about what the file held.
    pub(super) fn confirm_restore(
        self: &Rc<Self>,
        heading: &str,
        with: Snapshot,
        note: Option<String>,
    ) {
        let coming = Counts::of(&with);
        let now = Counts::of(&self.model.borrow().snap);
        let mut body = format!("It holds {}.", describe(coming));
        if let Some(n) = note {
            body.push(' ');
            body.push_str(&n);
        }
        if !now.is_empty() {
            body.push_str(&format!(
                "\n\nIt replaces the {} FocusFlow holds now. Tasks that are not \
                 in it go to Recently deleted, and a copy of everything is saved in {} first.",
                describe(now),
                self.paths.backups().display()
            ));
        }
        let dialog = adw::AlertDialog::new(Some(heading), Some(&body));
        dialog.add_response("cancel", "Cancel");
        if now.is_empty() {
            dialog.add_response("restore", "Restore");
            dialog.set_response_appearance("restore", adw::ResponseAppearance::Suggested);
        } else {
            dialog.add_response("restore", "Replace");
            dialog.set_response_appearance("restore", adw::ResponseAppearance::Destructive);
        }
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let me = self.clone();
        dialog.connect_response(None, move |_, response| {
            if response == "restore" {
                me.restore(&with, now);
            }
        });
        dialog.present(Some(&self.ui.window));
    }

    fn restore(self: &Rc<Self>, with: &Snapshot, now: Counts) {
        self.cancel_draft();
        self.inspector.load(self, None);
        if !now.is_empty()
            && let Err(e) = self.save_copy_before_restore()
        {
            self.toast(&format!(
                "Nothing was restored: cannot save a copy first ({e})"
            ));
            return;
        }
        if self.act(|m| m.replace_all(with)).is_some() {
            let c = Counts::of(&self.model.borrow().snap);
            self.toast(&format!("Restored {}", describe(c)));
        }
    }

    /// A backup of what is there now, in the backups folder.
    fn save_copy_before_restore(&self) -> Result<PathBuf, String> {
        let dir = self.paths.backups();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let path = dir.join(format!("before-restore-{stamp}.json"));
        let text = self.model.borrow().backup().to_json();
        write_file(&path, &text).map_err(|e| e.to_string())?;
        Ok(path)
    }
}
