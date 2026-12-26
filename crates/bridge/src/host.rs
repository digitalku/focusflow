//! The open app: its model and sync, safe to call from any thread. Network
//! work never holds the model, so lists stay usable during a sync.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use chrono::Local;
use focusflow_app::model::Model;
use focusflow_app::sync::{
    DROPBOX_APP_KEY, DROPBOX_PATH, DROPBOX_PORT, Error as SyncFail, Sync, dropbox_redirect,
};
use focusflow_store::Store;
use focusflow_store::backup::Counts;
use focusflow_sync::dropbox::{self, Client, DropboxError, Pkce};
use focusflow_sync::{ConnectChoice, DeviceMeta, SyncOutcome};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::commands::{self, Cmd};

/// How long the browser has to come back from Dropbox.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(10 * 60);

pub(crate) type Answer = Result<Value, String>;

pub(crate) fn success(v: Value) -> String {
    json!({ "ok": v }).to_string()
}

pub(crate) fn failure(message: &str) -> String {
    json!({ "error": message }).to_string()
}

struct Inner {
    model: Model,
    sync: Sync,
}

struct SignIn {
    pkce: Pkce,
    cancel: Arc<AtomicBool>,
}

pub struct Host {
    data_dir: PathBuf,
    inner: Mutex<Inner>,
    /// Held for a whole sync, and by whatever changes the sync target.
    cycle: Mutex<()>,
    sign_in: Mutex<Option<SignIn>>,
}

/// A panic while holding a lock was reported already; the data itself is in
/// SQLite and is read again on every change.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn say(e: impl ToString) -> String {
    e.to_string()
}

fn new_device_id(data_dir: &Path) -> Result<Uuid, String> {
    let id = focusflow_core::ids::new_id();
    fs::write(data_dir.join("device-id"), format!("{id}\n")).map_err(say)?;
    Ok(id)
}

/// The device id has its own file, outside the database (sync-design §8).
fn device_id(data_dir: &Path) -> Result<Uuid, String> {
    fs::create_dir_all(data_dir).map_err(say)?;
    match fs::read_to_string(data_dir.join("device-id")) {
        Ok(text) => match Uuid::try_parse(text.trim()) {
            Ok(id) => Ok(id),
            Err(_) => new_device_id(data_dir),
        },
        Err(_) => new_device_id(data_dir),
    }
}

fn db(data_dir: &Path) -> PathBuf {
    data_dir.join("focusflow.sqlite")
}

impl Host {
    pub fn open(
        data_dir: &Path,
        device_name: &str,
        platform: &str,
        app_version: &str,
    ) -> Result<Self, String> {
        let device = device_id(data_dir)?;
        let store = Store::open(&db(data_dir), device).map_err(say)?;
        let model = Model::new(store).map_err(say)?;
        let meta = DeviceMeta {
            name: device_name.into(),
            platform: platform.into(),
            app_version: app_version.into(),
        };
        let sync = Sync::new(&model, meta, data_dir).map_err(say)?;
        Ok(Self {
            data_dir: data_dir.to_path_buf(),
            inner: Mutex::new(Inner { model, sync }),
            cycle: Mutex::new(()),
            sign_in: Mutex::new(None),
        })
    }

    /// Run one JSON command.
    pub fn call(&self, command: &str) -> String {
        let answer = match serde_json::from_str::<Cmd>(command) {
            Ok(c) => self.run(c),
            Err(e) => Err(format!("bad command: {e}")),
        };
        match answer {
            Ok(v) => success(v),
            Err(e) => failure(&e),
        }
    }

