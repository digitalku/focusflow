//! The sync target of this device and running a cycle against it. No GTK.
//!
//! Two targets (sync-design §2): a folder kept up to date by another tool,
//! where the engine reads and writes directly, or Dropbox, where the engine
//! works on a local copy that a [`Transfer`] brings up to date (pull) and
//! sends back (push) off the UI thread.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use focusflow_sync::dropbox::{Client, DropboxError};
use focusflow_sync::mirror::{self, MirrorError, Recorder, State};
use focusflow_sync::{ConnectChoice, DeviceMeta, LocalFolder, SyncEngine, SyncError, SyncOutcome};

use crate::model::{Model, ModelError};

/// Device setting: the sync folder.
const FOLDER_KEY: &str = "sync.folder";
/// Device setting: set while this device syncs with Dropbox.
const DROPBOX_KEY: &str = "sync.dropbox";
/// Device setting: who is signed in to Dropbox, for the settings screen.
const ACCOUNT_KEY: &str = "sync.dropbox.account";

/// The Dropbox app `DigitalkuFocusFlow` (App folder access). An app key is
/// public; sign-in uses PKCE, so no app secret ships with FocusFlow.
pub const DROPBOX_APP_KEY: &str = "rrz52z3mji3kmhu";
/// Where Dropbox sends the browser back after sign-in. It must be listed in
/// the app's Redirect URIs exactly as written here.
pub const DROPBOX_PORT: u16 = 53682;
pub const DROPBOX_PATH: &str = "/dropbox";

