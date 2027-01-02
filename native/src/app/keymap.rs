//! Shortcuts: every one is an action with default keys, which the user can change (Settings → Shortcuts).
//!
//! `secondary` is Cmd on the Mac and Ctrl elsewhere. A changed shortcut is bound after the defaults, whose
//! keys get `NoAction`: clearing all bindings would also drop the kit's own (text fields, menus).

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::{actions, Action, App, KeyBinding, KeyBindingContextPredicate, Keystroke, Modifiers, NoAction, SharedString};
use gpui_component::kbd::Kbd;

use crate::model::navigation::Tab;
use crate::store::nav::Held;
use crate::store::prefs;

actions!(
    tora,
    [
        OpenPalette, OpenSettings, GoBack, GoForward, Rescan, SyncNow, ToggleFullscreen, ShowShortcuts, FindInList, ZoomIn, ZoomOut, ZoomReset,
        Undo, SelectAll, OpenSelected, OpenOther, PlayNext, NextEpisode, PreviousEpisode, DeleteSelected, ToggleDock, GridView,
        CompactView, TableView, Dismiss, Quit, CloseWindow, Minimize, Hide, MoveLeft, MoveRight, MoveUp, MoveDown,
        ExtendLeft, ExtendRight, ExtendUp, ExtendDown, AddPlanning, AddWatching, NotInterested, PaletteUp, PaletteDown, PaletteInto, PaletteOut, PaletteTab,
    ]
);

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = tora, no_json)]
pub struct OpenTab(pub usize);

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = tora, no_json)]
pub struct OpenListTab(pub usize);

/// Everywhere in the window, also while typing
const ANYWHERE: &str = "Shell";
/// Not while typing in a text field
const NOT_TYPING: &str = "Shell && !Input";

pub struct Shortcut {
    /// Its name in the preferences
    pub id: &'static str,
    pub label: SharedString,
    pub group: &'static str,
    /// The first is the one shown
    keys: &'static [&'static str],
    context: &'static str,
    action: Box<dyn Action>,
}

const MAC: bool = cfg!(target_os = "macos");

