//! Settings, the tracker and its account, the sync state and which library folders are offline.

use std::collections::HashMap;

use gpui::{App, WindowAppearance};
use tora_core::app::TrackerState;
use tora_core::db::storage::StoredAccount;
use tora_core::db::{AppSettings, LibraryFolder};
use tora_core::library::scanner::LibraryStatus;
use tora_core::sync::SyncStatus;
use tora_core::trackers::{TrackerDescriptor, TrackerFeature};

use super::{prefs, run, session_entity, toast, Tone};
use crate::model::dates::DateStyle;
use crate::model::format::plural;
use crate::model::scores::ScoreFormat;
use crate::model::titles::TitleLanguage;
use crate::ui::theme;

#[derive(Default)]
pub struct Session {
    pub settings: AppSettings,
    pub tracker: Option<TrackerState>,
    pub accounts: Vec<StoredAccount>,
    /// Waiting for the browser to finish a sign-in with this tracker
    pub signing_in: Option<String>,
    /// The account being switched to
    pub switching: Option<(String, i64)>,
    pub score_format: ScoreFormat,
    pub syncing: bool,
    /// The user asked for the running pull: its result is always told
    pub sync_asked: bool,
    pub last_synced: Option<i64>,
    /// Folder id → offline since
    pub offline: HashMap<i64, i64>,
    pub folders: Vec<LibraryFolder>,
    system_locale: String,
}

impl Session {
    pub fn dates(&self) -> DateStyle {
        DateStyle::new(&self.settings.date_locale, &self.system_locale, &self.settings.time_format)
    }

    pub fn titles(&self) -> TitleLanguage {
        TitleLanguage::parse(&self.settings.title_language)
    }

    pub fn descriptor(&self) -> Option<&TrackerDescriptor> {
        self.tracker.as_ref().map(|t| &t.tracker)
    }

    /// The active tracker's name, for texts
    pub fn tracker_name(&self) -> String {
        self.descriptor().map_or("the tracker", |t| &t.name).to_string()
    }

    pub fn signed_in(&self) -> bool {
        self.tracker.as_ref().is_some_and(|t| t.account.is_some())
    }

    /// Everything is offered until the tracker is known
    pub fn supports(&self, feature: TrackerFeature) -> bool {
        self.descriptor().is_none_or(|t| t.supports(feature))
    }

    pub fn anime_url(&self, id: i64) -> Option<String> {
        Some(self.descriptor()?.links.anime.replace("{id}", &id.to_string()))
    }

    pub fn user_url(&self) -> Option<String> {
        let state = self.tracker.as_ref()?;
        let account = state.account.as_ref()?;
        let link = &state.tracker.links.user;
        Some(link.replace("{name}", &account.username).replace("{id}", &account.user_id.to_string()))
    }
}

pub fn edit(cx: &mut App, change: impl FnOnce(&mut Session)) {
    session_entity(cx).update(cx, |s, cx| {
        change(s);
        cx.notify();
    });
}

/// The system's regional format; the engine only knows it on Windows.
fn system_locale() -> String {
    let locale = tora_core::system::locale();
    if locale.is_empty() { sys_locale::get_locale().unwrap_or_default() } else { locale }
}

pub fn load(cx: &mut App) {
    edit(cx, |s| s.system_locale = system_locale());
    run(
        cx,
        |core| async move { core.blocking(|db| Ok((db.get_settings()?, db.score_format()?, db.library_status()))).await },
        |result, cx| match result {
            Ok((settings, format, status)) => {
                let recovered = settings.settings_recovered;
                set_settings(settings, cx);
                edit(cx, |s| s.score_format = ScoreFormat::parse(&format));
                set_library_status(status, cx);
                if recovered {
                    toast(cx, Tone::Error, "The settings could not be read: the defaults are in use");
                }
            }
            Err(e) => toast(cx, Tone::Error, format!("The settings could not be loaded: {e}")),
        },
    );
    reload_tracker(cx);
    reload_accounts(cx);
    reload_folders(cx);
    run(
        cx,
        |core| async move { Ok(core.sync.status()) },
        |status: Result<SyncStatus, _>, cx| {
            if let Ok(status) = status {
                edit(cx, |s| {
                    s.syncing |= status.in_progress;
                    s.last_synced = s.last_synced.or(status.last_synced_at);
                });
                if let Some(progress) = status.progress {
                    super::activity::sync_progress(progress, cx);
                }
            }
        },
    );
}

