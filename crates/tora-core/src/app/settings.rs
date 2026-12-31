//! Settings as the apps change them, with what follows a change. The database keeps them safe
//! (`db::settings`); window, tray and startup behavior belong to the app.

use super::library::ensure_library_folder;
use super::AppCore;
use crate::db::AppSettings;
use crate::events::CoreEvent;
use crate::torrents::remote::{self, Remote, RemoteClient, RemoteClientInfo, RemoteClientInput, TORRENT_REMOTE_KEY};

impl AppCore {
    /// Stores the settings and returns them as stored. A new torrent download folder joins the library.
    pub async fn save_settings(&self, settings: AppSettings) -> Result<AppSettings, String> {
        let monitor = self.monitor.clone();
        self.blocking(move |db| {
            let previous_folder = db.get_settings().map(|s| s.torrent_download_folder).unwrap_or_default();
            db.save_settings(&settings)?;
            let folder = settings.torrent_download_folder.trim();
            if !folder.is_empty() && !folder.eq_ignore_ascii_case(previous_folder.trim()) {
                ensure_library_folder(db, &monitor, folder);
            }
            db.get_settings()
        })
        .await
    }

    /// Turns media detection on or off outside the settings page (tray), and tells the app, so a later
    /// save there doesn't put the old value back.
    pub async fn toggle_detection(&self) -> Result<AppSettings, String> {
        let settings = self
            .blocking(|db| {
                let mut settings = db.get_settings()?;
                // Unreadable stored settings: never overwrite them with defaults from here
                if settings.settings_recovered {
                    return Err("stored settings are unreadable".to_string());
                }
                settings.recognition_enabled = !settings.recognition_enabled;
                db.save_settings(&settings)?;
                db.get_settings()
            })
            .await?;
        log::info!(target: "playback", "detection {}", if settings.recognition_enabled { "on" } else { "off" });
        self.emit(CoreEvent::SettingsChanged(Box::new(settings.clone())));
        Ok(settings)
    }

    /// The remote qBittorrent's connection, as an app may show it (no secrets, the URL's path hidden).
    pub async fn torrent_remote(&self) -> Result<RemoteClientInfo, String> {
        Ok(self.remote_client().await?.info())
    }

    /// Saves the remote qBittorrent's connection; a URL or secret left out keeps the stored one.
    pub async fn save_torrent_remote(&self, input: RemoteClientInput) -> Result<RemoteClientInfo, String> {
        self.blocking(move |db| {
            let mut client: RemoteClient = db.get_config_json(TORRENT_REMOTE_KEY)?.unwrap_or_default();
            client.apply(input);
            db.set_config_json(TORRENT_REMOTE_KEY, &client)?;
            remote::forget_session();
            Ok(client.info())
        })
        .await
    }

    /// Connects to the saved remote qBittorrent: its version, or why it can't be reached.
    pub async fn test_torrent_remote(&self) -> Result<String, String> {
        let remote = Remote::new(&self.remote_client().await?)?;
        let version = remote.version().await?;
        log::info!(target: "torrents", "{}: qBittorrent {}", remote.label(), version);
        Ok(version)
    }

    async fn remote_client(&self) -> Result<RemoteClient, String> {
        self.blocking(|db| Ok(db.get_config_json(TORRENT_REMOTE_KEY)?.unwrap_or_default()))
            .await
    }
}
