//! The History tab: every watched episode, newest first, and one anime's episodes over time.

pub mod import;
mod picker;
mod timeline;

use std::sync::Arc;

use gpui::{
    div, prelude::*, px, App, Context, Div, Entity, FocusHandle, Focusable, FontWeight, MouseButton, SharedString, Stateful,
    Subscription, Window,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::spinner::Spinner;
use gpui_component::Sizable as _;
use tora_core::db::{HistoryQuery, HistoryRow, HistoryTitles, TimelineEpisode};

use crate::app::keymap::{MoveDown, MoveUp};
use crate::features::anime_menu;
use crate::features::nowplaying::dashboard::cover;
use crate::model::dates::{local, now_unix};
use crate::model::fuzzy::Record;
use crate::model::history::{self, day_label, row_episodes, title_filter, title_records, HistoryPage, Line, Months, Source};
use crate::model::navigation::Tab;
use crate::model::rows::PAD;
use crate::store::{self, nav, records, session, Store, Tone};
use crate::ui::popup;
use crate::ui::scroller::{self, Scroller, Scrolls};
use crate::ui::theme::*;
use crate::ui::widgets::{empty, icon, icon_button, segmented, tag, text_button, tip};

/// Rows per load
const PAGE: usize = 100;
/// The most the engine gives at once
const MOST: usize = 500;
const DAY: f32 = 42.;
const ROW: f32 = 56.;

/// What was asked for, and the state of the history then.
#[derive(Clone, PartialEq)]
struct Ask {
    page: HistoryPage,
    account: u64,
    version: (u64, u64),
}

pub struct HistoryTab {
    focus: FocusHandle,
    scroller: Scroller,
    text: Entity<InputState>,
    rows: Vec<HistoryRow>,
    lines: Vec<Line>,
    more: bool,
    loaded: bool,
    loading: bool,
    asked: Option<Ask>,
    /// Counts the loads: only the last one's rows are taken
    load: u64,
    /// The titles the search runs over, for one version of the history
    titles: Option<((u64, u64), Vec<HistoryTitles>, Vec<Record>)>,
    watched: Option<(i64, Vec<TimelineEpisode>)>,
    picker: bool,
    months: Months,
    /// The month a range starts from
    anchor: Option<i32>,
    _typed: Subscription,
}

impl Scrolls for HistoryTab {
    fn scroller(&mut self) -> &mut Scroller {
        &mut self.scroller
    }
}

/// The history as another view of it: the period or source changes in place.
fn show(change: impl FnOnce(&mut HistoryPage), cx: &mut App) {
    nav::alter(|p| change(&mut p.history), cx)
}

/// What the page shows; without imported activity there is only one source.
fn page(cx: &App) -> HistoryPage {
    let mut page = store::nav(cx).pages.history.clone();
    if !records::shown(cx) {
        page.source = Source::Local;
    }
    page
}

impl HistoryTab {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        store::follow(&[Store::Nav, Store::Session, Store::List, Store::Records], cx);
        let text = cx.new(|cx| InputState::new(window, cx).placeholder("Search the history"));
        let _typed = cx.subscribe(&text, |_, text, event, cx| {
            if matches!(event, InputEvent::Change) {
                let text = text.read(cx).value().trim().to_string();
                if store::nav(cx).pages.history.search != text {
                    show(|p| p.search = text, cx);
                }
            }
        });
        Self {
            focus: cx.focus_handle(),
            scroller: Scroller::default(),
            text,
            rows: Vec::new(),
            lines: Vec::new(),
            more: false,
            loaded: false,
            loading: false,
            asked: None,
            load: 0,
            titles: None,
            watched: None,
            picker: false,
            months: Months::default(),
            anchor: None,
            _typed,
        }
    }

    pub fn focus_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if store::nav(cx).pages.history.anime.is_none() {
            self.text.update(cx, |text, cx| {
                text.focus(window, cx);
                text.select_all(window, cx);
            });
        }
    }

    /// Esc, one thing at a time: true when it did something.
    pub fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let page = store::nav(cx).pages.history.clone();
        if page.anime.is_some() {
            show(|p| p.anime = None, cx);
        } else if !page.search.is_empty() {
            self.text.update(cx, |text, cx| text.set_value("", window, cx));
            show(|p| p.search.clear(), cx);
        } else if page.period.is_some() {
            show(|p| p.period = None, cx);
        } else {
            return false;
        }
        true
    }

    // -----------------------------------------------------------------------------------------------

    fn ensure(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let list = store::list(cx);
        let ask = Ask { page: page(cx), account: list.account, version: (list.revision, store::records(cx).version) };
        if self.text.read(cx).value().trim() != ask.page.search && !self.text.focus_handle(cx).is_focused(window) {
            let (text, search) = (self.text.clone(), ask.page.search.clone());
            cx.defer_in(window, move |_, window, cx| text.update(cx, |t, cx| t.set_value(search, window, cx)));
        }
        if self.asked.as_ref() == Some(&ask) {
            return;
        }
        let before = self.asked.replace(ask.clone());
        if let Some((id, _)) = &ask.page.anime {
            return self.read_timeline(*id, cx);
        }
        // The rows are still those of the last search: only what happened since is missing
        let same = before.is_some_and(|b| {
            let anime = b.page.anime.is_some();
            b.account == ask.account && HistoryPage { anime: None, ..b.page } == ask.page && (!anime || self.loaded)
        });
        let count = if same { self.rows.len().max(PAGE) } else { PAGE };
        if !same {
            self.loaded = false;
            if store::nav(cx).scroll_to.is_none() {
                self.scroller.jump(0.);
            }
        }
        self.read(count, false, cx);
    }

    /// `count` rows from the newest, or that many `more`.
    fn read(&mut self, count: usize, more: bool, cx: &mut Context<Self>) {
        let Some(ask) = self.asked.clone() else { return };
        self.load += 1;
        self.loading = true;
        let load = self.load;
        if !ask.page.search.is_empty() && self.titles.as_ref().is_none_or(|(v, ..)| *v != ask.version) {
            return self.read_titles(ask, count, cx);
        }
        let title_filter = self
            .titles
            .as_ref()
            .filter(|_| !ask.page.search.is_empty())
            .map(|(_, rows, records)| title_filter(rows, records, &ask.page.search));
        let (from, to) = ask.page.period.map(|p| p.bounds()).unzip();
        let mut query = HistoryQuery {
            source: ask.page.source.query(),
            title_filter,
            from,
            to,
            before: more.then(|| self.rows.last().map(|r| r.cursor)).flatten(),
            ..HistoryQuery::default()
        };
        let view = cx.weak_entity();
        store::run(
            cx,
            move |core| async move {
                core.blocking(move |db| {
                    let mut rows: Vec<HistoryRow> = Vec::new();
                    loop {
                        let limit = (count - rows.len()).min(MOST);
                        query.limit = limit as u32;
                        let next = db.list_history(&query)?;
                        let full = next.len() == limit;
                        rows.extend(next);
                        query.before = rows.last().map(|r| r.cursor);
                        if !full || rows.len() >= count {
                            return Ok((rows, full));
                        }
                    }
                })
                .await
            },
            move |result, cx| {
                let _ = view.update(cx, |this, cx| {
                    if this.load != load {
                        return;
                    }
                    this.loading = false;
                    this.loaded = true;
                    match result {
                        Ok((rows, full)) => {
                            if more { this.rows.extend(rows) } else { this.rows = rows }
                            this.more = full;
                            this.lines = history::lines(&this.rows);
                        }
                        Err(e) => {
                            this.more = false;
                            store::toast(cx, Tone::Error, format!("The history could not be read: {e}"));
                        }
                    }
                    cx.notify();
                });
            },
        );
    }

    fn read_titles(&mut self, ask: Ask, count: usize, cx: &mut Context<Self>) {
        let (load, view) = (self.load, cx.weak_entity());
        store::run(
            cx,
            |core| async move { core.blocking(|db| db.history_titles()).await },
            move |titles, cx| {
                let titles = titles.unwrap_or_default();
                let list = store::list(cx);
                let records = title_records(&titles, |id| list.get(id));
                let _ = view.update(cx, |this, cx| {
                    this.titles = Some((ask.version, titles, records));
                    if this.load == load {
                        this.read(count, false, cx);
                    }
                });
            },
        );
    }

    fn read_timeline(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.watched.as_ref().is_some_and(|(of, _)| *of != id) {
            self.watched = None;
        }
        let view = cx.weak_entity();
        store::run(
            cx,
            move |core| async move { core.blocking(move |db| db.history_timeline(id)).await },
            move |episodes, cx| {
                let _ = view.update(cx, |this, cx| {
                    let wanted = this.asked.as_ref().and_then(|a| a.page.anime.as_ref()).map(|(id, _)| *id);
                    if wanted == Some(id) {
                        this.watched = Some((id, episodes.unwrap_or_default()));
                        cx.notify();
                    }
                });
            },
        );
    }

    // -----------------------------------------------------------------------------------------------

    fn toolbar(&self, cx: &mut Context<Self>) -> Div {
        let page = page(cx);
        let tracker = session(cx).tracker_name();
        let refreshing = store::records(cx).refreshing;
        let can_refresh = store::records(cx).has_import() && session(cx).signed_in() && !store::records(cx).status.active;
        let bar = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(PAD))
            .py(px(12.))
            .border_b_1()
            .border_color(c(BORDER_SUBTLE));
        if page.anime.is_some() {
            return bar.child(
                text_button("all-history", "Whole history")
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .on_click(|_, _, cx| show(|p| p.anime = None, cx)),
            );
        }
        bar.child(
            div().w(px(250.)).child(
                Input::new(&self.text)
                    .aria_label("Search the history")
                    .cleanable(true)
                    .prefix(icon("search").size(px(14.)).text_color(c(TEXT_MUTED))),
            ),
        )
        .child(self.period(&page, cx))
        .child(div().flex_1())
        .when(self.loading, |el| el.child(Spinner::new().small()))
        .when(records::shown(cx), |el| {
            el.child(segmented(
                "history-source",
                [(Source::All, "All".into()), (Source::Tracker, tracker.clone().into()), (Source::Local, "Tora".into())],
                &page.source,
                |source, cx| show(|p| p.source = source, cx),
            ))
        })
        .when(can_refresh, |el| {
            el.child(if refreshing {
                Spinner::new().small().into_any_element()
            } else {
                icon_button("history-refresh", "refresh-cw", format!("Get what is new on {tracker}"))
                    .on_click(|_, _, cx| records::refresh(cx))
                    .into_any_element()
            })
        })
    }

    fn day(&self, day: chrono::NaiveDate, count: &str, cx: &App) -> Div {
        div()
            .size_full()
            .flex()
            .items_end()
            .gap(px(8.))
            .pb(px(6.))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::BOLD)
                    .child(day_label(day, local(now_unix()).date(), &session(cx).dates())),
            )
            .child(div().text_size(px(11.5)).text_color(c(TEXT_MUTED)).child(count.to_string()))
            .child(div().flex_1().h(px(1.)).mb(px(7.)).bg(c(BORDER_SUBTLE)))
    }

    fn row(&self, index: usize, page: &HistoryPage, cx: &mut Context<Self>) -> Stateful<Div> {
        let r = &self.rows[index];
        let entry = r.anime_id.and_then(|id| store::list(cx).get(id));
        let title = entry.map_or(r.anime_title.clone(), |a| session(cx).titles().title(a).to_string());
        let picture = entry.map(|a| a.cover_image.clone()).filter(|u| !u.is_empty()).or(r.cover.clone()).unwrap_or_default();
        let dates = session(cx).dates();
        let tracker = session(cx).tracker_name();
        let remote = r.kind == "anilist";
        let correction = r.progress_from.is_some();
        let about = if remote {
            format!("{} on {tracker}", if r.rewatch { "Rewatched" } else { "Watched" })
        } else if correction {
            "Progress corrected".into()
        } else if r.player_name == "Manual" {
            "Manual update".into()
        } else if r.file_name.is_empty() {
            r.player_name.clone()
        } else {
            format!("{} · {}", r.player_name, r.file_name)
        };
        let on_list = entry.map(|a| a.id);
        let row = div()
            .id(("row", index))
            .size_full()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(8.))
            .rounded(px(10.))
            .hover(|s| s.bg(c(BG_TERTIARY)))
            .child(
                div()
                    .id(("cover", index))
                    .flex_none()
                    .child(cover(&picture, 32., 45.))
                    .when_some(on_list, |el, id| {
                        el.role(gpui::Role::Button)
                            .aria_label("Open the details")
                            .cursor_pointer()
                            .tooltip(tip("Open the details"))
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                nav::open_drawer(id, cx)
                            })
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(13.))
                            .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(title.clone()))
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(if correction { c(TEXT_MUTED) } else { c(ACCENT) })
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(row_episodes(r)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(11.5))
                            .text_color(c(TEXT_MUTED))
                            .when(remote && page.source == Source::All, |el| el.child(tag(tracker.clone(), c(SKY_400))))
                            .when(correction, |el| el.child(icon("undo-2").size(px(12.)).text_color(c(TEXT_MUTED))))
                            .child(div().min_w_0().truncate().child(about)),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .text_color(c(TEXT_SECONDARY))
                    .when(r.scrobbled_to_tracker && !remote && r.player_name != "Manual", |el| {
                        el.child(
                            div()
                                .id(("sent", index))
                                .tooltip(tip(format!("Sent to {tracker}")))
                                .child(icon("cloud-check").size(px(14.)).text_color(c(EMERALD_400))),
                        )
                    })
                    .child(dates.time(local(r.timestamp_unix))),
            );
        let Some(id) = r.anime_id else { return row };
        row.role(gpui::Role::Button)
            .aria_label(format!("{title}, {}", row_episodes(r)))
            .cursor_pointer()
            .on_click({
                let title = title.clone();
                move |_, _, cx| open_anime(id, title.clone(), cx)
            })
            .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                cx.stop_propagation();
                let title: Arc<str> = title.clone().into();
                popup::open(event.position, window, cx, move |menu, window, cx| {
                    anime_menu::build_mixed(vec![(id, title.to_string())], None, menu, window, cx)
                });
            })
    }

    fn nothing(&self, page: &HistoryPage, cx: &App) -> Div {
        let tracker = session(cx).tracker_name();
        let (title, hint): (String, SharedString) = if !self.loaded {
            ("Reading the history".into(), "".into())
        } else if !page.search.is_empty() {
            let when = page.period.map_or(String::new(), |p| format!(" in {}", p.label(&session(cx).dates())));
            (format!("Nothing called “{}”{when}", page.search), "Titles in any language are searched, and your own names for an anime.".into())
        } else if let Some(period) = page.period {
            (format!("Nothing watched in {}", period.label(&session(cx).dates())), "".into())
        } else if page.source == Source::Tracker {
            let known = store::records(cx).has_import();
            let title = if known { format!("Tora logged everything {tracker} has") } else { format!("Nothing imported from {tracker} yet") };
            (title, "".into())
        } else {
            ("Nothing watched yet".into(), "Episodes you play or mark as watched are listed here.".into())
        };
        empty("clock", title, hint)
    }

    fn body(&mut self, page: &HistoryPage, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        self.scroller.frame(Some(Tab::History), window, cx);
        if let Some((id, title)) = &page.anime {
            let content = self.timeline(*id, title, cx);
            return scroller::page("timeline-scroll", &self.scroller.handle, content, cx);
        }
        if self.lines.is_empty() || !self.loaded && self.rows.is_empty() {
            return self.nothing(page, cx).into_any_element();
        }
        let (top, view) = (self.scroller.top(), self.scroller.view());
        let (mut y, mut seen) = (8., Vec::new());
        for (i, line) in self.lines.iter().enumerate() {
            let h = if matches!(line, Line::Day { .. }) { DAY } else { ROW };
            if y + h >= top - 200. && y <= top + view + 200. {
                seen.push((i, y, h));
            }
            y += h;
        }
        if self.more && !self.loading && top + view * 2. > y {
            // Not while this view is drawn
            cx.defer_in(window, |this, _, cx| {
                if this.more && !this.loading {
                    this.read(PAGE, true, cx);
                }
            });
        }
        let lines = seen.into_iter().map(|(i, y, h)| {
            let el = div().absolute().left(px(PAD)).right(px(PAD)).top(px(y)).h(px(h));
            match &self.lines[i] {
                Line::Day { day, count } => el.child(self.day(*day, count, cx)),
                Line::Row(r) => el.child(self.row(*r, page, cx)),
            }
        });
        let content = div().relative().w_full().h(px(y + 24.)).children(lines.collect::<Vec<_>>());
        scroller::page("history-scroll", &self.scroller.handle, content, cx)
    }

    fn scroll_by(&mut self, by: f32, cx: &mut Context<Self>) {
        let to = self.scroller.target() + by;
        self.scroller.glide_to(to);
        cx.notify();
    }
}

/// One anime's episodes over time.
pub fn open_anime(id: i64, title: String, cx: &mut App) {
    let page = HistoryPage { anime: Some((id, title)), ..store::nav(cx).pages.history.clone() };
    nav::open_history(page, cx)
}

impl Focusable for HistoryTab {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for HistoryTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure(window, cx);
        let page = page(cx);
        let strip = (page.anime.is_none() && page.source != Source::Local || !records::shown(cx) && page.anime.is_none())
            .then(|| import::strip(cx))
            .flatten();
        div()
            .id("history")
            .key_context("List")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.scroll_by(-ROW * 2., cx)))
            .on_action(cx.listener(|this, _: &MoveDown, _, cx| this.scroll_by(ROW * 2., cx)))
            .child(self.toolbar(cx))
            .children(strip.map(|s| div().flex_none().px(px(PAD)).pt(px(12.)).child(s)))
            .child(div().flex_1().min_h(px(0.)).child(self.body(&page, window, cx)))
    }
}
