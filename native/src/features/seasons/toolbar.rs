//! Which season, and what of it.

use gpui::{div, prelude::*, Context, Div, Entity, FontWeight, SharedString};
use gpui_component::input::{Input, InputState};
use gpui_component::menu::PopupMenuItem;
use gpui_component::popover::Popover;
use gpui_component::spinner::Spinner;
use gpui_component::Sizable as _;

use super::{current, go, wanted, Seasons};
use crate::app::keymap::with_hint;
use crate::model::anime::enum_label;
use crate::model::dates::now_unix;
use crate::model::format::{plural, relative};
use crate::model::rows::PAD;
use crate::model::season_list::{SeasonSort, FIRST_YEAR, FORMATS};
use crate::model::seasons::{Season, SeasonKey};
use crate::model::sort::SortDir;
use crate::store::{self, prefs, session};
use crate::ui::bar::{badge, panel, search_field, small_button, Trigger};
use crate::ui::popup;
use crate::ui::scale::px;
use crate::ui::theme::*;
use crate::ui::widgets::{chip, icon, icon_button, text_button, tip};

fn row() -> Div {
    div().flex().flex_wrap().items_center().gap(px(8.))
}

impl Seasons {
    pub(super) fn toolbar(&self, width: f32, cx: &mut Context<Self>) -> Div {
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
            .child(self.which(width, cx))
            .child(self.formats(cx))
            .child(self.more(width, cx))
    }

