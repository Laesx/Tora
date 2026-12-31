//! The Stats tab: the list in numbers, a year of watching, the backlog and the drives.

use chrono::{Days, NaiveDate};
use gpui::{div, prelude::*, px, App, Context, Div, FocusHandle, Focusable, FontWeight, Hsla, SharedString, Stateful, Window};
use tora_core::db::ListStats;
use tora_core::library::scanner::DriveStorageSummary;

use crate::app::keymap::{MoveDown, MoveUp};
use crate::app::shell::page_width;
use crate::features::nowplaying::dashboard::{thumb, tile};
use crate::model::dates::{local, now_unix, week_starts_monday};
use crate::model::format::{bytes, grouped, plural};
use crate::model::history::{heat, month_label, HistoryPage, Period, Source, HEAT};
use crate::model::navigation::Tab;
use crate::model::rows::PAD;
use crate::model::stats::{first_day, hours, month_marks, Activity, WEEKS};
use crate::model::status::Status;
use crate::model::watchlist::Scope;
use crate::store::{self, list, nav, prefs, records, session, Store};
use crate::ui::scroller::{self, Scroller, Scrolls};
use crate::ui::theme::*;
use crate::ui::widgets::{chip, empty, heading, icon, text_button, tip};

const GAP: f32 = 14.;
const MAX_WIDTH: f32 = 1240.;
/// Rows of Ready to watch until "Show all"
const READY: usize = 8;
const PLAYERS: usize = 6;
/// A day of the heatmap, and the gap to the next
const DAY: f32 = 12.;
const SPACE: f32 = 2.;
/// The names of the weekdays and the space after them
const NAMES: f32 = 32.;
/// A card's padding and borders
const CARD: f32 = 34.;
const BARS: f32 = 130.;

pub struct Stats {
    focus: FocusHandle,
    scroller: Scroller,
    stats: Option<ListStats>,
    activity: Activity,
    today: NaiveDate,
    drives: Vec<DriveStorageSummary>,
    all_ready: bool,
    /// What the numbers are of: the list, the history, and whether imported activity counts
    read: Option<(u64, u64, u64, bool)>,
}

impl Scrolls for Stats {
    fn scroller(&mut self) -> &mut Scroller {
        &mut self.scroller
    }
}

/// Steps of one hue with a fixed order (the status), told apart by color-blind eyes too and on both kinds
/// of theme; always next to their name and number.
fn status_fill(status: Status) -> Hsla {
    let (dark, light) = match status {
        Status::Current => (0x3987e5, 0x2a78d6),
        Status::Repeating => (0xd95926, 0xeb6834),
        Status::Completed => (0x199e70, 0x1baf7a),
        Status::Paused => (0xc98500, 0xeda100),
        Status::Dropped => (0xd55181, 0xe87ba4),
        Status::Planning => (0x9085e9, 0x6250d6),
    };
    c(if is_dark() { dark } else { light })
}

const ORDER: [Status; 6] =
    [Status::Current, Status::Repeating, Status::Completed, Status::Paused, Status::Dropped, Status::Planning];

fn card(title: &'static str, note: Option<String>) -> Div {
    div()
        .p(px(16.))
        .rounded(px(14.))
        .bg(c(BG_SECONDARY))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(8.))
                .child(div().text_size(px(14.)).font_weight(FontWeight::BOLD).child(title))
                .children(note.map(|n| div().text_size(px(12.)).text_color(c(TEXT_MUTED)).child(n))),
        )
}

fn number(value: String, label: &'static str, note: Option<String>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .child(div().text_size(px(17.)).font_weight(FontWeight::BOLD).truncate().child(value))
        .child(div().text_size(px(12.)).text_color(c(TEXT_SECONDARY)).truncate().child(label))
        .children(note.map(|n| div().text_size(px(11.)).text_color(c(TEXT_MUTED)).truncate().child(n)))
}

fn swatch(color: Hsla) -> Div {
    div().size(px(9.)).flex_none().rounded(px(3.)).bg(color)
}

/// Whether imported activity counts here; the page's own choice.
fn with_import(cx: &App) -> bool {
    prefs(cx).stats_import && records::shown(cx) && store::records(cx).has_import()
}

