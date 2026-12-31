//! The Search tab: any anime the tracker knows.

use std::collections::HashSet;
use std::rc::Rc;

use gpui::{div, prelude::*, px, App, Context, Entity, FocusHandle, Focusable, Subscription, Window};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::spinner::Spinner;
use gpui_component::Sizable as _;
use tora_core::trackers::{MediaMetadata, SeasonalAnime};

use crate::features::browse::{Field, Shown};
use crate::model::format::plural;
use crate::model::navigation::Tab;
use crate::model::rows::PAD;
use crate::model::season_list::{Part, Section, Tags};
use crate::store::{self, list, nav, prefs, session, Store};
use crate::app::keymap::with_hint;
use crate::ui::bar::small_button;
use crate::ui::theme::*;
use crate::ui::widgets::{empty, icon, text_button};

pub struct Search {
    field: Entity<Field>,
    text: Entity<InputState>,
    items: Option<Rc<Vec<SeasonalAnime>>>,
    /// What was asked for, and for which account
    asked: Option<(String, u64)>,
    loading: bool,
    error: Option<String>,
    extended: bool,
    _subscriptions: Vec<Subscription>,
}

impl Search {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        store::follow(&[Store::Nav, Store::Session], cx);
        let text = cx.new(|cx| InputState::new(window, cx).placeholder("Search by title, in any language"));
        let subscriptions = vec![
            cx.subscribe(&text, |this, text, event, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let query = text.read(cx).value().trim().to_string();
                    this.submit(query, cx);
                }
            }),
            // Back, or a search from elsewhere: the field follows
            cx.observe_in(&store::nav_entity(cx), window, |this, nav, window, cx| {
                let query = nav.read(cx).pages.search.clone();
                if this.asked.as_ref().is_none_or(|(asked, _)| *asked != query) {
                    this.text.update(cx, |input, cx| {
                        if input.value() != query.as_str() {
                            input.set_value(query, window, cx);
                        }
                    });
                }
            }),
            cx.observe(&store::prefs_entity(cx), |this, _, cx| {
                if this.extended != store::prefs(cx).seasons.extended {
                    this.show(false, cx);
                }
            }),
        ];
        let query = store::nav(cx).pages.search.clone();
        if !query.is_empty() {
            text.update(cx, |input, cx| input.set_value(query, window, cx));
        }
        Self {
            field: cx.new(|cx| Field::new(Tab::Search, false, cx)),
            text,
            items: None,
            asked: None,
            loading: false,
            error: None,
            extended: false,
            _subscriptions: subscriptions,
        }
    }

    fn submit(&mut self, query: String, cx: &mut Context<Self>) {
        if query.is_empty() {
            return;
        }
        if store::nav(cx).pages.search == query {
            // The same again: ask again
            self.asked = None;
            return cx.notify();
        }
        nav::search(query, cx);
    }

    fn ensure(&mut self, cx: &mut Context<Self>) {
        let ask = (store::nav(cx).pages.search.trim().to_string(), store::list(cx).account);
        if self.asked.as_ref() == Some(&ask) {
            return;
        }
        self.asked = Some(ask.clone());
        self.error = None;
        if ask.0.is_empty() {
            self.items = None;
            self.loading = false;
            return;
        }
        self.loading = true;
        let view = cx.weak_entity();
        let query = ask.0.clone();
        store::run(cx, move |core| async move { core.sync.search_anime(&query, None, None).await }, move |found, cx| {
            let _ = view.update(cx, |this, cx| {
                if this.asked.as_ref() != Some(&ask) {
                    return;
                }
                this.loading = false;
                match found {
                    Ok(found) => {
                        list::found(found.iter().cloned(), cx);
                        let full = |entry| SeasonalAnime { entry, popularity: None, metadata: MediaMetadata::default() };
                        this.items = Some(Rc::new(found.into_iter().map(full).collect()));
                        this.show(true, cx);
                    }
                    Err(e) => {
                        this.items = None;
                        this.error = Some(crate::model::format::unreachable(&e).unwrap_or(e));
                    }
                }
                cx.notify();
            });
        });
    }

    fn show(&mut self, fresh: bool, cx: &mut Context<Self>) {
        self.extended = store::prefs(cx).seasons.extended;
        let Some(items) = self.items.clone() else { return };
        let shown = Shown {
            sections: vec![Section { part: Part::All, items: (0..items.len()).collect() }],
            items,
            extended: self.extended,
            tags: Tags::default(),
            aside: HashSet::new(),
        };
        self.field.update(cx, |field, cx| field.set(shown, fresh, cx));
        cx.notify();
    }

    pub fn focus_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.text.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
    }

    /// Esc: true when it did something.
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        self.field.update(cx, |f, cx| f.deselect(cx))
    }

    pub fn selected(&self, cx: &App) -> Vec<i64> {
        self.field.read(cx).selection.ids().to_vec()
    }

    pub fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.field.focus_handle(cx), cx);
        self.field.update(cx, |f, cx| f.arrow(crate::model::selection::Move::Down, false, cx));
    }

    fn body(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let tracker = session(cx).tracker_name();
        if let Some(error) = &self.error {
            return empty("cloud-off", "The search failed", error.clone())
                .child(text_button("retry", "Try again").on_click(cx.listener(|this, _, _, cx| {
                    this.asked = None;
                    cx.notify();
                })))
                .into_any_element();
        }
        match &self.items {
            None if self.loading => empty("globe", format!("Searching {tracker}"), "").into_any_element(),
            None => empty(
                "globe",
                format!("Search {tracker}"),
                "For anime that aren't on your list yet. To look through your own list, just type in the Anime List.",
            )
            .into_any_element(),
            Some(items) if items.is_empty() => empty(
                "search-x",
                format!("Nothing found for “{}”", store::nav(cx).pages.search),
                format!("{tracker} finds titles by their words: try fewer of them, or the Japanese title."),
            )
            .into_any_element(),
            Some(_) => div().size_full().when(self.loading, |el| el.opacity(0.5)).child(self.field.clone()).into_any_element(),
        }
    }
}

