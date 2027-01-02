//! The window's frame while the app runs: title bar, sidebar, the page, and what lies over it.
//!
//! Each region is a cached view with a definite size, so a redraw of one (a hover, an animation) replays the
//! others instead of building them again.

use std::time::Duration;

use gpui::{
    div, prelude::*, relative, App, Context, Entity, FocusHandle, Focusable, FontWeight,
    SharedString, StyleRefinement, Subscription, Task, Window,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{TitleBar, WindowExt as _};

use super::activity_cards::ActivityCards;
use super::keymap::{self, *};
use super::sidebar::{self, Sidebar};
use crate::features::anime_menu;
use crate::features::history::HistoryTab;
use crate::features::torrents::Torrents;
use crate::features::schedule::Schedule;
use crate::features::stats::Stats;
use crate::features::search::Search;
use crate::features::seasons::Seasons;
use crate::features::nowplaying::banner::{self, Banner};
use crate::features::nowplaying::NowPlaying;
use crate::features::palette::{self, Palette};
use crate::features::settings::Settings;
use crate::features::detail::{self, Drawer};
use crate::features::sheet::SheetHost;
use crate::features::watchlist::list_view::{set_mode, ListView};
use crate::features::watchlist::toolbar::{self, Toolbar};
use crate::model::navigation::{Direction, Tab};
use crate::model::rows::Mode;
use crate::model::selection::Move;
use crate::model::watchlist::Scope;
use crate::store::nav::{self, Held};
use crate::store::{self, actions, list, prefs, session, Store};
use crate::ui::covers::{self, CoverCache};
use crate::ui::popup::{self, PopupHost};
use crate::ui::scale::{dp, px};
use crate::ui::theme::*;
use crate::ui::widgets::{heading, icon, keys};

/// A modifier held alone this long shows its shortcuts
const HINT_AFTER: Duration = Duration::from_millis(400);

pub struct Shell {
    sidebar: Entity<Sidebar>,
    cards: Entity<ActivityCards>,
    covers: Entity<CoverCache>,
    list: Entity<ListView>,
    toolbar: Entity<Toolbar>,
    banner: Entity<Banner>,
    now_playing: Entity<NowPlaying>,
    seasons: Entity<Seasons>,
    search: Entity<Search>,
    schedule: Entity<Schedule>,
    history: Entity<HistoryTab>,
    torrents: Entity<Torrents>,
    stats: Entity<Stats>,
    sheet: Entity<SheetHost>,
    drawer: Entity<Drawer>,
    settings: Entity<Settings>,
    palette: Entity<Palette>,
    popups: Entity<PopupHost>,
    focus: FocusHandle,
    hint: Option<Task<()>>,
    /// The search field was focused by typing and isn't drawn yet: it can't take letters itself
    search_waits: bool,
    _focus_lost: Subscription,
    _activation: Subscription,
    _tab: Subscription,
}

pub fn show_shortcuts(window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        return;
    }
    window.open_dialog(cx, |dialog, _, cx| {
        let row = |label: SharedString, shown: String| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(16.))
                .h(px(26.))
                .text_size(px(12.))
                .child(div().truncate().text_color(c(TEXT_SECONDARY)).child(label))
                .child(keys(shown))
        };
        let mut groups: Vec<(&str, Vec<_>)> = Vec::new();
        for s in keymap::shortcuts() {
            let shown: Vec<String> = keymap::keys_of(&s, cx).iter().map(|k| keymap::label(k, cx)).collect();
            if shown.is_empty() {
                continue;
            }
            let row = row(s.label.clone(), shown.join("  "));
            match groups.iter_mut().find(|(name, _)| *name == s.group) {
                Some((_, rows)) => rows.push(row),
                None => groups.push((s.group, vec![row])),
            }
        }
        groups.push(("Always", keymap::FIXED.iter().map(|(k, what)| row((*what).into(), k.to_string())).collect()));
        let section = |(name, rows): (&'static str, Vec<gpui::Div>)| {
            div().flex().flex_col().gap(px(2.)).child(heading(name)).children(rows)
        };
        let mut left = Vec::new();
        let mut right = Vec::new();
        for (i, group) in groups.into_iter().enumerate() {
            if i < 2 { left.push(section(group)) } else { right.push(section(group)) }
        }
        let column = || div().flex_1().min_w_0().flex().flex_col().gap(px(16.));
        dialog.title("Keyboard shortcuts").w(px(760.)).child(
            div()
                .id("shortcut-sheet")
                .max_h(px(560.))
                .overflow_y_scroll()
                .flex()
                .gap(px(32.))
                .child(column().children(left))
                .child(column().children(right)),
        )
    });
}