/// Every shortcut that can be changed, in the order the sheet and Settings show them.
pub fn shortcuts() -> Vec<Shortcut> {
    const TAB_KEYS: [&[&str]; 8] = [
        &["secondary-1"], &["secondary-2"], &["secondary-3"], &["secondary-4"], &["secondary-5"], &["secondary-6"],
        &["secondary-7"], &["secondary-8"],
    ];
    const TAB_IDS: [&str; 8] = [
        "tab_now_playing", "tab_list", "tab_torrents", "tab_seasons", "tab_schedule", "tab_search", "tab_history",
        "tab_stats",
    ];
    const LIST_KEYS: [&[&str]; 6] = [&["alt-1"], &["alt-2"], &["alt-3"], &["alt-4"], &["alt-5"], &["alt-6"]];
    const LIST_IDS: [&str; 6] =
        ["list_watching", "list_planning", "list_completed", "list_paused", "list_dropped", "list_all"];

    let mut all = Vec::new();
    let mut add = |group, id, label: &str, keys, context, action: Box<dyn Action>| {
        all.push(Shortcut { id, label: SharedString::from(label.to_string()), group, keys, context, action });
    };
    let app = "App";
    add(app, "palette", "Quick jump", &["secondary-s"], ANYWHERE, Box::new(OpenPalette));
    let settings: &[&str] = if MAC { &["secondary-,", "secondary-9"] } else { &["secondary-9"] };
    add(app, "settings", "Settings", settings, ANYWHERE, Box::new(OpenSettings));
    let back: &[&str] = if MAC { &["alt-left", "cmd-["] } else { &["alt-left"] };
    add(app, "back", "Back", back, ANYWHERE, Box::new(GoBack));
    let forward: &[&str] = if MAC { &["alt-right", "cmd-]"] } else { &["alt-right"] };
    add(app, "forward", "Forward", forward, ANYWHERE, Box::new(GoForward));
    add(app, "rescan", "Rescan library", &["f5"], ANYWHERE, Box::new(Rescan));
    add(app, "sync", "Sync", &["shift-f5"], ANYWHERE, Box::new(SyncNow));
    let fullscreen: &[&str] = if MAC { &["ctrl-cmd-f", "f11"] } else { &["f11"] };
    add(app, "fullscreen", "Full screen", fullscreen, ANYWHERE, Box::new(ToggleFullscreen));
    add(app, "zoom_in", "Zoom in", &["secondary-=", "secondary-+"], ANYWHERE, Box::new(ZoomIn));
    add(app, "zoom_out", "Zoom out", &["secondary--"], ANYWHERE, Box::new(ZoomOut));
    add(app, "zoom_reset", "Normal zoom", &["secondary-0"], ANYWHERE, Box::new(ZoomReset));
    add(app, "shortcuts", "Keyboard shortcuts", &["?"], NOT_TYPING, Box::new(ShowShortcuts));
    for (i, tab) in Tab::ALL.into_iter().enumerate() {
        add("Tabs", TAB_IDS[i], tab.label(), TAB_KEYS[i], ANYWHERE, Box::new(OpenTab(i)));
    }
    let list = "Anime list";
    add(list, "find", "Search the list", &["secondary-f"], ANYWHERE, Box::new(FindInList));
    for (i, scope) in crate::model::watchlist::Scope::TABS.iter().enumerate() {
        add(list, LIST_IDS[i], scope.label(), LIST_KEYS[i], ANYWHERE, Box::new(OpenListTab(i)));
    }
    add(list, "view_grid", "Posters", &["alt-q"], ANYWHERE, Box::new(GridView));
    add(list, "view_compact", "Compact cards", &["alt-w"], ANYWHERE, Box::new(CompactView));
    add(list, "view_table", "Table", &["alt-e"], ANYWHERE, Box::new(TableView));
    add(list, "select_all", "Select all", &["secondary-a"], NOT_TYPING, Box::new(SelectAll));
    let selected = "Selected anime";
    add(selected, "open", "Open", &["enter"], "List", Box::new(OpenSelected));
    add(selected, "open_other", "Open or close details", &["space"], "(List || Details || AnimePage) && !Input", Box::new(OpenOther));
    add(selected, "play", "Play next episode", &["secondary-enter"], ANYWHERE, Box::new(PlayNext));
    add(selected, "plus_one", "+1 episode", &["alt-up"], NOT_TYPING, Box::new(NextEpisode));
    add(selected, "minus_one", "−1 episode", &["alt-down"], NOT_TYPING, Box::new(PreviousEpisode));
    let delete: &[&str] = if MAC { &["cmd-backspace", "delete"] } else { &["delete"] };
    add(selected, "delete", "Delete from list", delete, NOT_TYPING, Box::new(DeleteSelected));
    add(selected, "undo", "Undo", &["secondary-z"], NOT_TYPING, Box::new(Undo));
    let seasons = "Seasons";
    const BROWSE: &str = "Browse && !Input";
    add(seasons, "season_plan", "Add to Plan to Watch", &["p"], BROWSE, Box::new(AddPlanning));
    add(seasons, "season_watch", "Add to Watching", &["w"], BROWSE, Box::new(AddWatching));
    add(seasons, "season_aside", "Not interested", &["x"], BROWSE, Box::new(NotInterested));
    add(selected, "dock", "Dock or float details", &["secondary-d"], ANYWHERE, Box::new(ToggleDock));
    all
}

/// Keys that can't be changed, for the sheet.
pub const FIXED: [(&str, &str); 7] = [
    ("Type", "Search the list"),
    ("Arrows", "Move (hold Shift to select)"),
    ("Esc", "Close, deselect or clear"),
    ("Click", "Select; double-click opens"),
    (if MAC { "⌘ double-click" } else { "Ctrl+double-click" }, "Open details or page"),
    ("Middle click", "Play next episode"),
    ("Right click", "All actions"),
];

fn bind(keys: &str, action: Box<dyn Action>, context: &str, cx: &App) -> Option<KeyBinding> {
    let predicate = KeyBindingContextPredicate::parse(context).ok().map(Rc::new);
    match KeyBinding::load(keys, action, predicate, false, None, cx) {
        Ok(binding) => Some(binding),
        Err(e) => {
            log::warn!(target: "settings", "shortcut {keys}: {e}");
            None
        }
    }
}

fn overridden<'a>(keys: &'a BTreeMap<String, String>, s: &Shortcut) -> Option<&'a str> {
    keys.get(s.id).map(String::as_str)
}

