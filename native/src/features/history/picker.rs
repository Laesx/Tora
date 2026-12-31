//! The period of the history: a year × month grid shaded by episodes watched, seasons and whole years.

use chrono::Datelike as _;
use gpui::{div, prelude::*, px, AnyElement, Context, Div, Entity, FontWeight, SharedString};
use gpui_component::popover::Popover;

use super::{show, HistoryTab};
use crate::model::dates::{local, now_unix};
use crate::model::format::{grouped, plural};
use crate::model::history::{heat, month_label, month_of, season_months, HistoryPage, Months, Period, HEAT};
use crate::model::seasons::{Season, SeasonKey};
use crate::store::{self, session};
use crate::ui::bar::{panel, Trigger};
use crate::ui::theme::*;
use crate::ui::widgets::{chip, heading, icon, icon_button, text_button, tip};

const CELL: f32 = 28.;

impl HistoryTab {
    pub(super) fn period(&self, page: &HistoryPage, cx: &mut Context<Self>) -> Div {
        let view = cx.entity();
        let now = now_unix();
        let period = page.period;
        let label = period.map_or("All time".to_string(), |p| p.label(&session(cx).dates()));
        let (search, source) = (page.search.clone(), page.source);
        let button = Popover::new("history-period")
            .open(self.picker)
            .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                this.picker = *open;
                if *open {
                    this.count(source, search.clone(), cx);
                }
                cx.notify();
            }))
            .appearance(false)
            .trigger(Trigger(
                chip("period", label, period.is_some())
                    .role(gpui::Role::Button)
                    .aria_label("Choose a period")
                    .h(px(32.))
                    .child(icon("calendar-days").size(px(13.)))
                    .child(icon("chevron-down").size(px(12.))),
                false,
            ))
            .content(move |_, _, cx| picker(&view, period, cx));
        let step = |id: &'static str, name: &'static str, label: &'static str, by: i32| {
            let to = period.map(|p| p.shift(by));
            let on = to.is_some_and(|p| !p.is_future(now));
            icon_button(id, name, label)
                .when(!on, |el| el.opacity(0.35).cursor_default())
                .when(on, |el| el.on_click(move |_, _, cx| show(|p| p.period = to, cx)))
        };
        div()
            .flex()
            .items_center()
            .gap(px(2.))
            .when(period.is_some(), |el| el.child(step("period-before", "chevron-left", "The one before", -1)))
            .child(button)
            .when(period.is_some(), |el| {
                el.child(step("period-after", "chevron-right", "The one after", 1))
                    .child(icon_button("period-clear", "x", "All time").on_click(|_, _, cx| show(|p| p.period = None, cx)))
            })
    }

    /// Reads how much was watched in each month, by the search and source in use.
    fn count(&mut self, source: crate::model::history::Source, search: String, cx: &mut Context<Self>) {
        let filter = self
            .titles
            .as_ref()
            .filter(|_| !search.is_empty())
            .map(|(_, rows, records)| crate::model::history::title_filter(rows, records, &search));
        let view = cx.weak_entity();
        store::run(
            cx,
            move |core| async move { core.blocking(move |db| db.history_month_counts(source.query(), filter.as_ref())).await },
            move |counts, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.months = Months::new(&counts.unwrap_or_default());
                    cx.notify();
                });
            },
        );
    }

    /// A month; with Shift, the span from the one picked before.
    fn pick_month(&mut self, month: i32, extend: bool, cx: &mut Context<Self>) {
        let from = self.anchor.filter(|_| extend).unwrap_or(month);
        self.anchor = Some(from);
        self.pick(Period::between(from, month), extend, cx);
    }

    fn pick(&mut self, period: Period, stay: bool, cx: &mut Context<Self>) {
        self.picker = stay;
        cx.notify();
        show(|p| p.period = Some(period), cx);
    }
}

