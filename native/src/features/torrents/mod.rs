//! The Torrents tab: releases of the user's feeds or a search, the feeds, and the rules that pick.

mod board;
mod feeds;
mod menu;
mod query_editor;
mod rules;

use gpui::{div, prelude::*, AnyElement, App, Context, Div, Entity, FocusHandle, Focusable, Stateful, Subscription, Window};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::menu::PopupMenuItem;
use gpui_component::spinner::Spinner;
use gpui_component::Sizable as _;
use tora_core::torrents::config::{resolve_search_feed, SearchFeed, TorrentFeed};

use crate::app::keymap::{MoveDown, MoveUp};
use crate::features::settings::Section;
use crate::model::dates::now_unix;
use crate::model::format::{plural, relative};
use crate::model::rows::PAD;
use crate::model::torrents::{display_url, request, Part, Search, TorrentsPage};
use crate::store::{self, nav, torrents, Store};
use crate::ui::bar::search_field;
use crate::ui::popup;
use crate::ui::scroller::{self, Scroller, Scrolls};
use crate::ui::scale::px;
use crate::ui::theme::*;
use crate::ui::widgets::{chip, icon, icon_button, segmented, text_button, tip};

pub struct Torrents {
    focus: FocusHandle,
    scroller: Scroller,
    text: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl Scrolls for Torrents {
    fn scroller(&mut self) -> &mut Scroller {
        &mut self.scroller
    }
}

/// Something else in the same place.
fn show(change: impl FnOnce(&mut TorrentsPage), cx: &mut App) {
    nav::alter(|p| change(&mut p.torrents), cx)
}

/// The bigger button of a page or a dialog.
fn action(id: &'static str, name: &'static str, label: String, on: bool) -> Stateful<Div> {
    crate::features::anime::hero::button(id, name, label, true)
        .h(px(32.))
        .when(!on, |el| el.opacity(0.4).cursor_default())
}

fn row() -> Div {
    div().flex().flex_wrap().items_center().gap(px(8.))
}

impl Torrents {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        store::follow(&[Store::Nav, Store::Session, Store::List, Store::Torrents], cx);
        let text = cx.new(|cx| InputState::new(window, cx).placeholder("Search every release"));
        let subscriptions = vec![
            cx.subscribe(&text, |_, text, event, cx| match event {
                InputEvent::PressEnter { .. } => {
                    let text = text.read(cx).value().trim().to_string();
                    let now = store::nav(cx).pages.torrents.search.clone();
                    if text.is_empty() {
                        show(|p| p.search = None, cx);
                    } else if now.as_ref().is_some_and(|s| s.text == text) {
                        // The same again: ask again
                        torrents::load(true, cx);
                    } else {
                        nav::show_torrents(Part::Releases, |p| p.search = Some(Search { text, anime: None }), cx);
                    }
                }
                InputEvent::Change if text.read(cx).value().is_empty() => {
                    if store::nav(cx).pages.torrents.search.is_some() {
                        show(|p| p.search = None, cx);
                    }
                }
                _ => {}
            }),
            // Back, or a search from an anime: the field follows
            cx.observe_in(&store::nav_entity(cx), window, |this, nav, window, cx| {
                let search = nav.read(cx).pages.torrents.search.as_ref().map(|s| s.text.clone()).unwrap_or_default();
                this.text.update(cx, |input, cx| {
                    if input.value() != search.as_str() && !input.focus_handle(cx).is_focused(window) {
                        input.set_value(search, window, cx);
                    }
                });
            }),
        ];
        if let Some(search) = store::nav(cx).pages.torrents.search.clone() {
            text.update(cx, |input, cx| input.set_value(search.text, window, cx));
        }
        Self { focus: cx.focus_handle(), scroller: Scroller::default(), text, _subscriptions: subscriptions }
    }

