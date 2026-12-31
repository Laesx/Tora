//! The window's frame while the app runs: title bar, sidebar, the page, and what lies over it.
//!
//! Each region is a cached view with a definite size, so a redraw of one (a hover, an animation) replays the
//! others instead of building them again.

use std::time::Duration;

use gpui::{
    div, prelude::*, px, relative, App, ClipboardItem, Context, Entity, FocusHandle, Focusable, FontWeight,
    SharedString, StyleRefinement, Task, Window,
};
use gpui_component::button::ButtonVariant;
use gpui_component::tooltip::Tooltip;
use gpui_component::{TitleBar, WindowExt as _};

use super::activity_cards::ActivityCards;
use super::keymap::{self, *};
use super::sidebar::{self, Sidebar};
use crate::model::navigation::{Direction, Tab};
use crate::model::watchlist::Scope;
use crate::store::nav::{self, Held};
use crate::store::{self, list, session, Store};
use crate::ui::covers::CoverCache;
use crate::ui::theme::*;
use crate::ui::widgets::{empty, heading, icon, keys};

/// A modifier held alone this long shows its shortcuts
const HINT_AFTER: Duration = Duration::from_millis(400);

pub struct Shell {
    sidebar: Entity<Sidebar>,
    cards: Entity<ActivityCards>,
    covers: Entity<CoverCache>,
    focus: FocusHandle,
    hint: Option<Task<()>>,
}

/// Asks before doing something, with the button that does it.
pub fn ask(
    title: String,
    text: SharedString,
    ok: &'static str,
    danger: bool,
    act: impl Fn(&mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let act = std::rc::Rc::new(act);
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let act = act.clone();
        let variant = if danger { ButtonVariant::Danger } else { ButtonVariant::Primary };
        dialog.confirm().title(title.clone()).description(text.clone()).ok_text(ok).ok_variant(variant).on_ok(
            move |_, _, cx| {
                act(cx);
                true
            },
        )
    });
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
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        store::follow(&[Store::Nav, Store::Prefs, Store::Session], cx);
        Self {
            sidebar: cx.new(Sidebar::new),
            cards: cx.new(ActivityCards::new),
            covers: cx.new(|cx| CoverCache::new(96, cx)),
            focus: cx.focus_handle(),
            hint: None,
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
        let title = if nav.settings { "Settings" } else { nav.tab.label() };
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

    fn page(&self, cx: &App) -> gpui::AnyElement {
        let tab = store::nav(cx).tab;
        match tab.arrives_in() {
            Some(phase) => empty(
                "hammer",
                format!("{} is on its way", tab.label()),
                format!("It arrives in phase {phase} of the native interface. Until then it is in the Tora you know."),
            )
            .into_any_element(),
            None => div().size_full().into_any_element(),
        }
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        let nav = store::nav(cx);
        if nav.palette {
            nav::set_palette(false, cx);
        } else if nav.settings {
            nav::close_settings(cx);
        } else if nav.drawer.is_some() {
            nav::close_drawer(cx);
        } else if !store::list(cx).selection.is_empty() {
            list::select(cx, |s| s.clear());
        } else if !store::list(cx).view.search.is_empty() {
            list::show(cx, |v| v.search.clear());
        }
    }

    fn open_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if sidebar::unavailable(tab, cx).is_none() {
            nav::open_tab(tab, cx);
        }
    }

    fn actions(&self, el: gpui::Stateful<gpui::Div>, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        el.on_action(cx.listener(|this, _: &Dismiss, _, cx| this.dismiss(cx)))
            .on_action(cx.listener(|this, OpenTab(i): &OpenTab, _, cx| this.open_tab(Tab::ALL[*i], cx)))
            .on_action(|OpenListTab(i): &OpenListTab, _, cx| {
                nav::open_tab(Tab::Watchlist, cx);
                let scope = Scope::TABS[*i].clone();
                list::show(cx, |v| v.scope = scope);
            })
            .on_action(|_: &OpenPalette, _, cx| nav::set_palette(!store::nav(cx).palette, cx))
            .on_action(|_: &OpenSettings, _, cx| {
                if store::nav(cx).settings { nav::close_settings(cx) } else { nav::open_settings(0, cx) }
            })
            .on_action(|_: &GoBack, _, cx| nav::go(Direction::Back, cx))
            .on_action(|_: &GoForward, _, cx| nav::go(Direction::Forward, cx))
            .on_action(|_: &Rescan, _, cx| session::rescan(cx))
            .on_action(|_: &SyncNow, _, cx| session::sync_now(cx))
            .on_action(|_: &ToggleFullscreen, window, _| window.toggle_fullscreen())
            .on_action(|_: &ShowShortcuts, window, cx| show_shortcuts(window, cx))
            .on_action(|_: &Undo, _, cx| list::undo(cx))
    }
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

impl Focusable for Shell {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
            .on_modifiers_changed(cx.listener(|this, event, _, cx| this.modifiers(event, cx)))
            .on_mouse_down(gpui::MouseButton::Navigate(gpui::NavigationDirection::Back), |_, _, cx| {
                nav::go(Direction::Back, cx)
            })
            .on_mouse_down(gpui::MouseButton::Navigate(gpui::NavigationDirection::Forward), |_, _, cx| {
                nav::go(Direction::Forward, cx)
            });
        self.actions(shell, cx)
            .child(self.title_bar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.sidebar.clone().cached(region(Some(sidebar::WIDTH))))
                    .child(div().flex_1().min_w_0().h_full().child(self.page(cx))),
            )
            .child(div().absolute().left(px(sidebar::WIDTH + 16.)).bottom(px(16.)).child(self.cards.clone()))
            .when(crate::dev::probe::enabled(), |el| el.child(crate::dev::probe::frame_end_marker()))
    }
}

/// Puts text on the clipboard and says so.
pub fn copy(text: String, what: &str, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    store::toast(cx, store::Tone::Info, format!("Copied {what}"));
}