/// The keys a shortcut has now; empty when the user removed them.
pub fn keys_of(s: &Shortcut, cx: &App) -> Vec<String> {
    match overridden(&crate::store::prefs(cx).keys, s) {
        Some("") => Vec::new(),
        Some(keys) => vec![keys.to_string()],
        None => s.keys.iter().map(|k| k.to_string()).collect(),
    }
}

pub fn is_changed(s: &Shortcut, cx: &App) -> bool {
    crate::store::prefs(cx).keys.contains_key(s.id)
}

/// Once, at startup.
pub fn install(cx: &mut App) {
    let fixed: &[(&str, Box<dyn Action>, &str)] = &[
        ("escape", Box::new(Dismiss), ANYWHERE),
        ("left", Box::new(MoveLeft), "List"),
        ("right", Box::new(MoveRight), "List"),
        ("up", Box::new(MoveUp), "List"),
        ("down", Box::new(MoveDown), "List"),
        ("shift-left", Box::new(ExtendLeft), "List"),
        ("shift-right", Box::new(ExtendRight), "List"),
        ("shift-up", Box::new(ExtendUp), "List"),
        ("shift-down", Box::new(ExtendDown), "List"),
        // From the search field into its results
        ("down", Box::new(MoveDown), "ListSearch > Input"),
        ("up", Box::new(PaletteUp), "Palette > Input"),
        ("down", Box::new(PaletteDown), "Palette > Input"),
        ("right", Box::new(PaletteInto), "Palette > Input"),
        ("left", Box::new(PaletteOut), "Palette > Input"),
        ("tab", Box::new(PaletteTab), "Palette > Input"),
        ("secondary-q", Box::new(Quit), ""),
        ("secondary-w", Box::new(CloseWindow), ""),
    ];
    let mut bindings: Vec<KeyBinding> = fixed
        .iter()
        .filter_map(|(keys, action, context)| match *context {
            "" => KeyBinding::load(keys, action.boxed_clone(), None, false, None, cx).ok(),
            context => bind(keys, action.boxed_clone(), context, cx),
        })
        .collect();
    if MAC {
        bindings.push(KeyBinding::new("cmd-m", Minimize, None));
        bindings.push(KeyBinding::new("cmd-h", Hide, None));
    }
    for s in shortcuts() {
        bindings.extend(s.keys.iter().filter_map(|keys| bind(keys, s.action.boxed_clone(), s.context, cx)));
    }
    cx.bind_keys(bindings);
    apply_changes(&BTreeMap::new(), cx);
}

/// Binds what differs from `before` (the changes bound so far) on top of the current bindings.
fn apply_changes(before: &BTreeMap<String, String>, cx: &mut App) {
    let now = crate::store::prefs(cx).keys.clone();
    let mut bindings = Vec::new();
    for s in shortcuts() {
        let (old, new) = (overridden(before, &s), overridden(&now, &s));
        if old == new {
            continue;
        }
        let listed = |keys: Option<&str>| match keys {
            Some("") => Vec::new(),
            Some(keys) => vec![keys.to_string()],
            None => s.keys.iter().map(|k| k.to_string()).collect::<Vec<_>>(),
        };
        bindings.extend(listed(old).iter().filter_map(|k| bind(k, Box::new(NoAction), s.context, cx)));
        bindings.extend(listed(new).iter().filter_map(|k| bind(k, s.action.boxed_clone(), s.context, cx)));
    }
    // `NoAction` above may have taken the key of a shortcut bound to it before: those come last
    let taken: Vec<String> = bindings.iter().map(|b| format!("{:?}", b.keystrokes())).collect();
    for s in shortcuts() {
        for keys in current(&s, &now) {
            if let Some(b) = bind(&keys, s.action.boxed_clone(), s.context, cx) {
                if taken.contains(&format!("{:?}", b.keystrokes())) {
                    bindings.push(b);
                }
            }
        }
    }
    cx.bind_keys(bindings);
}

fn current(s: &Shortcut, now: &BTreeMap<String, String>) -> Vec<String> {
    match overridden(now, s) {
        Some("") => Vec::new(),
        Some(keys) => vec![keys.to_string()],
        None => s.keys.iter().map(|k| k.to_string()).collect(),
    }
}

