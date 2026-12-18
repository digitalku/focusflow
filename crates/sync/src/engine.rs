//! The sync cycle (sync-design §6) and connecting to a sync root (§8).

use std::collections::BTreeMap;
use std::path::PathBuf;

use chrono::Utc;
use focusflow_core::hlc::ClockAhead;
use focusflow_core::ids::new_id;
use focusflow_store::{Kind, Record, Store, StoreError};
use serde_json::Map;
use uuid::Uuid;

use crate::backend::{BackendError, SyncBackend};
use crate::format::{
    self, DEVICE_JSON, DEVICES, DeviceInfo, EntityFile, FORMAT_VERSION, FormatError, HISTORY,
    MANIFEST, Manifest, archive_file, decode_item, encode_item, file_name, is_conflicted_copy,
    kind_of, sha256_hex, to_bytes,
};
use crate::repair::repair;

/// Device setting: the epoch this device joined.
const EPOCH_KEY: &str = "sync.epoch";
/// Device setting prefix: SHA-256 of the last `device.json` merged per device.
const SEEN_PREFIX: &str = "sync.seen.";

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error(transparent)]
    Backend(#[from] BackendError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Format(FormatError),
    #[error("cannot remove this device's own folder that way")]
    OwnDevice,
}

/// What this device says about itself in `device.json`.
#[derive(Debug, Clone)]
pub struct DeviceMeta {
    pub name: String,
    pub platform: String,
    pub app_version: String,
}

/// The user's answer when the sync root already has data (sync-design §8).
#[derive(Debug, Clone)]
pub enum ConnectChoice {
    /// Combine local and remote items (the default).
    Merge,
    /// Back up the local database to `backup_path`, clear it, then take the
    /// remote state.
    UseCloud { backup_path: PathBuf },
    /// Move every device folder to `history/`, start a new epoch, publish the
    /// local state.
    UseLocal,
}

#[derive(Debug)]
pub enum SyncOutcome {
    Synced(SyncReport),
    /// The root holds an epoch this device has not joined: ask the user and
    /// call [`SyncEngine::connect`].
    NeedsChoice {
        epoch: Uuid,
    },
    /// Files from a newer app: nothing was written; keep working locally.
    UpdateRequired {
        file: String,
        found: u64,
    },
}

#[derive(Debug, Default)]
pub struct SyncReport {
    /// Devices whose files were merged this round (may include this one).
    pub merged_devices: Vec<Uuid>,
    /// Devices left for the next round, with the reason.
    pub skipped_devices: Vec<(Uuid, String)>,
    pub items_changed: usize,
    pub repaired: usize,
    pub purged: usize,
    /// Paths written under this device's folder, `device.json` last.
    pub files_written: Vec<String>,
    pub clock_warnings: Vec<ClockAhead>,
    /// Conflicted copies found (and merged, then deleted) in this device's
    /// own folder. Non-empty means two apps share one device id: the app must
    /// generate a new one and warn the user (sync-design §8).
    pub conflicted_copies: Vec<String>,
    /// Items or files that could not be read; they were skipped.
    pub unreadable: Vec<String>,
}

/// Short-circuits a cycle when a file comes from a newer app.
enum Stop {
    Newer { file: String, found: u64 },
    Error(SyncError),
}

impl<E: Into<SyncError>> From<E> for Stop {
    fn from(e: E) -> Self {
        Stop::Error(e.into())
    }
}

fn format_stop(e: FormatError) -> Stop {
    match e {
        FormatError::Newer { file, found } => Stop::Newer { file, found },
        other => Stop::Error(SyncError::Format(other)),
    }
}

pub struct SyncEngine<B> {
    backend: B,
    meta: DeviceMeta,
    /// Whether this device's own folder was already read since start (§6 step 3).
    own_folder_read: bool,
}

