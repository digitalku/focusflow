//! Syncing through Dropbox with a local copy of the sync root.
//!
//! The engine needs many small reads, which would be slow and would block
//! over the network. So the app keeps a copy of the app folder on disk:
//! [`pull`] brings it up to date (only what changed, by Dropbox's cursor and
//! content hashes), the engine runs on the copy through a [`Recorder`], which
//! notes every file it writes, deletes or moves, and [`push`] sends those to
//! Dropbox. Pull and push block; the engine itself is fast.
//!
//! What is still to send is kept in [`State`] on disk, so nothing is lost when
//! the app quits or the network drops in between.

use std::cell::RefCell;
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::backend::{BackendResult, Entry, LocalFolder, SyncBackend};
use crate::dropbox::{Change, Client, DropboxError, Page, content_hash};
use crate::format::HISTORY;

/// Remote folders the copy leaves out: nothing in them is read when syncing.
const NOT_COPIED: [&str; 2] = [HISTORY, "attachments"];

#[derive(Debug, thiserror::Error)]
pub enum MirrorError {
    #[error(transparent)]
    Dropbox(#[from] DropboxError),
    #[error("{path}: {source}")]
    Io { path: String, source: io::Error },
}

impl MirrorError {
    fn io(path: &Path) -> impl FnOnce(io::Error) -> MirrorError + '_ {
        move |source| MirrorError::Io {
            path: path.display().to_string(),
            source,
        }
    }
}

/// A change made to the copy that Dropbox does not have yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    Write { path: String },
    Delete { path: String },
    Rename { from: String, to: String },
}

impl Op {
    /// Whether the op changes `path` or something inside it.
    fn touches(&self, path: &str) -> bool {
        let within = |p: &str| path == p || path.starts_with(&format!("{p}/"));
        match self {
            Op::Write { path: p } | Op::Delete { path: p } => within(p),
            Op::Rename { from, to } => within(from) || within(to),
        }
    }
}

/// What a pull resumes from, and what a push still has to send.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub cursor: Option<String>,
    #[serde(default)]
    pub pending: Vec<Op>,
}

impl State {
    pub fn load(path: &Path) -> Self {
        fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<(), MirrorError> {
        let folder = LocalFolder::new(path.parent().unwrap_or(Path::new(".")));
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let bytes = serde_json::to_vec_pretty(self).expect("plain data");
        folder.write(&name, &bytes).map_err(|e| MirrorError::Io {
            path: path.display().to_string(),
            source: io::Error::other(e.to_string()),
        })
    }
}

/// The file calls pull and push need; [`Client`] in the app, a fake in tests.
pub trait Remote {
    fn list(&mut self, cursor: Option<&str>) -> Result<Option<Page>, DropboxError>;
    fn download(&mut self, path: &str) -> Result<Option<Vec<u8>>, DropboxError>;
    fn upload(&mut self, path: &str, bytes: &[u8]) -> Result<(), DropboxError>;
    fn delete(&mut self, path: &str) -> Result<(), DropboxError>;
    fn rename(&mut self, from: &str, to: &str) -> Result<(), DropboxError>;
}

impl Remote for Client {
    fn list(&mut self, cursor: Option<&str>) -> Result<Option<Page>, DropboxError> {
        Client::list(self, cursor)
    }
    fn download(&mut self, path: &str) -> Result<Option<Vec<u8>>, DropboxError> {
        Client::download(self, path)
    }
    fn upload(&mut self, path: &str, bytes: &[u8]) -> Result<(), DropboxError> {
        Client::upload(self, path, bytes)
    }
    fn delete(&mut self, path: &str) -> Result<(), DropboxError> {
        Client::delete(self, path)
    }
    fn rename(&mut self, from: &str, to: &str) -> Result<(), DropboxError> {
        Client::rename(self, from, to)
    }
}

/// The local copy as the engine's backend. Reads go to the copy; changes go
/// to the copy and are noted for [`push`].
#[derive(Debug)]
pub struct Recorder {
    folder: LocalFolder,
    ops: RefCell<Vec<Op>>,
}

impl Recorder {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            folder: LocalFolder::new(root),
            ops: RefCell::default(),
        }
    }

    pub fn root(&self) -> &Path {
        self.folder.root()
    }

    /// The changes noted since the last call.
    pub fn take_ops(&self) -> Vec<Op> {
        self.ops.take()
    }
}

impl SyncBackend for Recorder {
    fn list(&self, dir: &str) -> BackendResult<Vec<Entry>> {
        self.folder.list(dir)
    }

    fn read(&self, path: &str) -> BackendResult<Option<Vec<u8>>> {
        self.folder.read(path)
    }

    fn write(&self, path: &str, bytes: &[u8]) -> BackendResult<()> {
        self.folder.write(path, bytes)?;
        self.ops.borrow_mut().push(Op::Write { path: path.into() });
        Ok(())
    }

    fn delete(&self, path: &str) -> BackendResult<()> {
        self.folder.delete(path)?;
        self.ops.borrow_mut().push(Op::Delete { path: path.into() });
        Ok(())
    }

    fn rename(&self, from: &str, to: &str) -> BackendResult<()> {
        self.folder.rename(from, to)?;
        self.ops.borrow_mut().push(Op::Rename {
            from: from.into(),
            to: to.into(),
        });
        Ok(())
    }
}