    fn run(&self, c: Cmd) -> Answer {
        match c {
            Cmd::SyncStatus => Ok(self.sync_status()),
            Cmd::Sync { choice } => self.sync(choice.as_deref()),
            Cmd::SignInStart => Ok(self.sign_in_start()),
            Cmd::SignInWait => self.sign_in_wait(),
            Cmd::SignInCancel => {
                if let Some(s) = lock(&self.sign_in).as_ref() {
                    s.cancel.store(true, Ordering::Relaxed);
                }
                Ok(Value::Null)
            }
            Cmd::UseToken { token } => {
                lock(&self.inner).sync.use_dropbox_token(&token);
                Ok(Value::Null)
            }
            Cmd::Disconnect => self.disconnect(),
            other => {
                let mut inner = lock(&self.inner);
                // A new day changes what is due and available.
                if inner.model.today != Local::now().date_naive() {
                    inner.model.reload().map_err(say)?;
                }
                let out = commands::run(&mut inner.model, other);
                if out.is_err() {
                    // The model may hold a half-applied change.
                    inner.model.reload().map_err(say)?;
                }
                out
            }
        }
    }

    // -----------------------------------------------------------------------
    // Sync

    fn sync_status(&self) -> Value {
        let inner = lock(&self.inner);
        let devices: Vec<Value> = inner
            .sync
            .devices()
            .unwrap_or_default()
            .into_iter()
            .map(|d| {
                json!({
                    "name": d.name,
                    "platform": d.platform,
                    "this": d.device_id == inner.model.store().device_id(),
                })
            })
            .collect();
        json!({
            "on": inner.sync.is_on(),
            "needs_token": inner.sync.waiting_for_sign_in(),
            "account": inner.sync.dropbox_account(&inner.model),
            "devices": devices,
        })
    }

    /// One sync: pull, merge on the local copy, push. `choice` answers an
    /// earlier `"choice"` state.
    fn sync(&self, choice: Option<&str>) -> Answer {
        let _cycle = lock(&self.cycle);
        let choice = match choice {
            None => None,
            Some("merge") => Some(ConnectChoice::Merge),
            Some("cloud") => {
                let dir = self.data_dir.join("backups");
                fs::create_dir_all(&dir).map_err(say)?;
                let stamp = Local::now().format("%Y%m%d-%H%M%S");
                Some(ConnectChoice::UseCloud {
                    backup_path: dir.join(format!("before-use-dropbox-{stamp}.sqlite")),
                })
            }
            Some("local") => Some(ConnectChoice::UseLocal),
            Some(other) => return Err(format!("unknown choice {other}")),
        };
        let transfer = {
            let inner = lock(&self.inner);
            if !inner.sync.is_on() {
                return Ok(json!({ "state": "off" }));
            }
            inner.sync.transfer()
        };
        match self.round(transfer, choice) {
            Ok(v) => Ok(v),
            Err(e) if e.needs_sign_in() => Ok(json!({ "state": "sign_in" })),
            Err(e) => Ok(json!({ "state": "error", "message": e.to_string() })),
        }
    }

    fn round(
        &self,
        transfer: Option<focusflow_app::sync::Transfer>,
        choice: Option<ConnectChoice>,
    ) -> Result<Value, SyncFail> {
        if let Some(t) = transfer {
            let (t, pulled) = t.pull();
            lock(&self.inner).sync.take_back(t);
            pulled?;
        }
        let (outcome, push) = {
            let mut guard = lock(&self.inner);
            let Inner { model, sync } = &mut *guard;
            let outcome = match choice {
                Some(c) => {
                    // It may swap this device's data for the synced data.
                    model.forget_history();
                    sync.connect(model, c)?
                }
                None => match sync.run(model)? {
                    // Nothing here yet: there is nothing to choose between.
                    Some(SyncOutcome::NeedsChoice { .. }) if Counts::of(&model.snap).is_empty() => {
                        sync.connect(model, ConnectChoice::Merge)?
                    }
                    other => other,
                },
            };
            (outcome, sync.transfer().filter(|t| t.has_pending()))
        };
        if let Some(t) = push {
            let (t, pushed) = t.push();
            lock(&self.inner).sync.take_back(t);
            pushed?;
        }
        Ok(match outcome {
            None => json!({ "state": "off" }),
            Some(SyncOutcome::NeedsChoice { .. }) => json!({ "state": "choice" }),
            Some(SyncOutcome::UpdateRequired { .. }) => json!({ "state": "update" }),
            Some(SyncOutcome::Synced(r)) => {
                let changed = r.items_changed > 0 || r.repaired > 0 || r.purged > 0;
                let new_identity = !r.conflicted_copies.is_empty();
                let mut out = json!({
                    "state": "synced", "changed": changed, "new_identity": new_identity,
                });
                if new_identity && let Err(e) = self.take_new_identity() {
                    out = json!({ "state": "error", "message": e });
                }
                out
            }
        })
    }

