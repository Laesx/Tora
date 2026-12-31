//! What is playing and what it does to the list: the player check every [`POLL_INTERVAL`], the match, the
//! countdown and the update. It runs here, not in the interface, so it never depends on a visible window.

use super::AppCore;
use crate::db::AppSettings;
use crate::detection::anisthesia::{DetectedMediaSession, UpdatePolicy};
use crate::detection::source::PlaybackSource;
use crate::discord::{PresenceAnime, PresenceInfo};
use crate::events::CoreEvent;
use crate::sync::{ChangeSource, UserStateChange};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const POLL_INTERVAL: Duration = Duration::from_millis(2500);

pub(super) struct Playback {
    source: Arc<dyn PlaybackSource>,
    /// Shared with the sync service, which mirrors list changes into it
    session: Arc<Mutex<Option<DetectedMediaSession>>>,
    /// The session the app knows about: the last one sent, or returned by a call of its own
    known: Mutex<Option<DetectedMediaSession>>,
    label: Mutex<Option<String>>,
    /// `Database::matcher_generation` at the last match attempt for the active (unmatched) session.
    /// A continuing unmatched session is only re-matched once the matcher data changed since then.
    unmatched_check_generation: AtomicU64,
    /// `recognition_library_only`: the last media found outside the library (player + title) and when it
    /// was checked, so the poll skips the query for it for `IGNORED_MEDIA_RECHECK_SECS`.
    ignored_media: Mutex<Option<(String, i64)>>,
}

impl Playback {
    pub(super) fn new(source: Arc<dyn PlaybackSource>, session: Arc<Mutex<Option<DetectedMediaSession>>>) -> Self {
        Self {
            source,
            session,
            known: Mutex::new(None),
            label: Mutex::new(None),
            unmatched_check_generation: AtomicU64::new(u64::MAX),
            ignored_media: Mutex::new(None),
        }
    }
}

/// A list update decided under the session's lock and executed after it is released.
struct PendingScrobble {
    anime_id: i64,
    episode: u32,
    title: String,
    player: String,
    file: String,
}

impl PendingScrobble {
    /// The session's matched anime and episode (None when unmatched or without an episode number).
    fn of(session: &DetectedMediaSession) -> Option<Self> {
        Some(Self {
            anime_id: session.matched_anime_id?,
            episode: session.parsed.episode_number?,
            title: session
                .matched_anime_title
                .clone()
                .unwrap_or_else(|| session.parsed.anime_title.clone()),
            player: session.player_name.clone(),
            file: session.cleaned_media_title.clone(),
        })
    }
}

fn update_policy(settings: &AppSettings) -> UpdatePolicy {
    UpdatePolicy {
        manual: settings.update_mode == "manual",
        delay_seconds: settings.recognition_delay_seconds,
        wait_for_close: settings.update_wait_for_close,
        require_focus: settings.update_require_focus,
    }
}

/// Whether the app would show both the same way (the countdown ticks from its deadline by itself).
fn looks_the_same(a: &DetectedMediaSession, b: &DetectedMediaSession) -> bool {
    a.cleaned_media_title == b.cleaned_media_title
        && a.player_name == b.player_name
        && a.matched_anime_id == b.matched_anime_id
        && a.matched_current_progress == b.matched_current_progress
        && a.auto_synced == b.auto_synced
        && a.awaiting_confirmation == b.awaiting_confirmation
        && a.waiting_for_close == b.waiting_for_close
        && a.update_due_at == b.update_due_at
        && a.update_remaining_seconds == b.update_remaining_seconds
}

/// "Watching Frieren · Ep 5"
fn now_playing_label(title: &str, episode: Option<u32>) -> String {
    match episode {
        Some(ep) => format!("Watching {} · Ep {}", title, ep),
        None => format!("Watching {}", title),
    }
}

/// The media file of a detected session: Anisthesia reports a file path for players it can read open
/// files from, and only the process name otherwise.
fn media_file_path(executable_path: &str) -> Option<String> {
    executable_path
        .contains(['\\', '/'])
        .then(|| executable_path.to_string())
}

/// How long media found outside the library stays ignored before the poll checks it again (a file
/// that is being downloaded into a library folder gets indexed meanwhile).
const IGNORED_MEDIA_RECHECK_SECS: i64 = 30;

