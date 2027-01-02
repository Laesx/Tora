//! What to watch next, while nothing plays.

use gpui::{div, img, prelude::*, AnyElement, App, Context, Div, FontWeight, ObjectFit, ScrollHandle, SharedString, Stateful, Window};
use gpui_component::menu::PopupMenuItem;
use gpui_component::scroll::ScrollableElement as _;
use tora_core::app::WatchStats;
use tora_core::db::AnimeEntry;

use super::detection_switch;
use crate::features::anime_menu;
use crate::features::watchlist::cards::{airing_dot, Style};
use crate::model::dates::{local, now_unix};
use crate::model::episodes::unwatched_on_disk;
use crate::model::format::{minutes, plural};
use crate::model::playing::{continue_watching, next_offline, recently_aired, to_finish, totals};
use crate::model::status::status_label;
use crate::store::{self, actions, list, nav, prefs, session, Store};
use crate::ui::covers::optimized_cover_url;
use crate::ui::popup;
use crate::ui::scale::px;
use crate::ui::theme::*;
use crate::ui::widgets::{icon, tag, text_button, tip};

const GAP: f32 = 14.;
/// Rows of Continue watching until "Show all"
const ROWS: usize = 3;
const AIRED_SHOWN: usize = 8;

pub struct Dashboard {
    stats: Option<WatchStats>,
    show_all: bool,
    scroll: ScrollHandle,
}

/// A small cover in a rounded box.
pub fn thumb(a: &AnimeEntry, width: f32, height: f32) -> Div {
    cover(&a.cover_image, width, height)
}

/// A small cover from its address, which may be missing.
pub fn cover(url: &str, width: f32, height: f32) -> Div {
    let url = optimized_cover_url(url, false);
    div().flex_none().relative().w(px(width)).h(px(height)).rounded(px(7.)).bg(c(BG_ELEVATED)).when(!url.is_empty(), |el| {
        el.child(img(SharedString::from(url)).size_full().rounded(px(7.)).object_fit(ObjectFit::Cover))
    })
}

fn card() -> Div {
    div().rounded(px(14.)).bg(c(BG_SECONDARY)).border_1().border_color(c(BORDER_SUBTLE))
}

fn title_row(name: &'static str, text: &'static str, count: usize) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(icon(name).size(px(16.)).text_color(c(ACCENT)))
        .child(div().text_size(px(14.)).font_weight(FontWeight::BOLD).child(text))
        .child(div().text_size(px(12.)).text_color(c(TEXT_MUTED)).child(count.to_string()))
}