impl<B: SyncBackend> SyncEngine<B> {
    pub fn new(backend: B, meta: DeviceMeta) -> Self {
        Self {
            backend,
            meta,
            own_folder_read: false,
        }
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    /// One sync cycle. With an empty root, creates the manifest and joins it.
    pub fn sync(&mut self, store: &mut Store) -> Result<SyncOutcome, SyncError> {
        let manifest = match self.read_manifest() {
            Ok(m) => m,
            Err(Stop::Newer { file, found }) => {
                return Ok(SyncOutcome::UpdateRequired { file, found });
            }
            Err(Stop::Error(e)) => return Err(e),
        };
        let joined = store
            .device_setting(EPOCH_KEY)?
            .and_then(|s| Uuid::try_parse(&s).ok());
        let manifest = match manifest {
            None => self.create_manifest(store)?,
            Some(m) if Some(m.epoch) == joined => m,
            Some(m) => return Ok(SyncOutcome::NeedsChoice { epoch: m.epoch }),
        };
        match self.cycle(store, &manifest) {
            Ok(report) => Ok(SyncOutcome::Synced(report)),
            Err(Stop::Newer { file, found }) => Ok(SyncOutcome::UpdateRequired { file, found }),
            Err(Stop::Error(e)) => Err(e),
        }
    }

    /// Join a sync root that already has data, as the user chose (§8), then sync.
    pub fn connect(
        &mut self,
        store: &mut Store,
        choice: ConnectChoice,
    ) -> Result<SyncOutcome, SyncError> {
        let manifest = match self.read_manifest() {
            Ok(m) => m,
            Err(Stop::Newer { file, found }) => {
                return Ok(SyncOutcome::UpdateRequired { file, found });
            }
            Err(Stop::Error(e)) => return Err(e),
        };
        store.delete_device_settings(SEEN_PREFIX)?;
        let Some(manifest) = manifest else {
            self.create_manifest(store)?;
            return self.sync(store);
        };
        match choice {
            ConnectChoice::Merge => {}
            ConnectChoice::UseCloud { backup_path } => {
                store.backup_to(&backup_path)?;
                store.clear_synced_data()?;
                // Our folder holds the local state we just discarded.
                self.own_folder_read = true;
            }
            ConnectChoice::UseLocal => {
                let stamp = history_stamp("replaced");
                for entry in self.backend.list(DEVICES)?.into_iter().filter(|e| e.is_dir) {
                    self.backend.rename(
                        &format!("{DEVICES}/{}", entry.name),
                        &format!("{HISTORY}/{stamp}/{}", entry.name),
                    )?;
                }
                let fresh = Manifest {
                    epoch: new_id(),
                    created_at: Utc::now(),
                    ..manifest
                };
                self.backend.write(MANIFEST, &to_bytes(&fresh))?;
                store.set_device_setting(EPOCH_KEY, &fresh.epoch.to_string())?;
                self.own_folder_read = true;
                return self.sync(store);
            }
        }
        store.set_device_setting(EPOCH_KEY, &manifest.epoch.to_string())?;
        self.sync(store)
    }

    /// Stop syncing here. With `remove_folder`, this device's folder moves to
    /// `history/` (its items stay in the other devices' folders).
    pub fn disconnect(&mut self, store: &mut Store, remove_folder: bool) -> Result<(), SyncError> {
        if remove_folder {
            let own = store.device_id();
            self.backend.rename(
                &format!("{DEVICES}/{own}"),
                &format!("{HISTORY}/{}/{own}", history_stamp("left")),
            )?;
        }
        store.delete_device_settings(EPOCH_KEY)?;
        store.delete_device_settings(SEEN_PREFIX)?;
        self.own_folder_read = false;
        Ok(())
    }

    /// The devices in the sync root, for the sync settings screen.
    pub fn devices(&self) -> Result<Vec<DeviceInfo>, SyncError> {
        let mut out = Vec::new();
        for entry in self.backend.list(DEVICES)?.into_iter().filter(|e| e.is_dir) {
            let path = format!("{DEVICES}/{}/{DEVICE_JSON}", entry.name);
            if let Some(bytes) = self.backend.read(&path)?
                && let Ok(info) = format::parse::<DeviceInfo>(&path, &bytes)
            {
                out.push(info);
            }
        }
        Ok(out)
    }

    /// Remove another device, e.g. a lost phone: its folder moves to
    /// `history/` (sync-design §8).
    pub fn remove_device(&self, store: &Store, device: Uuid) -> Result<(), SyncError> {
        if device == store.device_id() {
            return Err(SyncError::OwnDevice);
        }
        self.backend.rename(
            &format!("{DEVICES}/{device}"),
            &format!("{HISTORY}/{}/{device}", history_stamp("removed")),
        )?;
        store.delete_device_settings(&format!("{SEEN_PREFIX}{device}"))?;
        Ok(())
    }

    // -----------------------------------------------------------------------

    fn read_manifest(&self) -> Result<Option<Manifest>, Stop> {
        match self.backend.read(MANIFEST)? {
            None => Ok(None),
            Some(bytes) => format::parse(MANIFEST, &bytes)
                .map(Some)
                .map_err(format_stop),
        }
    }

    fn create_manifest(&self, store: &Store) -> Result<Manifest, SyncError> {
        let m = Manifest {
            format_version: FORMAT_VERSION,
            epoch: new_id(),
            created_at: Utc::now(),
            extra: Map::new(),
        };
        self.backend.write(MANIFEST, &to_bytes(&m))?;
        store.set_device_setting(EPOCH_KEY, &m.epoch.to_string())?;
        Ok(m)
    }

    fn cycle(&mut self, store: &mut Store, manifest: &Manifest) -> Result<SyncReport, Stop> {
        let mut report = SyncReport::default();
        let own = store.device_id();

        // 1–5: read and merge every device that changed.
        for entry in self.backend.list(DEVICES)? {
            let Some(device) = entry
                .is_dir
                .then(|| Uuid::try_parse(&entry.name).ok())
                .flatten()
            else {
                continue;
            };
            if device == own && self.own_folder_read {
                continue;
            }
            self.read_device(store, device, manifest, &mut report)?;
        }
        self.merge_conflicted_copies(store, own, &mut report)?;
        self.own_folder_read = true;

        // 6: repair integrity and drop old tombstones.
        report.repaired = repair(store)?;
        report.purged += store.purge()?;

        // 7: publish this device's full state, device.json last.
        self.write_own(store, manifest, &mut report)?;
        Ok(report)
    }

    fn read_device(
        &self,
        store: &mut Store,
        device: Uuid,
        manifest: &Manifest,
        report: &mut SyncReport,
    ) -> Result<(), Stop> {
        let dir = format!("{DEVICES}/{device}");
        let info_path = format!("{dir}/{DEVICE_JSON}");
        let Some(info_bytes) = self.backend.read(&info_path)? else {
            report
                .skipped_devices
                .push((device, "no device.json yet".into()));
            return Ok(());
        };
        let info: DeviceInfo = match format::parse(&info_path, &info_bytes) {
            Ok(i) => i,
            Err(FormatError::Newer { file, found }) => return Err(Stop::Newer { file, found }),
            Err(e) => {
                report.skipped_devices.push((device, e.to_string()));
                return Ok(());
            }
        };
        if info.epoch != manifest.epoch {
            report
                .skipped_devices
                .push((device, "writes an older epoch".into()));
            return Ok(());
        }
        let seen_key = format!("{SEEN_PREFIX}{device}");
        let hash = sha256_hex(&info_bytes);
        if store.device_setting(&seen_key)?.as_deref() == Some(hash.as_str()) {
            return Ok(());
        }

        // Read every listed file; a hash that does not match means the
        // device is still writing: try again next round.
        let mut files = Vec::new();
        for (name, expected) in &info.files {
            let path = format!("{dir}/{name}");
            match self.backend.read(&path)? {
                Some(bytes) if sha256_hex(&bytes) == *expected => files.push((path, bytes)),
                _ => {
                    report
                        .skipped_devices
                        .push((device, format!("{name} does not match device.json yet")));
                    return Ok(());
                }
            }
        }
        let mut records = Vec::new();
        for (path, bytes) in files {
            records.extend(decode_file(&path, &bytes, report).map_err(format_stop)?);
        }
        let merged = store.merge(records)?;
        report.items_changed += merged.changed.len();
        report.purged += merged.purged;
        report.clock_warnings.extend(merged.clock_warnings);
        report.merged_devices.push(device);
        store.set_device_setting(&seen_key, &hash)?;
        Ok(())
    }

    fn merge_conflicted_copies(
        &self,
        store: &mut Store,
        own: Uuid,
        report: &mut SyncReport,
    ) -> Result<(), Stop> {
        let dir = format!("{DEVICES}/{own}");
        let mut found = Vec::new();
        for sub in [dir.clone(), format!("{dir}/{}", format::ARCHIVE_DIR)] {
            for e in self.backend.list(&sub)? {
                if !e.is_dir && is_conflicted_copy(&e.name) {
                    found.push(format!("{sub}/{}", e.name));
                }
            }
        }
        for path in found {
            if let Some(bytes) = self.backend.read(&path)? {
                // Only entity files carry items; a copy of device.json has none.
                if let Ok(records) = decode_file(&path, &bytes, report) {
                    let merged = store.merge(records)?;
                    report.items_changed += merged.changed.len();
                }
            }
            self.backend.delete(&path)?;
            report.conflicted_copies.push(path);
        }
        Ok(())
    }

    fn write_own(
        &self,
        store: &Store,
        manifest: &Manifest,
        report: &mut SyncReport,
    ) -> Result<(), Stop> {
        let own = store.device_id();
        let dir = format!("{DEVICES}/{own}");
        let info_path = format!("{dir}/{DEVICE_JSON}");
        let previous: Option<DeviceInfo> = match self.backend.read(&info_path)? {
            Some(bytes) => match format::parse(&info_path, &bytes) {
                Ok(i) => Some(i),
                Err(FormatError::Newer { file, found }) => return Err(Stop::Newer { file, found }),
                Err(_) => None,
            },
            None => None,
        };

        let files = build_files(store)?;
        let hashes: BTreeMap<String, String> = files
            .iter()
            .map(|(n, b)| (n.clone(), sha256_hex(b)))
            .collect();
        let old_hashes = previous
            .as_ref()
            .map(|p| p.files.clone())
            .unwrap_or_default();

        let mut changed = false;
        for (name, bytes) in &files {
            if old_hashes.get(name) != hashes.get(name) {
                let path = format!("{dir}/{name}");
                self.backend.write(&path, bytes)?;
                report.files_written.push(path);
                changed = true;
            }
        }
        for name in old_hashes.keys().filter(|n| !files.contains_key(*n)) {
            self.backend.delete(&format!("{dir}/{name}"))?;
            changed = true;
        }

        let meta_changed = previous.as_ref().is_none_or(|p| {
            p.epoch != manifest.epoch
                || p.name != self.meta.name
                || p.platform != self.meta.platform
                || p.app_version != self.meta.app_version
                || p.format_version != FORMAT_VERSION
        });
        if changed || meta_changed {
            let info = DeviceInfo {
                format_version: FORMAT_VERSION,
                device_id: own,
                name: self.meta.name.clone(),
                platform: self.meta.platform.clone(),
                app_version: self.meta.app_version.clone(),
                epoch: manifest.epoch,
                last_sync_hlc: store.last_clock(),
                files: hashes,
                extra: previous.map(|p| p.extra).unwrap_or_default(),
            };
            self.backend.write(&info_path, &to_bytes(&info))?;
            report.files_written.push(info_path);
        }
        Ok(())
    }
}

/// This device's entity files: every kind, archived tasks split by year.
fn build_files(store: &Store) -> Result<BTreeMap<String, Vec<u8>>, StoreError> {
    let device = store.device_id();
    let mut grouped: BTreeMap<String, (Kind, Vec<Map<String, serde_json::Value>>)> =
        BTreeMap::new();
    for kind in Kind::ALL {
        grouped
            .entry(file_name(kind).to_owned())
            .or_insert((kind, Vec::new()));
        for rec in store.records(kind)? {
            let name = archive_file(&rec).unwrap_or_else(|| file_name(kind).to_owned());
            grouped
                .entry(name)
                .or_insert((kind, Vec::new()))
                .1
                .push(encode_item(&rec));
        }
    }
    Ok(grouped
        .into_iter()
        .map(|(name, (kind, items))| {
            let file = EntityFile {
                format_version: FORMAT_VERSION,
                device_id: device,
                entity: kind.to_string(),
                items,
            };
            (name, to_bytes(&file))
        })
        .collect())
}

fn decode_file(
    path: &str,
    bytes: &[u8],
    report: &mut SyncReport,
) -> Result<Vec<Record>, FormatError> {
    let file: EntityFile = format::parse(path, bytes)?;
    let Some(kind) = kind_of(&file.entity) else {
        // An entity type from a newer app with the same format version:
        // nothing here can store it.
        report
            .unreadable
            .push(format!("{path}: unknown entity {:?}", file.entity));
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(file.items.len());
    for item in file.items {
        match decode_item(kind, item) {
            Ok(r) => out.push(r),
            Err(e) => report.unreadable.push(format!("{path}: {e}")),
        }
    }
    Ok(out)
}

fn history_stamp(reason: &str) -> String {
    format!("{}-{reason}", Utc::now().format("%Y-%m-%d-%H%M%S"))
}