impl AppCore {
    /// The session right now, for an app that starts (or reloads) while something plays.
    pub fn playback_session(&self) -> Option<DetectedMediaSession> {
        self.playback.session.lock().ok().and_then(|s| s.clone())
    }

    /// Forget the session; a file still playing is found again as a new one.
    pub fn dismiss_playback_session(&self) -> Result<(), String> {
        *self.playback.session.lock().map_err(|e| e.to_string())? = None;
        self.returned_session().map(|_| ())
    }

    /// The user said which anime the playing file is: store the title as an alias and match the session.
    pub async fn link_playing_episode(
        &self,
        anime_id: i64,
        alias_title: String,
    ) -> Result<Option<DetectedMediaSession>, String> {
        let entry = self
            .blocking(move |db| db.link_alias_to_anime(anime_id, &alias_title))
            .await?;
        {
            let mut guard = self.playback.session.lock().map_err(|e| e.to_string())?;
            if let Some(session) = guard.as_mut() {
                session.matched_anime_id = Some(entry.id);
                session.matched_anime_title = Some(entry.title_romaji.clone());
                session.matched_cover_image = Some(entry.cover_image.clone());
                session.matched_current_progress = Some(entry.user_progress);
                session.matched_total_episodes = entry.episodes;
                session.restart_countdown(chrono::Utc::now().timestamp());
            }
        }
        self.returned_session()
    }

    /// The session as a call of the app's own gets it: no event follows for it.
    fn returned_session(&self) -> Result<Option<DetectedMediaSession>, String> {
        let current = self.playback.session.lock().map_err(|e| e.to_string())?.clone();
        *self.playback.known.lock().map_err(|e| e.to_string())? = current.clone();
        Ok(current)
    }

    /// Tell the app when the session looks different from the one it knows.
    fn publish_session(&self) {
        let changed = {
            let (Ok(session), Ok(mut known)) = (self.playback.session.lock(), self.playback.known.lock()) else {
                return;
            };
            let same = match (session.as_ref(), known.as_ref()) {
                (Some(a), Some(b)) => looks_the_same(a, b),
                (None, None) => true,
                _ => false,
            };
            if same {
                return;
            }
            known.clone_from(&session);
            session.clone()
        };
        self.emit(CoreEvent::PlaybackChanged(changed.map(Box::new)));
    }

    fn publish_label(&self, label: Option<String>) {
        {
            let Ok(mut last) = self.playback.label.lock() else {
                return;
            };
            if *last == label {
                return;
            }
            last.clone_from(&label);
        }
        self.emit(CoreEvent::NowPlayingLabel(label));
    }

    /// Checks the players every [`POLL_INTERVAL`], one check at a time.
    pub(super) fn spawn_playback_loop(self: &Arc<Self>) {
        let core = self.clone();
        self.rt.spawn(async move {
            let mut tick = tokio::time::interval(POLL_INTERVAL);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            tick.tick().await;
            let mut failing: Option<String> = None;
            loop {
                tick.tick().await;
                let result = core.poll_playback().await;
                if let Err(e) = &result {
                    if failing.as_ref() != Some(e) {
                        log::warn!(target: "playback", "checking the players failed: {}", e);
                    }
                }
                failing = result.err();
            }
        });
    }

    /// One check: detect, match, advance the countdown, then tell the app, Discord and the tray.
    async fn poll_playback(&self) -> Result<(), String> {
        let settings = self.blocking(|db| db.get_settings()).await?;
        let session = self.poll_session(&settings).await;
        if session.is_ok() {
            self.publish_session();
        }

        // Discord and the tray show a matched episode while its player is open; anything else clears them
        let playing = match session.as_ref() {
            Ok(Some(s)) if settings.discord_presence_enabled || settings.tray_icon_enabled => match s.matched_anime_id {
                Some(id) => self
                    .presence_anime_for(id, &settings.title_language)
                    .await
                    .map(|anime| (s, anime)),
                None => None,
            },
            _ => None,
        };
        self.publish_label(
            playing
                .as_ref()
                .map(|(s, anime)| now_playing_label(&anime.title, s.parsed.episode_number)),
        );
        let presence = playing
            .filter(|_| settings.discord_presence_enabled)
            .map(|(s, anime)| PresenceInfo {
                anime,
                episode: s.parsed.episode_number,
                total_episodes: s.matched_total_episodes,
                started_at_unix: s.detected_at_unix,
            });
        self.discord.update(presence);
        session.map(|_| ())
    }

