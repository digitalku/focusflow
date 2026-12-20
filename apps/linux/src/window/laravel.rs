//! TEMPORARY: Main menu → Restore → From FocusFlow Laravel, which brings over
//! the data of the old web app once (`focusflow_store::laravel`). To remove
//! it: delete this file, `mod laravel;` and the `restore-laravel` action and
//! menu item in `window.rs`, and `crates/store/src/laravel.rs`.

use std::rc::Rc;

use focusflow_store::laravel;

use super::App;

impl App {
    pub(super) fn restore_laravel(self: &Rc<Self>) {
        let me = self.clone();
        self.open_json("Restore from FocusFlow Laravel", move |text| {
            let (today, review) = {
                let m = me.model.borrow();
                (m.today, m.settings.default_review)
            };
            match laravel::read(&text, today, review) {
                Ok(out) => {
                    let note = match out.skipped_deleted {
                        0 => None,
                        1 => Some("1 task from the web app's Trash is left out.".to_string()),
                        n => Some(format!("{n} tasks from the web app's Trash are left out.")),
                    };
                    me.confirm_restore("Restore from FocusFlow Laravel?", out.snapshot, note);
                }
                Err(e) => me.toast(&format!("Cannot restore: {e}")),
            }
        });
    }
}