impl Shell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        store::follow(&[Store::Nav, Store::Prefs, Store::Session, Store::Playing], cx);
        Self {
            sidebar: cx.new(Sidebar::new),
            cards: cx.new(ActivityCards::new),
            covers: covers::shared(cx),
            list: cx.new(ListView::new),
            toolbar: cx.new(|cx| Toolbar::new(window, cx)),
            banner: cx.new(Banner::new),
            now_playing: cx.new(|cx| NowPlaying::new(window, cx)),
            seasons: cx.new(|cx| Seasons::new(window, cx)),
            search: cx.new(|cx| Search::new(window, cx)),
            schedule: cx.new(Schedule::new),
            history: cx.new(|cx| HistoryTab::new(window, cx)),
            torrents: cx.new(|cx| Torrents::new(window, cx)),
            stats: cx.new(Stats::new),
            sheet: cx.new(|cx| SheetHost::new(window, cx)),
            drawer: cx.new(|cx| Drawer::new(window, cx)),
            settings: cx.new(|cx| Settings::new(window, cx)),
            palette: cx.new(|cx| Palette::new(window, cx)),
            popups: popup::host(cx),
            focus: cx.focus_handle(),
            hint: None,
            search_waits: false,
            // What had the keyboard is gone (a closed panel): the page gets it
            // Another tab gets the keyboard, unless something lies over it
            _tab: cx.observe_in(&store::nav_entity(cx), window, {
                let mut before = store::nav(cx).tab;
                move |this, _, window, cx| {
                    let nav = store::nav(cx);
                    let moved = std::mem::replace(&mut before, nav.tab) != nav.tab;
                    if moved && !nav.palette && !nav.settings {
                        this.focus_page(window, cx);
                    }
                }
            }),
            _focus_lost: cx.on_focus_lost(window, |this, window, cx| this.focus_page(window, cx)),
            // Windows doesn't say that a key was let go in another window (Alt+Tab)
            _activation: cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.hint = None;
                    nav::set_held(None, cx);
                }
            }),
        }
    }

    /// Cmd / Ctrl or Alt held alone for a moment shows its shortcuts.
    fn modifiers(&mut self, event: &gpui::ModifiersChangedEvent, cx: &mut Context<Self>) {
        let m = event.modifiers;
        let secondary = m.secondary(cx);
        let held = match (secondary, m.alt, m.number_of_modifiers()) {
            (true, false, 1) => Some(Held::Secondary),
            (false, true, 1) => Some(Held::Alt),
            _ => None,
        };
        self.hint = None;
        let Some(held) = held else { return nav::set_held(None, cx) };
        self.hint = Some(cx.spawn(async move |_, cx| {
            cx.background_executor().timer(HINT_AFTER).await;
            cx.update(|cx| nav::set_held(Some(held), cx));
        }));
    }

    fn title_bar(&self, cx: &App) -> impl IntoElement {
        let nav = store::nav(cx);
        let title = match nav.sheet {
            _ if nav.settings => "Settings".to_string(),
            Some(sheet) => format!("{} › {}", nav.tab.label(), actions::title(sheet.anime(), cx)),
            None => nav.tab.label().to_string(),
        };
        let arrow = |name: &'static str, dir, label: &'static str, id: &'static str| {
            let on = nav.can(dir) || nav.settings;
            div()
                .id(id)
                .role(gpui::Role::Button)
                .aria_label(label)
                .flex()
                .items_center()
                .justify_center()
                .size(px(24.))
                .rounded(px(6.))
                .text_color(if on { c(TEXT_SECONDARY) } else { ca(TEXT_MUTED, 0.45) })
                .when(on, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.bg(c(BG_TERTIARY)).text_color(c(TEXT_PRIMARY)))
                        .on_click(move |_, _, cx| nav::go(dir, cx))
                })
                // The bar moves the window; its buttons don't
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .tooltip(move |window, cx| Tooltip::new(keymap::with_hint(label, id, cx)).build(window, cx))
                .child(icon(name).size(px(15.)))
        };
        TitleBar::new().child(
            div()
                .flex()
                .items_center()
                .gap(px(2.))
                .child(arrow("arrow-left", Direction::Back, "Back", "back"))
                .child(arrow("arrow-right", Direction::Forward, "Forward", "forward"))
                .child(
                    div()
                        .pl(px(8.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(TEXT_SECONDARY))
                        .child(title),
                ),
        )
    }

    fn page(&self, window: &Window, cx: &App) -> gpui::AnyElement {
        let tab = store::nav(cx).tab;
        let whole = StyleRefinement::default().size_full();
        match tab {
            Tab::NowPlaying => return self.now_playing.clone().cached(whole).into_any_element(),
            Tab::Seasons => return self.seasons.clone().cached(whole).into_any_element(),
            Tab::Search => return self.search.clone().cached(whole).into_any_element(),
            Tab::Schedule => return self.schedule.clone().cached(whole).into_any_element(),
            Tab::History => return self.history.clone().cached(whole).into_any_element(),
            Tab::Torrents => return self.torrents.clone().cached(whole).into_any_element(),
            Tab::Stats => return self.stats.clone().cached(whole).into_any_element(),
            _ => {}
        }
        let mut bar = region(None);
        bar.size.width = Some(relative(1.).into());
        bar.size.height = Some(px(toolbar::height(page_width(window, cx))).into());
        bar.flex_grow = Some(0.);
        bar.flex_shrink = Some(0.);
        bar.flex_basis = None;
        let mut rest = region(None);
        rest.size.width = Some(relative(1.).into());
        rest.min_size.height = Some(px(0.).into());
        rest.size.height = Some(px(0.).into());
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.toolbar.clone().cached(bar))
            .child(self.list.clone().cached(rest))
            .into_any_element()
    }

    /// The anime the shortcuts act on: the one whose page is open, the selection, else the one in the details.
    fn targets(&self, cx: &App) -> Vec<i64> {
        if let Some(sheet) = store::nav(cx).sheet {
            let id = store::nav(cx).drawer.unwrap_or(sheet.anime());
            return store::list(cx).get(id).map(|a| a.id).into_iter().collect();
        }
        let ids = match store::nav(cx).tab {
            Tab::Watchlist => store::list(cx).selection.ids().to_vec(),
            Tab::Seasons => self.seasons.read(cx).selected(cx),
            Tab::Search => self.search.read(cx).selected(cx),
            _ => Vec::new(),
        };
        let ids: Vec<i64> = ids.into_iter().filter(|id| store::list(cx).get(*id).is_some()).collect();
        if ids.is_empty() { store::nav(cx).drawer.into_iter().collect() } else { ids }
    }

    fn step_selected(&self, delta: i32, cx: &mut App) {
        match self.targets(cx)[..] {
            [] => {}
            [id] => list::step(id, delta, cx),
            ref ids => {
                let patch = tora_core::db::BatchAnimeUpdatePatch { progress_delta: Some(delta), ..list::patch(ids.to_vec()) };
                list::batch(patch, if delta > 0 { "one more episode" } else { "one episode back" }, cx);
            }
        }
    }

    /// Typing over the list searches it.
    fn typed(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let nav = store::nav(cx);
        let key = &event.keystroke;
        let m = key.modifiers;
        let plain = !(m.control || m.platform || m.alt || m.function);
        let Some(text) = key.key_char.as_deref().filter(|t| !t.trim().is_empty() && !t.chars().any(char::is_control)) else {
            return;
        };
        // Letters typed into a field are the field's
        let on_page = [Some(self.focus.clone()), Some(self.list.focus_handle(cx)), None].contains(&window.focused(cx));
        if !(on_page || self.search_waits) {
            return;
        }
        if !plain || !nav.on_list() || nav.palette || window.has_active_dialog(cx) || self.popups.read(cx).is_open() {
            return;
        }
        cx.stop_propagation();
        let more = self.search_waits;
        self.toolbar.update(cx, |bar, cx| bar.type_search(text, more, window, cx));
        if !more {
            self.search_waits = true;
            cx.on_next_frame(window, |this, _, _| this.search_waits = false);
        }
    }

    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Only the drag, not what is behind it
        if cx.stop_active_drag(window) {
            return self.list.update(cx, |_, cx| cx.notify());
        }
        let behind = store::nav(cx).palette || store::nav(cx).settings;
        let panels = [
            self.drawer.read(cx).panels.clone(),
            self.sheet.read(cx).page().read(cx).panels().clone(),
            self.now_playing.read(cx).page().read(cx).panels().clone(),
        ];
        if !behind && panels.iter().any(|p| p.update(cx, |p, cx| p.close_calendar(cx))) {
            return self.focus_page(window, cx);
        }
        let nav = store::nav(cx);
        if nav.palette {
            if !self.palette.update(cx, |p, cx| p.out(window, cx)) {
                nav::set_palette(false, cx);
            }
        } else if nav.settings {
            if !self.settings.update(cx, |s, cx| s.back(window, cx)) {
                nav::close_settings(cx);
            }
        } else if panels.iter().any(|p| p.read(cx).typing(window, cx)) {
            // Out of the field first; leaving it saves it
            self.focus_page(window, cx);
        } else if nav.drawer.is_some() {
            nav::close_drawer(cx);
            self.focus_page(window, cx);
        } else if nav.sheet.is_some() {
            nav::close_sheet(cx);
            self.focus_page(window, cx);
        } else if nav.tab != Tab::Watchlist {
            match nav.tab {
                Tab::NowPlaying => self.now_playing.update(cx, |p, cx| p.back(cx)),
                Tab::Seasons => self.seasons.update(cx, |p, cx| p.back(window, cx)),
                Tab::Search => self.search.update(cx, |p, cx| p.back(cx)),
                Tab::History => self.history.update(cx, |p, cx| p.back(window, cx)),
                Tab::Torrents => self.torrents.update(cx, |p, cx| p.back(window, cx)),
                _ => false,
            };
            self.focus_page(window, cx);
        } else if !store::list(cx).selection.is_empty() {
            list::select(cx, |s| s.clear());
        } else if !store::list(cx).view.search.is_empty() {
            list::show(cx, |v| v.search.clear());
        } else {
            self.focus_page(window, cx);
        }
    }

    fn focus_page(&self, window: &mut Window, cx: &mut App) {
        let nav = store::nav(cx);
        let page = match nav.sheet {
            Some(_) if !nav.settings => self.sheet.focus_handle(cx),
            _ if nav.on_list() => self.list.focus_handle(cx),
            _ if nav.settings => self.focus.clone(),
            _ => match nav.tab {
                Tab::NowPlaying => self.now_playing.focus_handle(cx),
                Tab::Seasons => self.seasons.focus_handle(cx),
                Tab::Search => self.search.focus_handle(cx),
                Tab::Schedule => self.schedule.focus_handle(cx),
                Tab::History => self.history.focus_handle(cx),
                Tab::Torrents => self.torrents.focus_handle(cx),
                Tab::Stats => self.stats.focus_handle(cx),
                _ => self.focus.clone(),
            },
        };
        window.focus(&page, cx);
    }

    /// The search field of the tab, or of the anime list.
    fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let nav = store::nav(cx);
        let here = !nav.settings && nav.sheet.is_none();
        match nav.tab {
            Tab::Seasons if here => self.seasons.update(cx, |p, cx| p.focus_text(window, cx)),
            Tab::Search if here => self.search.update(cx, |p, cx| p.focus_text(window, cx)),
            Tab::History if here => self.history.update(cx, |p, cx| p.focus_text(window, cx)),
            Tab::Torrents if here => self.torrents.update(cx, |p, cx| p.focus_text(window, cx)),
            _ => {
                nav::open_tab(Tab::Watchlist, cx);
                self.toolbar.update(cx, |bar, cx| bar.focus_search(window, cx));
            }
        }
    }

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        match store::nav(cx).tab {
            Tab::Seasons | Tab::Search => prefs::edit(cx, |p| p.seasons.extended = mode != Mode::Grid),
            _ => set_mode(mode, cx),
        }
    }

    fn arrow(&mut self, to: Move, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        // From the field of another tab; its cards handle their own keys
        match store::nav(cx).tab {
            Tab::Seasons => return self.seasons.update(cx, |p, cx| p.enter(window, cx)),
            Tab::Search => return self.search.update(cx, |p, cx| p.enter(window, cx)),
            Tab::History => return window.focus(&self.history.focus_handle(cx), cx),
            Tab::Torrents => return window.focus(&self.torrents.focus_handle(cx), cx),
            _ => {}
        }
        self.list.update(cx, |list, cx| {
            // Down from the search field goes into its results
            if list.focus_handle(cx).is_focused(window) { list.step(to, extend, cx) } else { list.enter(window, cx) }
        });
    }

    fn open_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if sidebar::unavailable(tab, cx).is_none() {
            nav::open_tab(tab, cx);
        }
    }

    fn actions(&self, el: gpui::Stateful<gpui::Div>, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        el.on_action(cx.listener(|this, _: &Dismiss, window, cx| this.dismiss(window, cx)))
            .on_action(cx.listener(|this, OpenTab(i): &OpenTab, _, cx| this.open_tab(Tab::ALL[*i], cx)))
            .on_action(|OpenListTab(i): &OpenListTab, _, cx| {
                nav::open_tab(Tab::Watchlist, cx);
                let scope = Scope::TABS[*i].clone();
                list::show(cx, |v| v.scope = scope);
            })
            .on_action(|_: &OpenPalette, window, cx| palette::toggle(window, cx))
            .on_action(|_: &OpenSettings, _, cx| {
                if store::nav(cx).settings { nav::close_settings(cx) } else { nav::open_settings(0, cx) }
            })
            .on_action(|_: &GoBack, _, cx| nav::go(Direction::Back, cx))
            .on_action(|_: &GoForward, _, cx| nav::go(Direction::Forward, cx))
            .on_action(|_: &Rescan, _, cx| {
                if store::prefs(cx).library {
                    session::rescan(cx)
                }
            })
            .on_action(|_: &SyncNow, _, cx| session::sync_now(cx))
            .on_action(|_: &ToggleFullscreen, window, _| window.toggle_fullscreen())
            .on_action(|_: &ZoomIn, _, cx| prefs::step_zoom(true, cx))
            .on_action(|_: &ZoomOut, _, cx| prefs::step_zoom(false, cx))
            .on_action(|_: &ZoomReset, _, cx| prefs::set_zoom(crate::ui::scale::DEFAULT, cx))
            .on_action(|_: &ShowShortcuts, window, cx| show_shortcuts(window, cx))
            .on_action(|_: &Undo, _, cx| list::undo(cx))
            .on_action(cx.listener(|this, _: &FindInList, window, cx| this.find(window, cx)))
            .on_action(cx.listener(|this, _: &GridView, _, cx| this.set_mode(Mode::Grid, cx)))
            .on_action(cx.listener(|this, _: &CompactView, _, cx| this.set_mode(Mode::Compact, cx)))
            .on_action(cx.listener(|this, _: &TableView, _, cx| this.set_mode(Mode::Table, cx)))
            .on_action(|_: &SelectAll, _, cx| {
                if store::nav(cx).on_list() {
                    let ids = store::list(cx).shown_ids();
                    list::select(cx, |s| s.all(&ids));
                }
            })
            .on_action(cx.listener(|this, _: &OpenSelected, _, cx| this.list.update(cx, |list, cx| list.open_selected(false, cx))))
            .on_action(cx.listener(|this, _: &OpenOther, window, cx| {
                if nav::close_other(cx) {
                    this.focus_page(window, cx);
                } else if store::nav(cx).on_list() {
                    this.list.update(cx, |list, cx| list.open_selected(true, cx));
                }
            }))
            .on_action(|_: &ToggleDock, _, cx| prefs::edit(cx, |p| p.drawer_docked = !p.drawer_docked))
            .on_action(cx.listener(|this, _: &PlayNext, _, cx| {
                if let Some(id) = this.targets(cx).first() {
                    actions::play_next(*id, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextEpisode, _, cx| this.step_selected(1, cx)))
            .on_action(cx.listener(|this, _: &PreviousEpisode, _, cx| this.step_selected(-1, cx)))
            .on_action(cx.listener(|this, _: &DeleteSelected, window, cx| {
                anime_menu::confirm_delete(this.targets(cx), window, cx)
            }))
            .on_action(cx.listener(|this, _: &MoveLeft, window, cx| this.arrow(Move::Left, false, window, cx)))
            .on_action(cx.listener(|this, _: &MoveRight, window, cx| this.arrow(Move::Right, false, window, cx)))
            .on_action(cx.listener(|this, _: &MoveUp, window, cx| this.arrow(Move::Up, false, window, cx)))
            .on_action(cx.listener(|this, _: &MoveDown, window, cx| this.arrow(Move::Down, false, window, cx)))
            .on_action(cx.listener(|this, _: &ExtendLeft, window, cx| this.arrow(Move::Left, true, window, cx)))
            .on_action(cx.listener(|this, _: &ExtendRight, window, cx| this.arrow(Move::Right, true, window, cx)))
            .on_action(cx.listener(|this, _: &ExtendUp, window, cx| this.arrow(Move::Up, true, window, cx)))
            .on_action(cx.listener(|this, _: &ExtendDown, window, cx| this.arrow(Move::Down, true, window, cx)))
    }
}

/// How wide the page beside the sidebar is.
pub fn page_width(window: &Window, cx: &App) -> f32 {
    dp(window.viewport_size().width) - sidebar::WIDTH - docked_width(window, cx)
}

/// What the docked details take of it.
fn docked_width(window: &Window, cx: &App) -> f32 {
    let nav = store::nav(cx);
    if nav.drawer.is_some() && detail::docked(window, cx) { detail::WIDTH } else { 0. }
}

/// What lies over the whole window.
fn over() -> gpui::Div {
    div().absolute().inset_0().flex()
}

/// A cached region over the right edge of the page.
fn sheet(width: f32) -> StyleRefinement {
    StyleRefinement::default().absolute().top_0().bottom_0().right_0().w(px(width))
}

/// The size of a cached region: `None` fills the rest of its row or column.
pub fn region(width: Option<f32>) -> StyleRefinement {
    let mut style = StyleRefinement::default();
    style.size.height = Some(relative(1.).into());
    match width {
        Some(width) => {
            style.size.width = Some(px(width).into());
            style.flex_shrink = Some(0.);
        }
        None => {
            style.flex_grow = Some(1.);
            style.flex_basis = Some(px(0.).into());
            style.min_size.width = Some(px(0.).into());
        }
    }
    style
}

/// The mouse's back and forward buttons, wherever the pointer is: a listener on the shell itself hears nothing
/// over what covers it (an anime's page, the details, Settings).
fn mouse_navigation() -> impl IntoElement {
    let paint = |_, _, window: &mut Window, _: &mut App| {
        window.on_mouse_event(|event: &gpui::MouseDownEvent, phase, _, cx| {
            let gpui::MouseButton::Navigate(way) = event.button else { return };
            if phase == gpui::DispatchPhase::Capture && !store::nav(cx).palette {
                cx.stop_propagation();
                nav::go(
                    match way {
                        gpui::NavigationDirection::Back => Direction::Back,
                        gpui::NavigationDirection::Forward => Direction::Forward,
                    },
                    cx,
                );
            }
        });
    };
    gpui::canvas(|_, _, _| (), paint).absolute().size_0()
}

impl Focusable for Shell {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::dev::probe::frame_start();
        let shell = div()
            .image_cache(self.covers.clone())
            .id("shell")
            .track_focus(&self.focus)
            .key_context("Shell")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .on_modifiers_changed(cx.listener(|this, event, _, cx| this.modifiers(event, cx)));
        let shell = shell.on_key_down(cx.listener(|this, event, window, cx| this.typed(event, window, cx)));
        self.actions(shell, cx)
            .child(mouse_navigation())
            .child(self.title_bar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.sidebar.clone().cached(region(Some(sidebar::WIDTH))))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .when(banner::shown(cx), |el| {
                                let strip = StyleRefinement::default().w_full().h(px(banner::HEIGHT)).flex_none();
                                el.child(self.banner.clone().cached(strip))
                            })
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_h_0()
                                    .w_full()
                                    .overflow_hidden()
                                    .pr(px(docked_width(window, cx)))
                                    .child(self.page(window, cx))
                                    .child(self.sheet.clone().cached(StyleRefinement::default().absolute().inset_0()))
                                    .child(self.drawer.clone().cached(sheet(detail::WIDTH))),
                            ),
                    ),
            )
            .child(div().absolute().left(px(sidebar::WIDTH + 16.)).bottom(px(16.)).child(self.cards.clone()))
            .when(store::nav(cx).settings, |el| el.child(over().child(self.settings.clone().cached(region(None)))))
            .when(store::nav(cx).palette, |el| el.child(over().child(self.palette.clone().cached(region(None)))))
            .child(self.popups.clone())
            .when(crate::dev::probe::measures(), |el| el.child(crate::dev::probe::frame_end_marker()))
    }
}
