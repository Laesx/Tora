//! The Schedule tab: what airs on which day of a week, in the user's own time.

use std::collections::HashSet;
use std::time::Duration;

use gpui::{
    div, prelude::*, px, App, Context, Div, FocusHandle, Focusable, FontWeight, MouseButton, SharedString, Stateful, Window,
};
use gpui_component::spinner::Spinner;
use gpui_component::Sizable as _;
use tora_core::db::AnimeEntry;
use tora_core::trackers::AiringScheduleItem;

use crate::app::keymap::{MoveDown, MoveLeft, MoveRight, MoveUp};
use crate::features::anime_menu;
use crate::features::nowplaying::dashboard::thumb;
use crate::model::anime::enum_label;
use crate::model::dates::{local, now_unix, utc_offset};
use crate::model::format::{countdown, plural, relative};
use crate::model::navigation::Tab;
use crate::model::rows::PAD;
use crate::model::schedule::{self, Airing, Board, Break, Place, Row, What};
use crate::model::status::Status;
use crate::store::{self, actions, nav, prefs, session, Store, Tone};
use crate::ui::bar::small_button;
use crate::ui::popup;
use crate::ui::scroller::{self, Scroller, Scrolls};
use crate::ui::theme::*;
use crate::ui::widgets::{chip, empty, icon, icon_button, segmented, text_button, tip};

/// Below this seven columns are too narrow to read: the days go under each other
const COLUMNS_FROM: f32 = 860.;

/// A week as it was loaded.
struct Week {
    from: i64,
    fetched_at: i64,
    items: Vec<AiringScheduleItem>,
}

pub struct Schedule {
    focus: FocusHandle,
    scroller: Scroller,
    week: Option<Week>,
    /// The start of the week asked for, and for which account
    asked: Option<(i64, u64)>,
    busy: usize,
    error: Option<String>,
    /// What passes the filters, by day
    days: [Vec<Row>; 7],
    formats: Vec<(String, usize)>,
    countries: Vec<(String, usize)>,
    /// Shown, of how many, and how many take a break
    shown: (usize, usize, usize),
    dirty: bool,
    /// The agenda goes to today once per week
    to_today: bool,
    agenda: bool,
}

impl Scrolls for Schedule {
    fn scroller(&mut self) -> &mut Scroller {
        &mut self.scroller
    }
}

/// By how many weeks the tab is away from this one.
fn turn(by: i32, cx: &mut App) {
    nav::alter(|p| p.week += by, cx)
}

