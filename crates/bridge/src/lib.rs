//! FocusFlow for apps not written in Rust. The app sends one JSON command
//! and gets one JSON answer (`{"ok": …}` or `{"error": "…"}`); every rule
//! stays in the shared crates.

mod commands;
mod host;
mod rows;
#[cfg(test)]
mod tests;

#[cfg(target_os = "android")]
mod android;

pub use host::Host;
