//! The sidebar: the way to every page, and the account.

use gpui::{div, img, prelude::*, App, Context, Entity, Focusable as _, FontWeight, SharedString, Subscription, Window};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use gpui_component::spinner::Spinner;
use gpui_component::Sizable as _;
use tora_core::trackers::TrackerFeature;

use super::keymap;
use crate::model::navigation::Tab;
use crate::store::nav::{self, Held};
use crate::store::session::{self, account_name, tracker_label};
use crate::store::{self, Store};
use crate::ui::dialogs::ask;
use crate::ui::glide::Glide;
use crate::ui::scale::px;
use crate::ui::theme::*;
use crate::ui::widgets::{icon, keys, mark, open_link};

pub const WIDTH: f32 = 232.;

pub struct Sidebar {
    /// The account menu, while it is open
    menu: Option<Entity<PopupMenu>>,
    _menu_closed: Option<Subscription>,
    glide: Glide,
}

pub fn tab_icon(tab: Tab) -> &'static str {
    match tab {
        Tab::NowPlaying => "circle-play",
        Tab::Watchlist => "tv",
        Tab::Torrents => "magnet",
        Tab::Seasons => "calendar-days",
        Tab::Schedule => "calendar-clock",
        Tab::Search => "compass",
        Tab::History => "clock",
        Tab::Stats => "chart-column",
    }
}

/// Turned off in the settings.
pub fn hidden(tab: Tab, cx: &App) -> bool {
    tab == Tab::Torrents && !store::prefs(cx).torrents
}

/// Why a tab can't be opened with the active tracker.
pub fn unavailable(tab: Tab, cx: &App) -> Option<String> {
    let session = store::session(cx);
    if hidden(tab, cx) {
        return Some(format!("{} is turned off in the settings", tab.label()));
    }
    (tab == Tab::Schedule && !session.supports(TrackerFeature::AiringSchedule))
        .then(|| format!("{} has no airing schedule", session.tracker_name()))
}

/// "AL", "MAL": the tracker on an avatar.
fn short_name(tracker: &str) -> &'static str {
    match tracker {
        "anilist" => "AL",
        "mal" => "MAL",
        _ => "?",
    }
}

/// An account's picture (or its initial) with its tracker in the corner.
pub fn avatar(url: Option<&str>, name: &str, tracker: &str, size: f32) -> gpui::Div {
    let picture = div().size(px(size)).rounded_full().overflow_hidden().border_1().border_color(c(BORDER_SUBTLE));
    let picture = match url {
        Some(url) => picture.child(img(url.to_string()).size_full().rounded_full()),
        None => picture
            .bg(ca(ACCENT, 0.15))
            .flex()
            .items_center()
            .justify_center()
            .text_color(c(ACCENT))
            .font_weight(FontWeight::BOLD)
            .text_size(px(12.))
            .child(name.chars().next().unwrap_or('?').to_uppercase().to_string()),
    };
    div().relative().flex_none().size(px(size)).child(picture).child(
        div()
            .absolute()
            .bottom(px(-4.))
            .right(px(-6.))
            .px(px(3.))
            .rounded(px(4.))
            .bg(c(BG_TERTIARY))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .text_size(px(8.))
            .line_height(px(11.))
            .font_weight(FontWeight::BOLD)
            .text_color(c(TEXT_SECONDARY))
            .child(short_name(tracker)),
    )
}

pub fn confirm_sign_out(window: &mut Window, cx: &mut App) {
    let name = store::session(cx).tracker_name();
    ask(
        format!("Sign out of {name}?"),
        "Your list stays here. Changes you make while signed out are sent when you sign in again.",
        "Sign out",
        false,
        session::sign_out,
        window,
        cx,
    );
}