impl Schedule {
    pub fn new(cx: &mut Context<Self>) -> Self {
        store::follow(&[Store::Nav, Store::Session], cx);
        for store in [Store::List, Store::Prefs] {
            let dirty = |this: &mut Self, cx: &mut Context<Self>| {
                this.dirty = true;
                cx.notify();
            };
            match store {
                Store::List => cx.observe(&store::list_entity(cx), move |this, _, cx| dirty(this, cx)).detach(),
                _ => cx.observe(&store::prefs_entity(cx), move |this, _, cx| dirty(this, cx)).detach(),
            }
        }
        // Countdowns and the "now" marker
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(30)).await;
            let shown = this.update(cx, |this, cx| {
                this.dirty = true;
                cx.notify()
            });
            if shown.is_err() {
                break;
            }
        })
        .detach();
        Self {
            focus: cx.focus_handle(),
            scroller: Scroller::default(),
            week: None,
            asked: None,
            busy: 0,
            error: None,
            days: Default::default(),
            formats: Vec::new(),
            countries: Vec::new(),
            shown: (0, 0, 0),
            dirty: false,
            to_today: true,
            agenda: false,
        }
    }

    fn monday(cx: &App) -> chrono::NaiveDate {
        schedule::monday(local(now_unix()).date(), store::nav(cx).pages.week)
    }

    fn ensure(&mut self, cx: &mut Context<Self>) {
        let (from, _) = schedule::bounds(Self::monday(cx));
        let ask = (from, store::list(cx).account);
        if self.asked == Some(ask) || !session(cx).supports(tora_core::trackers::TrackerFeature::AiringSchedule) {
            return;
        }
        if self.asked.is_some_and(|(_, account)| account != ask.1) {
            self.week = None;
        }
        self.asked = Some(ask);
        self.error = None;
        self.to_today = true;
        self.load(false, cx);
    }

    fn load(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(ask) = self.asked else { return };
        let (from, to) = schedule::bounds(local(ask.0).date());
        self.busy += 1;
        let view = cx.weak_entity();
        store::run(
            cx,
            move |core| async move { core.sync.fetch_airing_schedule(from, to, force).await },
            move |result, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.busy -= 1;
                    cx.notify();
                    if this.asked != Some(ask) {
                        return;
                    }
                    match result {
                        Ok(r) => {
                            this.error = None;
                            this.dirty = true;
                            this.week = Some(Week { from, fetched_at: r.fetched_at, items: r.items });
                            if r.stale && !force {
                                this.load(true, cx);
                            }
                        }
                        Err(e) => {
                            let e = crate::model::format::unreachable(&e).unwrap_or(e);
                            if this.week.as_ref().is_some_and(|w| w.from == from) {
                                store::toast(cx, Tone::Error, format!("The schedule could not be refreshed: {e}"));
                            } else {
                                this.week = None;
                                this.error = Some(e);
                            }
                        }
                    }
                });
            },
        );
    }

    fn arrange(&mut self, cx: &App) {
        let monday = Self::monday(cx);
        let bounds = schedule::bounds(monday);
        // The week before stays, dimmed, until this one is here
        let Some(week) = self.week.as_ref().filter(|w| w.from == bounds.0) else { return };
        let prefs = &store::prefs(cx).schedule;
        let list = store::list(cx);
        let scoped: Vec<usize> =
            (0..week.items.len()).filter(|i| schedule::passes(prefs, list.get(week.items[*i].media.id))).collect();
        self.formats = schedule::counts(scoped.iter().map(|i| week.items[*i].media.format.as_str()).filter(|f| !f.is_empty()));
        self.countries = schedule::counts(scoped.iter().filter_map(|i| week.items[*i].country.as_deref()));
        let shown: Vec<usize> = scoped
            .iter()
            .copied()
            .filter(|i| {
                let it = &week.items[*i];
                !prefs.hidden_formats.contains(&it.media.format)
                    && !it.country.as_ref().is_some_and(|c| prefs.hidden_countries.contains(c))
            })
            .collect();
        let scheduled: HashSet<i64> = week.items.iter().map(|it| it.media.id).collect();
        let usual = list.all().iter().filter(|a| schedule::passes(prefs, Some(a)) && !prefs.hidden_formats.contains(&a.format));
        let breaks = schedule::breaks(usual, &scheduled, bounds, now_unix());
        self.shown = (shown.len(), scoped.len(), breaks.len());
        self.days = schedule::days(monday, &week.items, &shown, breaks);
    }

    // -----------------------------------------------------------------------------------------------

    fn toolbar(&self, cx: &mut Context<Self>) -> Div {
        let monday = Self::monday(cx);
        let dates = session(cx).dates();
        let now = now_unix();
        let week = store::nav(cx).pages.week;
        let p = store::prefs(cx).schedule.clone();
        let tracker = session(cx).tracker_name();
        let name = match week {
            0 => "This week".to_string(),
            1 => "Next week".into(),
            -1 => "Last week".into(),
            n if n > 0 => format!("In {n} weeks"),
            n => format!("{} ago", plural(n.unsigned_abs() as usize, "week")),
        };
        let first = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(icon_button("week-before", "chevron-left", "The week before").size(px(30.)).on_click(|_, _, cx| turn(-1, cx)))
            .child(
                div()
                    .min_w(px(150.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .font_weight(FontWeight::BOLD)
                            .child(schedule::week_label(monday, local(now).date(), &dates)),
                    )
                    .child(div().text_size(px(10.5)).line_height(px(13.)).text_color(c(TEXT_MUTED)).child(name)),
            )
            .child(icon_button("week-after", "chevron-right", "The week after").size(px(30.)).on_click(|_, _, cx| turn(1, cx)))
            .when(week != 0, |el| {
                el.child(chip("this-week", "This week", false).role(gpui::Role::Button).on_click(|_, _, cx| nav::alter(|p| p.week = 0, cx)))
            })
            .child(div().text_size(px(11.)).text_color(c(TEXT_MUTED)).child(format!("Times in {}", utc_offset())))
            .child(div().flex_1())
            .children(self.week.as_ref().filter(|_| self.busy == 0).map(|w| {
                div()
                    .text_size(px(11.5))
                    .text_color(c(TEXT_MUTED))
                    .child(format!("Updated {}", relative(w.fetched_at, now, false)))
            }))
            .child(if self.busy > 0 {
                Spinner::new().small().into_any_element()
            } else {
                icon_button("schedule-refresh", "refresh-cw", format!("Refresh from {tracker}"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.error = None;
                        this.load(true, cx);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .child(segmented(
                "schedule-scope",
                [(false, "My list".into()), (true, "All anime".into())],
                &p.all,
                |all, cx| prefs::edit(cx, |p| {
                    p.schedule.all = all;
                    // "Watching" is a question about the own list
                    p.schedule.watching &= !all;
                }),
            ))
            .child(
                small_button("schedule-columns", "columns-3", "Columns", !p.agenda)
                    .on_click(|_, _, cx| prefs::edit(cx, |p| p.schedule.agenda = false)),
            )
            .child(
                small_button("schedule-agenda", "rows-3", "Agenda", p.agenda)
                    .on_click(|_, _, cx| prefs::edit(cx, |p| p.schedule.agenda = true)),
            );
        let (shown, all, breaks) = self.shown;
        let mut count = if shown == all { plural(all, "episode") } else { format!("{shown} of {}", plural(all, "episode")) };
        if breaks > 0 {
            count.push_str(&format!(" · {breaks} on a break"));
        }
        let kinds = |id: &'static str, all: &[(String, usize)], countries: bool| {
            let hidden = if countries { &p.hidden_countries } else { &p.hidden_formats };
            all.iter()
                .enumerate()
                .map(|(i, (value, n))| {
                    let label = if countries { schedule::country_label(value).to_string() } else { enum_label(value) };
                    let on = !hidden.contains(value);
                    let value = value.clone();
                    chip((id, i), label, on)
                        .role(gpui::Role::CheckBox)
                        .aria_selected(on)
                        .child(div().text_size(px(10.5)).opacity(0.7).child(n.to_string()))
                        .on_click(move |_, _, cx| {
                            prefs::edit(cx, |p| {
                                let p = &mut p.schedule;
                                schedule::toggle(if countries { &mut p.hidden_countries } else { &mut p.hidden_formats }, &value)
                            })
                        })
                })
                .collect::<Vec<_>>()
        };
        let line = || div().w(px(1.)).h(px(18.)).bg(c(BORDER_SUBTLE));
        let second = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(
                chip("only-watching", "Only what I'm watching", p.watching)
                    .role(gpui::Role::CheckBox)
                    .aria_selected(p.watching)
                    .on_click(move |_, _, cx| prefs::edit(cx, |s| s.schedule.watching = !p.watching)),
            )
            .when(!self.formats.is_empty(), |el| el.child(line()).children(kinds("format", &self.formats, false)))
            .when(self.countries.len() > 1, |el| el.child(line()).children(kinds("country", &self.countries, true)))
            .child(div().flex_1())
            .child(div().text_size(px(11.5)).text_color(c(TEXT_MUTED)).child(count));
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(10.))
            .px(px(PAD))
            .pt(px(14.))
            .pb(px(10.))
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .child(first)
            .child(second)
    }

    // -----------------------------------------------------------------------------------------------

    fn day(&self, day: usize, agenda: bool, cx: &App) -> Div {
        let date = Self::monday(cx) + chrono::Days::new(day as u64);
        let today = date == local(now_unix()).date();
        let episodes: usize = self.days[day]
            .iter()
            .map(|r| match r {
                Row::Slot { airings, .. } => airings.iter().map(|a| a.episodes.len()).sum(),
                Row::Break(_) => 0,
            })
            .sum();
        div()
            .flex()
            .items_baseline()
            .gap(px(7.))
            .pt(px(8.))
            .child(
                div()
                    .text_size(px(17.))
                    .font_weight(FontWeight::EXTRA_BOLD)
                    .when(today, |el| el.text_color(c(ACCENT)))
                    .child(if agenda { date.format("%A").to_string() } else { date.format("%a").to_string() }),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(if today { ca(ACCENT, 0.85) } else { c(TEXT_MUTED) })
                    .child(session(cx).dates().day_month(date, true)),
            )
            .when(agenda && episodes > 0, |el| {
                el.child(div().text_size(px(11.)).text_color(c(TEXT_MUTED)).child(format!("· {}", plural(episodes, "episode"))))
            })
    }

    fn time(&self, row: &Row, agenda: bool, cx: &App) -> Div {
        let (at, now) = (row.at(), now_unix());
        let on_break = matches!(row, Row::Break(_));
        let aired = at <= now;
        let (word, color) = match (on_break, aired) {
            (true, _) => ("break".to_string(), c(AMBER_400)),
            (_, true) => ("aired".into(), c(TEXT_MUTED)),
            _ => (countdown(at, now), c(EMERALD_400)),
        };
        let dot = if on_break { c(AMBER_500) } else if aired { c(TEXT_MUTED) } else { c(ACCENT) };
        div()
            .relative()
            .flex()
            .gap(px(6.))
            .items_baseline()
            .when(agenda, |el| el.pt(px(4.)))
            .child(
                div()
                    .absolute()
                    .left(px(-schedule::INDENT - 3.5))
                    .top(px(if agenda { 10. } else { 6. }))
                    .size(px(8.))
                    .rounded_full()
                    .bg(dot),
            )
            .child(div().text_size(px(12.)).font_weight(FontWeight::BOLD).child(session(cx).dates().time(local(at))))
            .child(div().text_size(px(10.5)).text_color(color).truncate().child(word))
    }

    fn now(&self, cx: &App) -> Div {
        div()
            .flex()
            .items_center()
            .child(div().w(px(schedule::INDENT)).h(px(1.)).bg(c(ACCENT)))
            .child(
                div()
                    .px(px(9.))
                    .py(px(2.))
                    .rounded_full()
                    .bg(c(ACCENT))
                    .text_color(c(ON_ACCENT))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("Now {}", session(cx).dates().time(local(now_unix())))),
            )
            .child(div().flex_1().h(px(1.)).bg(ca(ACCENT, 0.35)))
    }

    /// A clickable card for an anime, on the list or not.
    fn frame(&self, id: impl Into<gpui::ElementId>, anime: i64, title: String, about: String, cx: &mut Context<Self>) -> Stateful<Div> {
        let named = title.clone();
        div()
            .id(id)
            .role(gpui::Role::Button)
            .aria_label(title.clone())
            .group("airing")
            .size_full()
            .flex()
            .gap(px(8.))
            .p(px(6.))
            .rounded(px(10.))
            .cursor_pointer()
            .hover(|s| s.bg(c(BG_TERTIARY)))
            .tooltip(tip(about))
            .on_click(move |event, _, cx| nav::open_anime(anime, event.modifiers().secondary(cx), cx))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |_, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let ids = vec![(anime, named.clone())];
                    popup::open(event.position, window, cx, move |menu, window, cx| {
                        anime_menu::build_mixed(ids.clone(), None, menu, window, cx)
                    });
                }),
            )
    }

    fn card(&self, at: i64, airing: &Airing, agenda: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let week = self.week.as_ref();
        let Some(item) = week.and_then(|w| w.items.get(airing.item)) else { return div().id("gone") };
        let entry = store::list(cx).get(item.media.id);
        let a: &AnimeEntry = entry.unwrap_or(&item.media);
        let id = a.id;
        let title = session(cx).titles().title(a).to_string();
        let aired = at <= now_unix();
        let last = airing.episodes.last().copied().unwrap_or(0);
        let status = entry.and_then(|e| Status::parse(&e.user_status));
        let watching = matches!(status, Some(Status::Current | Status::Repeating));
        let watched = entry.is_some_and(|e| e.user_progress >= last);
        // Their next episode, if it is one up to this airing and on disk
        let ready = entry.map(|e| e.user_progress + 1).filter(|n| *n <= last && a.available_episodes.contains(n));
        let behind = entry.filter(|_| aired && watching).map_or(0, |e| last.saturating_sub(e.user_progress));

        let mut facts = format!("Ep {}", schedule::episodes_label(&airing.episodes));
        if let Some(total) = a.episodes {
            facts.push_str(&format!("/{total}"));
        }
        if agenda && !a.format.is_empty() {
            facts.push_str(&format!(" · {}", enum_label(&a.format)));
        }
        if let Some(country) = item.country.as_deref().filter(|c| *c != "JP") {
            facts.push_str(&format!(" · {country}"));
        }
        let marks = div()
            .flex()
            .items_center()
            .gap(px(5.))
            .min_w_0()
            .overflow_hidden()
            .when_some(status.filter(|_| agenda || (!watching && ready.is_none())), |el, status| {
                let (bg, text) = status_badge(status.id());
                el.child(
                    div()
                        .flex_none()
                        .px(px(5.))
                        .rounded(px(5.))
                        .text_size(px(9.5))
                        .line_height(px(15.))
                        .font_weight(FontWeight::BOLD)
                        .bg(bg)
                        .text_color(text)
                        .child(if status == Status::Planning { "Planned" } else { status.label() }),
                )
            })
            .when(watched, |el| el.child(icon("circle-check").size(px(13.)).text_color(c(EMERALD_400))))
            .when_some(ready, |el, n| {
                el.child(
                    div()
                        .id(("play", airing.item))
                        .role(gpui::Role::Button)
                        .aria_label(format!("Play episode {n}"))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(3.))
                        .px(px(6.))
                        .h(px(18.))
                        .rounded(px(5.))
                        .bg(ca(EMERALD_500, 0.16))
                        .text_color(c(EMERALD_400))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .hover(|s| s.bg(ca(EMERALD_500, 0.3)))
                        .tooltip(tip(format!("Play episode {n}")))
                        .child(icon("play").size(px(9.)))
                        .child(format!("Ep {n}"))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            actions::play_episode(id, n, cx)
                        }),
                )
            })
            .when(behind > 0 && (agenda || ready.is_none()), |el| {
                el.child(
                    div()
                        .flex_none()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(AMBER_400))
                        .child(format!("{behind} behind")),
                )
            });
        let (w, h) = if agenda { (52., 74.) } else { (42., 60.) };
        let cover = thumb(a, w, h);
        self.frame(("airing", (at as usize) << 9 | airing.item), id, title.clone(), title.clone(), cx)
            .when(aired && ready.is_none(), |el| el.opacity(0.66))
            .child(cover)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(if agenda { 12.5 } else { 11.5 }))
                            .line_height(px(if agenda { 16. } else { 14. }))
                            .font_weight(FontWeight::BOLD)
                            .group_hover("airing", |s| s.text_color(c(ACCENT)))
                            .line_clamp(if agenda { 2 } else { 3 }).text_ellipsis()
                            .child(title),
                    )
                    .child(div().text_size(px(10.5)).line_height(px(13.)).text_color(c(TEXT_MUTED)).truncate().child(facts))
                    .child(marks),
            )
    }

    fn on_break(&self, b: &Break, cx: &mut Context<Self>) -> Stateful<Div> {
        let title = store::list(cx).get(b.id).map(|a| session(cx).titles().title(a).to_string()).unwrap_or_default();
        let dates = session(cx).dates();
        let next = local(b.next_at);
        let when = format!("Ep {} on {}", b.next_episode, dates.day_month(next.date(), true));
        let about = format!("{title}: no episode this week. {when}, {}", dates.weekday_time(b.next_at));
        self.frame(("break", b.id as u64), b.id, title.clone(), about, cx)
            .bg(ca(AMBER_500, 0.06))
            .border_1()
            .border_color(ca(AMBER_500, 0.28))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div().text_size(px(11.5)).line_height(px(14.)).font_weight(FontWeight::BOLD).line_clamp(2).text_ellipsis().child(title),
                    )
                    .child(div().text_size(px(10.5)).line_height(px(13.)).text_color(c(AMBER_400)).child("No episode this week"))
                    .child(div().text_size(px(10.5)).line_height(px(13.)).text_color(c(TEXT_MUTED)).truncate().child(when)),
            )
    }

    fn place(&self, p: &Place, agenda: bool, cx: &mut Context<Self>) -> Div {
        let el = div().absolute().left(px(PAD + p.x)).top(px(p.y)).w(px(p.w)).h(px(p.h));
        match p.what {
            What::Day(day) => el.child(self.day(day, agenda, cx)),
            What::Now => el.child(self.now(cx)),
            What::Nothing(_) => el.text_size(px(11.5)).text_color(c(TEXT_MUTED)).child("Nothing"),
            What::Time { day, row } => el.child(self.time(&self.days[day][row], agenda, cx)),
            What::Card { day, row, airing } => match &self.days[day][row] {
                Row::Slot { at, airings } => el.child(self.card(*at, &airings[airing], agenda, cx)),
                Row::Break(_) => el,
            },
            What::Break { day, row } => match &self.days[day][row] {
                Row::Break(b) => el.child(self.on_break(b, cx)),
                Row::Slot { .. } => el,
            },
        }
    }

    fn board(&mut self, board: &Board, agenda: bool, dim: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        let (top, view) = (self.scroller.top(), self.scroller.view());
        let seen = |p: &&Place| p.y + p.h >= top - 100. && p.y <= top + view + 100.;
        let places: Vec<Place> = board.places.iter().filter(seen).copied().collect();
        let content = div()
            .relative()
            .w_full()
            .h(px(board.height + 24.))
            .when(dim, |el| el.opacity(0.45))
            .children(board.lines.iter().map(|(x, from, to)| {
                div().absolute().left(px(PAD + x)).top(px(*from)).w(px(1.)).h(px(to - from)).bg(c(BORDER_SUBTLE))
            }))
            .children(places.iter().map(|p| self.place(p, agenda, cx)));
        scroller::page("schedule-scroll", &self.scroller.handle, content, cx)
    }

    fn body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        if let Some(error) = &self.error {
            return empty("cloud-off", "The schedule could not be loaded", error.clone())
                .child(text_button("retry", "Try again").on_click(cx.listener(|this, _, _, cx| {
                    this.error = None;
                    this.load(true, cx)
                })))
                .into_any_element();
        }
        if self.week.is_none() {
            return empty("calendar-days", "Loading the week", "").into_any_element();
        }
        let monday = Self::monday(cx);
        let current = self.week.as_ref().is_some_and(|w| w.from == schedule::bounds(monday).0);
        let (shown, scoped, breaks) = self.shown;
        if current && shown + breaks == 0 {
            let p = &store::prefs(cx).schedule;
            let (title, hint): (&str, SharedString) = match (scoped > 0, p.all) {
                (true, _) => ("Nothing matches the filters", "Show more formats or countries to see more.".into()),
                (_, true) => ("Nothing is announced for this week", "Schedules are known a few weeks ahead.".into()),
                _ if p.watching => ("Nothing you're watching airs this week", "What you plan to watch may.".into()),
                _ => ("Nothing on your list airs this week", "Look at everything that airs to find something.".into()),
            };
            let all = p.all;
            return empty("calendar-days", title, hint)
                .when(!all && scoped == 0, |el| {
                    el.child(text_button("show-all", "Show all anime").on_click(|_, _, cx| {
                        prefs::edit(cx, |p| (p.schedule.all, p.schedule.watching) = (true, false))
                    }))
                })
                .into_any_element();
        }
        let width = crate::app::shell::page_width(window, cx);
        let agenda = store::prefs(cx).schedule.agenda || width < COLUMNS_FROM;
        self.to_today |= std::mem::replace(&mut self.agenda, agenda) != agenda;
        let now = now_unix();
        let today = (local(now).date() - monday).num_days();
        let today = (0..7).contains(&today).then_some((today as usize, now));
        let board = schedule::board(&self.days, agenda, width - PAD * 2., today);
        if std::mem::take(&mut self.to_today) && current {
            // Unless Back brings it to where it was
            if store::nav(cx).scroll_to.is_none() {
                self.scroller.jump(if agenda { board.today.unwrap_or(0.) } else { 0. });
            }
        } else if !current {
            self.to_today = true;
        }
        self.scroller.frame(Some(Tab::Schedule), window, cx);
        self.board(&board, agenda, !current, cx)
    }

    fn scroll_by(&mut self, by: f32, cx: &mut Context<Self>) {
        let to = self.scroller.target() + by;
        self.scroller.glide_to(to);
        cx.notify();
    }
}

impl Focusable for Schedule {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Schedule {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure(cx);
        if std::mem::take(&mut self.dirty) {
            self.arrange(cx);
        }
        div()
            .id("schedule")
            .key_context("List")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .on_action(|_: &MoveLeft, _, cx| turn(-1, cx))
            .on_action(|_: &MoveRight, _, cx| turn(1, cx))
            .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.scroll_by(-160., cx)))
            .on_action(cx.listener(|this, _: &MoveDown, _, cx| this.scroll_by(160., cx)))
            .child(self.toolbar(cx))
            .child(div().flex_1().min_h(px(0.)).child(self.body(window, cx)))
    }
}