    /// ‹ Fall 2026 › and the ones around now.
    fn which(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let key = wanted(cx);
        let now = current();
        let mut near = vec![(now.shift(-1), "Last season"), (now, "This season"), (now.shift(1), "Next season")];
        near.retain(|_| width > 900.);
        let step = |id: &'static str, name, by: i32| {
            let to = key.shift(by);
            icon_button(id, name, to.label()).size(px(30.)).on_click(move |_, _, cx| go(to, cx))
        };
        let season = self.season.as_ref().filter(|s| s.key == key);
        let tracker = session(cx).tracker_name();
        row()
            .child(step("season-before", "chevron-left", -1))
            .child(self.picker(cx))
            .child(step("season-after", "chevron-right", 1))
            .children(near.into_iter().enumerate().map(|(i, (to, label))| {
                chip(("near", i), label, to == key)
                    .role(gpui::Role::Button)
                    .aria_label(to.label())
                    .tooltip(tip(to.label()))
                    .on_click(move |_, _, cx| go(to, cx))
            }))
            .child(div().flex_1())
            .children(season.filter(|_| self.busy == 0).map(|s| {
                div()
                    .text_size(px(11.5))
                    .text_color(c(TEXT_MUTED))
                    .child(format!("Updated {}", relative(s.fetched_at, now_unix(), false)))
            }))
            .child(if self.busy > 0 {
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .h(px(26.))
                    .text_size(px(11.5))
                    .text_color(c(TEXT_SECONDARY))
                    .child(Spinner::new().xsmall())
                    .child(format!("Asking {tracker}…"))
                    .into_any_element()
            } else {
                icon_button("season-refresh", "refresh-cw", format!("Refresh from {tracker}"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.error = None;
                        this.load(true, cx);
                        cx.notify();
                    }))
                    .into_any_element()
            })
    }

    /// Any season of any year.
    fn picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let key = wanted(cx);
        let view = cx.entity();
        Popover::new("season-picker")
            .open(self.picker)
            .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                this.picker = *open;
                this.picker_year = key.year;
                this.picker_years = false;
                cx.notify();
            }))
            .appearance(false)
            .trigger(Trigger(
                chip("season-name", key.label(), false)
                    .role(gpui::Role::Button)
                    .h(px(32.))
                    .min_w(px(136.))
                    .justify_center()
                    .text_size(px(14.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(c(TEXT_PRIMARY))
                    .child(icon("chevron-down").size(px(13.))),
                false,
            ))
            .content(move |_, _, cx| picker_panel(&view, cx))
    }

    fn formats(&self, cx: &mut Context<Self>) -> Div {
        let shown = &store::prefs(cx).seasons.formats;
        let counts = self.season.as_ref().map(|s| s.formats);
        let mut formats: Vec<_> = FORMATS
            .into_iter()
            .enumerate()
            .map(|(i, format)| {
                let on = shown.iter().any(|f| f == format);
                chip(("format", i), enum_label(format), on)
                    .role(gpui::Role::CheckBox)
                    .aria_label(enum_label(format))
                    .aria_selected(on)
                    .children(counts.map(|counts| badge(counts[i], false)))
                    .on_click(move |_, _, cx| prefs::edit(cx, |p| p.seasons.toggle_format(format)))
            })
            .collect();
        // The divider stays with the last one, so that it never starts a line
        let last = formats.pop();
        let divider = div().w(px(1.)).h(px(18.)).bg(c(BORDER_SUBTLE));
        row()
            .gap(px(6.))
            .children(formats)
            .child(div().flex().flex_none().items_center().gap(px(6.)).children(last).child(divider))
            .child({
                let on = store::prefs(cx).seasons.not_on_list;
                chip("not-on-list", "Not on my list", on)
                    .role(gpui::Role::CheckBox)
                    .aria_label("Not on my list")
                    .aria_selected(on)
                    .on_click(move |_, _, cx| prefs::edit(cx, |p| p.seasons.not_on_list = !on))
            })
            .child(self.tags_chip(cx))
            .children(self.tags.iter().enumerate().map(|(i, (name, only))| {
                let color = c(if only { EMERALD_400 } else { ROSE_400 });
                let removed = name.to_string();
                chip(("tag-on", i), if only { name.to_string() } else { format!("Not {name}") }, false)
                    .role(gpui::Role::Button)
                    .aria_label(format!("Remove the filter {name}"))
                    .text_color(color)
                    .border_color(color.opacity(0.4))
                    .child(icon("x").size(px(11.)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tags.remove(&removed);
                        this.changed(cx)
                    }))
            }))
    }

    fn tags_chip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let field = self.tag_text.clone();
        Popover::new("season-tags")
            .open(self.tags_open)
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                this.tags_open = *open;
                cx.notify();
            }))
            .appearance(false)
            .trigger(Trigger(
                chip("season-tags-chip", "Genres & tags", !self.tags.is_empty())
                    .role(gpui::Role::Button)
                    .aria_label("Genres and tags")
                    .child(icon("chevron-down").size(px(12.))),
                false,
            ))
            .content(move |_, _, cx| tags_panel(&view, &field, cx))
    }

    /// Text filter, how many are left, order and looks.
    fn more(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let p = store::prefs(cx).seasons.clone();
        let up = p.dir == SortDir::Asc;
        let total = self.season.as_ref().map_or(0, |s| s.items.len());
        let (shown, aside) = self.shown;
        let mut count = format!("{shown} of {total}");
        if aside > 0 {
            count.push_str(&format!(" · {aside} not interested"));
        }
        let tracker = session(cx).tracker_name();
        row()
            .child(
                div().key_context("ListSearch").w(px(if width > 900. { 270. } else { 200. })).child(
                    search_field(&self.text, "Filter this season"),
                ),
            )
            .when(!self.text.read(cx).value().is_empty(), |el| {
                el.child(
                    text_button("search-all", format!("Search {tracker} (Enter)")).on_click(cx.listener(|this, _, _, cx| {
                        let query = this.text.read(cx).value().trim().to_string();
                        crate::store::nav::search(query, cx)
                    })),
                )
            })
            .child(div().flex_1())
            .child(div().text_size(px(11.5)).text_color(c(TEXT_MUTED)).child(count))
            .child(
                chip("season-sort", p.sort.label(), false)
                    .role(gpui::Role::Button)
                    .aria_label(format!("Sorted by {}", p.sort.label()))
                    .h(px(32.))
                    .w(px(124.))
                    .justify_between()
                    .child(icon("chevron-down").size(px(12.)))
                    .on_mouse_down(gpui::MouseButton::Left, |event, window, cx| {
                        popup::open(event.position, window, cx, |menu, _, cx| {
                            let now = store::prefs(cx).seasons.sort;
                            SeasonSort::ALL.into_iter().fold(menu, |menu, sort| {
                                menu.item(PopupMenuItem::new(sort.label()).checked(sort == now).on_click(move |_, _, cx| {
                                    prefs::edit(cx, |p| {
                                        p.seasons.sort = sort;
                                        p.seasons.dir = sort.natural();
                                    })
                                }))
                            })
                        })
                    }),
            )
            .child(
                small_button(
                    "season-direction",
                    if up { "arrow-up-narrow-wide" } else { "arrow-down-wide-narrow" },
                    if up { "Ascending" } else { "Descending" },
                    false,
                )
                .on_click(|_, _, cx| prefs::edit(cx, |p| p.seasons.dir = p.seasons.dir.flipped())),
            )
            .child(
                small_button("season-group", "list-tree", "Group by list status", p.group)
                    .on_click(move |_, _, cx| prefs::edit(cx, |s| s.seasons.group = !p.group)),
            )
            .child(
                small_button("season-grid", "layout-grid", with_hint("Posters", "view_grid", cx), !p.extended)
                    .on_click(|_, _, cx| prefs::edit(cx, |p| p.seasons.extended = false)),
            )
            .child(
                small_button("season-extended", "layout-list", with_hint("Large cards", "view_compact", cx), p.extended)
                    .on_click(|_, _, cx| prefs::edit(cx, |p| p.seasons.extended = true)),
            )
    }
}