    /// Manual mode's "Update" button.
    pub async fn confirm_playback_update(&self) -> Result<Option<DetectedMediaSession>, String> {
        let pending = {
            let mut guard = self.playback.session.lock().map_err(|e| e.to_string())?;
            let Some(session) = guard.as_mut() else {
                return Ok(None);
            };
            if session.auto_synced {
                return Ok(Some(session.clone()));
            }
            let pending = PendingScrobble::of(session).ok_or("No matched episode to update")?;
            session.auto_synced = true;
            session.awaiting_confirmation = false;
            session.waiting_for_close = false;
            pending
        };
        let file = pending.file.clone();
        if let Err(e) = self.run_scrobble(pending).await {
            // Offer it again
            if let Some(session) = self
                .playback
                .session
                .lock()
                .map_err(|e| e.to_string())?
                .as_mut()
                .filter(|s| s.cleaned_media_title == file)
            {
                session.auto_synced = false;
                session.awaiting_confirmation = true;
            }
            return Err(e);
        }
        self.returned_session()
    }

    /// Record the watch and set the progress through the sync service, unless the list already reached
    /// the episode meanwhile. Returns whether the list was updated. Never call with the session locked.
    async fn run_scrobble(&self, pending: PendingScrobble) -> Result<bool, String> {
        let PendingScrobble { anime_id, episode, title, player, file } = pending;
        let db = self.db.clone();
        // Record the watch as not-yet-scrobbled; the sync service marks it scrobbled once AniList accepts it.
        let history_id = self.rt.spawn_blocking(move || {
            let entry = db.get_anime_entry_by_id(anime_id)?;
            if episode <= entry.user_progress {
                log::debug!(target: "scrobble", "{} episode {} already watched, skipped", title, episode);
                return Ok::<_, String>(None);
            }
            let history = db
                .record_watch_history(Some(anime_id), &title, episode, &player, &file, false)
                .map_err(|e| log::warn!(target: "scrobble", "failed to record watch history: {}", e))
                .ok();
            Ok(Some(history))
        })
        .await
        .map_err(|e| e.to_string())??;
        let Some(history_id) = history_id else {
            return Ok(false);
        };

        // The service derives status (PLANNING -> CURRENT, COMPLETED at total) and dates, writes SQLite,
        // refreshes the session's `matched_current_progress` and pushes to AniList in the background.
        let change = UserStateChange {
            progress: Some(episode),
            ..UserStateChange::new(anime_id, ChangeSource::Scrobble)
        };
        self.sync
            .apply_local_update_with_history(change, history_id)
            .await
            .map_err(|e| format!("failed to update anime {}: {}", anime_id, e))?;
        log::info!(target: "scrobble", "anime {} updated to episode {}", anime_id, episode);
        Ok(true)
    }

    /// A session is over (player closed or another file started): it is gone in every mode. Only an
    /// update held for the player to close still runs ([`CoreEvent::PlaybackScrobbled`]); an
    /// update offered in manual mode is dropped with the session.
    async fn end_session(&self, ended: Option<DetectedMediaSession>) {
        if let Some(s) = &ended {
            log::info!(target: "playback", "session ended: {:?} in {}", s.cleaned_media_title, s.player_name);
        }
        let Some(mut session) = ended.filter(|s| s.waiting_for_close && !s.auto_synced) else {
            return;
        };
        let Some(pending) = PendingScrobble::of(&session) else {
            return;
        };
        match self.run_scrobble(pending).await {
            Ok(true) => {
                session.auto_synced = true;
                session.waiting_for_close = false;
                self.emit(CoreEvent::PlaybackScrobbled(Box::new(session)));
            }
            Ok(false) => {}
            Err(e) => log::warn!(target: "scrobble", "update failed: {}", e),
        }
    }