impl Sidebar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        store::follow(&[Store::Nav, Store::List, Store::Session, Store::Prefs], cx);
        Self { menu: None, _menu_closed: None, glide: Glide::default() }
    }

    fn tab(&self, index: usize, tab: Tab, cx: &mut Context<Self>) -> impl IntoElement {
        let nav = store::nav(cx);
        let active = nav.tab == tab && !nav.settings;
        let why = unavailable(tab, cx);
        let hints = nav.held == Some(Held::Secondary) && why.is_none();
        let count = (tab == Tab::Watchlist && !hints).then(|| store::list(cx).all().len());
        let off = why.is_some();
        div()
            .id(("tab", index))
            .role(gpui::Role::Tab)
            .aria_label(tab.label())
            .aria_selected(active)
            .relative()
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(34.))
            .px(px(12.))
            .rounded(px(10.))
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .map(|el| {
                let ink = self.glide.ink(index, active, c(TEXT_SECONDARY), c(ON_ACCENT));
                if active {
                    el.text_color(ink)
                } else if off {
                    el.text_color(ca(TEXT_MUTED, 0.6))
                } else {
                    el.text_color(ink)
                        .cursor_pointer()
                        .hover(|s| s.bg(c(BG_TERTIARY)).text_color(c(TEXT_PRIMARY)))
                }
            })
            .child(self.glide.spot(index))
            .child(icon(tab_icon(tab)).size(px(16.)))
            .child(div().flex_1().child(tab.label()))
            .when_some(count.filter(|n| *n > 0), |el, n| {
                el.child(div().text_size(px(11.)).opacity(0.8).child(n.to_string()))
            })
            .when(hints, |el| {
                let id = keymap::shortcuts().into_iter().filter(|s| s.group == "Tabs").nth(index).map(|s| s.id);
                el.children(id.and_then(|id| keymap::held_hint(id, Held::Secondary, cx)).map(keys))
            })
            .when_some(why, |el, why| {
                el.tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(why.clone()).build(window, cx))
            })
            .when(!off, |el| el.on_click(move |_, _, cx| nav::open_tab(tab, cx)))
    }

    fn account_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        session::reload_accounts(cx);
        let state = store::session(cx);
        let tracker = state.tracker_name();
        let profile = state.user_url();
        let accounts = state.accounts.clone();
        let entries = store::list(cx).all().len();
        let menu = PopupMenu::build(window, cx, |menu, _, cx| {
            let mut menu = menu.min_w(px(WIDTH - 24.));
            if let Some(current) = accounts.iter().find(|a| a.active) {
                menu = menu.label(format!("{} · {tracker} · {entries} anime", account_name(current)));
            }
            let others: Vec<_> = accounts.into_iter().filter(|a| !a.active).collect();
            if !others.is_empty() {
                menu = menu.separator().label("Switch account");
            }
            for account in others {
                let tracker = tracker_label(&account.tracker, cx);
                let count = format!("{} anime", account.entries);
                let signed_in = account.signed_in;
                let detail = if signed_in { format!("{tracker} · {count}") } else { format!("{tracker} · sign in") };
                let shown = account.clone();
                let item = PopupMenuItem::element(move |_, _| {
                    let name = account_name(&shown);
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .py(px(3.))
                        .child(avatar(shown.avatar_url.as_deref(), name.trim_start_matches('@'), &shown.tracker, 24.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(div().text_size(px(13.)).child(name))
                                .child(div().text_size(px(11.)).text_color(c(TEXT_MUTED)).child(detail.clone())),
                        )
                });
                menu = menu.item(item.on_click(move |_, _, cx| {
                    if signed_in {
                        session::switch_account(&account, cx);
                    } else {
                        session::sign_in(account.tracker.clone(), tracker_label(&account.tracker, cx), cx);
                    }
                }));
            }
            menu = menu.separator();
            if let Some(url) = profile {
                let open = PopupMenuItem::new(format!("View profile on {tracker}")).icon(icon("external-link"));
                menu = menu.item(open.on_click(move |_, _, cx| open_link(&url, cx)));
            }
            menu.item(
                PopupMenuItem::new("Manage accounts…")
                    .icon(icon("settings"))
                    .on_click(|_, _, cx| nav::open_settings(crate::features::settings::TRACKER, cx)),
            )
            .item(
                PopupMenuItem::new("Sign out")
                    .icon(icon("log-out"))
                    .danger()
                    .on_click(|_, window, cx| confirm_sign_out(window, cx)),
            )
        });
        self._menu_closed = Some(cx.subscribe(&menu, |this, _, _: &gpui::DismissEvent, cx| {
            this.menu = None;
            cx.notify();
        }));
        window.focus(&menu.focus_handle(cx), cx);
        self.menu = Some(menu);
        cx.notify();
    }

    fn account(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let session = store::session(cx);
        let Some(state) = &session.tracker else { return div().h(px(52.)).into_any_element() };
        let tracker = state.tracker.name.clone();
        let Some(account) = &state.account else {
            let waiting = session.signing_in.is_some();
            let id = state.tracker.id.clone();
            return div()
                .id("sign-in")
                .flex()
                .items_center()
                .gap(px(10.))
                .p(px(10.))
                .rounded(px(12.))
                .border_1()
                .border_color(ca(ACCENT, 0.4))
                .bg(ca(ACCENT, 0.1))
                .cursor_pointer()
                .hover(|s| s.border_color(c(ACCENT)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(34.))
                        .rounded(px(10.))
                        .bg(c(ACCENT))
                        .text_color(c(ON_ACCENT))
                        .child(icon("log-in").size(px(16.))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .text_size(px(12.))
                        .font_weight(FontWeight::BOLD)
                        .child(if waiting { format!("Waiting for {tracker}…") } else { format!("Sign in with {tracker}") })
                        .when(waiting, |el| {
                            el.child(
                                div()
                                    .text_size(px(10.))
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(c(TEXT_MUTED))
                                    .child("Continue in the browser, or click to retry"),
                            )
                        }),
                )
                .on_click(move |_, _, cx| session::sign_in(id.clone(), tracker.clone(), cx))
                .into_any_element();
        };
        let open = self.menu.is_some();
        let switching = session.switching.is_some();
        let profile = session.user_url();
        let name: SharedString = account.username.clone().into();
        let card = div()
            .flex()
            .items_center()
            .rounded(px(12.))
            .bg(c(BG_PRIMARY))
            .border_1()
            .border_color(if open { c(ACCENT) } else { c(BORDER_SUBTLE) })
            .hover(|s| s.border_color(ca(ACCENT, 0.5)))
            .child(
                div()
                    .id("profile")
                    .p(px(8.))
                    .cursor_pointer()
                    .tooltip({
                        let text = format!("View profile on {tracker}");
                        move |window, cx| gpui_component::tooltip::Tooltip::new(text.clone()).build(window, cx)
                    })
                    .child(avatar(account.avatar_url.as_deref(), &account.username, &account.tracker, 34.))
                    .when_some(profile, |el, url| el.on_click(move |_, _, cx| open_link(&url, cx))),
            )
            .child(
                div()
                    .id("account")
                    .role(gpui::Role::Button)
                    .aria_label("Switch account")
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(8.))
                    .py(px(8.))
                    .px(px(8.))
                    .cursor_pointer()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_size(px(12.)).font_weight(FontWeight::BOLD).child(name))
                            .child(div().text_size(px(10.)).text_color(c(TEXT_MUTED)).child(tracker)),
                    )
                    .child(if switching {
                        Spinner::new().xsmall().into_any_element()
                    } else {
                        icon("chevrons-up-down").size(px(15.)).text_color(c(TEXT_MUTED)).into_any_element()
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.menu.take().is_none() {
                            this.account_menu(window, cx);
                        }
                        cx.notify();
                    })),
            );
        div()
            .relative()
            .child(card)
            .when_some(self.menu.clone(), |el, menu| {
                el.child(
                    gpui::deferred(
                        gpui::anchored().anchor(gpui::Anchor::BottomLeft).snap_to_window_with_margin(px(8.)).child(
                            div().occlude().mb(px(6.)).child(menu),
                        ),
                    )
                    .with_priority(2),
                )
            })
            .into_any_element()
    }
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings_open = store::nav(cx).settings;
        let palette = keymap::hint("palette", cx);
        let sheet = keymap::hint("shortcuts", cx);
        let tabs: Vec<_> =
            Tab::ALL
                .into_iter()
                .enumerate()
                .filter(|(_, tab)| !hidden(*tab, cx))
                .collect::<Vec<_>>()
                .into_iter()
                .map(|(i, tab)| self.tab(i, tab, cx).into_any_element())
                .collect();
        let nav = store::nav(cx);
        let chosen = Tab::ALL.iter().position(|tab| *tab == nav.tab).filter(|_| !nav.settings);
        let highlight = self.glide.back(chosen, c(ACCENT), px(10.));
        let account = self.account(cx);
        let mut tabs = tabs.into_iter();
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_between()
            .bg(c(BG_SECONDARY))
            .border_r_1()
            .border_color(c(BORDER_SUBTLE))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .p(px(14.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(mark(px(34.)))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .items_start()
                                    .gap(px(3.))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .line_height(px(14.))
                                            .font_weight(FontWeight::EXTRA_BOLD)
                                            .child("TORA"),
                                    )
                                    .child(
                                        div()
                                            .px(px(6.))
                                            .rounded(px(5.))
                                            .bg(ca(ACCENT, 0.15))
                                            .text_color(c(ACCENT))
                                            .text_size(px(10.))
                                            .line_height(px(15.))
                                            .child(format!("preview {}", super::identity::VERSION)),
                                    ),
                            )
                            .child(
                                crate::ui::widgets::icon_box("settings", "settings", settings_open)
                                    .role(gpui::Role::Button)
                                    .aria_label("Settings")
                                    .tooltip(|window, cx| {
                                        let text = keymap::with_hint("Settings", "settings", cx);
                                        gpui_component::tooltip::Tooltip::new(text).build(window, cx)
                                    })
                                    .on_click(move |_, _, cx| {
                                        if settings_open { nav::close_settings(cx) } else { nav::open_settings(0, cx) }
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .id("quick-jump")
                            .role(gpui::Role::Button)
                            .aria_label("Quick jump")
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .h(px(38.))
                            .px(px(12.))
                            .rounded(px(12.))
                            .bg(c(BG_PRIMARY))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .text_size(px(13.))
                            .text_color(c(TEXT_SECONDARY))
                            .cursor_pointer()
                            .hover(|s| s.border_color(ca(ACCENT, 0.5)).text_color(c(TEXT_PRIMARY)))
                            .child(icon("search").size(px(15.)).text_color(c(ACCENT)))
                            .child(div().flex_1().child("Quick Jump"))
                            .children(palette.map(keys))
                            .on_click(|_, _, cx| nav::set_palette(true, cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .relative()
                            .child(highlight)
                            .children(tabs.next())
                            .child(div().my(px(6.)).mx(px(4.)).h(px(1.)).bg(c(BORDER_SUBTLE)))
                            .children(tabs),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .p(px(12.))
                    .child(
                        div()
                            .id("shortcuts")
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .h(px(32.))
                            .px(px(12.))
                            .rounded(px(10.))
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_SECONDARY))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_TERTIARY)).text_color(c(TEXT_PRIMARY)))
                            .child(icon("keyboard").size(px(15.)))
                            .child(div().flex_1().child("Shortcuts"))
                            .children(sheet.map(keys))
                            .on_click(|_, window, cx| super::shell::show_shortcuts(window, cx)),
                    )
                    .child(account),
            )
    }
}
