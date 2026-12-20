//! Two devices syncing through a fake Dropbox, each with its own local copy.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;

use chrono::Utc;
use focusflow_core::ids::new_id;
use focusflow_core::model::Task;
use focusflow_core::order::OrderKey;
use focusflow_store::Store;
use uuid::Uuid;

use super::*;
use crate::{ConnectChoice, DeviceMeta, SyncEngine, SyncOutcome};

/// An app folder in memory. Every change is logged; a cursor is a position
/// in that log.
#[derive(Default)]
struct Fake {
    files: BTreeMap<String, Vec<u8>>,
    log: Vec<Change>,
    calls: usize,
}

#[derive(Clone, Default)]
struct Shared(Rc<RefCell<Fake>>);

impl Remote for Shared {
    fn list(&mut self, cursor: Option<&str>) -> Result<Option<Page>, DropboxError> {
        let mut f = self.0.borrow_mut();
        f.calls += 1;
        let changes = match cursor {
            None => f
                .files
                .iter()
                .map(|(p, b)| Change::File {
                    path: p.clone(),
                    content_hash: content_hash(b),
                })
                .collect(),
            Some(c) => match c.parse::<usize>() {
                Ok(n) if n <= f.log.len() => f.log[n..].to_vec(),
                _ => return Ok(None),
            },
        };
        Ok(Some(Page {
            changes,
            cursor: f.log.len().to_string(),
            has_more: false,
        }))
    }

    fn download(&mut self, path: &str) -> Result<Option<Vec<u8>>, DropboxError> {
        let mut f = self.0.borrow_mut();
        f.calls += 1;
        Ok(f.files.get(path).cloned())
    }

    fn upload(&mut self, path: &str, bytes: &[u8]) -> Result<(), DropboxError> {
        let mut f = self.0.borrow_mut();
        f.calls += 1;
        f.files.insert(path.into(), bytes.to_vec());
        f.log.push(Change::File {
            path: path.into(),
            content_hash: content_hash(bytes),
        });
        Ok(())
    }

    fn delete(&mut self, path: &str) -> Result<(), DropboxError> {
        let mut f = self.0.borrow_mut();
        f.calls += 1;
        let gone: Vec<String> = f
            .files
            .keys()
            .filter(|k| *k == path || k.starts_with(&format!("{path}/")))
            .cloned()
            .collect();
        for k in gone {
            f.files.remove(&k);
            f.log.push(Change::Deleted { path: k });
        }
        Ok(())
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<(), DropboxError> {
        let mut f = self.0.borrow_mut();
        f.calls += 1;
        let moved: Vec<String> = f
            .files
            .keys()
            .filter(|k| *k == from || k.starts_with(&format!("{from}/")))
            .cloned()
            .collect();
        for k in moved {
            let bytes = f.files.remove(&k).unwrap();
            let new = format!("{to}{}", &k[from.len()..]);
            f.log.push(Change::Deleted { path: k });
            f.log.push(Change::File {
                path: new.clone(),
                content_hash: content_hash(&bytes),
            });
            f.files.insert(new, bytes);
        }
        Ok(())
    }
}

struct Device {
    store: Store,
    engine: SyncEngine<Recorder>,
    root: tempfile::TempDir,
    state: State,
}

impl Device {
    fn new(n: u128) -> Self {
        let root = tempfile::tempdir().unwrap();
        let meta = DeviceMeta {
            name: format!("device-{n}"),
            platform: "linux".into(),
            app_version: "0.1.0".into(),
        };
        Self {
            store: Store::open_in_memory(Uuid::from_u128(n)).unwrap(),
            engine: SyncEngine::new(Recorder::new(root.path()), meta),
            root,
            state: State::default(),
        }
    }

    /// Pull, run the engine on the copy, push: what the app does.
    fn sync(&mut self, remote: &mut Shared) -> SyncOutcome {
        self.round(remote, |e, s| e.sync(s))
    }

    fn connect(&mut self, remote: &mut Shared, choice: ConnectChoice) -> SyncOutcome {
        self.round(remote, |e, s| e.connect(s, choice))
    }

    fn round(
        &mut self,
        remote: &mut Shared,
        run: impl FnOnce(&mut SyncEngine<Recorder>, &mut Store) -> Result<SyncOutcome, crate::SyncError>,
    ) -> SyncOutcome {
        let root = self.root.path().to_path_buf();
        pull(remote, &root, &mut self.state).unwrap();
        let out = run(&mut self.engine, &mut self.store).unwrap();
        self.state.pending.extend(self.engine.backend().take_ops());
        push(remote, &root, &mut self.state, |_| Ok(())).unwrap();
        out
    }

    fn add(&mut self, title: &str) {
        let t = Task::new(new_id(), title, OrderKey::first(), Utc::now());
        self.store.write(&[&t]).unwrap();
    }

    fn titles(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .store
            .load()
            .unwrap()
            .snapshot
            .live_tasks()
            .map(|t| t.title.clone())
            .collect();
        v.sort();
        v
    }

