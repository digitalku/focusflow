//! FocusFlow sync (docs/sync-design.md): every device writes its full state to
//! its own folder in a shared sync root and merges the other devices' folders
//! field by field.

pub mod backend;
pub mod dropbox;
pub mod engine;
pub mod format;
pub mod mirror;
pub mod repair;

pub use backend::{LocalFolder, SyncBackend};
pub use engine::{ConnectChoice, DeviceMeta, SyncEngine, SyncError, SyncOutcome, SyncReport};

#[cfg(test)]
mod tests;
