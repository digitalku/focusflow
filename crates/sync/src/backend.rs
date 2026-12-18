//! Where sync files live (sync-design §2). The engine only lists, reads,
//! writes, deletes and renames; every backend keeps the same layout.

use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    #[error("{path}: {source}")]
    Io { path: String, source: io::Error },
    #[error("invalid path {0:?}")]
    InvalidPath(String),
}

pub type BackendResult<T> = Result<T, BackendError>;

/// Paths are relative to the sync root and use `/`.
pub trait SyncBackend {
    /// Entries directly inside `dir`. A missing directory lists as empty.
    fn list(&self, dir: &str) -> BackendResult<Vec<Entry>>;
    /// The file's bytes, or `None` if it does not exist.
    fn read(&self, path: &str) -> BackendResult<Option<Vec<u8>>>;
    /// Replace the file atomically, creating parent directories.
    fn write(&self, path: &str, bytes: &[u8]) -> BackendResult<()>;
    /// Remove a file. A missing file is not an error.
    fn delete(&self, path: &str) -> BackendResult<()>;
    /// Move a file or directory, creating the target's parent directories.
    fn rename(&self, from: &str, to: &str) -> BackendResult<()>;
}

/// A folder on this machine, e.g. `~/Dropbox/Apps/DigitalkuFocusFlow`, synced
/// by another tool (Dropbox client, Syncthing, Nextcloud).
#[derive(Debug, Clone)]
pub struct LocalFolder {
    root: PathBuf,
}

impl LocalFolder {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn resolve(&self, path: &str) -> BackendResult<PathBuf> {
        let rel = Path::new(path);
        let safe = rel.components().all(|c| matches!(c, Component::Normal(_)));
        if !safe && !path.is_empty() {
            return Err(BackendError::InvalidPath(path.to_owned()));
        }
        Ok(self.root.join(rel))
    }
}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> BackendError + '_ {
    move |source| BackendError::Io {
        path: path.display().to_string(),
        source,
    }
}

impl SyncBackend for LocalFolder {
    fn list(&self, dir: &str) -> BackendResult<Vec<Entry>> {
        let full = self.resolve(dir)?;
        let iter = match fs::read_dir(&full) {
            Ok(it) => it,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io_err(&full)(e)),
        };
        let mut out = Vec::new();
        for entry in iter {
            let entry = entry.map_err(io_err(&full))?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let is_dir = entry.file_type().map_err(io_err(&full))?.is_dir();
            out.push(Entry { name, is_dir });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    fn read(&self, path: &str) -> BackendResult<Option<Vec<u8>>> {
        let full = self.resolve(path)?;
        match fs::read(&full) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io_err(&full)(e)),
        }
    }

    /// Writes `.~<name>.tmp` next to the target, then renames it over the
    /// target, so readers never see a half-written file.
    fn write(&self, path: &str, bytes: &[u8]) -> BackendResult<()> {
        let full = self.resolve(path)?;
        let (Some(parent), Some(name)) = (full.parent(), full.file_name()) else {
            return Err(BackendError::InvalidPath(path.to_owned()));
        };
        fs::create_dir_all(parent).map_err(io_err(parent))?;
        let tmp = parent.join(format!(".~{}.tmp", name.to_string_lossy()));
        let result = (|| {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(bytes)?;
            f.sync_all()?;
            fs::rename(&tmp, &full)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result.map_err(io_err(&full))
    }

    fn delete(&self, path: &str) -> BackendResult<()> {
        let full = self.resolve(path)?;
        match fs::remove_file(&full) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io_err(&full)(e)),
        }
    }

    fn rename(&self, from: &str, to: &str) -> BackendResult<()> {
        let src = self.resolve(from)?;
        let dst = self.resolve(to)?;
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).map_err(io_err(parent))?;
        }
        fs::rename(&src, &dst).map_err(io_err(&src))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_folder_basics() {
        let dir = tempfile::tempdir().unwrap();
        let b = LocalFolder::new(dir.path());
        assert_eq!(b.read("devices/x/tasks.json").unwrap(), None);
        assert!(b.list("devices").unwrap().is_empty());

        b.write("devices/x/tasks.json", b"[1]").unwrap();
        b.write("devices/x/tasks.json", b"[2]").unwrap();
        assert_eq!(
            b.read("devices/x/tasks.json").unwrap().as_deref(),
            Some(&b"[2]"[..])
        );
        let names: Vec<_> = b
            .list("devices/x")
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, vec!["tasks.json"], "no temp file left behind");
        assert!(b.list("devices").unwrap()[0].is_dir);

        b.rename("devices/x", "history/2026-12-18-090000-removed/x")
            .unwrap();
        assert!(b.list("devices").unwrap().is_empty());
        assert!(
            b.read("history/2026-12-18-090000-removed/x/tasks.json")
                .unwrap()
                .is_some()
        );

        b.delete("history/2026-12-18-090000-removed/x/tasks.json")
            .unwrap();
        b.delete("history/2026-12-18-090000-removed/x/tasks.json")
            .unwrap();
        for bad in ["../escape", "/etc/passwd", "a/../../b"] {
            assert!(
                matches!(b.read(bad), Err(BackendError::InvalidPath(_))),
                "{bad}"
            );
        }
    }
}