    fn file(&self, path: &str) -> Option<Vec<u8>> {
        fs::read(self.root.path().join(path)).ok()
    }
}

#[test]
fn two_devices_meet_through_dropbox() {
    let mut remote = Shared::default();
    let mut a = Device::new(1);
    let mut b = Device::new(2);

    a.add("from laptop");
    assert!(matches!(a.sync(&mut remote), SyncOutcome::Synced(_)));
    assert!(remote.0.borrow().files.contains_key("manifest.json"));
    assert!(
        remote
            .0
            .borrow()
            .files
            .contains_key(&format!("devices/{}/device.json", Uuid::from_u128(1)))
    );

    b.add("from phone");
    assert!(matches!(
        b.sync(&mut remote),
        SyncOutcome::NeedsChoice { .. }
    ));
    b.connect(&mut remote, ConnectChoice::Merge);
    a.sync(&mut remote);
    assert_eq!(a.titles(), ["from laptop", "from phone"]);
    assert_eq!(b.titles(), a.titles());

    // Nothing changed: a round lists once and sends nothing.
    a.sync(&mut remote);
    let before = remote.0.borrow().calls;
    a.sync(&mut remote);
    assert_eq!(
        remote.0.borrow().calls - before,
        1,
        "one listing, no transfers"
    );
}

#[test]
fn a_change_not_yet_sent_survives_a_pull() {
    let mut remote = Shared::default();
    let mut a = Device::new(1);
    a.sync(&mut remote);
    let path = format!("devices/{}/tasks.json", Uuid::from_u128(1));

    // The engine wrote a newer file, but the push failed: it stays pending.
    LocalFolder::new(a.root.path())
        .write(&path, b"newer")
        .unwrap();
    a.state.pending.push(Op::Write { path: path.clone() });
    // Meanwhile Dropbox still holds the older file, and the copy is listed
    // from scratch: the pending file is neither replaced nor removed.
    a.state.cursor = None;
    pull(&mut remote, a.root.path(), &mut a.state).unwrap();
    assert_eq!(a.file(&path).as_deref(), Some(&b"newer"[..]));
    push(&mut remote, a.root.path(), &mut a.state, |_| Ok(())).unwrap();
    assert_eq!(
        remote.0.borrow().files.get(&path).map(Vec::as_slice),
        Some(&b"newer"[..])
    );
    assert!(a.state.pending.is_empty());
}

#[test]
fn deletes_and_expired_cursors_reach_the_copy() {
    let mut remote = Shared::default();
    remote.upload("devices/x/tasks.json", b"1").unwrap();
    remote.upload("history/old/y.json", b"2").unwrap();
    let root = tempfile::tempdir().unwrap();
    let mut state = State::default();
    assert_eq!(pull(&mut remote, root.path(), &mut state).unwrap(), 1);
    assert!(root.path().join("devices/x/tasks.json").exists());
    assert!(
        !root.path().join("history").exists(),
        "history is not copied"
    );

    remote.delete("devices/x").unwrap();
    pull(&mut remote, root.path(), &mut state).unwrap();
    assert!(!root.path().join("devices/x/tasks.json").exists());

    // A cursor Dropbox no longer knows: everything is listed again, and
    // files Dropbox lacks leave the copy.
    LocalFolder::new(root.path())
        .write("devices/z/tasks.json", b"stale")
        .unwrap();
    state.cursor = Some("999".into());
    remote.upload("manifest.json", b"{}").unwrap();
    pull(&mut remote, root.path(), &mut state).unwrap();
    assert!(!root.path().join("devices/z/tasks.json").exists());
    assert!(root.path().join("manifest.json").exists());
}

#[test]
fn moves_are_sent_in_order_and_repeated_writes_once() {
    let mut remote = Shared::default();
    let root = tempfile::tempdir().unwrap();
    let rec = Recorder::new(root.path());
    rec.write("devices/a/tasks.json", b"1").unwrap();
    rec.write("devices/a/tasks.json", b"2").unwrap();
    rec.write("devices/a/device.json", b"d").unwrap();
    rec.rename("devices/a", "history/now-replaced/a").unwrap();
    let mut state = State {
        cursor: None,
        pending: rec.take_ops(),
    };
    assert_eq!(state.pending.len(), 4);
    let sent = push(&mut remote, root.path(), &mut state, |_| Ok(())).unwrap();
    // The first write is dropped; the second finds its file moved away, and
    // the move then carries nothing on Dropbox: only the local copy moved.
    assert_eq!(sent, 3);
    let f = remote.0.borrow();
    assert!(
        f.files.is_empty(),
        "{:?}",
        f.files.keys().collect::<Vec<_>>()
    );
    assert!(
        root.path()
            .join("history/now-replaced/a/tasks.json")
            .exists()
    );
    drop(f);

    // Saved state reads back.
    let path = root.path().join("state.json");
    let s = State {
        cursor: Some("7".into()),
        pending: vec![Op::Rename {
            from: "a".into(),
            to: "b".into(),
        }],
    };
    s.save(&path).unwrap();
    assert_eq!(State::load(&path), s);
    assert_eq!(
        State::load(Path::new("/nonexistent/state.json")),
        State::default()
    );
}