/// That period in the history, with the source these numbers have.
fn open_period(period: Period, cx: &mut App) {
    let source = if with_import(cx) { Source::All } else { Source::Local };
    nav::open_history(HistoryPage { source, period: Some(period), ..HistoryPage::default() }, cx)
}

impl Stats {
    pub fn new(cx: &mut Context<Self>) -> Self {
        store::follow(&[Store::Nav, Store::Session, Store::List, Store::Prefs, Store::Records], cx);
        Self {
            focus: cx.focus_handle(),
            scroller: Scroller::default(),
            stats: None,
            activity: Activity::default(),
            today: local(now_unix()).date(),
            drives: Vec::new(),
            all_ready: false,
            read: None,
        }
    }

    fn ensure(&mut self, cx: &mut Context<Self>) {
        let l = list(cx);
        let wanted = (l.account, l.revision, store::records(cx).version, with_import(cx));
        let first = self.read.is_none();
        if self.read == Some(wanted) && self.today == local(now_unix()).date() {
            return;
        }
        if self.read.is_some_and(|(account, ..)| account != wanted.0) {
            self.stats = None;
        }
        self.read = Some(wanted);
        self.today = local(now_unix()).date();
        let view = cx.weak_entity();
        store::run(cx, move |core| async move { core.list_stats(wanted.3).await }, move |stats, cx| {
            let _ = view.update(cx, |this, cx| {
                if this.read != Some(wanted) {
                    return;
                }
                match stats {
                    Ok(stats) => {
                        this.activity = Activity::new(&stats.watch_events, this.today);
                        this.stats = Some(stats);
                    }
                    Err(e) => log::warn!(target: "app", "the stats could not be read: {e}"),
                }
                cx.notify();
            });
        });
        if first {
            self.read_drives(cx);
        }
    }

    /// Apart from the rest: a drive that is away takes its time to say so.
    fn read_drives(&mut self, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        store::run(cx, |core| async move { core.blocking(|db| db.list_drive_summaries()).await }, move |drives, cx| {
            let _ = view.update(cx, |this, cx| {
                this.drives = drives.unwrap_or_default();
                cx.notify();
            });
        });
    }

    fn overview(&self, s: &ListStats, wide: bool, cx: &App) -> Div {
        let of = |id: &str| s.status_counts.get(id).copied().unwrap_or(0);
        let (completed, dropped) = (of("COMPLETED"), of("DROPPED"));
        let ended = completed + dropped;
        let rate = if ended == 0 { "–".into() } else { format!("{}%", (completed as f32 * 100. / ended as f32).round()) };
        let mean = match s.mean_score {
            Some(score) => session(cx).score_format.label_of(score),
            None => "–".into(),
        };
        // Three in a row when it is narrow
        let tile = |name, value, label, note| tile(name, value, label, note).when(!wide, |el| el.min_w(gpui::relative(0.3)));
        div()
            .flex()
            .flex_wrap()
            .gap(px(GAP))
            .child(tile("library", grouped(s.total_entries as u64), "Anime in the list", None))
            .child(tile("film", grouped(s.episodes_watched as u64), "Episodes watched", Some("Rewatches included".into())))
            .child(tile(
                "clock",
                format!("{:.1} days", s.minutes_watched as f64 / 1440.),
                "Spent watching",
                Some(hours(s.minutes_watched as u64)),
            ))
            .child(tile("star", mean, "Mean score", Some(format!("{} scored", grouped(s.scored_count as u64)))))
            .child(tile(
                "circle-check",
                rate,
                "Finished what I started",
                Some(format!("{} completed, {} dropped", grouped(completed as u64), grouped(dropped as u64))),
            ))
    }

