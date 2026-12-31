//! Tora's engine: everything that isn't the user interface. It never depends on a UI toolkit; the apps
//! (`src-tauri`, `native-gpui`) call it and show what it reports.

pub mod app;
pub mod data_migration;
pub mod db;
pub mod detection;
pub mod discord;
pub mod events;
pub mod library;
pub mod logging;
pub mod sign_in;
pub mod sync;
pub mod system;
pub mod torrents;
pub mod trackers;
pub mod updates;

/// HTTP user agent for every request Tora makes (trackers, feeds, .torrent downloads, GitHub).
pub const USER_AGENT: &str = concat!("Tora/", env!("CARGO_PKG_VERSION"), " (Anime Library Manager)");