pub fn dropbox_redirect() -> String {
    format!("http://localhost:{DROPBOX_PORT}{DROPBOX_PATH}")
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Sync(#[from] SyncError),
    #[error(transparent)]
    Model(#[from] ModelError),
    #[error(transparent)]
    Store(#[from] focusflow_store::StoreError),
    #[error(transparent)]
    Mirror(#[from] MirrorError),
    #[error("sign in to Dropbox again in Preferences")]
    SignIn,
}

impl Error {
    /// Dropbox no longer accepts this sign-in.
    pub fn needs_sign_in(&self) -> bool {
        matches!(
            self,
            Error::SignIn | Error::Mirror(MirrorError::Dropbox(DropboxError::SignIn))
        )
    }
}

/// Dropbox through a local copy.
struct Dropbox {
    engine: SyncEngine<Recorder>,
    /// `None` until the keyring hands the sign-in over.
    client: Option<Arc<Mutex<Client>>>,
    state: State,
    state_path: PathBuf,
}

impl Dropbox {
    fn save_state(&self) -> Result<(), Error> {
        Ok(self.state.save(&self.state_path)?)
    }
}

enum Target {
    Folder(SyncEngine<LocalFolder>),
    Dropbox(Box<Dropbox>),
}

/// What a pull or a push needs, sent to a worker thread and back.
pub struct Transfer {
    client: Arc<Mutex<Client>>,
    root: PathBuf,
    state: State,
    state_path: PathBuf,
}

impl Transfer {
    /// Send what is left from last time, then bring the copy up to date.
    pub fn pull(mut self) -> (Self, Result<usize, MirrorError>) {
        let result = self.push_pending().and_then(|_| {
            let mut client = self.client.lock().expect("not poisoned");
            mirror::pull(&mut *client, &self.root, &mut self.state)
        });
        let saved = self.state.save(&self.state_path);
        (self, result.and_then(|n| saved.map(|()| n)))
    }

    /// Send what the engine changed in the copy.
    pub fn push(mut self) -> (Self, Result<usize, MirrorError>) {
        let result = self.push_pending();
        (self, result)
    }

    fn push_pending(&mut self) -> Result<usize, MirrorError> {
        let mut client = self.client.lock().expect("not poisoned");
        let path = self.state_path.clone();
        mirror::push(&mut *client, &self.root, &mut self.state, |s| s.save(&path))
    }

    pub fn has_pending(&self) -> bool {
        !self.state.pending.is_empty()
    }
}

pub struct Sync {
    target: Option<Target>,
    meta: DeviceMeta,
    data_dir: PathBuf,
}

impl Sync {
    pub fn new(model: &Model, meta: DeviceMeta, data_dir: &Path) -> Result<Self, Error> {
        let mut s = Self {
            target: None,
            meta,
            data_dir: data_dir.to_path_buf(),
        };
        let store = model.store();
        if store.device_setting(DROPBOX_KEY)?.is_some() {
            s.target = Some(s.dropbox_target(None));
        } else if let Some(folder) = store.device_setting(FOLDER_KEY)? {
            s.target = Some(s.folder_target(Path::new(&folder)));
        }
        Ok(s)
    }

    fn folder_target(&self, folder: &Path) -> Target {
        Target::Folder(SyncEngine::new(LocalFolder::new(folder), self.meta.clone()))
    }

    fn copy_dir(&self) -> PathBuf {
        self.data_dir.join("dropbox")
    }

    fn dropbox_target(&self, client: Option<Client>) -> Target {
        let state_path = self.copy_dir().join("state.json");
        Target::Dropbox(Box::new(Dropbox {
            engine: SyncEngine::new(
                Recorder::new(self.copy_dir().join("files")),
                self.meta.clone(),
            ),
            client: client.map(|c| Arc::new(Mutex::new(c))),
            state: State::load(&state_path),
            state_path,
        }))
    }

    /// The sync folder, when syncing with a folder.
    pub fn folder(&self) -> Option<PathBuf> {
        match &self.target {
            Some(Target::Folder(e)) => Some(e.backend().root().to_path_buf()),
            _ => None,
        }
    }

    pub fn is_dropbox(&self) -> bool {
        matches!(self.target, Some(Target::Dropbox(_)))
    }

    /// Syncing with Dropbox, but the keyring has not handed the sign-in over.
    pub fn waiting_for_sign_in(&self) -> bool {
        matches!(&self.target, Some(Target::Dropbox(d)) if d.client.is_none())
    }

    /// Who is signed in to Dropbox, as saved when signing in.
    pub fn dropbox_account(&self, model: &Model) -> Option<String> {
        model.store().device_setting(ACCOUNT_KEY).ok().flatten()
    }

    /// Where this device syncs, in words.
    pub fn describe(&self, model: &Model) -> String {
        match &self.target {
            None => "nothing".into(),
            Some(Target::Folder(e)) => e.backend().root().display().to_string(),
            Some(Target::Dropbox(_)) => match self.dropbox_account(model) {
                Some(a) => format!("Dropbox ({a})"),
                None => "Dropbox".into(),
            },
        }
    }

    /// The devices in the sync root (from their `device.json`).
    pub fn devices(&self) -> Result<Vec<focusflow_sync::format::DeviceInfo>, Error> {
        Ok(match &self.target {
            Some(Target::Folder(e)) => e.devices()?,
            Some(Target::Dropbox(d)) => d.engine.devices()?,
            None => Vec::new(),
        })
    }

    pub fn is_on(&self) -> bool {
        self.target.is_some()
    }

    fn leave(&mut self, model: &mut Model) -> Result<(), Error> {
        match self.target.take() {
            Some(Target::Folder(mut e)) => e.disconnect(model.store_mut(), false)?,
            Some(Target::Dropbox(mut d)) => {
                d.engine.disconnect(model.store_mut(), false)?;
                // The copy belongs to this sign-in; a new one starts afresh.
                let _ = std::fs::remove_dir_all(self.copy_dir());
            }
            None => {}
        }
        let store = model.store();
        store.delete_device_settings(FOLDER_KEY)?;
        store.delete_device_settings(DROPBOX_KEY)?;
        Ok(())
    }

    /// Start syncing with `folder`. The caller runs [`Sync::run`] next, which
    /// may ask for a [`ConnectChoice`].
    pub fn set_folder(&mut self, model: &mut Model, folder: &Path) -> Result<(), Error> {
        self.leave(model)?;
        model
            .store()
            .set_device_setting(FOLDER_KEY, &folder.to_string_lossy())?;
        self.target = Some(self.folder_target(folder));
        Ok(())
    }

    /// Start syncing with Dropbox after signing in, or go on after signing
    /// in again to the same account. `account` names who signed in. The
    /// caller saves the refresh token in the keyring.
    pub fn set_dropbox(
        &mut self,
        model: &mut Model,
        client: Client,
        account: &str,
    ) -> Result<(), Error> {
        // Signing in again to the same account: keep the local copy and what
        // it has not sent yet.
        let same_account = self.dropbox_account(model).as_deref() == Some(account);
        if let Some(Target::Dropbox(d)) = &mut self.target
            && same_account
        {
            d.client = Some(Arc::new(Mutex::new(client)));
            return Ok(());
        }
        self.leave(model)?;
        let store = model.store();
        store.set_device_setting(DROPBOX_KEY, "on")?;
        store.set_device_setting(ACCOUNT_KEY, account)?;
        self.target = Some(self.dropbox_target(Some(client)));
        Ok(())
    }

    /// The keyring handed the sign-in over at start.
    pub fn use_dropbox_token(&mut self, refresh_token: &str) {
        if let Some(Target::Dropbox(d)) = &mut self.target {
            d.client = Some(Arc::new(Mutex::new(Client::new(
                DROPBOX_APP_KEY,
                refresh_token,
            ))));
        }
    }

    /// The Dropbox client, to end the sign-in after stopping.
    pub fn dropbox_client(&self) -> Option<Arc<Mutex<Client>>> {
        match &self.target {
            Some(Target::Dropbox(d)) => d.client.clone(),
            _ => None,
        }
    }

    /// Stop syncing. With `remove_folder`, this device's folder moves to the
    /// sync folder's `history/`.
    pub fn stop(&mut self, model: &mut Model, remove_folder: bool) -> Result<(), Error> {
        if remove_folder && let Some(Target::Folder(e)) = &mut self.target {
            e.disconnect(model.store_mut(), true)?;
        }
        self.leave(model)?;
        model.store().delete_device_settings(ACCOUNT_KEY)?;
        Ok(())
    }

    /// A fresh engine (after the device id changed): the own folder is read
    /// again on the next cycle.
    pub fn restart(&mut self) {
        let files = self.copy_dir().join("files");
        match &mut self.target {
            Some(Target::Folder(e)) => {
                *e = SyncEngine::new(LocalFolder::new(e.backend().root()), self.meta.clone());
            }
            Some(Target::Dropbox(d)) => {
                d.engine = SyncEngine::new(Recorder::new(files), self.meta.clone());
            }
            None => {}
        }
    }

    /// Work for a worker thread, when syncing with Dropbox and signed in.
    pub fn transfer(&self) -> Option<Transfer> {
        let Some(Target::Dropbox(d)) = &self.target else {
            return None;
        };
        Some(Transfer {
            client: d.client.clone()?,
            root: d.engine.backend().root().to_path_buf(),
            state: d.state.clone(),
            state_path: d.state_path.clone(),
        })
    }

    /// Take back what a transfer pulled or pushed.
    pub fn take_back(&mut self, t: Transfer) {
        if let Some(Target::Dropbox(d)) = &mut self.target
            && d.engine.backend().root() == t.root
        {
            d.state = t.state;
        }
    }

    /// One cycle; reloads the model when anything changed. `None` when sync
    /// is off. With Dropbox, this runs on the local copy: pull first, push
    /// after.
    pub fn run(&mut self, model: &mut Model) -> Result<Option<SyncOutcome>, Error> {
        let outcome = match &mut self.target {
            None => return Ok(None),
            Some(Target::Folder(e)) => e.sync(model.store_mut())?,
            Some(Target::Dropbox(d)) => {
                if d.client.is_none() {
                    return Err(Error::SignIn);
                }
                let out = d.engine.sync(model.store_mut());
                d.state.pending.extend(d.engine.backend().take_ops());
                d.save_state()?;
                out?
            }
        };
        after(model, &outcome)?;
        Ok(Some(outcome))
    }

    pub fn connect(
        &mut self,
        model: &mut Model,
        choice: ConnectChoice,
    ) -> Result<Option<SyncOutcome>, Error> {
        let outcome = match &mut self.target {
            None => return Ok(None),
            Some(Target::Folder(e)) => e.connect(model.store_mut(), choice)?,
            Some(Target::Dropbox(d)) => {
                let out = d.engine.connect(model.store_mut(), choice);
                d.state.pending.extend(d.engine.backend().take_ops());
                d.save_state()?;
                out?
            }
        };
        // Use cloud data clears the database, so reload in any case.
        model.reload()?;
        Ok(Some(outcome))
    }
}

fn after(model: &mut Model, outcome: &SyncOutcome) -> Result<(), Error> {
    if let SyncOutcome::Synced(r) = outcome
        && (r.items_changed > 0 || r.repaired > 0 || r.purged > 0)
    {
        model.reload()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Place;
    use chrono::NaiveDate;
    use focusflow_core::views::{Perspective, Toggles};
    use focusflow_store::Store;
    use uuid::Uuid;

    fn model(dev: u128) -> Model {
        let store = Store::open_in_memory(Uuid::from_u128(dev)).unwrap();
        Model::with_today(store, NaiveDate::from_ymd_opt(2026, 12, 18).unwrap()).unwrap()
    }

    fn meta() -> DeviceMeta {
        DeviceMeta {
            name: "test".into(),
            platform: "linux".into(),
            app_version: "0".into(),
        }
    }

    fn inbox(m: &Model) -> Vec<String> {
        m.view(Perspective::Inbox, Toggles::default())
            .rows()
            .map(|r| match r.item {
                focusflow_core::views::Item::Task(id) => m.snap.task(id).unwrap().title.clone(),
                _ => unreachable!(),
            })
            .collect()
    }

    #[test]
    fn signing_in_again_keeps_the_copy_of_the_same_account() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = model(1);
        let mut s = Sync::new(&m, meta(), dir.path()).unwrap();
        let client = || Client::new(DROPBOX_APP_KEY, "token");
        s.set_dropbox(&mut m, client(), "A <a@example.com>")
            .unwrap();
        let marker = s.copy_dir().join("pending-marker");
        std::fs::create_dir_all(s.copy_dir()).unwrap();
        std::fs::write(&marker, "x").unwrap();

        s.set_dropbox(&mut m, client(), "A <a@example.com>")
            .unwrap();
        assert!(marker.exists(), "same account: the copy stays");
        assert!(!s.waiting_for_sign_in());

        s.set_dropbox(&mut m, client(), "B <b@example.com>")
            .unwrap();
        assert!(!marker.exists(), "another account starts afresh");
        assert_eq!(s.dropbox_account(&m).as_deref(), Some("B <b@example.com>"));
    }

    #[test]
    fn two_apps_on_one_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, mut b) = (model(1), model(2));
        let mut sa = Sync::new(&a, meta(), dir.path()).unwrap();
        let mut sb = Sync::new(&b, meta(), dir.path()).unwrap();
        assert!(
            sa.run(&mut a).unwrap().is_none(),
            "off until a folder is set"
        );

        a.add_task("from laptop", Place::Inbox, false).unwrap();
        sa.set_folder(&mut a, dir.path()).unwrap();
        assert!(matches!(
            sa.run(&mut a).unwrap(),
            Some(SyncOutcome::Synced(_))
        ));

        b.add_task("from phone", Place::Inbox, false).unwrap();
        sb.set_folder(&mut b, dir.path()).unwrap();
        assert!(matches!(
            sb.run(&mut b).unwrap(),
            Some(SyncOutcome::NeedsChoice { .. })
        ));
        sb.connect(&mut b, ConnectChoice::Merge).unwrap();
        sa.run(&mut a).unwrap();
        assert_eq!(inbox(&a), inbox(&b));
        assert_eq!(inbox(&a).len(), 2);

        // Tags put on one task on both devices at once: both stay.
        let task = a
            .snap
            .live_tasks()
            .find(|t| t.title == "from laptop")
            .unwrap()
            .id;
        let office = a.add_tag("Office", None).unwrap();
        sa.run(&mut a).unwrap();
        sb.run(&mut b).unwrap();
        a.tag_task(task, office).unwrap();
        let phone = b.add_tag("Phone", None).unwrap();
        b.tag_task(task, phone).unwrap();
        sa.run(&mut a).unwrap();
        sb.run(&mut b).unwrap();
        sa.run(&mut a).unwrap();
        let names = |m: &Model| -> Vec<String> {
            let mut v: Vec<String> = m.tags_of(task).iter().map(|t| t.name.clone()).collect();
            v.sort();
            v
        };
        assert_eq!(names(&a), ["Office", "Phone"]);
        assert_eq!(names(&b), ["Office", "Phone"]);

        // The folder setting survives a restart.
        let again = Sync::new(&a, meta(), dir.path()).unwrap();
        assert_eq!(again.folder().as_deref(), Some(dir.path()));
        sa.stop(&mut a, false).unwrap();
        assert!(
            Sync::new(&a, meta(), dir.path())
                .unwrap()
                .folder()
                .is_none()
        );
    }
}