    /// The matched anime's display data (title in the user's language, cover, link), cached per
    /// (id, language) by `DiscordPresence`. Shared by Discord and the tray tooltip.
    async fn presence_anime_for(&self, anime_id: i64, title_language: &str) -> Option<PresenceAnime> {
        let anime = match self.discord.cached_anime(anime_id, title_language) {
            Some(anime) => anime,
            None => {
                let db = self.db.clone();
                let trackers = self.trackers.clone();
                let lang = title_language.to_string();
                let anime = self.rt.spawn_blocking(move || {
                    let tracker = db
                        .active_tracker_id()
                        .ok()
                        .and_then(|id| trackers.get(&id))
                        .map(|t| t.descriptor());
                    db.get_anime_entry_by_id(anime_id)
                        .ok()
                        .map(|entry| PresenceAnime::from_entry(&entry, &lang, tracker.as_ref()))
                })
                .await
                .ok()??;
                self.discord.cache_anime(anime_id, title_language, anime.clone());
                anime
            }
        };
        Some(anime)
    }

    /// `recognition_library_only`: whether the media a player shows belongs to the library. A miss is
    /// remembered for [`IGNORED_MEDIA_RECHECK_SECS`] and logged once per file.
    async fn is_library_media_cached(
        &self,
        player_name: &str,
        cleaned_title: &str,
        media_path: Option<String>,
        now: i64,
    ) -> Result<bool, String> {
        let key = format!("{}\u{1f}{}", player_name, cleaned_title);
        let known_miss = {
            let ignored = self.playback.ignored_media.lock().map_err(|e| e.to_string())?;
            match ignored.as_ref() {
                Some((k, at)) if *k == key => Some(now - at < IGNORED_MEDIA_RECHECK_SECS),
                _ => None,
            }
        };
        if known_miss == Some(true) {
            return Ok(false);
        }
        let db = self.db.clone();
        let title = cleaned_title.to_string();
        let in_library =
            self.rt.spawn_blocking(move || db.is_library_media(media_path.as_deref(), &title))
                .await
                .map_err(|e| e.to_string())?;
        let mut ignored = self.playback.ignored_media.lock().map_err(|e| e.to_string())?;
        if in_library {
            *ignored = None;
        } else {
            if known_miss.is_none() {
                log::info!(
                    target: "playback",
                    "ignored (not in the library): {:?} in {}",
                    cleaned_title,
                    player_name
                );
            }
            *ignored = Some((key, now));
        }
        Ok(in_library)
    }