    fn statuses(&self, s: &ListStats) -> Div {
        let total = s.total_entries.max(1) as f32;
        let shown: Vec<_> = ORDER
            .into_iter()
            .filter_map(|status| Some((status, s.status_counts.get(status.id()).copied().filter(|n| *n > 0)?)))
            .collect();
        let open = |status: Status| {
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                nav::to_list(cx);
                list::show(cx, |view| view.scope = Scope::Status(status.tab()));
            }
        };
        let text = |status: Status, n: u32| {
            format!("{}: {} anime ({}%)", status.label(), grouped(n as u64), (n as f32 * 100. / total).round())
        };
        card("Anime by status", None)
            .child(div().flex().gap(px(2.)).h(px(14.)).children(shown.iter().map(|&(status, n)| {
                div()
                    .id(("part", status as usize))
                    .role(gpui::Role::Button)
                    .aria_label(text(status, n))
                    .h_full()
                    .min_w(px(4.))
                    .flex_basis(px(0.))
                    .map(|mut el| {
                        el.style().flex_grow = Some(n as f32);
                        el
                    })
                    .rounded(px(4.))
                    .bg(status_fill(status))
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.8))
                    .tooltip(tip(text(status, n)))
                    .on_click(open(status))
            })))
            .child(div().flex().flex_wrap().gap(px(6.)).children(shown.iter().map(|&(status, n)| {
                div()
                    .id(("legend", status as usize))
                    .role(gpui::Role::Button)
                    .aria_label(text(status, n))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(BG_TERTIARY)))
                    .text_size(px(12.))
                    .child(swatch(status_fill(status)))
                    .child(div().text_color(c(TEXT_SECONDARY)).child(status.label()))
                    .child(div().font_weight(FontWeight::BOLD).child(grouped(n as u64)))
                    .on_click(open(status))
            })))
    }

    /// The newest weeks that fit in `room`, at most a year.
    fn heatmap(&self, room: f32, cx: &App) -> Div {
        let dates = session(cx).dates();
        let monday = week_starts_monday(&dates);
        let shown = (((room - NAMES + SPACE) / (DAY + SPACE)) as usize).clamp(1, WEEKS);
        let first = first_day(self.today, monday) + Days::new(((WEEKS - shown) * 7) as u64);
        let a = &self.activity;
        let fill = |level: usize| if level == 0 { c(BG_TERTIARY) } else { ca(ACCENT, HEAT[level]) };
        let small = |text: SharedString| div().text_size(px(10.)).text_color(c(TEXT_MUTED)).child(text);
        let day_of = |week: usize, row: usize| first + Days::new((week * 7 + row) as u64);
        let names = (0..7).map(|row| {
            // Every other one: they are taller than a row
            let name = if row % 2 == usize::from(!monday) { day_of(0, row).format("%a").to_string() } else { String::new() };
            small(name.into()).h(px(DAY + SPACE)).line_height(px(DAY))
        });
        let weeks = (0..shown).map(|week| {
            div().flex().flex_col().gap(px(SPACE)).children((0..7).filter_map(move |row| {
                let day = day_of(week, row);
                (day <= self.today).then(|| {
                    let n = a.on(day);
                    let label = format!("{} {}: {}", day.format("%a"), dates.date(day), plural(n as usize, "episode"));
                    div()
                        .id(("day", week * 7 + row))
                        .size(px(DAY))
                        .rounded(px(3.))
                        .bg(fill(heat(n, a.busiest)))
                        .border_1()
                        .border_color(gpui::transparent_black())
                        .hover(|s| s.border_color(c(TEXT_PRIMARY)))
                        .tooltip(tip(label))
                        .when(n > 0, |el| {
                            el.cursor_pointer().on_click(move |_, _, cx| open_period(Period::Day(day), cx))
                        })
                })
            }))
        });
        let marks = month_marks(first, shown)
            .into_iter()
            .map(|(week, name)| small(name.into()).absolute().top_0().left(px(week as f32 * (DAY + SPACE))));
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div().flex().gap(px(6.)).child(div().pt(px(16.)).w(px(26.)).flex_none().children(names)).child(
                    div()
                        .child(div().relative().h(px(16.)).children(marks))
                        .child(div().flex().gap(px(SPACE)).children(weeks)),
                ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .pl(px(NAMES))
                    .child(small("Less".into()).pr(px(3.)))
                    .children((0..HEAT.len()).map(|level| div().size(px(DAY - 2.)).rounded(px(3.)).bg(fill(level))))
                    .child(small("More".into()).pl(px(3.))),
            )
    }

    fn months(&self) -> Div {
        let busiest = self.activity.months.iter().map(|m| m.episodes).max().unwrap_or(0);
        let last = self.activity.months.len() - 1;
        let bars = self.activity.months.iter().enumerate().map(|(i, m)| {
            let height = if busiest == 0 { 0. } else { m.episodes as f32 / busiest as f32 * BARS };
            let label = format!("{}: {}, {}", month_label(m.month), plural(m.episodes as usize, "episode"), hours(m.minutes as u64));
            let period = Period::between(m.month, m.month);
            // Said on the busiest month and this one; the others when pointed at
            let named = m.episodes > 0 && (m.episodes == busiest || i == last);
            div()
                .id(("bar", i))
                .group("bar")
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.))
                .tooltip(tip(label))
                .when(m.episodes > 0, |el| el.cursor_pointer().on_click(move |_, _, cx| open_period(period, cx)))
                .child(
                    div()
                        .h(px(BARS + 18.))
                        .w_full()
                        .flex()
                        .flex_col()
                        .justify_end()
                        .items_center()
                        .child(
                            div()
                                .text_size(px(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .when(!named, |el| el.invisible().group_hover("bar", |s| s.visible()))
                                .child(m.episodes.to_string()),
                        )
                        .child(
                            div()
                                .w_full()
                                .max_w(px(34.))
                                .h(px(height.max(if m.episodes > 0 { 3. } else { 0. })))
                                .rounded_t(px(4.))
                                .bg(ca(ACCENT, 0.85))
                                .group_hover("bar", |s| s.bg(c(ACCENT_HOVER))),
                        )
                        .child(div().w_full().h(px(1.)).bg(c(BORDER_SUBTLE))),
                )
                .child(div().text_size(px(10.5)).text_color(c(TEXT_MUTED)).child(month_label(m.month)[..3].to_string()))
        });
        div().flex().gap(px(6.)).children(bars.collect::<Vec<_>>())
    }

    fn players(&self) -> Div {
        let all: u32 = self.activity.players.iter().map(|(_, n)| n).sum();
        let most = self.activity.players.first().map_or(1, |(_, n)| *n) as f32;
        div().flex().flex_col().gap(px(8.)).children(self.activity.players.iter().take(PLAYERS).map(|(name, n)| {
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .text_size(px(12.))
                .child(div().w(px(110.)).flex_none().truncate().text_color(c(TEXT_SECONDARY)).child(name.clone()))
                .child(
                    div()
                        .flex_1()
                        .h(px(8.))
                        .child(div().h_full().rounded_r(px(4.)).bg(ca(ACCENT, 0.85)).w(gpui::relative(*n as f32 / most))),
                )
                .child(div().w(px(86.)).flex_none().text_right().child(format!(
                    "{} ({}%)",
                    grouped(*n as u64),
                    (*n as f32 * 100. / all.max(1) as f32).round()
                )))
        }))
    }

    fn activity(&self, s: &ListStats, width: f32, wide: bool, cx: &App) -> Div {
        let a = &self.activity;
        let note = s.first_logged_at.map(|at| {
            format!("{} logged since {}", plural(s.logged_episodes as usize, "episode"), session(cx).dates().date(local(at).date()))
        });
        let card = card("The last year", note);
        if s.watch_events.is_empty() {
            return card.child(div().h(px(150.)).child(empty(
                "calendar-days",
                "Nothing watched in the last year",
                "Episodes you play or mark as watched show up here.",
            )));
        }
        let hour = a.hour.map(|h| {
            let at = |h: u32| session(cx).dates().time(self.today.and_hms_opt(h % 24, 0, 0).unwrap_or_default());
            format!("{} – {}", at(h), at(h + 1))
        });
        let day = a.weekday.map(|d| (self.today + Days::new(((d as u64) + 7 - self.weekday()) % 7)).format("%A").to_string());
        let days = |n: u32| plural(n as usize, "day");
        // Two in a row when it is narrow
        let number = |value, label, note| number(value, label, note).when(!wide, |el| el.min_w(gpui::relative(0.4)));
        let numbers = div()
            .flex()
            .flex_wrap()
            .gap(px(GAP))
            .child(number(days(a.streak), "Current streak", None))
            .child(number(days(a.longest), "Longest streak", None))
            .child(number(day.unwrap_or("–".into()), "Favorite day", None))
            .child(number(hour.unwrap_or("–".into()), "Favorite hour", None));
        let half = |title: &'static str, el: Div| {
            div().flex_1().min_w_0().flex().flex_col().gap(px(10.)).child(heading(title)).child(el)
        };
        card.child(self.heatmap(width.min(MAX_WIDTH) - 2. * PAD - CARD, cx)).child(numbers).child(
            div()
                .flex()
                .gap(px(28.))
                .when(!wide, |el| el.flex_col())
                .child(half("Episodes per month", self.months()))
                .child(half("Logged by", self.players())),
        )
    }

    fn weekday(&self) -> u64 {
        use chrono::Datelike as _;
        self.today.weekday().num_days_from_monday() as u64
    }

    fn backlog(&self, s: &ListStats, library: bool) -> Div {
        let on_disk: u32 = s.ready_to_watch.iter().map(|r| r.unwatched_on_disk).sum();
        let of = |id: &str| s.status_counts.get(id).copied().unwrap_or(0);
        div()
            .flex()
            .gap(px(GAP))
            .children(library.then(|| {
                let of = format!("of {} anime", s.ready_to_watch.len());
                tile("hard-drive", grouped(on_disk as u64), "Unwatched episodes on disk", Some(of))
            }))
            .child(tile(
                "tv",
                hours(s.watching_remaining_minutes as u64),
                "Left of what I'm watching",
                Some(format!("{} aired or announced", plural(s.watching_remaining_episodes as usize, "episode"))),
            ))
            .child(tile(
                "bookmark",
                hours(s.planning_minutes as u64),
                "Planned",
                Some(format!("{} of {} anime", plural(s.planning_episodes as usize, "episode"), of("PLANNING"))),
            ))
    }

    fn ready(&self, s: &ListStats, cx: &mut Context<Self>) -> Div {
        let shown = if self.all_ready { usize::MAX } else { READY };
        let rows: Vec<Stateful<Div>> = s
            .ready_to_watch
            .iter()
            .filter_map(|r| Some((r, list(cx).get(r.anime_id)?)))
            .take(shown)
            .map(|(r, a)| {
                let id = a.id;
                let next = if r.next_episode_on_disk {
                    format!("Episode {} is ready", a.user_progress + 1)
                } else {
                    format!("Episode {} is missing", a.user_progress + 1)
                };
                div()
                    .id(("ready", id as usize))
                    .role(gpui::Role::Button)
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(46.))
                    .px(px(8.))
                    .rounded(px(9.))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(BG_TERTIARY)))
                    .on_click(move |_, _, cx| nav::open_drawer(id, cx))
                    .child(thumb(a, 26., 37.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(session(cx).titles().title(a).to_string()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(if r.next_episode_on_disk { c(EMERALD_400) } else { c(TEXT_MUTED) })
                                    .child(next),
                            ),
                    )
                    .child(
                        div().flex_none().text_size(px(12.)).text_color(c(TEXT_SECONDARY)).child(format!("{} on disk", r.unwatched_on_disk)),
                    )
            })
            .collect();
        let more = s.ready_to_watch.len();
        card("Ready to watch", None)
            .flex_1()
            .min_w_0()
            .when(rows.is_empty(), |el| {
                el.child(div().text_size(px(12.5)).text_color(c(TEXT_MUTED)).child("No unwatched episodes in the library."))
            })
            .child(div().flex().flex_col().children(rows))
            .when(more > READY, |el| {
                let label = if self.all_ready { "Show fewer".to_string() } else { format!("Show all {more}") };
                el.child(div().flex().child(text_button("all-ready", label).on_click(cx.listener(|this, _, _, cx| {
                    this.all_ready = !this.all_ready;
                    cx.notify();
                }))))
            })
    }

    fn drives(&self) -> Div {
        let rows = self.drives.iter().map(|d| {
            let total = d.drive_total_bytes;
            let other = total.saturating_sub(d.drive_free_bytes).saturating_sub(d.anime_bytes);
            let part = |bytes: u64, color: Hsla| {
                div().h_full().rounded(px(4.)).bg(color).w(gpui::relative(bytes as f32 / total.max(1) as f32)).when(bytes > 0, |el| el.min_w(px(3.)))
            };
            let legend = |color: Hsla, text: String| {
                div().flex().items_center().gap(px(6.)).child(swatch(color)).child(text)
            };
            let (anime, rest) = (c(ACCENT), ca(TEXT_MUTED, 0.6));
            div()
                .flex()
                .flex_col()
                .gap(px(7.))
                .text_size(px(12.))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(px(10.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(d.drive_root.clone()))
                        .child(div().flex_none().text_color(c(TEXT_MUTED)).child(if total == 0 {
                            "Can't be read right now".into()
                        } else {
                            format!("{} free of {}", bytes(d.drive_free_bytes), bytes(total))
                        })),
                )
                .when(total > 0, |el| {
                    el.child(
                        div()
                            .flex()
                            .gap(px(2.))
                            .h(px(10.))
                            .rounded(px(4.))
                            .overflow_hidden()
                            .bg(c(BG_TERTIARY))
                            .child(part(d.anime_bytes, anime))
                            .child(part(other, rest)),
                    )
                })
                .child(
                    div()
                        .flex()
                        .gap(px(16.))
                        .text_color(c(TEXT_SECONDARY))
                        .child(legend(anime, format!("Anime {} in {}", bytes(d.anime_bytes), plural(d.anime_file_count as usize, "file"))))
                        .when(total > 0, |el| el.child(legend(rest, format!("Other {}", bytes(other))))),
                )
        });
        card("Library drives", None)
            .flex_1()
            .min_w_0()
            .when(self.drives.is_empty(), |el| {
                el.child(div().text_size(px(12.5)).text_color(c(TEXT_MUTED)).child("No library folder yet."))
            })
            .child(div().flex().flex_col().gap(px(18.)).children(rows))
    }

    fn scroll_by(&mut self, by: f32, cx: &mut Context<Self>) {
        let to = self.scroller.target() + by;
        self.scroller.glide_to(to);
        cx.notify();
    }
}

