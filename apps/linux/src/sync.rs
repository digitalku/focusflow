//! The sync target of this device and running a cycle against it. No GTK.

use std::path::{Path, PathBuf};

use focusflow_sync::{ConnectChoice, DeviceMeta, LocalFolder, SyncEngine, SyncError, SyncOutcome};

use crate::model::{Model, ModelError};

/// Device setting: the sync folder.
const FOLDER_KEY: &str = "sync.folder";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Sync(#[from] SyncError),
    #[error(transparent)]
    Model(#[from] ModelError),
    #[error(transparent)]
    Store(#[from] focusflow_store::StoreError),
}

pub struct Sync {
    engine: Option<SyncEngine<LocalFolder>>,
    meta: DeviceMeta,
}

impl Sync {
    pub fn new(model: &Model, meta: DeviceMeta) -> Result<Self, Error> {
        let mut s = Self { engine: None, meta };
        if let Some(folder) = model.store().device_setting(FOLDER_KEY)? {
            s.engine = Some(s.engine_for(Path::new(&folder)));
        }
        Ok(s)
    }

    fn engine_for(&self, folder: &Path) -> SyncEngine<LocalFolder> {
        SyncEngine::new(LocalFolder::new(folder), self.meta.clone())
    }

    pub fn folder(&self) -> Option<PathBuf> {
        self.engine
            .as_ref()
            .map(|e| e.backend().root().to_path_buf())
    }

    /// The devices in the sync folder (from their `device.json`).
    pub fn devices(&self) -> Result<Vec<focusflow_sync::format::DeviceInfo>, Error> {
        match &self.engine {
            Some(e) => Ok(e.devices()?),
            None => Ok(Vec::new()),
        }
    }

    pub fn is_on(&self) -> bool {
        self.engine.is_some()
    }

    /// Start syncing with `folder`. The caller runs [`Sync::run`] next, which
    /// may ask for a [`ConnectChoice`].
    pub fn set_folder(&mut self, model: &mut Model, folder: &Path) -> Result<(), Error> {
        if let Some(mut old) = self.engine.take() {
            old.disconnect(model.store_mut(), false)?;
        }
        model
            .store()
            .set_device_setting(FOLDER_KEY, &folder.to_string_lossy())?;
        self.engine = Some(self.engine_for(folder));
        Ok(())
    }

    /// Stop syncing. With `remove_folder`, this device's folder moves to the
    /// sync folder's `history/`.
    pub fn stop(&mut self, model: &mut Model, remove_folder: bool) -> Result<(), Error> {
        if let Some(mut engine) = self.engine.take() {
            engine.disconnect(model.store_mut(), remove_folder)?;
        }
        model.store().delete_device_settings(FOLDER_KEY)?;
        Ok(())
    }

    /// A fresh engine (after the device id changed): the own folder is read
    /// again on the next cycle.
    pub fn restart(&mut self) {
        if let Some(folder) = self.folder() {
            self.engine = Some(self.engine_for(&folder));
        }
    }

    /// One cycle; reloads the model when anything changed. `None` when sync
    /// is off.
    pub fn run(&mut self, model: &mut Model) -> Result<Option<SyncOutcome>, Error> {
        let Some(engine) = &mut self.engine else {
            return Ok(None);
        };
        let outcome = engine.sync(model.store_mut())?;
        after(model, &outcome)?;
        Ok(Some(outcome))
    }

    pub fn connect(
        &mut self,
        model: &mut Model,
        choice: ConnectChoice,
    ) -> Result<Option<SyncOutcome>, Error> {
        let Some(engine) = &mut self.engine else {
            return Ok(None);
        };
        let outcome = engine.connect(model.store_mut(), choice)?;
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
    fn two_apps_on_one_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, mut b) = (model(1), model(2));
        let mut sa = Sync::new(&a, meta()).unwrap();
        let mut sb = Sync::new(&b, meta()).unwrap();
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
        let again = Sync::new(&a, meta()).unwrap();
        assert_eq!(again.folder().as_deref(), Some(dir.path()));
        sa.stop(&mut a, false).unwrap();
        assert!(Sync::new(&a, meta()).unwrap().folder().is_none());
    }
}
