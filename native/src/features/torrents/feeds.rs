//! The feeds: the ones that are read, and the ones searches go to.

use gpui::{div, prelude::*, px, App, Context, Div, Entity, FontWeight, Stateful, Subscription, Window};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::PopupMenuItem;
use gpui_component::switch::Switch;
use gpui_component::{Sizable as _, WindowExt as _};
use tora_core::torrents::config::{SearchFeed, TorrentFeed};
use tora_core::torrents::feed::{has_title_placeholder, is_feed_url, search_url, url_host};

use super::rules::{card, drag_row, line, List};
use super::Torrents;
use crate::model::torrents::{display_url, nyaa_feed, CATEGORIES};
use crate::store::{self, torrents};
use crate::ui::dialogs::ask;
use crate::ui::popup;
use crate::ui::theme::*;
use crate::ui::widgets::{chip, icon, icon_button, segmented, text_button, tip};

fn address(name: String, url: &str, on: bool) -> Div {
    let url = display_url(url);
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(1.))
        .when(!on, |el| el.opacity(0.5))
        .child(div().truncate().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(name))
        .child(div().truncate().text_size(px(11.)).text_color(c(TEXT_MUTED)).child(url))
}

fn add(id: &'static str, label: &'static str) -> Stateful<Div> {
    super::action(id, "plus", label.into(), true).h(px(30.))
}

pub fn view(cx: &mut Context<Torrents>) -> Div {
    let Some(rules) = store::torrents(cx).rules.clone() else { return div() };
    let feeds = rules.feeds.iter().enumerate().map(|(i, f)| {
        let (id, edited, name) = (f.id, f.clone(), f.name.clone());
        drag_row(List::Feeds, i, f.name.clone(), |from, to, cx| {
            torrents::feeds(cx, |all| *all = crate::model::torrents::moved(std::mem::take(all), from, to))
        })
        .child(
            Switch::new(("feed-on", id as u64)).small().checked(f.enabled).accessibility_label(f.name.clone()).on_change(
                move |on, _, cx| {
                    let on = *on;
                    torrents::feeds(cx, |all| all.iter_mut().filter(|f| f.id == id).for_each(|f| f.enabled = on))
                },
            ),
        )
        .child(address(f.name.clone(), &f.url, f.enabled))
        .child(icon_button(("edit-feed", id as u64), "pencil", "Edit").on_click(move |_, window, cx| {
            edit(Draft { id: Some(edited.id), search: false, name: edited.name.clone(), url: edited.url.clone() }, window, cx)
        }))
        .child(icon_button(("drop-feed", id as u64), "trash", "Delete").on_click(move |_, window, cx| {
            let act = move |cx: &mut App| torrents::feeds(cx, |all| all.retain(|f| f.id != id));
            ask(format!("Delete “{name}”?"), "Its releases are no longer read.", "Delete", true, act, window, cx)
        }))
    });
    let last = rules.searches.len() == 1;
    let searches = rules.searches.iter().enumerate().map(|(i, f)| {
        let (id, edited, name) = (f.id, f.clone(), f.name.clone());
        drag_row(List::Searches, i, f.name.clone(), |from, to, cx| {
            torrents::searches(cx, |all| *all = crate::model::torrents::moved(std::mem::take(all), from, to))
        })
        .child(address(f.name.clone(), &f.url, true))
        .child(icon_button(("edit-search", id as u64), "pencil", "Edit").on_click(move |_, window, cx| {
            edit(Draft { id: Some(edited.id), search: true, name: edited.name.clone(), url: edited.url.clone() }, window, cx)
        }))
        .when(!last, |el| {
            el.child(icon_button(("drop-search", id as u64), "trash", "Delete").on_click(move |_, window, cx| {
                let act = move |cx: &mut App| torrents::searches(cx, |all| all.retain(|f| f.id != id));
                ask(format!("Delete “{name}”?"), "Searches no longer go there.", "Delete", true, act, window, cx)
            }))
        })
    });
    let new = |search| Draft { id: None, search, name: String::new(), url: String::new() };
    super::rules::column()
        .child(
            card("rss", "Feeds", "Read when you refresh, and as often as the settings say. Any site's RSS address works.")
                .children(feeds)
                .when(rules.feeds.is_empty(), |el| el.child(line("No feeds yet.")))
                .child(div().flex().p(px(12.)).child(add("add-feed", "Add a feed").on_click(move |_, window, cx| edit(new(false), window, cx)))),
        )
        .child(
            card("search", "Search feeds", "Where searches look: %title% in the address becomes what you search for.")
                .children(searches)
                .child(div().flex().p(px(12.)).child(add("add-search", "Add a search feed").on_click(move |_, window, cx| edit(new(true), window, cx)))),
        )
}

