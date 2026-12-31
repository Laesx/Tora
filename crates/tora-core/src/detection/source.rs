//! Where playback is read from. The countdown, matching and list updates (`app::playback`) only know a
//! [`PlaybackSource`], so another way to see a player is one more source (docs/media-detection.md).

use super::anisthesia::{detect_active_media_player, foreground_process_id, PlayerDefinition};
use super::anitomy::AnitomyElements;

/// A video open in a player.
#[derive(Debug, Clone)]
pub struct PlayingMedia {
    pub player_id: String,
    pub player_name: String,
    pub process_id: u32,
    /// Path of the open file, when the source knows it
    pub file_path: Option<String>,
    /// The player's process, for media without a file path
    pub process_name: String,
    pub window_title: String,
    /// File name, or the title the player shows
    pub media_title: String,
    pub parsed: AnitomyElements,
    /// None when the source can't tell (window and open file detection)
    pub position: Option<PlaybackPosition>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaybackPosition {
    pub seconds: f64,
    pub length_seconds: Option<f64>,
    pub paused: bool,
}

/// The source for this system: Anisthesia, or the experimental one for macOS.
pub fn for_this_system() -> std::sync::Arc<dyn PlaybackSource> {
    #[cfg(target_os = "macos")]
    return std::sync::Arc::new(super::open_files::OpenFilesSource);
    #[cfg(not(target_os = "macos"))]
    std::sync::Arc::new(AnisthesiaSource)
}

/// The players that source knows. A player missing from the settings counts as on.
pub fn known_players() -> Vec<PlayerDefinition> {
    #[cfg(target_os = "macos")]
    return super::open_files::players();
    #[cfg(not(target_os = "macos"))]
    super::anisthesia::default_players()
}

/// Asked every few seconds, on a blocking thread.
pub trait PlaybackSource: Send + Sync {
    /// What an enabled player has open now. The media stays the same while its player is paused.
    fn detect(&self, players: &[PlayerDefinition]) -> Option<PlayingMedia>;

    /// Whether the player's window has the focus, for "only count while the player is in front".
    fn in_front(&self, process_id: u32) -> bool;
}

/// Anisthesia: open files, window titles and UI Automation. Finds nothing outside Windows.
pub struct AnisthesiaSource;

impl PlaybackSource for AnisthesiaSource {
    fn detect(&self, players: &[PlayerDefinition]) -> Option<PlayingMedia> {
        let (player, window, media_title, parsed) = detect_active_media_player(players)?;
        // `exe_path` is the media file for players whose open files can be read, else the process name
        let is_path = window.exe_path.contains(['\\', '/']);
        Some(PlayingMedia {
            player_id: player.id,
            player_name: player.name,
            process_id: window.process_id,
            file_path: is_path.then_some(window.exe_path),
            process_name: window.exe_name,
            window_title: window.window_title,
            media_title,
            parsed,
            position: None,
        })
    }

    fn in_front(&self, process_id: u32) -> bool {
        foreground_process_id() == Some(process_id)
    }
}