    async fn poll_session(&self, settings: &AppSettings) -> Result<Option<DetectedMediaSession>, String> {
        if !settings.recognition_enabled {
            let mut active = self.playback.session.lock().map_err(|e| e.to_string())?;
            *active = None;
            return Ok(None);
        }

        let now = chrono::Utc::now().timestamp();
        let players = settings.players.clone();
        let policy = update_policy(settings);
        let check_focus = policy.require_focus && !policy.manual;

        let source = self.playback.source.clone();
        let (detected, foreground_pid) = self.rt.spawn_blocking(move || {
            let media = source.detect(&players);
            let foreground = if check_focus { source.foreground_process() } else { None };
            (media, foreground)
        })
        .await
        .map_err(|e| e.to_string())?;

        let Some(media) = detected else {
            let ended = self.playback.session.lock().map_err(|e| e.to_string())?.take();
            self.end_session(ended).await;
            return Ok(None);
        };

        let is_same_session = |s: &DetectedMediaSession| {
            s.cleaned_media_title == media.media_title && s.player_name == media.player_name
        };

        // Snapshot the continuing session (if any), or take the one this file replaces.
        // DB work happens without holding the lock.
        let (continuing, replaced) = {
            let mut guard = self.playback.session.lock().map_err(|e| e.to_string())?;
            match guard.as_ref().filter(|s| is_same_session(s)) {
                Some(s) => (
                    Some((s.matched_anime_id, s.parsed.clone(), media_file_path(&s.executable_path))),
                    None,
                ),
                None => (None, guard.take()),
            }
        };

        let Some((snapshot_matched_id, mut session_parsed, session_media_path)) = continuing else {
            // New playback session detected; the previous one may still owe its held update
            self.end_session(replaced).await;

            // A file on a share comes as `\\server\share\…`: the library has it under its drive letter
            let media_path = match media.file_path {
                Some(path) if path.starts_with(r"\\") => {
                    let db = self.db.clone();
                    let path = self
                        .rt
                        .spawn_blocking(move || db.library_path_form(&path))
                        .await
                        .map_err(|e| e.to_string())?;
                    Some(path)
                }
                path => path,
            };
            let executable_path = media_path.clone().unwrap_or(media.process_name);
            if settings.recognition_library_only
                && !self.is_library_media_cached(&media.player_name, &media.media_title, media_path.clone(), now)
                    .await?
            {
                return Ok(None);
            }

            let db = self.db.clone();
            let parsed = media.parsed;
            let (parsed, matched, generation) = self.rt.spawn_blocking(move || {
                let mut parsed = parsed;
                // Read before matching: a change that lands meanwhile triggers one more attempt later.
                let generation = db.matcher_generation();
                let matched = db.match_playback(&mut parsed, media_path.as_deref());
                (parsed, matched, generation)
            })
            .await
            .map_err(|e| e.to_string())?;
            self.playback
                .unmatched_check_generation
                .store(generation, Ordering::SeqCst);
            let (
                matched_anime_id,
                matched_anime_title,
                matched_cover_image,
                matched_current_progress,
                matched_total_episodes,
            ) = match matched {
                Some((id, title, cover, prog, total)) => {
                    (Some(id), Some(title), Some(cover), Some(prog), total)
                }
                None => (None, None, None, None, None),
            };

            let mut new_session = DetectedMediaSession {
                player_id: media.player_id,
                player_name: media.player_name,
                process_id: media.process_id,
                executable_path,
                raw_window_title: media.window_title,
                cleaned_media_title: media.media_title,
                parsed,
                matched_anime_id,
                matched_anime_title,
                matched_cover_image,
                matched_current_progress,
                matched_total_episodes,
                detected_at_unix: now,
                auto_synced: false,
                update_due_at: None,
                update_remaining_seconds: None,
                awaiting_confirmation: false,
                waiting_for_close: false,
            };
            // Start the countdown now (or, in manual mode, offer the update right away)
            if new_session.matched_anime_id.is_some() {
                let focused = foreground_pid == Some(new_session.process_id);
                new_session.advance_update(&policy, focused, now);
            }

            match new_session.matched_anime_id {
                Some(id) => log::info!(
                    target: "playback",
                    "session started: {:?} in {} -> anime {} episode {:?}",
                    new_session.cleaned_media_title,
                    new_session.player_name,
                    id,
                    new_session.parsed.episode_number
                ),
                None => log::info!(
                    target: "playback",
                    "session started: {:?} in {} -> no match (title {:?})",
                    new_session.cleaned_media_title,
                    new_session.player_name,
                    new_session.parsed.anime_title
                ),
            }
            *self.playback.session.lock().map_err(|e| e.to_string())? = Some(new_session.clone());
            return Ok(Some(new_session));
        };

        // Same session continuing: re-check an unmatched session (the user may have just added the anime or
        // bound an alias) and load the matched entry's current progress, off the async worker.
        // Only re-run matching when the matcher data (entries / aliases) changed since the last attempt.
        let db = self.db.clone();
        let last_checked_generation = self.playback.unmatched_check_generation.load(Ordering::SeqCst);
        let (rematch, entry, checked_generation) = self.rt.spawn_blocking(move || {
            let generation = db.matcher_generation();
            let mut checked_generation = None;
            let rematch = if snapshot_matched_id.is_none() && generation != last_checked_generation {
                checked_generation = Some(generation);
                db.match_playback(&mut session_parsed, session_media_path.as_deref())
                    .map(|m| (m, session_parsed))
            } else {
                None
            };
            let aid = snapshot_matched_id.or_else(|| rematch.as_ref().map(|(m, _)| m.0));
            let entry = aid.and_then(|id| db.get_anime_entry_by_id(id).ok());
            (rematch, entry, checked_generation)
        })
        .await
        .map_err(|e| e.to_string())?;

        // Under the lock: update countdown state and only DECIDE whether to scrobble.
        let mut scrobble: Option<PendingScrobble> = None;
        let session_now = {
            let mut guard = self.playback.session.lock().map_err(|e| e.to_string())?;
            let Some(existing) = guard.as_mut().filter(|s| is_same_session(s)) else {
                // The session changed while we were querying; report whatever is current.
                return Ok(guard.clone());
            };
            if let Some(generation) = checked_generation {
                self.playback
                    .unmatched_check_generation
                    .store(generation, Ordering::SeqCst);
            }

            if existing.matched_anime_id.is_none() {
                if let Some(((id, title, cover, prog, total), new_parsed)) = rematch {
                    existing.parsed = new_parsed;
                    existing.matched_anime_id = Some(id);
                    existing.matched_anime_title = Some(title);
                    existing.matched_cover_image = Some(cover);
                    existing.matched_current_progress = Some(prog);
                    existing.matched_total_episodes = total;
                    existing.restart_countdown(now);
                    log::info!(target: "playback", "{:?} now matches anime {}", existing.cleaned_media_title, id);
                }
            }

            if let Some(aid) = existing.matched_anime_id {
                // Ignore the loaded entry if the match changed concurrently (e.g. linked meanwhile).
                let entry = entry.filter(|e| e.id == aid);
                if let Some(entry) = entry.as_ref() {
                    existing.matched_current_progress = Some(entry.user_progress);
                    existing.matched_total_episodes = entry.episodes;
                }

                // Already-seen episodes (detected <= progress) never count down. In auto mode the update
                // is due once the delay passed (held instead while waiting for the player to close);
                // manual mode only offers it.
                let focused = foreground_pid == Some(existing.process_id);
                let due = existing.advance_update(&policy, focused, now);
                if due && entry.is_some() {
                    existing.auto_synced = true;
                    scrobble = PendingScrobble::of(existing);
                }
            } else {
                // Unmatched media never counts down or updates
                let detected_at = existing.detected_at_unix;
                existing.restart_countdown(detected_at);
            }

            existing.clone()
        }; // the session is unlocked here: never held across an `.await`.

        let Some(pending) = scrobble else {
            return Ok(Some(session_now));
        };
        if let Err(e) = self.run_scrobble(pending).await {
            log::warn!(target: "scrobble", "update failed: {}", e);
        }

        let current = self.playback.session.lock().map_err(|e| e.to_string())?.clone();
        Ok(current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::CoreConfig;
    use crate::detection::anisthesia::PlayerDefinition;
    use crate::detection::anitomy::parse_filename;
    use crate::detection::source::PlayingMedia;

    /// A player showing whatever the test puts in it.
    #[derive(Default)]
    struct FakePlayer(Mutex<Option<String>>);

    impl PlaybackSource for FakePlayer {
        fn detect(&self, _players: &[PlayerDefinition]) -> Option<PlayingMedia> {
            let file = self.0.lock().unwrap().clone()?;
            Some(PlayingMedia {
                player_id: "fake".into(),
                player_name: "Fake Player".into(),
                process_id: 1,
                file_path: None,
                process_name: "fake".into(),
                window_title: file.clone(),
                parsed: parse_filename(&file),
                media_title: file,
                position: None,
            })
        }

        fn foreground_process(&self) -> Option<u32> {
            None
        }
    }

    struct Setup {
        core: Arc<AppCore>,
        player: Arc<FakePlayer>,
        events: Arc<Mutex<Vec<CoreEvent>>>,
        dir: std::path::PathBuf,
    }

    impl Setup {
        /// An engine without its background work, with "Alpha" (12 episodes, 3 watched) on the list.
        fn new(name: &str, change: impl FnOnce(&mut AppSettings)) -> Self {
            let dir = std::env::temp_dir().join(format!("tora-playback-{}-{}", name, std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let events: Arc<Mutex<Vec<CoreEvent>>> = Arc::default();
            let sink = events.clone();
            let player = Arc::new(FakePlayer::default());
            let core = AppCore::open(
                CoreConfig { data_dir: dir.clone(), log_dir: dir.join("logs") },
                tokio::runtime::Handle::current(),
                Arc::new(move |event| sink.lock().unwrap().push(event)),
                player.clone(),
            )
            .unwrap();
            // Never the Discord of whoever runs the tests
            let mut settings = AppSettings {
                discord_presence_enabled: false,
                recognition_delay_seconds: 0,
                ..Default::default()
            };
            change(&mut settings);
            core.db.save_settings(&settings).unwrap();
            let entry = crate::db::AnimeEntry {
                user_status: "CURRENT".into(),
                user_progress: 3,
                ..crate::db::test_entry(1, "Alpha")
            };
            core.db.upsert_anime_entry(&entry).unwrap();
            Self { core, player, events, dir }
        }

        fn play(&self, file: Option<&str>) {
            *self.player.0.lock().unwrap() = file.map(String::from);
        }

        /// One check; the names of the playback events it sent.
        async fn poll(&self) -> Vec<&'static str> {
            self.events.lock().unwrap().clear();
            self.core.poll_playback().await.unwrap();
            let events = self.events.lock().unwrap();
            events.iter().map(CoreEvent::name).filter(|n| n.contains("play")).collect()
        }

        fn progress(&self) -> u32 {
            self.core.db.get_anime_entry_by_id(1).unwrap().user_progress
        }
    }

    impl Drop for Setup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_episode_is_found_updated_and_ends() {
        let t = Setup::new("auto", |_| {});
        assert!(t.poll().await.is_empty(), "nothing plays, nothing to tell");

        t.play(Some("[Group] Alpha - 04.mkv"));
        assert_eq!(t.poll().await, ["playback-changed", "now-playing-label"]);
        let session = t.core.playback_session().unwrap();
        assert_eq!((session.matched_anime_id, session.parsed.episode_number), (Some(1), Some(4)));
        assert_eq!(t.core.playback.label.lock().unwrap().as_deref(), Some("Watching Alpha · Ep 4"));
        assert_eq!(t.progress(), 3);

        // The delay (0 s here) is over: updated once, then silence
        assert_eq!(t.poll().await, ["playback-changed"]);
        assert_eq!(t.progress(), 4);
        assert!(t.core.playback_session().unwrap().auto_synced);
        // (the next check still clears the finished countdown)
        t.poll().await;
        assert!(t.poll().await.is_empty());

        t.play(None);
        assert_eq!(t.poll().await, ["playback-changed", "now-playing-label"]);
        assert!(t.core.playback_session().is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_held_update_runs_when_the_player_closes() {
        let t = Setup::new("held", |s| s.update_wait_for_close = true);
        t.play(Some("[Group] Alpha - 04.mkv"));
        t.poll().await;
        t.poll().await;
        assert!(t.core.playback_session().unwrap().waiting_for_close);
        assert_eq!(t.progress(), 3);
        t.play(None);
        assert_eq!(t.poll().await, ["playback-scrobbled", "playback-changed", "now-playing-label"]);
        assert_eq!(t.progress(), 4);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_apps_own_changes_send_no_event_and_a_dismissed_file_comes_back() {
        let t = Setup::new("own", |s| s.update_mode = "manual".into());
        t.play(Some("[Group] Alpha - 04.mkv"));
        t.poll().await;
        assert!(t.core.playback_session().unwrap().awaiting_confirmation);

        assert!(t.core.confirm_playback_update().await.unwrap().unwrap().auto_synced);
        assert_eq!(t.progress(), 4);
        assert!(t.poll().await.is_empty());

        t.core.dismiss_playback_session().unwrap();
        assert!(t.core.playback_session().is_none());
        assert_eq!(t.poll().await, ["playback-changed"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_linked_file_is_matched_and_off_means_nothing_plays() {
        let t = Setup::new("link", |s| s.recognition_delay_seconds = 600);
        t.play(Some("[Group] Some Other Name - 04.mkv"));
        assert_eq!(t.poll().await, ["playback-changed"]);
        assert_eq!(t.core.playback_session().unwrap().matched_anime_id, None);
        let title = t.core.playback_session().unwrap().parsed.anime_title;
        let linked = t.core.link_playing_episode(1, title).await.unwrap().unwrap();
        assert_eq!(linked.matched_anime_id, Some(1));
        // The countdown starts with the next check
        assert_eq!(t.poll().await, ["playback-changed", "now-playing-label"]);

        t.core.toggle_detection().await.unwrap();
        assert_eq!(t.events.lock().unwrap().last().unwrap().name(), "settings-changed");
        assert_eq!(t.poll().await, ["playback-changed", "now-playing-label"]);
        assert!(t.core.playback_session().is_none());
    }
}