fn picker(view: &Entity<HistoryTab>, period: Option<Period>, cx: &mut gpui::App) -> Div {
    let months = view.read(cx).months.clone();
    let today = local(now_unix()).date();
    let now = month_of(today);
    let chosen = period.map_or(0..0, Period::months);
    let pick = |to: Period| {
        let view = view.clone();
        move |_: &gpui::ClickEvent, _: &mut gpui::Window, cx: &mut gpui::App| view.update(cx, |this, cx| this.pick(to, false, cx))
    };
    let names = div().flex().gap(px(6.)).pl(px(94.)).children(Season::ALL.map(|season| {
        div().flex().gap(px(2.)).children(season_months(2000, season).map(|m| {
            div()
                .w(px(CELL))
                .text_center()
                .text_size(px(10.))
                .text_color(c(TEXT_MUTED))
                .child(month_label(m)[..3].to_string())
        }))
    }));
    let year_row = |year: i32| -> AnyElement {
        let on = period == Some(Period::Year(year));
        let seasons = Season::ALL.map(|season| {
            let key = SeasonKey { year, season };
            let span = season_months(year, season);
            let on = period == Some(Period::Season(key));
            let future = span.start > now;
            let cells = span.map(|m| {
                let count = months.of(m);
                let level = heat(count, months.max);
                let label = format!("{}: {}", month_label(m), plural(count as usize, "episode"));
                let view = view.clone();
                div()
                    .id(("month", m as usize))
                    .role(gpui::Role::Button)
                    .aria_label(label.clone())
                    .size(px(CELL))
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.))
                    .border_1()
                    .border_color(if chosen.contains(&m) {
                        c(TEXT_PRIMARY)
                    } else if m == now {
                        ca(ACCENT, 0.7)
                    } else {
                        gpui::transparent_black()
                    })
                    .bg(if level == 0 { c(BG_TERTIARY) } else { ca(ACCENT, HEAT[level]) })
                    .text_size(px(10.))
                    .text_color(if level >= 3 { c(ON_ACCENT) } else { c(TEXT_PRIMARY) })
                    .map(|el| {
                        if m > now {
                            return el.opacity(0.35);
                        }
                        el.cursor_pointer()
                            .hover(|s| s.border_color(c(ACCENT)))
                            .tooltip(tip(label))
                            .on_click(move |event, _, cx| {
                                let extend = event.modifiers().shift;
                                view.update(cx, |this, cx| this.pick_month(m, extend, cx))
                            })
                    })
                    .when(count > 0, |el| el.child(count.to_string()))
            });
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().flex().gap(px(2.)).children(cells))
                .child(
                    div()
                        .id((SharedString::from(season.name()), year as usize))
                        .role(gpui::Role::Button)
                        .aria_label(key.label())
                        .h(px(14.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .text_size(px(9.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .map(|el| {
                            if on { el.bg(c(ACCENT)).text_color(c(ON_ACCENT)) } else { el.bg(c(BG_PRIMARY)).text_color(c(TEXT_MUTED)) }
                        })
                        .map(|el| {
                            if future {
                                return el.opacity(0.35);
                            }
                            el.cursor_pointer()
                                .when(!on, |el| el.hover(|s| s.text_color(c(TEXT_PRIMARY)).bg(c(BG_TERTIARY))))
                                .on_click(pick(Period::Season(key)))
                        })
                        .child(season.name()),
                )
        });
        div()
            .flex()
            .gap(px(6.))
            .child(
                div()
                    .id(("year", year as usize))
                    .role(gpui::Role::Button)
                    .w(px(46.))
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .text_size(px(12.))
                    .font_weight(FontWeight::BOLD)
                    .cursor_pointer()
                    .map(|el| if on { el.bg(c(ACCENT)).text_color(c(ON_ACCENT)) } else { el.hover(|s| s.bg(c(BG_TERTIARY))) })
                    .on_click(pick(Period::Year(year)))
                    .child(year.to_string()),
            )
            .child(
                div()
                    .w(px(36.))
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .text_size(px(10.5))
                    .text_color(c(TEXT_MUTED))
                    .child(grouped(months.of_year(year) as u64)),
            )
            .children(seasons)
            .into_any_element()
    };
    let first = months.first_year.unwrap_or(today.year()).min(today.year());
    let years: Vec<_> = (first..=today.year()).rev().map(year_row).collect();
    let clear = view.clone();
    panel(510.)
        .mt(px(6.))
        .p(px(12.))
        .gap(px(10.))
        .child(
            div().flex().items_center().justify_between().child(heading("Episodes watched")).child(
                text_button("all-time", "All time").on_click(move |_, _, cx| {
                    clear.update(cx, |this, cx| {
                        this.picker = false;
                        cx.notify();
                    });
                    show(|p| p.period = None, cx)
                }),
            ),
        )
        .child(names)
        .child(div().id("years").max_h(px(330.)).overflow_y_scroll().flex().flex_col().gap(px(8.)).children(years))
        .child(div().text_size(px(10.5)).text_color(c(TEXT_MUTED)).child("Shift-click a second month for all between them"))
}
