//! Signing in to Dropbox and out again (Preferences → Sync), and handing the
//! sign-in over from the keyring at start.

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use adw::prelude::*;
use focusflow_sync::dropbox::{self, Client, DropboxError, Pkce};
use gtk::{gio, glib};

use super::App;
use crate::secret;
use crate::sync::{DROPBOX_APP_KEY, DROPBOX_PATH, DROPBOX_PORT, dropbox_redirect};

/// How long the browser has to come back.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// What signing in brings back from the worker thread.
struct Done {
    client: Client,
    refresh_token: String,
    account: String,
}

impl App {
    /// At start: get the Dropbox sign-in from the keyring, then sync.
    pub(super) fn load_dropbox_sign_in(self: &Rc<Self>) {
        if !self.sync.borrow().is_dropbox() {
            return;
        }
        let me = self.clone();
        glib::spawn_future_local(async move {
            match secret::load(&me.paths.data_dir).await {
                Ok(Some(token)) => {
                    me.sync.borrow_mut().use_dropbox_token(&token);
                    me.sync_now();
                }
                Ok(None) => me.handle_sync_result(Err(crate::sync::Error::SignIn)),
                Err(e) => {
                    eprintln!("keyring: {e}");
                    me.toast(&format!(
                        "Cannot read the Dropbox sign-in from the keyring: {e}"
                    ));
                }
            }
        });
    }

    /// Preferences → Connect Dropbox: sign in in the browser, then sync.
    pub(super) fn connect_dropbox(self: &Rc<Self>, after: Rc<dyn Fn()>) {
        if DROPBOX_APP_KEY.is_empty() {
            self.toast("This build of FocusFlow has no Dropbox app key");
            return;
        }
        let pkce = Pkce::new();
        let url = pkce.authorize_url(DROPBOX_APP_KEY, &dropbox_redirect());
        let cancel = Arc::new(AtomicBool::new(false));

        let dialog = adw::AlertDialog::new(
            Some("Sign in to Dropbox"),
            Some(
                "Your browser opens Dropbox. Allow FocusFlow there, then come back here. \
                 FocusFlow can only see its own folder, Apps/DigitalkuFocusFlow.",
            ),
        );
        dialog.add_response("cancel", "Cancel");
        dialog.set_close_response("cancel");
        {
            let cancel = cancel.clone();
            dialog.connect_response(None, move |_, _| cancel.store(true, Ordering::Relaxed));
        }
        dialog.present(Some(&self.ui.window));
        gtk::UriLauncher::new(&url).launch(
            Some(&self.ui.window),
            None::<&gio::Cancellable>,
            |_| {},
        );

        let me = self.clone();
        glib::spawn_future_local(async move {
            let waiting = cancel.clone();
            let result = gio::spawn_blocking(move || -> Result<Done, DropboxError> {
                let code = dropbox::wait_for_code(
                    DROPBOX_PORT,
                    DROPBOX_PATH,
                    &pkce.state,
                    SIGN_IN_TIMEOUT,
                    &waiting,
                )?;
                let signed =
                    dropbox::finish_sign_in(DROPBOX_APP_KEY, &code, &pkce, &dropbox_redirect())?;
                let mut client = Client::signed_in(DROPBOX_APP_KEY, &signed);
                let account = match client.account() {
                    Ok((name, email)) if !email.is_empty() => format!("{name} <{email}>"),
                    Ok((name, _)) => name,
                    Err(_) => String::new(),
                };
                Ok(Done {
                    client,
                    refresh_token: signed.refresh_token,
                    account,
                })
            })
            .await
            .expect("signing in does not panic");
            dialog.close();
            let done = match result {
                Ok(d) => d,
                Err(DropboxError::Cancelled) if cancel.load(Ordering::Relaxed) => return,
                Err(e) => {
                    me.toast(&format!("Dropbox is not connected: {e}"));
                    return;
                }
            };
            if let Err(e) = secret::save(&me.paths.data_dir, &done.refresh_token).await {
                me.toast(&format!(
                    "Cannot keep the Dropbox sign-in in the keyring: {e}"
                ));
                return;
            }
            let set = {
                let mut sync = me.sync.borrow_mut();
                let mut model = me.model.borrow_mut();
                sync.set_dropbox(&mut model, done.client, &done.account)
            };
            if let Err(e) = set {
                me.toast(&e.to_string());
                return;
            }
            me.sign_in_lost.set(false);
            me.last_sync_error.replace(None);
            me.ui.banner.set_revealed(false);
            me.toast("Connected to Dropbox");
            after();
            me.sync_now();
        });
    }

    /// Preferences → Disconnect: stop syncing, forget the sign-in here and
    /// end it on Dropbox. Tasks stay on this computer.
    pub(super) fn disconnect_dropbox(self: &Rc<Self>, after: Rc<dyn Fn()>) {
        let dialog = adw::AlertDialog::new(
            Some("Disconnect Dropbox?"),
            Some(
                "This computer stops syncing. Its tasks stay here, and other devices keep \
                 syncing with Dropbox.",
            ),
        );
        dialog.add_response("cancel", "Cancel");
        dialog.add_response("disconnect", "Disconnect");
        dialog.set_response_appearance("disconnect", adw::ResponseAppearance::Destructive);
        dialog.set_close_response("cancel");
        let me = self.clone();
        dialog.connect_response(None, move |_, response| {
            if response != "disconnect" {
                return;
            }
            let client = me.sync.borrow().dropbox_client();
            let result = {
                let mut sync = me.sync.borrow_mut();
                let mut model = me.model.borrow_mut();
                sync.stop(&mut model, false)
            };
            if let Err(e) = result {
                me.toast(&e.to_string());
            }
            if let Some(client) = client {
                gio::spawn_blocking(move || {
                    let _ = client.lock().map(|mut c| c.revoke());
                });
            }
            let me2 = me.clone();
            glib::spawn_future_local(async move {
                if let Err(e) = secret::delete(&me2.paths.data_dir).await {
                    eprintln!("keyring: {e}");
                }
            });
            me.sign_in_lost.set(false);
            me.last_sync_error.replace(None);
            me.ui.banner.set_revealed(false);
            me.toast("Dropbox is disconnected");
            me.update_sync_button();
            after();
        });
        dialog.present(Some(&self.ui.window));
    }
}