struct Draft {
    /// `None`: a new one
    id: Option<i64>,
    search: bool,
    name: String,
    url: String,
}

/// What was searched for, as a feed of its own.
pub fn from_search(text: &str, window: &mut Window, cx: &mut App) {
    let Some(rules) = store::torrents(cx).rules.clone() else { return };
    let feed = tora_core::torrents::config::resolve_search_feed(&rules.searches, rules.options.search_feed_id);
    edit(Draft { id: None, search: false, name: text.to_string(), url: search_url(&feed.url, text) }, window, cx)
}

fn edit(draft: Draft, window: &mut Window, cx: &mut App) {
    let title = match (draft.id.is_some(), draft.search) {
        (true, false) => "Edit the feed",
        (true, true) => "Edit the search feed",
        (false, false) => "Add a feed",
        (false, true) => "Add a search feed",
    };
    let view = cx.new(|cx| FeedDialog::new(draft, window, cx));
    let first = view.read(cx).url.clone();
    window.open_dialog(cx, move |dialog, _, _| dialog.title(title).w(px(520.)).child(view.clone()));
    window.defer(cx, move |window, cx| first.update(cx, |input, cx| input.focus(window, cx)));
}

struct FeedDialog {
    id: Option<i64>,
    search: bool,
    name: Entity<InputState>,
    url: Entity<InputState>,
    /// The helper that writes a Nyaa address: shown, its category and filter, and the words
    nyaa: bool,
    category: usize,
    filter: u8,
    words: Entity<InputState>,
    error: Option<&'static str>,
    _subscriptions: Vec<Subscription>,
}

