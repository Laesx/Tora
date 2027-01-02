//! What this device remembers about the interface, in `ui.json` next to the databases. What the engine or
//! the other app also uses (theme, title language, …) is in `AppSettings` instead.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{App, Context, Task};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::model::columns::Columns;
use crate::model::filters::SmartList;
use crate::model::navigation::Location;
use crate::model::schedule::SchedulePrefs;
use crate::model::season_list::SeasonPrefs;
use crate::model::watchlist::SortPrefs;
use crate::ui::scale;

const FILE: &str = "ui.json";
/// Dragging a slider or the window saves once it stops
const SAVE_AFTER: Duration = Duration::from_millis(500);

/// Poster sizes: the widest a card gets, in pixels
pub const POSTER_MIN: f32 = 130.;
pub const POSTER_MAX: f32 = 340.;
pub const POSTER_DEFAULT: f32 = 220.;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowPlace {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub maximized: bool,
    #[serde(default)]
    pub fullscreen: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Data {
    pub window: Option<WindowPlace>,
    /// Follow the system: this theme while it is light, the chosen one while it is dark
    pub follow_system: bool,
    pub light_theme: String,
    /// Start where Tora was closed
    pub reopen: bool,
    pub location: Location,
    pub sort: SortPrefs,
    pub columns: Columns,
    pub poster: f32,
    /// How large everything is, in percent
    pub zoom: u16,
    pub smart_lists: Vec<SmartList>,
    /// The drawer is a panel next to the list instead of a sheet over it (wide windows)
    pub drawer_docked: bool,
    /// Shortcuts the user changed: action → keystroke (empty: none)
    pub keys: BTreeMap<String, String>,
    /// Anime opened from the palette, newest first
    pub recent: Vec<i64>,
    /// Commands run from it, newest first
    pub recent_commands: Vec<String>,
    /// Sections of the anime page the user opened or closed
    pub sections: BTreeMap<String, bool>,
    /// The voice actors shown on it
    pub voice_language: String,
    /// People who come first under Following
    pub pinned_users: Vec<i64>,
    pub saga_order: crate::features::saga::Order,
    /// Formats left out of the saga
    pub saga_hidden: Vec<String>,
    /// Tell when the next episode of an anime being watched is on disk
    pub notify_episodes: bool,
    /// The custom list Continue watching is narrowed to
    pub continue_list: Option<String>,
    pub seasons: SeasonPrefs,
    pub schedule: SchedulePrefs,
    /// The stats count activity imported from the tracker too
    pub stats_import: bool,
    /// Files on this computer: folders, what is on disk, playing them
    pub library: bool,
    /// The tab with releases, and the searches from an anime
    pub torrents: bool,
}

impl Default for Data {
    fn default() -> Self {
        Self {
            window: None,
            follow_system: false,
            light_theme: "taiga-classic".into(),
            reopen: true,
            location: Location::default(),
            sort: SortPrefs::default(),
            columns: Columns::default(),
            poster: POSTER_DEFAULT,
            zoom: scale::DEFAULT,
            smart_lists: Vec::new(),
            drawer_docked: false,
            keys: BTreeMap::new(),
            recent: Vec::new(),
            recent_commands: Vec::new(),
            sections: BTreeMap::new(),
            voice_language: "Japanese".into(),
            pinned_users: Vec::new(),
            saga_order: Default::default(),
            saga_hidden: Vec::new(),
            notify_episodes: true,
            continue_list: None,
            seasons: SeasonPrefs::default(),
            schedule: SchedulePrefs::default(),
            stats_import: false,
            library: true,
            torrents: true,
        }
    }
}

/// Stored fields over the defaults, one by one: one that can't be read only loses itself.
fn parse(text: &str) -> Data {
    let mut data = Data::default();
    let Ok(Value::Object(stored)) = serde_json::from_str::<Value>(text) else { return data };
    let Ok(Value::Object(mut fields)) = serde_json::to_value(&data) else { return data };
    for (key, value) in stored {
        let before = fields.insert(key.clone(), value);
        match serde_json::from_value::<Data>(Value::Object(fields.clone())) {
            Ok(read) => data = read,
            Err(e) => {
                log::warn!(target: "settings", "interface preference `{key}` can't be read: {e}");
                restore(&mut fields, key, before);
            }
        }
    }
    data.poster = data.poster.clamp(POSTER_MIN, POSTER_MAX);
    data.zoom = data.zoom.clamp(scale::MIN, scale::MAX);
    data
}

fn restore(fields: &mut Map<String, Value>, key: String, before: Option<Value>) {
    match before {
        Some(value) => fields.insert(key, value),
        None => fields.remove(&key),
    };
}

pub struct Prefs {
    path: PathBuf,
    data: Data,
    saved: Data,
    save: Option<Task<()>>,
}

impl std::ops::Deref for Prefs {
    type Target = Data;

    fn deref(&self) -> &Data {
        &self.data
    }
}

impl Prefs {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join(FILE);
        let data = fs::read_to_string(&path).map(|text| parse(&text)).unwrap_or_default();
        Self { path, saved: data.clone(), data, save: None }
    }

    fn write(&mut self) {
        self.save = None;
        if self.saved == self.data {
            return;
        }
        let temp = self.path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(&self.data).unwrap_or_default();
        match fs::write(&temp, text).and_then(|()| fs::rename(&temp, &self.path)) {
            Ok(()) => self.saved = self.data.clone(),
            Err(e) => log::warn!(target: "settings", "{}: {e}", self.path.display()),
        }
    }

    fn change(&mut self, edit: impl FnOnce(&mut Data), cx: &mut Context<Self>) {
        edit(&mut self.data);
        self.save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = this.update(cx, |this, _| this.write());
        }));
    }
}

