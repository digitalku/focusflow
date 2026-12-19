//! FocusFlow for Linux: GTK 4 and libadwaita on top of the shared Rust core.

mod inspector;
mod model;
mod paths;
mod rows;
mod sync;
mod tagfield;
mod window;

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};

/// Reverse-DNS application id (desktop file, D-Bus name, settings).
const APP_ID: &str = "id.digitalku.FocusFlow";

const CSS: &str = r#"
.ff-pill {
  border-radius: 999px;
  padding: 1px 8px;
  font-size: 0.85em;
  background: alpha(currentColor, 0.08);
}
.ff-overdue { color: var(--error-color); background: alpha(var(--error-color), 0.12); }
.ff-soon { color: var(--warning-color); background: alpha(var(--warning-color), 0.14); }
.ff-waiting { color: var(--accent-color); background: alpha(var(--accent-color), 0.12); }
.ff-muted { opacity: 0.75; }
.ff-flag { color: var(--warning-color); }
.ff-done { text-decoration: line-through; opacity: 0.55; }
.ff-section { opacity: 0.8; }
.ff-expander { min-width: 24px; min-height: 24px; padding: 0; }
.ff-note { font-size: 0.95em; }
.ff-tag { background: alpha(currentColor, 0.06); opacity: 0.85; }
.ff-chips { margin: 6px 12px; }
"#;

fn main() -> glib::ExitCode {
    gtk::gio::resources_register_include!("focusflow.gresource")
        .expect("the bundled resources are valid");
    let mut flags = gtk::gio::ApplicationFlags::empty();
    // A second data folder means a second, separate instance (e.g. to try
    // sync between two "devices" on one computer).
    if std::env::var_os("FOCUSFLOW_DATA_DIR").is_some() {
        flags |= gtk::gio::ApplicationFlags::NON_UNIQUE;
    }
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(flags)
        .build();
    // The window state lives as long as the application.
    let holder: Rc<RefCell<Option<Rc<window::App>>>> = Rc::default();
    app.connect_startup(|_| {
        let provider = gtk::CssProvider::new();
        provider.load_from_string(CSS);
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            gtk::IconTheme::for_display(&display)
                .add_resource_path("/id/digitalku/FocusFlow/icons");
        }
    });
    app.connect_activate(move |app| {
        if let Some(existing) = holder.borrow().as_ref() {
            existing.ui.window.present();
            return;
        }
        match window::App::build(app) {
            Ok(state) => {
                state.present();
                *holder.borrow_mut() = Some(state);
            }
            Err(e) => {
                eprintln!("FocusFlow: {e}");
                let dialog = adw::AlertDialog::new(Some("FocusFlow cannot start"), Some(&e));
                dialog.add_response("close", "Close");
                let window = adw::ApplicationWindow::builder().application(app).build();
                window.present();
                let app = app.clone();
                dialog.connect_response(None, move |_, _| app.quit());
                dialog.present(Some(&window));
            }
        }
    });
    app.run()
}