impl Focusable for Stats {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Stats {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure(cx);
        self.scroller.frame(Some(Tab::Stats), window, cx);
        let width = page_width(window, cx);
        let wide = width >= 1000.;
        let root = div()
            .id("stats")
            .key_context("List")
            .track_focus(&self.focus)
            .size_full()
            .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.scroll_by(-90., cx)))
            .on_action(cx.listener(|this, _: &MoveDown, _, cx| this.scroll_by(90., cx)));
        let Some(s) = self.stats.take() else { return root };
        if s.total_entries == 0 && s.logged_episodes == 0 {
            self.stats = Some(s);
            return root.child(empty("chart-column", "Nothing to count yet", "Add anime to the list, or sign in to bring yours."));
        }
        let on = with_import(cx);
        let choice = (records::shown(cx) && store::records(cx).has_import()).then(|| {
            let tracker = session(cx).tracker_name();
            div().flex().justify_end().child(
                chip("stats-import", format!("Include history from {tracker}"), on)
                    .role(gpui::Role::CheckBox)
                    .aria_selected(on)
                    .when(on, |el| el.child(icon("check").size(px(12.))))
                    .on_click(move |_, _, cx| prefs::edit(cx, |p| p.stats_import = !on)),
            )
        });
        let library = store::prefs(cx).library;
        let content = div()
            .flex()
            .flex_col()
            .gap(px(GAP))
            .max_w(px(MAX_WIDTH))
            .mx_auto()
            .px(px(PAD))
            .py(px(16.))
            .children(choice)
            .child(self.overview(&s, wide, cx))
            .child(self.statuses(&s))
            .child(self.activity(&s, width, wide, cx))
            .child(self.backlog(&s, library))
            .when(library, |el| {
                let row = div().flex().items_start().gap(px(GAP)).when(!wide, |el| el.flex_col().items_stretch());
                el.child(row.child(self.ready(&s, cx)).child(self.drives()))
            });
        self.stats = Some(s);
        root.child(scroller::page("stats-scroll", &self.scroller.handle, content, cx))
    }
}