/// A number with what it counts.
pub fn tile(name: &'static str, value: String, label: &'static str, note: Option<String>) -> Div {
    card()
        .flex_1()
        .min_w_0()
        .p(px(14.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(icon(name).size(px(16.)).text_color(c(ACCENT)))
                .child(div().text_size(px(20.)).font_weight(FontWeight::EXTRA_BOLD).truncate().child(value)),
        )
        .child(div().mt(px(2.)).text_size(px(12.)).text_color(c(TEXT_SECONDARY)).truncate().child(label))
        .child(div().h(px(15.)).text_size(px(11.)).text_color(c(TEXT_MUTED)).truncate().children(note))
}

fn menu_of(id: i64, el: Stateful<Div>) -> Stateful<Div> {
    el.on_mouse_down(gpui::MouseButton::Right, move |event, window, cx| {
        cx.stop_propagation();
        popup::open(event.position, window, cx, move |menu, window, cx| anime_menu::build(vec![id], menu, window, cx))
    })
}

/// The custom list Continue watching is narrowed to.
pub fn continue_list(cx: &App) -> Option<String> {
    prefs(cx).continue_list.clone().filter(|name| list(cx).list_names.contains(name))
}

impl Dashboard {
    pub fn new(cx: &mut Context<Self>) -> Self {
        store::follow(&[Store::Session, Store::Prefs], cx);
        // Every progress change is in the history too
        cx.observe(&store::list_entity(cx), |this, _, cx| {
            this.read(cx);
            cx.notify();
        })
        .detach();
        let mut this = Self { stats: None, show_all: false, scroll: ScrollHandle::new() };
        this.read(cx);
        this
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        store::run(cx, |core| async move { core.watch_stats().await }, move |stats, cx| {
            let _ = this.update(cx, |this, cx| {
                if let Ok(stats) = stats {
                    this.stats = Some(stats);
                    cx.notify();
                }
            });
        });
    }

    fn tiles(&self, narrow: bool, cx: &App) -> Div {
        let t = totals(list(cx).all());
        let s = self.stats.as_ref();
        let dash = || "–".to_string();
        let change = s.filter(|s| s.episodes_last_week + s.episodes_prev_week > 0).map(|s| {
            match s.episodes_last_week as i64 - s.episodes_prev_week as i64 {
                0 => "same as the week before".to_string(),
                n => format!("{n:+} vs. the week before"),
            }
        });
        // Two in a row when it is narrow
        let tile = |name, value, label, note| tile(name, value, label, note).when(narrow, |el| el.min_w(gpui::relative(0.4)));
        div()
            .flex()
            .flex_wrap()
            .gap(px(GAP))
            .child(tile("film", s.map_or_else(dash, |s| s.episodes_last_week.to_string()), "Episodes in 7 days", change))
            .child(tile("clock", s.map_or_else(dash, |s| minutes(s.minutes_last_week as u64)), "Watched in 7 days", None))
            .children(prefs(cx).library.then(|| {
                let of = (t.anime_on_disk > 0).then(|| format!("of {} anime", t.anime_on_disk));
                tile("hard-drive", t.on_disk.to_string(), "Unwatched on disk", of)
            }))
            .child(tile("tv", t.watching.to_string(), "Watching", (t.airing > 0).then(|| format!("{} airing", t.airing))))
    }

    fn next_card(a: &AnimeEntry, style: &Style, cx: &App) -> Stateful<Div> {
        let id = a.id;
        let next = a.user_progress + 1;
        let away = next_offline(a);
        let library = style.library;
        let more = unwatched_on_disk(a, a.user_progress).saturating_sub(1);
        let hint = if away {
            format!("Episode {next} is offline")
        } else if style.library {
            format!("Play episode {next}")
        } else {
            format!("Episode {next} is out")
        };
        let progress = format!("{}/{}", a.user_progress, a.episodes.map_or("?".into(), |n| n.to_string()));
        let more = if more > 0 { format!("{progress} · {more} more on disk") } else { progress };
        let left = to_finish(a, session(cx).settings.skip_op_ed).map(|(episodes, left)| {
            format!("{} left, about {}", plural(episodes as usize, "episode"), minutes(left))
        });
        let el = div()
            .id(("next", id as u64))
            .group("next")
            .role(gpui::Role::Button)
            .aria_label(format!("{}: {hint}", style.titles.title(a)))
            .flex()
            .items_center()
            .gap(px(11.))
            .h(px(84.))
            .p(px(8.))
            .rounded(px(12.))
            .bg(c(BG_PRIMARY))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .cursor_pointer()
            .hover(|s| s.border_color(ca(ACCENT, 0.6)))
            .when(away, |el| el.opacity(0.6))
            .tooltip(tip(hint))
            .on_click(move |event, _, cx| {
                // As everywhere: with Cmd / Ctrl it opens instead
                if !library || event.modifiers().secondary(cx) { nav::open_anime(id, false, cx) } else { actions::play_episode(id, next, cx) }
            })
            .child(
                thumb(a, 47., 66.)
                    .children(airing_dot(a, 8., style).map(|d| div().absolute().top(px(4.)).left(px(4.)).child(d)))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(7.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(ca(0x000000, 0.55))
                            .text_color(gpui::white())
                            .invisible()
                            .group_hover("next", |s| s.visible())
                            .child(icon("play").size(px(20.))),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).truncate().child(style.titles.title(a).to_string()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if away { c(TEXT_MUTED) } else { c(EMERALD_400) })
                            .when(away, |el| el.child(icon("cloud-off").size(px(12.))))
                            .child(if away { format!("Episode {next} is offline") } else if !library { format!("Episode {next} is out") } else { format!("Episode {next} is ready") }),
                    )
                    .child(div().text_size(px(11.)).text_color(c(TEXT_MUTED)).truncate().child(more))
                    .children(left.map(|t| div().text_size(px(11.)).text_color(c(TEXT_SECONDARY)).truncate().child(t))),
            );
        menu_of(id, el)
    }

    fn filter_chip(now: Option<String>, cx: &App) -> Option<AnyElement> {
        let names = list(cx).list_names.clone();
        if names.is_empty() {
            return None;
        }
        let label = now.clone().unwrap_or_else(|| "All anime".into());
        let chip = crate::ui::widgets::chip("continue-list", label, now.is_some()).child(icon("chevron-down").size(px(12.))).on_click(
            move |event, window, cx| {
                let (names, now) = (names.clone(), now.clone());
                popup::open(event.position(), window, cx, move |menu, _, _| {
                    let set = |name: Option<String>| move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                        let name = name.clone();
                        prefs::edit(cx, |p| p.continue_list = name)
                    };
                    let all = PopupMenuItem::new("All anime").checked(now.is_none()).on_click(set(None));
                    names.iter().fold(menu.item(all).separator(), |menu, name| {
                        menu.item(PopupMenuItem::new(name.clone()).checked(now.as_ref() == Some(name)).on_click(set(Some(name.clone()))))
                    })
                });
            },
        );
        Some(chip.into_any_element())
    }

    fn continue_section(&self, width: f32, style: &Style, cx: &mut Context<Self>) -> Div {
        let filter = continue_list(cx);
        let l = list(cx);
        let found = continue_watching(l.all(), style.library, style.now, |a| filter.as_ref().is_none_or(|name| l.membership(a.id).lists.contains(name)));
        let count = found.len();
        let columns = ((width - 32. + 10.) / 270.).floor().clamp(1., 6.) as usize;
        let shown = if self.show_all { count } else { count.min(columns * ROWS) };
        let cards: Vec<_> = found.into_iter().take(shown).map(|a| Self::next_card(a, style, cx)).collect();
        let nothing = match &filter {
            _ if !style.library => "You're all caught up.".into(),
            Some(name) => format!("No unwatched episodes on disk in “{name}”."),
            None => "No unwatched episodes on disk.".into(),
        };
        let all = (count > columns * ROWS).then(|| {
            text_button("continue-all", if self.show_all { "Show less" } else { "Show all" }).on_click(cx.listener(|this, _, _, cx| {
                this.show_all = !this.show_all;
                cx.notify();
            }))
        });
        card()
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                title_row("circle-play", "Continue watching", count)
                    .children(Self::filter_chip(filter, cx))
                    .child(div().flex_1())
                    .children(all),
            )
            .child(if cards.is_empty() {
                div().py(px(22.)).text_center().text_size(px(12.5)).text_color(c(TEXT_MUTED)).child(nothing).into_any_element()
            } else {
                div().grid().grid_cols(columns as u16).gap(px(10.)).children(cards).into_any_element()
            })
    }

    fn aired(&self, name: &'static str, title: &'static str, all: Vec<&AnimeEntry>, ended: bool, style: &Style) -> Div {
        let rows = all.iter().take(AIRED_SHOWN).map(|a| {
            let id = a.id;
            let (bg, fg) = status_badge(&a.user_status);
            let date = if ended { &a.end_date } else { &a.start_date };
            let el = div()
                .id((title, id as u64))
                .role(gpui::Role::Button)
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(52.))
                .px(px(6.))
                .rounded(px(9.))
                .cursor_pointer()
                .hover(|s| s.bg(c(BG_TERTIARY)))
                .on_click(move |event, _, cx| nav::open_anime(id, event.modifiers().secondary(cx), cx))
                .child(thumb(a, 31., 43.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).truncate().child(style.titles.title(a).to_string()))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(c(TEXT_MUTED))
                                .child(date.as_deref().map(|d| style.dates.fuzzy(d)).unwrap_or_default()),
                        ),
                )
                .child(tag(status_label(&a.user_status).to_string(), fg).bg(bg));
            menu_of(id, el)
        });
        let rows: Vec<_> = rows.collect();
        card()
            .flex_1()
            .min_w_0()
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(title_row(name, title, all.len()))
            .child(if rows.is_empty() {
                div().py(px(16.)).text_center().text_size(px(12.5)).text_color(c(TEXT_MUTED)).child("None in the last 14 days.").into_any_element()
            } else {
                div().flex().flex_col().children(rows).into_any_element()
            })
    }
}