    pub fn focus_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if store::nav(cx).pages.torrents.part != Part::Releases {
            show(|p| p.part = Part::Releases, cx);
        }
        self.text.update(cx, |text, cx| {
            text.focus(window, cx);
            text.select_all(window, cx);
        });
    }

    /// Esc: from a search back to the feeds.
    pub fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let page = &store::nav(cx).pages.torrents;
        if page.part != Part::Releases || page.search.is_none() {
            return false;
        }
        self.text.update(cx, |input, cx| input.set_value("", window, cx));
        show(|p| p.search = None, cx);
        true
    }

    fn scroll_by(&mut self, by: f32, cx: &mut Context<Self>) {
        let to = self.scroller.target() + by;
        self.scroller.glide_to(to);
        cx.notify();
    }

    fn head(&self, page: &TorrentsPage, cx: &mut Context<Self>) -> Div {
        let t = store::torrents(cx);
        let feeds = t.rules.as_ref().map_or(0, |r| r.feeds.len());
        let parts = [
            (Part::Releases, "Releases".into()),
            (Part::Feeds, if feeds > 0 { format!("Feeds ({feeds})").into() } else { "Feeds".into() }),
            (Part::Rules, "Rules".into()),
        ];
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(10.))
            .px(px(PAD))
            .py(px(12.))
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .child(
                row()
                    .child(segmented("torrent-part", parts, &page.part, |part, cx| show(|p| p.part = part, cx)))
                    .when(page.part == Part::Releases, |el| el.child(self.search_field(cx)))
                    // One box, or the last button goes to a line of its own in a narrow window
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(8.))
                            .ml_auto()
                            .when(page.part == Part::Releases, |el| el.children(self.fetching(page, cx)))
                            .child(
                                icon_button("torrent-settings", "settings", "Torrent settings")
                                    .on_click(|_, _, cx| nav::open_settings(Section::Torrents as usize, cx)),
                            ),
                    ),
            )
            .when(page.part == Part::Releases, |el| el.child(self.sources(page, cx)))
    }

    /// The field, and where it searches.
    fn search_field(&self, cx: &mut Context<Self>) -> Div {
        let rules = store::torrents(cx).rules.clone();
        let feed: Option<SearchFeed> = rules.as_ref().map(|r| resolve_search_feed(&r.searches, r.options.search_feed_id));
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div().w(px(240.)).child(
                    search_field(&self.text, "Search releases"),
                ),
            )
            .children(feed.zip(rules).map(|(feed, rules)| {
                let now = feed.id;
                chip("search-feed", format!("on {}", feed.name), false)
                    .role(gpui::Role::Button)
                    .h(px(32.))
                    .max_w(px(220.))
                    .tooltip(tip(display_url(&feed.url)))
                    .child(icon("chevron-down").size(px(12.)))
                    .on_click(move |event, window, cx| {
                        let feeds = rules.searches.clone();
                        popup::open(event.position(), window, cx, move |mut menu, _, _| {
                            for f in &feeds {
                                let id = f.id;
                                menu = menu.item(PopupMenuItem::new(f.name.clone()).checked(id == now).on_click(
                                    move |_, _, cx| torrents::options(cx, |o| o.search_feed_id = Some(id)),
                                ));
                            }
                            menu.separator().item(
                                PopupMenuItem::new("Edit search feeds…")
                                    .icon(icon("pencil"))
                                    .on_click(|_, _, cx| show(|p| p.part = Part::Feeds, cx)),
                            )
                        });
                    })
            }))
    }

    /// How old the board is, Refresh, and the download of what is ticked.
    fn fetching(&self, page: &TorrentsPage, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = store::torrents(cx);
        let at = t.board.as_ref().and_then(|b| b.fetched_at);
        let (requests, sending) = match &t.board {
            Some(board) => (t.choices.picked(board).into_iter().map(|(card, r)| request(r, card)).collect(), t.sending),
            None => (Vec::new(), false),
        };
        let mut all = Vec::new();
        if let Some(at) = at {
            let text = format!("Updated {}", relative(at, now_unix(), false));
            all.push(div().text_size(px(11.5)).text_color(c(TEXT_MUTED)).child(text).into_any_element());
        }
        let label = if page.search.is_some() { "Search again" } else { "Refresh feeds" };
        all.push(if t.loading {
            div().w(px(30.)).flex().justify_center().child(Spinner::new().small()).into_any_element()
        } else {
            icon_button("torrent-refresh", "refresh-cw", label)
                .on_click(|_, _, cx| torrents::load(true, cx))
                .into_any_element()
        });
        let count = requests.len();
        let label = match count {
            _ if sending => "Sending…".to_string(),
            0 => "Download".into(),
            n => format!("Download {n}"),
        };
        all.push(
            action("download-picked", "download", label, count > 0 && !sending)
                .when(count > 0 && !sending, |el| {
                    el.tooltip(tip(format!("Send {} to your torrent app", plural(count, "ticked release"))))
                        .on_click(move |_, _, cx| torrents::download(requests.clone(), cx))
                })
                .into_any_element(),
        );
        all
    }

    /// The feeds as chips, or the search; and what else is shown.
    fn sources(&self, page: &TorrentsPage, cx: &mut Context<Self>) -> Div {
        let t = store::torrents(cx);
        let mut bar = row();
        if let Some(search) = &page.search {
            let known = search.anime.and_then(|id| store::list(cx).get(id));
            let label = match known {
                Some(a) => format!("For {}", store::session(cx).titles().title(a)),
                None => format!("“{}”", search.text),
            };
            let text = search.text.clone();
            bar = bar
                .child(
                    chip("searched", label, true)
                        .role(gpui::Role::Button)
                        .tooltip(tip("Back to the feeds"))
                        .child(icon("x").size(px(12.)))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.back(window, cx);
                        })),
                )
                .child(
                    text_button("save-search", "Save as a feed")
                        .on_click(move |_, window, cx| feeds::from_search(&text, window, cx)),
                );
        } else if let Some(rules) = &t.rules {
            let all = page.feeds.is_none();
            bar = bar.child(
                chip("all-feeds", "All feeds", all)
                    .role(gpui::Role::Button)
                    .on_click(|_, _, cx| show(|p| p.feeds = None, cx)),
            );
            for f in &rules.feeds {
                let on = page.feeds.as_ref().is_some_and(|ids| ids.contains(&f.id));
                let id = f.id;
                let label = if f.enabled { f.name.clone() } else { format!("{} (off)", f.name) };
                bar = bar.child(
                    chip(("feed", id as u64), label, on)
                        .role(gpui::Role::Button)
                        .tooltip(tip(display_url(&f.url)))
                        .on_click(move |_, _, cx| toggle_feed(id, cx)),
                );
            }
        }
        let Some(board) = &t.board else { return bar };
        let unknown = board.cards.iter().filter(|card| card.anime_id.is_none()).count();
        let hidden = board.cards.iter().flat_map(|card| &card.releases).filter(|r| r.discarded_by.is_some()).count();
        bar.child(div().flex_1())
            .when(unknown > 0, |el| {
                el.child(
                    chip("unknown", format!("Not on my list ({unknown})"), t.choices.unknown)
                        .role(gpui::Role::Button)
                        .on_click(|_, _, cx| torrents::choose(cx, |c| c.unknown = !c.unknown)),
                )
            })
            .when(hidden > 0, |el| {
                el.child(
                    chip("hidden", format!("Hidden ({hidden})"), t.choices.hidden)
                        .role(gpui::Role::Button)
                        .tooltip(tip("Releases hidden by your filters"))
                        .on_click(|_, _, cx| torrents::choose(cx, |c| c.hidden = !c.hidden)),
                )
            })
    }
}