pub fn reload_tracker(cx: &mut App) {
    run(cx, |core| async move { core.tracker_state().await }, |state, cx| match state {
        Ok(state) => edit(cx, |s| s.tracker = Some(state)),
        Err(e) => log::warn!(target: "app", "tracker state: {e}"),
    });
}

pub fn reload_accounts(cx: &mut App) {
    run(cx, |core| async move { core.blocking(|db| db.stored_accounts()).await }, |accounts, cx| {
        if let Ok(accounts) = accounts {
            edit(cx, |s| s.accounts = accounts);
        }
    });
}

pub fn reload_folders(cx: &mut App) {
    run(cx, |core| async move { core.blocking(|db| db.list_library_folders()).await }, |folders, cx| {
        if let Ok(folders) = folders {
            edit(cx, |s| s.folders = folders);
        }
    });
}

pub fn reload_score_format(cx: &mut App) {
    run(cx, |core| async move { core.blocking(|db| db.score_format()).await }, |format, cx| {
        if let Ok(format) = format {
            edit(cx, |s| s.score_format = ScoreFormat::parse(&format));
        }
    });
}

pub fn set_library_status(status: LibraryStatus, cx: &mut App) {
    edit(cx, |s| s.offline = status.offline.iter().map(|o| (o.folder_id, o.since)).collect());
}

/// New settings from the engine or the user: what depends on them follows.
pub fn set_settings(settings: AppSettings, cx: &mut App) {
    edit(cx, |s| s.settings = settings);
    apply_theme(cx);
    super::list_entity(cx).update(cx, |l, cx| l.refresh(cx));
}

/// Changes settings: at once in the interface, then saved.
pub fn change_settings(cx: &mut App, change: impl FnOnce(&mut AppSettings)) {
    let mut settings = super::session(cx).settings.clone();
    change(&mut settings);
    set_settings(settings.clone(), cx);
    run(cx, |core| async move { core.save_settings(settings).await }, |saved, cx| {
        if let Err(e) = saved {
            toast(cx, Tone::Error, format!("The settings could not be saved: {e}"));
        }
    });
}

/// Shows the theme of the settings, or the light one while the system is light and Tora follows it.
pub fn apply_theme(cx: &mut App) {
    let settings = &super::session(cx).settings;
    let (id, accent) = (settings.theme.clone(), theme::parse_hex(&settings.accent_color));
    let p = prefs(cx);
    let light = theme::preset(&p.light_theme).id;
    let appearance: WindowAppearance = cx.window_appearance();
    let system = p.follow_system.then_some(theme::System { appearance, light });
    let preset = theme::effective(&id, system);
    // The accent was picked for the chosen theme: the system's light one keeps its own
    let accent = accent.filter(|_| preset.id == id).unwrap_or(preset.accent);
    theme::apply(preset, accent, cx);
}

// ---------------------------------------------------------------------------------------------------
// Sync and accounts

pub fn sync_now(cx: &mut App) {
    let session = super::session(cx);
    if session.syncing {
        return;
    }
    if !session.signed_in() {
        let name = session.tracker_name();
        return toast(cx, Tone::Info, format!("Sign in to {name} to sync your list"));
    }
    edit(cx, |s| {
        s.syncing = true;
        s.sync_asked = true;
    });
    // Its events bring the changes and the result
    run(cx, |core| async move { core.sync.pull("manual").await.map(|_| ()) }, |_, cx| {
        edit(cx, |s| {
            s.syncing = false;
            s.sync_asked = false;
        })
    });
}

pub fn sign_in(tracker: String, name: String, cx: &mut App) {
    edit(cx, |s| s.signing_in = Some(tracker.clone()));
    run(cx, |core| async move { core.start_sign_in(&tracker).await }, move |started, cx| match started {
        Ok(()) => toast(cx, Tone::Info, format!("Finish signing in to {name} in your browser")),
        Err(e) => {
            edit(cx, |s| s.signing_in = None);
            toast(cx, Tone::Error, format!("Signing in to {name} failed: {e}"));
        }
    });
}