impl Render for Dashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = (crate::app::shell::page_width(window, cx) - 48.).min(1500.);
        let style = Style::now(cx);
        let next = self.continue_section(width, &style, cx);
        let (started, finished) = recently_aired(list(cx).all(), local(now_unix()).date());
        let on = session(cx).settings.recognition_enabled;
        let state = if on { "Nothing playing" } else { "Player detection is off" };
        let head = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(div().text_size(px(20.)).font_weight(FontWeight::BOLD).child("Now Playing"))
            .child(div().size(px(7.)).rounded_full().bg(if on { c(EMERALD_500) } else { ca(TEXT_MUTED, 0.6) }))
            .child(div().flex_1().text_size(px(12.5)).text_color(c(TEXT_MUTED)).child(state))
            .child(detection_switch(cx));
        div()
            .id("dashboard")
            .size_full()
            .relative()
            .child(
                div().id("dashboard-scroll").size_full().overflow_y_scroll().track_scroll(&self.scroll).child(
                    div()
                        .w_full()
                        .max_w(px(1548.))
                        .mx_auto()
                        .p(px(24.))
                        .flex()
                        .flex_col()
                        .gap(px(GAP))
                        .child(head)
                        .child(self.tiles(width < 700., cx))
                        .child(next)
                        .child(
                            div()
                                .flex()
                                .items_start()
                                .gap(px(GAP))
                                .child(self.aired("calendar-plus", "Recently started airing", started, false, &style))
                                .child(self.aired("calendar-check", "Recently finished airing", finished, true, &style)),
                        ),
                ),
            )
            .vertical_scrollbar(&self.scroll)
    }
}