    /// Two apps wrote as one device (sync-design §8): take a new id.
    fn take_new_identity(&self) -> Result<(), String> {
        let id = new_device_id(&self.data_dir)?;
        let store = Store::open(&db(&self.data_dir), id).map_err(say)?;
        let mut inner = lock(&self.inner);
        inner.model.replace_store(store).map_err(say)?;
        inner.sync.restart();
        Ok(())
    }

    /// The page to open in the browser. `sign_in_wait` comes next.
    fn sign_in_start(&self) -> Value {
        let pkce = Pkce::new();
        let url = pkce.authorize_url(DROPBOX_APP_KEY, &dropbox_redirect());
        let mut slot = lock(&self.sign_in);
        if let Some(old) = slot.take() {
            old.cancel.store(true, Ordering::Relaxed);
        }
        *slot = Some(SignIn {
            pkce,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        json!({ "url": url })
    }

    /// Wait for the browser, finish signing in and start syncing with
    /// Dropbox. The app keeps the refresh token this returns; it is never in
    /// the database.
    fn sign_in_wait(&self) -> Answer {
        let (verifier, cancel) = match lock(&self.sign_in).as_ref() {
            Some(s) => (
                Pkce {
                    verifier: s.pkce.verifier.clone(),
                    challenge: s.pkce.challenge.clone(),
                    state: s.pkce.state.clone(),
                },
                s.cancel.clone(),
            ),
            None => return Err("signing in was not started".into()),
        };
        let code = match dropbox::wait_for_code(
            DROPBOX_PORT,
            DROPBOX_PATH,
            &verifier.state,
            SIGN_IN_TIMEOUT,
            &cancel,
        ) {
            Err(DropboxError::Cancelled) if cancel.load(Ordering::Relaxed) => {
                return Ok(json!({ "cancelled": true }));
            }
            other => other.map_err(say)?,
        };
        let signed =
            dropbox::finish_sign_in(DROPBOX_APP_KEY, &code, &verifier, &dropbox_redirect())
                .map_err(say)?;
        let mut client = Client::signed_in(DROPBOX_APP_KEY, &signed);
        let account = match client.account() {
            Ok((name, email)) if !email.is_empty() => format!("{name} <{email}>"),
            Ok((name, _)) => name,
            Err(_) => String::new(),
        };
        let _cycle = lock(&self.cycle);
        let mut guard = lock(&self.inner);
        let Inner { model, sync } = &mut *guard;
        sync.set_dropbox(model, client, &account).map_err(say)?;
        Ok(json!({ "token": signed.refresh_token, "account": account }))
    }

    /// Stop syncing and end the sign-in on Dropbox. The tasks stay here.
    fn disconnect(&self) -> Answer {
        let _cycle = lock(&self.cycle);
        let client = {
            let mut guard = lock(&self.inner);
            let Inner { model, sync } = &mut *guard;
            let client = sync.dropbox_client();
            sync.stop(model, false).map_err(say)?;
            client
        };
        if let Some(c) = client {
            // Best effort: offline, the sign-in is only forgotten here.
            let _ = c.lock().map(|mut c| c.revoke());
        }
        Ok(Value::Null)
    }
}
