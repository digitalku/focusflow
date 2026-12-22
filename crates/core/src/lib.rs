//! FocusFlow core: the domain model and its rules, independent of any UI or
//! storage. The rules are specified in `docs/domain-model.md`; section numbers
//! in comments refer to that document unless they name `sync-design`.

pub mod compute;
pub mod hlc;
pub mod ids;
pub mod model;
pub mod ops;
pub mod order;
pub mod repeat;
pub mod snapshot;
pub mod views;
pub mod when;

#[cfg(test)]
mod testkit;
