//! FocusFlow for Linux: GTK 4 and libadwaita on top of the shared Rust core.

mod inspector;
mod model;
mod openrow;
mod paths;
mod rows;
mod secret;
mod sync;
mod tagfield;
mod viewstate;
mod window;

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};

/// Reverse-DNS application id (desktop file, D-Bus name, settings).
pub const APP_ID: &str = "com.digitalku.focusflow";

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
.ff-done { opacity: 0.55; }
.ff-leaving { opacity: 0.45; filter: blur(0.6px); }
.ff-strike { min-height: 2px; margin-top: 2px; background-color: currentColor; border-radius: 1px; }
.ff-section { opacity: 0.8; }
.ff-expander { min-width: 24px; min-height: 24px; padding: 0; }
.ff-note { font-size: 0.95em; }
.ff-tag { background: alpha(currentColor, 0.06); opacity: 0.85; }
.ff-chips { margin: 6px 12px; }
.ff-status-label b { font-weight: 700; }
.ff-status-segment > button { min-height: 32px; }
.ff-status-segment > button.ff-status-active:checked,
.ff-status-segment > button.ff-status-complete:checked { background: var(--accent-bg-color); color: var(--accent-fg-color); }
.ff-status-segment > button.ff-status-waiting:checked { background: #0ea5e9; color: white; }
button.ff-status-drop, button.ff-status-delete { min-height: 32px; }
button.ff-status-drop:checked { background: alpha(var(--warning-color), 0.18); color: var(--warning-color); }
button.ff-status-delete:hover { background: alpha(var(--destructive-color), 0.15); color: var(--destructive-color); }
.ff-drop-line { min-height: 2px; background: var(--accent-color); border-radius: 1px; }
.ff-dragging { opacity: 0.4; }
.ff-drag-chip { padding: 6px 12px; border-radius: 8px; background: var(--accent-bg-color); color: var(--accent-fg-color); font-weight: 600; }
.ff-drop-into { background: alpha(var(--accent-color), 0.16); border-radius: 6px; }
.ff-rail { background: none; }
.ff-rail row { padding: 8px 2px 6px; margin: 2px 4px; border-radius: 8px; outline: none; }
.ff-rail row:hover:not(:selected) { background: none; }
.ff-rail row:selected, .ff-rail row:selected:hover { background: alpha(var(--accent-color), 0.14); }
.ff-rail row:selected label.caption { font-weight: bold; }
.ff-rail-badge { font-size: 9px; font-weight: bold; min-width: 10px; padding: 0 4px; border-radius: 99px; background: alpha(var(--window-fg-color), 0.18); }
.ff-rail-inbox { color: var(--blue-4); }
.ff-rail-projects { color: var(--blue-3); }
.ff-rail-tags { color: var(--purple-2); }
.ff-rail-forecast { color: var(--red-3); }
.ff-rail-flagged { color: var(--orange-3); }
.ff-rail-nodate { color: var(--yellow-4); }
.ff-rail-review { color: var(--purple-1); }
.ff-rail-completed { color: var(--green-4); }
.ff-rail-deleted { color: var(--light-5); }
.ff-project-column { background: var(--secondary-sidebar-bg-color); box-shadow: inset -1px 0 var(--border-color); }
.ff-project-column row { outline: none; }
.ff-detail { min-height: 24px; padding: 0 6px; font-size: 0.9em; }
menubutton.ff-detail > button { min-height: 24px; padding: 0 6px; }
textview.ff-row-note, textview.ff-row-note > text { background: none; }
textview.ff-row-note { font-size: 0.95em; }
.ff-project-foot { padding: 6px; box-shadow: inset 0 1px var(--border-color); }
.ff-project-column row:hover:not(:selected) { background: none; }
.ff-pc-folder { color: var(--blue-3); }
.ff-pc-project { color: var(--blue-2); }
entry.ff-draft { min-height: 26px; padding-left: 4px; background: alpha(var(--accent-color), 0.08); }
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
                .add_resource_path("/com/digitalku/focusflow/icons");
        }
        gtk::Window::set_default_icon_name(APP_ID);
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