pub fn edit(cx: &mut App, edit: impl FnOnce(&mut Data)) {
    super::prefs_entity(cx).update(cx, |p, cx| {
        p.change(edit, cx);
        cx.notify();
    });
}

/// Remembers something no view shows (the window's place, the page): nothing is redrawn.
pub fn note(cx: &mut App, edit: impl FnOnce(&mut Data)) {
    super::prefs_entity(cx).update(cx, |p, cx| p.change(edit, cx));
}

/// Shows everything at this size, in percent.
pub fn set_zoom(percent: u16, cx: &mut App) {
    let percent = percent.clamp(scale::MIN, scale::MAX);
    if super::prefs(cx).zoom != percent {
        edit(cx, |p| p.zoom = percent);
        super::in_window(cx, |window, cx| fit_zoom(window, cx));
    }
}

pub fn step_zoom(up: bool, cx: &mut App) {
    set_zoom(scale::step(super::prefs(cx).zoom, up), cx);
}

/// Gives everything the chosen size, or what the window has room for.
pub fn fit_zoom(window: &gpui::Window, cx: &mut App) {
    if scale::fit(super::prefs(cx).zoom, window) {
        // The kit's sizes are in its theme
        cx.defer(super::session::apply_theme);
    }
}

/// Before the app ends.
pub fn flush(cx: &mut App) {
    super::prefs_entity(cx).update(cx, |p, _| p.write());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::navigation::Tab;

    #[test]
    fn a_broken_field_only_loses_itself() {
        let data = parse(r#"{"follow_system": true, "sort": 5, "drawer_docked": true, "gone": 1, "poster": 9000}"#);
        assert!(data.follow_system && data.drawer_docked);
        assert_eq!((data.sort, data.poster), (SortPrefs::default(), POSTER_MAX));
        assert_eq!(parse("not json"), Data::default());
    }

    #[test]
    fn everything_comes_back() {
        let mut data = Data { reopen: false, ..Data::default() };
        data.location.tab = Tab::Stats;
        data.keys.insert("palette".into(), "ctrl-k".into());
        assert_eq!(parse(&serde_json::to_string(&data).unwrap()), data);
    }
}