/// Gives a shortcut other keys (`Some("")`: none), or its own again (`None`). A shortcut that had them
/// loses them: returns its label.
pub fn change(id: &str, keys: Option<String>, cx: &mut App) -> Option<SharedString> {
    let before = crate::store::prefs(cx).keys.clone();
    let all = shortcuts();
    let taken = keys.as_deref().filter(|k| !k.is_empty()).and_then(|keys| {
        let wanted = parse(keys, cx)?;
        all.iter().find(|s| s.id != id && keys_of(s, cx).iter().any(|k| parse(k, cx).as_ref() == Some(&wanted)))
    });
    prefs::edit(cx, |p| {
        match keys {
            Some(keys) => p.keys.insert(id.to_string(), keys),
            None => p.keys.remove(id),
        };
        if let Some(other) = taken {
            p.keys.insert(other.id.to_string(), String::new());
        }
    });
    apply_changes(&before, cx);
    taken.map(|s| s.label.clone())
}

/// Every shortcut has its own keys again.
pub fn reset_all(cx: &mut App) {
    let before = crate::store::prefs(cx).keys.clone();
    prefs::edit(cx, |p| p.keys.clear());
    apply_changes(&before, cx);
}

/// A pressed key as it is stored: "secondary-s", the same on every system.
pub fn text_of(key: &Keystroke, cx: &App) -> String {
    let os = cx.platform_info().os;
    let text = key.unparse(os);
    let main = if MAC { "cmd-" } else { "ctrl-" };
    // Only when it still means the same
    let portable = text.replacen(main, "secondary-", 1);
    if Keystroke::parse_with_os(&portable, os).ok().as_ref() == Keystroke::parse_with_os(&text, os).ok().as_ref() { portable } else { text }
}

fn parse(keys: &str, cx: &App) -> Option<Keystroke> {
    Keystroke::parse_with_os(keys, cx.platform_info().os).ok()
}

/// "⌘S" / "Ctrl+S"
pub fn label(keys: &str, cx: &App) -> String {
    parse(keys, cx).map(|k| Kbd::format(&k)).unwrap_or_else(|| keys.to_string())
}

/// The keys of a shortcut as shown; `None` when it has none.
pub fn hint(id: &str, cx: &App) -> Option<String> {
    let s = shortcuts().into_iter().find(|s| s.id == id)?;
    Some(label(keys_of(&s, cx).first()?, cx))
}

/// The keys of a shortcut on its badge while `held` is down: what is left to press ("1", not "Alt+1").
pub fn held_hint(id: &str, held: Held, cx: &App) -> Option<String> {
    let s = shortcuts().into_iter().find(|s| s.id == id)?;
    let keys = keys_of(&s, cx);
    let key = without(parse(keys.first()?, cx)?, held, Modifiers::secondary_key(cx));
    Some(Kbd::format(&key))
}

fn without(mut key: Keystroke, held: Held, secondary: Modifiers) -> Keystroke {
    match held {
        Held::Alt => key.modifiers.alt = false,
        Held::Secondary if secondary.platform => key.modifiers.platform = false,
        Held::Secondary => key.modifiers.control = false,
    }
    key
}

/// "Back (Alt+←)"
pub fn with_hint(text: &str, id: &str, cx: &App) -> SharedString {
    match hint(id, cx) {
        Some(keys) => format!("{text} ({keys})").into(),
        None => text.to_string().into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn a_badge_shows_what_is_left_to_press() {
        let left = |keys: &str, held| {
            let os = gpui::OperatingSystem::Linux;
            let secondary = Modifiers { control: true, ..Default::default() };
            Kbd::format(&without(Keystroke::parse_with_os(keys, os).unwrap(), held, secondary))
        };
        assert_eq!(left("alt-1", Held::Alt), "1");
        assert_eq!(left("alt-q", Held::Alt), "Q");
        assert_eq!(left("secondary-1", Held::Secondary), "1");
        assert!(left("alt-shift-q", Held::Alt).len() > 1);
    }

    #[test]
    fn ids_and_keys_are_unique() {
        let all = shortcuts();
        let ids: HashSet<_> = all.iter().map(|s| s.id).collect();
        assert_eq!(ids.len(), all.len());
        let keys: Vec<_> = all.iter().flat_map(|s| s.keys).collect();
        assert_eq!(keys.iter().collect::<HashSet<_>>().len(), keys.len());
        assert!(keys.iter().all(|k| Keystroke::parse_with_os(k, gpui::OperatingSystem::Linux).is_ok()));
    }
}