pub fn switch_account(account: &StoredAccount, cx: &mut App) {
    if super::session(cx).switching.is_some() {
        return;
    }
    let (tracker, user_id) = (account.tracker.clone(), account.user_id);
    edit(cx, |s| s.switching = Some((tracker.clone(), user_id)));
    super::list::save_steps(cx);
    // The details save what was typed in them when they close, still in this account
    super::nav::close_drawer(cx);
    cx.defer(move |cx| {
        run(cx, |core| async move { core.switch_account(&tracker, user_id).await }, |switched, cx| {
            edit(cx, |s| s.switching = None);
            if let Err(e) = switched {
                toast(cx, Tone::Error, format!("The account could not be switched: {e}"));
            }
            reload_accounts(cx);
        })
    });
}

pub fn sign_out(cx: &mut App) {
    let name = super::session(cx).tracker_name();
    super::list::save_steps(cx);
    run(cx, |core| async move { core.sync.sign_out().await }, move |outcome, cx| {
        match outcome {
            Ok(outcome) if outcome.unsent > 0 => {
                let changes = plural(outcome.unsent, "change");
                toast(cx, Tone::Info, format!("Signed out of {name}. {changes} will be sent when you sign in again"));
            }
            Ok(_) => toast(cx, Tone::Success, format!("Signed out of {name}")),
            Err(e) => toast(cx, Tone::Error, format!("Signing out failed: {e}")),
        }
        reload_tracker(cx);
        reload_accounts(cx);
    });
}

pub fn remove_account(account: &StoredAccount, cx: &mut App) {
    let owner = tora_core::db::ListOwner::new(&account.tracker, account.user_id);
    let name = account_name(account);
    run(cx, |core| async move { core.blocking(move |db| db.remove_stored_account(&owner)).await }, move |r, cx| {
        match r {
            Ok(_) => toast(cx, Tone::Success, format!("Removed {name} from this computer")),
            Err(e) => toast(cx, Tone::Error, format!("{name} could not be removed: {e}")),
        }
        reload_accounts(cx);
    });
}

pub fn account_name(account: &StoredAccount) -> String {
    account.username.as_ref().map_or_else(|| format!("Account {}", account.user_id), |name| format!("@{name}"))
}

/// Names of trackers for stored accounts of one that isn't active
pub fn tracker_label(id: &str, cx: &App) -> String {
    super::core(cx).trackers.get(id).map_or_else(|| id.to_string(), |t| t.descriptor().name.clone())
}

// ---------------------------------------------------------------------------------------------------
// Library folders

pub fn rescan(cx: &mut App) {
    if super::session(cx).folders.is_empty() {
        let open = |cx: &mut App| super::nav::open_settings(crate::features::settings::LIBRARY, cx);
        return super::toast_with(cx, "There are no library folders to scan yet", "Add one", open);
    }
    super::activity::reveal_scan(cx);
    run(cx, |core| async move { core.scan_library().await }, |_, cx| reload_folders(cx));
}

/// What the app looks at when it starts: new and gone files, not every match again.
pub fn startup_scan(cx: &mut App) {
    run(cx, |core| async move { core.quick_scan_library().await }, |_, cx| reload_folders(cx));
}

/// Adds folders to the library, then reads them.
pub fn add_folders(paths: Vec<String>, cx: &mut App) {
    let work = |core: std::sync::Arc<tora_core::app::AppCore>| async move {
        let mut folders = Vec::new();
        for path in paths {
            folders = core.add_library_folder(path, None).await?;
        }
        Ok(folders)
    };
    run(cx, work, |folders, cx| match folders {
        Ok(folders) => {
            edit(cx, |s| s.folders = folders);
            rescan(cx);
        }
        Err(e) => {
            reload_folders(cx);
            toast(cx, Tone::Error, format!("The folder could not be added: {e}"));
        }
    });
}

pub fn remove_folder(id: i64, cx: &mut App) {
    run(cx, |core| async move { core.remove_library_folder(id).await }, |folders, cx| match folders {
        Ok(folders) => {
            edit(cx, |s| s.folders = folders);
            super::list::load(cx);
        }
        Err(e) => toast(cx, Tone::Error, format!("The folder could not be removed: {e}")),
    });
}

pub fn retry_offline(cx: &mut App) {
    super::core(cx).monitor.retry_now();
    toast(cx, Tone::Info, "Checking the offline folders");
}