fn toggle_feed(id: i64, cx: &mut App) {
    show(
        |p| {
            let mut ids = p.feeds.take().unwrap_or_default();
            match ids.iter().position(|i| *i == id) {
                Some(i) => drop(ids.remove(i)),
                None => ids.push(id),
            }
            p.feeds = (!ids.is_empty()).then_some(ids);
        },
        cx,
    )
}

/// The name of a feed as the user sees it, when it still exists.
fn feed_name(feeds: &[TorrentFeed], id: i64) -> Option<&str> {
    feeds.iter().find(|f| f.id == id).map(|f| f.name.as_str())
}

impl Focusable for Torrents {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Torrents {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Not while this view is drawn
        cx.defer(torrents::ensure);
        let page = store::nav(cx).pages.torrents.clone();
        self.scroller.frame(Some(crate::model::navigation::Tab::Torrents), window, cx);
        let body = match page.part {
            Part::Releases => self.releases(&page, window, cx),
            Part::Feeds => scroller::page("feeds", &self.scroller.handle, feeds::view(cx), cx),
            Part::Rules => scroller::page("rules", &self.scroller.handle, rules::view(cx), cx),
        };
        div()
            .id("torrents")
            .key_context("List")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.scroll_by(-board::RELEASE * 2., cx)))
            .on_action(cx.listener(|this, _: &MoveDown, _, cx| this.scroll_by(board::RELEASE * 2., cx)))
            .child(self.head(&page, cx))
            .child(div().flex_1().min_h(px(0.)).child(body))
    }
}