fn picker_panel(view: &Entity<Seasons>, cx: &mut gpui::App) -> Div {
    let this = view.read(cx);
    let (year, years) = (this.picker_year, this.picker_years);
    let key = wanted(cx);
    let last = current().year + 1;
    let set = |year: i32, years: bool| {
        let view = view.clone();
        move |_: &gpui::ClickEvent, _: &mut gpui::Window, cx: &mut gpui::App| {
            view.update(cx, |this, cx| {
                this.picker_year = year;
                this.picker_years = years;
                cx.notify();
            })
        }
    };
    let step = if years { 10 } else { 1 };
    let clamp = |y: i32| y.clamp(FIRST_YEAR, last);
    let first = year.div_euclid(10) * 10;
    let title = if years { format!("{first} – {}", first + 9) } else { year.to_string() };
    let cell = |id: (&'static str, usize), text: String, on: bool, dot: bool| {
        div()
            .id(id)
            .role(gpui::Role::Button)
            .aria_label(text.clone())
            .relative()
            .flex_1()
            .h(px(36.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(9.))
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .map(|el| {
                if on {
                    el.bg(c(ACCENT)).text_color(c(ON_ACCENT))
                } else {
                    el.bg(c(BG_TERTIARY)).text_color(c(TEXT_SECONDARY)).hover(|s| s.text_color(c(TEXT_PRIMARY)))
                }
            })
            .child(text)
            .when(dot, |el| {
                el.child(div().absolute().top(px(5.)).right(px(5.)).size(px(5.)).rounded_full().bg(if on {
                    c(ON_ACCENT)
                } else {
                    c(ACCENT)
                }))
            })
    };
    let body = if years {
        let rows = (0..2).map(|r| {
            div().flex().gap(px(6.)).children((0..5).map(|i| {
                let y = first + r * 5 + i;
                let known = (FIRST_YEAR..=last).contains(&y);
                cell(("year", y as usize), y.to_string(), y == key.year, false)
                    .when(!known, |el| el.opacity(0.35))
                    .when(known, |el| el.on_click(set(y, false)))
            }))
        });
        div().flex().flex_col().gap(px(6.)).children(rows)
    } else {
        div().flex().gap(px(6.)).children(Season::ALL.into_iter().enumerate().map(|(i, season)| {
            let to = SeasonKey { year, season };
            let view = view.clone();
            cell(("season", i), season.name().to_string(), to == key, this.cached.contains(&to)).on_click(move |_, _, cx| {
                view.update(cx, |this, cx| {
                    this.picker = false;
                    cx.notify();
                });
                go(to, cx);
            })
        }))
    };
    panel(320.)
        .mt(px(6.))
        .p(px(12.))
        .gap(px(10.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(icon_button("picker-before", "chevron-left", if years { "Ten years earlier" } else { "Previous year" }).on_click(set(clamp(year - step), years)))
                .child(
                    text_button("picker-years", SharedString::from(title))
                        .text_size(px(13.))
                        .text_color(c(TEXT_PRIMARY))
                        .tooltip(tip(if years { "Back to seasons" } else { "Choose a year" }))
                        .on_click(set(year, !years)),
                )
                .child(icon_button("picker-after", "chevron-right", if years { "Ten years later" } else { "Next year" }).on_click(set(clamp(year + step), years))),
        )
        .child(body)
        .when(!years, |el| {
            el.child(div().text_size(px(10.5)).text_color(c(TEXT_MUTED)).child("Dot: on disk"))
        })
}

fn tags_panel(view: &Entity<Seasons>, field: &Entity<InputState>, cx: &mut gpui::App) -> Div {
    let this = view.read(cx);
    let text = field.read(cx).value().trim().to_lowercase();
    let none = Default::default();
    let options = this.season.as_ref().map_or(&none, |s| &s.options);
    let groups = options.iter().zip(["Genres", "Tags"]).enumerate().map(|(g, (options, title))| {
        let found: Vec<_> = options.iter().filter(|o| o.name.to_lowercase().contains(&text)).take(120).collect();
        let words = found.iter().enumerate().map(|(i, o)| {
            let state = this.tags.of(&o.name);
            let (view, name) = (view.clone(), o.name.clone());
            chip((title, g * 1000 + i), o.name.clone(), false)
                .role(gpui::Role::Button)
                .h(px(24.))
                .px(px(8.))
                .text_size(px(11.))
                .map(|el| match state {
                    Some(true) => el.text_color(c(EMERALD_400)).bg(ca(EMERALD_500, 0.15)).border_color(ca(EMERALD_500, 0.5)),
                    Some(false) => el.text_color(c(ROSE_400)).bg(ca(ROSE_500, 0.15)).border_color(ca(ROSE_500, 0.5)).line_through(),
                    None => el,
                })
                .child(div().text_color(c(TEXT_MUTED)).text_size(px(10.)).child(o.count.to_string()))
                .on_click(move |_, _, cx| {
                    view.update(cx, |this, cx| {
                        this.tags.cycle(&name);
                        this.changed(cx)
                    })
                })
        });
        div()
            .flex()
            .flex_col()
            .gap(px(7.))
            .child(crate::ui::widgets::heading(if found.is_empty() { format!("{title}: none") } else { title.to_string() }))
            .child(div().flex().flex_wrap().gap(px(5.)).children(words))
    });
    let clear = {
        let view = view.clone();
        text_button("tags-clear", "Clear").on_click(move |_, _, cx| {
            view.update(cx, |this, cx| {
                this.tags.clear();
                this.changed(cx)
            })
        })
    };
    panel(420.)
        .mt(px(6.))
        .p(px(12.))
        .gap(px(10.))
        .child(Input::new(field).aria_label("Find a genre or tag").small().cleanable(true))
        .child(
            div()
                .id("tag-options")
                .max_h(px(340.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(14.))
                .children(groups),
        )
        .child(
            div()
                .flex()
                .justify_between()
                .text_size(px(11.))
                .text_color(c(TEXT_MUTED))
                .child(format!(
                    "Click: show only. Again: hide. Again: off{}",
                    match this.tags.iter().count() {
                        0 => String::new(),
                        n => format!(" ({})", plural(n, "filter")),
                    }
                ))
                .when(!this.tags.is_empty(), |el| el.child(clear)),
        )
}