impl Focusable for Search {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.items.as_ref().is_some_and(|i| !i.is_empty()) {
            self.field.focus_handle(cx)
        } else {
            self.text.focus_handle(cx)
        }
    }
}

impl Render for Search {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure(cx);
        let count = self.items.as_ref().filter(|i| !i.is_empty()).map(|i| plural(i.len(), "result"));
        let bar = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(PAD))
            .py(px(14.))
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .child(
                div().key_context("ListSearch").flex_1().max_w(px(560.)).child(
                    Input::new(&self.text)
                        .aria_label("Search the tracker")
                        .prefix(icon("search").size(px(15.)).text_color(c(TEXT_MUTED)))
                        .cleanable(true)
                        .h(px(36.)),
                ),
            )
            .child(
                text_button("search-go", "Search")
                    .h(px(36.))
                    .px(px(16.))
                    .rounded(px(10.))
                    .bg(c(ACCENT))
                    .text_color(c(ON_ACCENT))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let query = this.text.read(cx).value().trim().to_string();
                        this.submit(query, cx)
                    })),
            )
            .when(self.loading, |el| el.child(Spinner::new().small()))
            .child(div().flex_1())
            .children(count.map(|n| div().text_size(px(11.5)).text_color(c(TEXT_MUTED)).child(n)))
            .child(
                small_button("search-grid", "layout-grid", with_hint("Posters", "view_grid", cx), !self.extended)
                    .on_click(|_, _, cx| prefs::edit(cx, |p| p.seasons.extended = false)),
            )
            .child(
                small_button("search-extended", "layout-list", with_hint("Large cards", "view_compact", cx), self.extended)
                    .on_click(|_, _, cx| prefs::edit(cx, |p| p.seasons.extended = true)),
            );
        div().size_full().flex().flex_col().child(bar).child(div().flex_1().min_h(px(0.)).child(self.body(cx)))
    }
}