fn copied(path: &str) -> bool {
    let first = path.split('/').next().unwrap_or_default().to_lowercase();
    !NOT_COPIED.contains(&first.as_str())
}

/// Bring the copy at `root` up to date with Dropbox. Paths with changes still
/// to push are left alone. Returns how many files were downloaded or removed.
pub fn pull(
    remote: &mut impl Remote,
    root: &Path,
    state: &mut State,
) -> Result<usize, MirrorError> {
    let pending = |path: &str| state.pending.iter().any(|op| op.touches(path));
    let mut changed = 0;
    let mut cursor = state.cursor.clone().filter(|c| !c.is_empty());
    let mut full = cursor.is_none();
    let mut seen: HashSet<String> = HashSet::new();
    let mut page = remote.list(cursor.as_deref())?;
    if page.is_none() {
        // The cursor expired: list everything again.
        full = true;
        page = remote.list(None)?;
    }
    loop {
        let Some(p) = page else {
            return Err(MirrorError::Dropbox(DropboxError::Unexpected(
                "the listing restarted twice".into(),
            )));
        };
        for change in &p.changes {
            match change {
                Change::File {
                    path,
                    content_hash: hash,
                } if copied(path) => {
                    seen.insert(path.to_lowercase());
                    if pending(path) {
                        continue;
                    }
                    let local = root.join(path);
                    let same = fs::read(&local).is_ok_and(|b| content_hash(&b) == *hash);
                    if same {
                        continue;
                    }
                    if let Some(bytes) = remote.download(path)? {
                        write_local(root, path, &bytes)?;
                        changed += 1;
                    }
                }
                Change::Deleted { path } if copied(path) && !pending(path) => {
                    changed += usize::from(remove_local(&root.join(path))?);
                }
                _ => {}
            }
        }
        cursor = Some(p.cursor.clone()).filter(|c| !c.is_empty());
        if !p.has_more {
            break;
        }
        page = remote.list(cursor.as_deref())?;
    }
    if full {
        changed += remove_unseen(root, root, &seen, &pending)?;
    }
    state.cursor = cursor;
    Ok(changed)
}

fn write_local(root: &Path, path: &str, bytes: &[u8]) -> Result<(), MirrorError> {
    LocalFolder::new(root)
        .write(path, bytes)
        .map_err(|e| MirrorError::Io {
            path: path.to_owned(),
            source: io::Error::other(e.to_string()),
        })
}

/// Remove a file or a folder of the copy. `false` when it was not there.
fn remove_local(full: &Path) -> Result<bool, MirrorError> {
    let result = match fs::symlink_metadata(full) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(full),
        Ok(_) => fs::remove_file(full),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => Err(e),
    };
    result.map_err(MirrorError::io(full))?;
    Ok(true)
}

/// After a full listing: drop copied files Dropbox no longer has.
fn remove_unseen(
    root: &Path,
    dir: &Path,
    seen: &HashSet<String>,
    pending: &dyn Fn(&str) -> bool,
) -> Result<usize, MirrorError> {
    let mut n = 0;
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(MirrorError::io(dir)(e)),
    };
    for entry in entries {
        let entry = entry.map_err(MirrorError::io(dir))?;
        let full = entry.path();
        let rel = full
            .strip_prefix(root)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let name = entry.file_name().to_string_lossy().into_owned();
        if !copied(&rel) || name.starts_with(".~") {
            continue;
        }
        if entry.file_type().map_err(MirrorError::io(&full))?.is_dir() {
            n += remove_unseen(root, &full, seen, pending)?;
        } else if !seen.contains(&rel.to_lowercase()) && !pending(&rel) {
            fs::remove_file(&full).map_err(MirrorError::io(&full))?;
            n += 1;
        }
    }
    Ok(n)
}

/// Send what the copy has and Dropbox lacks, oldest first, saving progress
/// with `save` after each step. Returns how many changes were sent.
pub fn push(
    remote: &mut impl Remote,
    root: &Path,
    state: &mut State,
    save: impl Fn(&State) -> Result<(), MirrorError>,
) -> Result<usize, MirrorError> {
    state.pending = coalesce(std::mem::take(&mut state.pending));
    let mut sent = 0;
    while let Some(op) = state.pending.first().cloned() {
        match &op {
            Op::Write { path } => match fs::read(root.join(path)) {
                Ok(bytes) => remote.upload(path, &bytes)?,
                // Gone from the copy since: a later op says what happened.
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(MirrorError::io(&root.join(path))(e)),
            },
            Op::Delete { path } => remote.delete(path)?,
            Op::Rename { from, to } => remote.rename(from, to)?,
        }
        state.pending.remove(0);
        save(state)?;
        sent += 1;
    }
    Ok(sent)
}

/// Drop a write that a later write of the same file makes useless.
fn coalesce(ops: Vec<Op>) -> Vec<Op> {
    let mut out: Vec<Op> = Vec::with_capacity(ops.len());
    for op in ops {
        if let Op::Write { path } = &op
            && let Some(i) = out.iter().rposition(|o| o.touches(path))
            && out[i] == op
        {
            out.remove(i);
        }
        out.push(op);
    }
    out
}

#[cfg(test)]
mod tests;