impl FeedDialog {
    fn new(draft: Draft, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = |cx: &mut Context<Self>, window: &mut Window, value: String, hint: &'static str| {
            cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(value))
        };
        let example = if draft.search { "https://nyaa.si/?page=rss&q=%title%" } else { "https://subsplease.org/rss/?r=1080" };
        let name = field(cx, window, draft.name, "Named after the site when empty");
        let url = field(cx, window, display_url(&draft.url), example);
        let words = field(cx, window, String::new(), "1080p HEVC");
        let mut _subscriptions = Vec::new();
        for input in [&name, &url] {
            _subscriptions.push(cx.subscribe_in(input, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.save(window, cx),
                InputEvent::Change => {
                    this.error = None;
                    cx.notify();
                }
                _ => {}
            }));
        }
        _subscriptions.push(cx.subscribe_in(&words, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => this.save(window, cx),
            InputEvent::Change => this.build(window, cx),
            _ => {}
        }));
        let (id, search) = (draft.id, draft.search);
        Self { id, search, name, url, nyaa: false, category: 0, filter: 0, words, error: None, _subscriptions }
    }

    fn build(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let words = self.words.read(cx).value().to_string();
        let url = nyaa_feed(&words, CATEGORIES[self.category].0, self.filter, self.search);
        self.url.update(cx, |input, cx| input.set_value(url, window, cx));
        self.error = None;
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.url.read(cx).value().trim().to_string();
        let name = self.name.read(cx).value().trim().to_string();
        self.error = if !is_feed_url(&url) {
            Some("The address starts with http:// or https://")
        } else if self.search && !has_title_placeholder(&url) {
            Some("Put %title% in the address where the search goes")
        } else {
            None
        };
        if self.error.is_some() {
            return cx.notify();
        }
        let name = if name.is_empty() { url_host(&url) } else { name };
        let id = self.id;
        if self.search {
            torrents::searches(cx, |all| match all.iter_mut().find(|f| Some(f.id) == id) {
                Some(f) => (f.name, f.url) = (name, url),
                None => all.push(SearchFeed { id: torrents::free_id(all.iter().map(|f| f.id)), name, url }),
            });
        } else {
            torrents::feeds(cx, |all| match all.iter_mut().find(|f| Some(f.id) == id) {
                Some(f) => (f.name, f.url) = (name, url),
                None => {
                    let mut feed = TorrentFeed::new(name, url);
                    feed.id = torrents::free_id(all.iter().map(|f| f.id));
                    all.push(feed)
                }
            });
        }
        window.close_dialog(cx);
    }

    fn helper(&self, cx: &mut Context<Self>) -> Div {
        let view = cx.entity();
        let again = {
            let view = view.clone();
            move |change: Box<dyn FnOnce(&mut Self)>, cx: &mut App| {
                let view = view.clone();
                store::in_window(cx, move |window, cx| {
                    view.update(cx, |this, cx| {
                        change(this);
                        this.build(window, cx);
                    })
                })
            }
        };
        let now = self.category;
        let category = chip("nyaa-category", CATEGORIES[now].1, false)
            .role(gpui::Role::Button)
            .h(px(30.))
            .child(icon("chevron-down").size(px(12.)))
            .on_click({
                let again = again.clone();
                move |event, window, cx| {
                    let again = again.clone();
                    popup::open(event.position(), window, cx, move |mut menu, _, _| {
                        for (i, (_, label)) in CATEGORIES.iter().enumerate() {
                            let again = again.clone();
                            menu = menu.item(PopupMenuItem::new(*label).checked(i == now).on_click(move |_, _, cx| {
                                again(Box::new(move |this| this.category = i), cx)
                            }));
                        }
                        menu
                    })
                }
            });
        let filters = [(0u8, "Everyone".into()), (1, "No remakes".into()), (2, "Trusted only".into())];
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(10.))
            .bg(ca(BG_TERTIARY, 0.5))
            .child(div().flex().flex_wrap().items_center().gap(px(8.)).child(category).child(segmented(
                "nyaa-filter",
                filters,
                &self.filter,
                move |filter, cx: &mut App| again(Box::new(move |this| this.filter = filter), cx),
            )))
            .child(Input::new(&self.words).small().aria_label("Words every release has"))
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(c(TEXT_MUTED))
                    .child(if self.search { "Words added to every search" } else { "Words every release has" }),
            )
    }
}

fn label(text: &'static str) -> Div {
    div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(c(TEXT_SECONDARY)).child(text)
}

impl Render for FeedDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div().flex().flex_col().gap(px(6.)).child(label("Address")).child(Input::new(&self.url).aria_label("Address")),
            )
            .child(if self.nyaa {
                self.helper(cx).into_any_element()
            } else {
                div()
                    .flex()
                    .child(
                        text_button("nyaa", "Put a Nyaa address together…")
                            .tooltip(tip("Replaces the address above"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.nyaa = true;
                                this.build(window, cx);
                            })),
                    )
                    .into_any_element()
            })
            .child(div().flex().flex_col().gap(px(6.)).child(label("Name")).child(Input::new(&self.name).aria_label("Name")))
            .children(self.error.map(|e| div().text_size(px(12.)).text_color(c(ROSE_400)).child(e)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(Button::new("cancel").label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(
                        Button::new("save")
                            .primary()
                            .label("Save")
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}
