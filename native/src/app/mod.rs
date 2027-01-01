//! The app around the screens: where its data is, logging, the first run, windows, the shell and its
//! shortcuts.

pub mod activity_cards;
#[cfg(target_os = "macos")]
pub mod alloc;
pub mod crash;
pub mod identity;
pub mod import;
pub mod keymap;
pub mod logger;
pub mod notify;
pub mod shell;
pub mod sidebar;
pub mod single_instance;
pub mod start;
pub mod tray;
pub mod window;
