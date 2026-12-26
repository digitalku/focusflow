//! What every FocusFlow app shares above the store: the model with its edits
//! and undo, and running sync. No UI, so Linux and Android behave the same.

pub mod model;
pub mod sync;
