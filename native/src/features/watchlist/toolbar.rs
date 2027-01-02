//! The bar over the list: which part of it, search, filters, sort and how it looks. Its own view, so the
//! caret of the search field and hovers redraw only this bar.

use gpui::{div, prelude::*, App, Context, Entity, FontWeight, SharedString, Subscription, Window};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use gpui_component::popover::Popover;
use gpui_component::slider::{Slider, SliderEvent, SliderState};
use gpui_component::tooltip::Tooltip;
use gpui_component::Sizable as _;
use tora_core::trackers::TrackerFeature;

use super::list_view::{mode, refresh, set_mode};
use crate::app::keymap;
use crate::model::filters::{toggle, Disk, Filters, Options, SmartList};
use crate::model::format::relative;
use crate::model::rows::{Mode, PAD};
use crate::model::sort::{SortDir, SORT_GROUPS};
use crate::model::watchlist::{can_group, Scope};
use crate::store::list::ListEdit;
use crate::store::nav::Held;
use crate::store::{self, list, nav, prefs, session, Store};
use crate::ui::bar::{badge, panel, search_field, segment, small_button, Trigger};
use crate::ui::dialogs::{ask, prompt, Prompt};
use crate::ui::glide::Glide;
use crate::ui::popup;
use crate::ui::scale::px;
use crate::ui::theme::*;
use crate::ui::widgets::{chip, heading, icon, keys};

/// How much room the bar has, by the page's width.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Room {
    /// Short names without counts, no poster size, no random or sync button (they have shortcuts or menus)
    Tight,
    /// Short names without counts
    Narrow,
    TwoLines,
    OneLine,
}

fn room(width: f32) -> Room {
    match width {
        w if w >= 1790. => Room::OneLine,
        w if w >= 1050. => Room::TwoLines,
        w if w >= 760. => Room::Narrow,
        _ => Room::Tight,
    }
}

/// The bar's height on a page `width` wide.
pub fn height(width: f32) -> f32 {
    if room(width) == Room::OneLine { 62. } else { 104. }
}

pub struct Toolbar {
    pub search: Entity<InputState>,
    years: [Entity<InputState>; 2],
    size: Entity<SliderState>,
    lists_open: bool,
    filters_open: bool,
    /// The highlights of the tabs and of the views
    scope_glide: Glide,
    view_glide: Glide,
    _subscriptions: Vec<Subscription>,
}

impl Toolbar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        store::follow(&[Store::List, Store::Session, Store::Prefs, Store::Nav], cx);
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Search every list")
                .default_value(store::list(cx).view.search.clone())
        });
        let years = ["From", "To"].map(|text| cx.new(|cx| InputState::new(window, cx).placeholder(text)));
        let size = cx.new(|cx| {
            SliderState::new().min(prefs::POSTER_MIN).max(prefs::POSTER_MAX).step(5.).default_value(store::prefs(cx).poster)
        });
        let mut subscriptions = vec![
            cx.subscribe(&search, |_, input, event, cx| {
                if matches!(event, InputEvent::Change) {
                    let text = input.read(cx).value().to_string();
                    list::show(cx, |v| v.search = text);
                }
            }),
            cx.subscribe(&size, |_, _, event, cx| {
                if let SliderEvent::Change(value) = event {
                    let size = value.end();
                    prefs::edit(cx, |p| p.poster = size);
                }
            }),
            // Back, a smart list or Esc changed the view: the fields follow
            cx.observe_in(&store::list_entity(cx), window, |this, _, window, cx| this.fields(window, cx)),
        ];
        for (i, year) in years.iter().enumerate() {
            subscriptions.push(cx.subscribe(year, move |_, input, event, cx| {
                if matches!(event, InputEvent::Change) {
                    let text = input.read(cx).value().trim().to_string();
                    // A half-typed year filters nothing yet
                    let year = text.parse::<u32>().ok().filter(|y| (1900..=2100).contains(y));
                    list::show(cx, |v| if i == 0 { v.filters.year_from = year } else { v.filters.year_to = year });
                }
            }));
        }
        Self {
            search,
            years,
            size,
            lists_open: false,
            filters_open: false,
            scope_glide: Glide::default(),
            view_glide: Glide::default(),
            _subscriptions: subscriptions,
        }
    }

    fn fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = store::list(cx).view.clone();
        if self.search.read(cx).value() != view.search.as_str() {
            self.search.update(cx, |input, cx| input.set_value(view.search.clone(), window, cx));
        }
        for (field, year) in self.years.iter().zip([view.filters.year_from, view.filters.year_to]) {
            let typed = field.read(cx).value().to_string();
            let shown = year.map(|y| y.to_string()).unwrap_or_default();
            // What is being typed stays
            if typed != shown && (year.is_some() || typed.len() >= 4) {
                field.update(cx, |input, cx| input.set_value(shown, window, cx));
            }
        }
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
    }

    /// The first letter of a search typed over the list (`more`: another one right behind it).
    pub fn type_search(&mut self, text: &str, more: bool, window: &mut Window, cx: &mut Context<Self>) {
        let text = if more { format!("{}{text}", self.search.read(cx).value()) } else { text.to_string() };
        self.search.update(cx, |input, cx| {
            input.focus(window, cx);
            input.set_value(text.clone(), window, cx);
        });
        list::show(cx, |v| v.search = text);
    }

    // -----------------------------------------------------------------------------------------------
    // Which part of the list

    fn tabs(&self, short: bool, roomy: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let l = store::list(cx);
        let searching = !l.view.search.trim().is_empty();
        let hints = store::nav(cx).held == Some(Held::Alt);
        let chosen = match &l.view.scope {
            Scope::Custom(_) => Some(LISTS),
            scope => Scope::TABS.iter().position(|tab| tab == scope),
        };
        let highlight = self.scope_glide.back(chosen.filter(|_| !searching), c(ACCENT), px(9.));
        let mut bar = framed(px(12.)).child(highlight).id("scopes").role(gpui::Role::TabList).min_w_0();
        for (i, scope) in Scope::TABS.into_iter().enumerate() {
            let on = !searching && l.view.scope == scope;
            let count = (!short).then_some(l.counts[i]);
            let label = scope.label().to_string();
            let shown = match label.as_str() {
                "Plan to Watch" if short => "Planned".to_string(),
                "All Anime" if short => "All".to_string(),
                _ => label.clone(),
            };
            let all = format!("{label}: {}", l.counts[i]);
            bar = bar.child(
                segment(("scope", i), &self.scope_glide, i, on)
                    .flex_none()
                    .role(gpui::Role::Tab)
                    .aria_label(label.clone())
                    .aria_selected(on)
                    .child(shown)
                    .when(short, |el| el.tooltip(move |window, cx| Tooltip::new(all.clone()).build(window, cx)))
                    .children(count.map(|n| badge(n, self.scope_glide.cover(i, on) > 0.5)))
                    .when(hints, |el| el.children(key_badge(LIST_IDS[i], cx)))
                    .on_click(move |_, _, cx| pick(scope.clone(), cx)),
            );
        }
        bar.child(self.lists(short, roomy, cx))
    }

    /// Custom lists and saved filters: one chip, however many there are.
    /// Without much room a list's name matters more than how many it has, or the icon.
    fn lists(&self, short: bool, roomy: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let l = store::list(cx);
        let searching = !l.view.search.trim().is_empty();
        let shown = match &l.view.scope {
            Scope::Custom(name) if !searching => Some(name.clone()),
            _ => None,
        };
        let on = shown.is_some();
        let count = shown.as_ref().map(|name| l.list_counts.get(name).copied().unwrap_or(0));
        let full = shown.as_ref().zip(count).map(|(name, n)| format!("{name}: {n}"));
        let label = shown.unwrap_or_else(|| "Lists".into());
        let view = cx.entity();
        // A long name is cut before the bar gets too wide
        Popover::new("lists")
            .trigger_style(gpui::StyleRefinement::default().min_w_0())
            .open(self.lists_open)
            .on_open_change({
                let view = view.clone();
                move |open, _, cx| view.update(cx, |this, cx| {
                    this.lists_open = *open;
                    cx.notify();
                })
            })
            .appearance(false)
            .trigger(Trigger(
                segment("lists-chip", &self.scope_glide, LISTS, on)
                    .role(gpui::Role::Button)
                    .aria_label("Custom lists")
                    .min_w(px(88.))
                    .max_w(px(190.))
                    .when(!(short && on), |el| el.child(icon("list-checks").size(px(14.)).flex_none()))
                    .child(div().min_w_0().truncate().child(label))
                    .children(count.filter(|_| roomy).map(|n| badge(n, on)))
                    .when_some(full.filter(|_| !roomy), |el, full| {
                        el.tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
                    })
                    .child(icon("chevron-down").size(px(12.)).flex_none()),
                false,
            ))
            .content(move |_, _, cx| lists_panel(&view, cx))
    }

    // -----------------------------------------------------------------------------------------------
    // Search, filters, sort

    fn search(&self) -> impl IntoElement {
        div().key_context("ListSearch").w(px(270.)).min_w(px(110.)).flex_shrink(1.).child(
            search_field(&self.search, "Search every list"),
        )
    }

    fn filters(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let filters = &store::list(cx).view.filters;
        let on = !filters.is_empty();
        let label = match store::prefs(cx).smart_lists.iter().find(|s| on && s.filters == *filters) {
            Some(saved) => saved.name.clone(),
            None => "Filters".into(),
        };
        let count = on.then(|| filters.chips(|s| s.to_string()).len());
        let view = cx.entity();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .child(
                Popover::new("filters")
                    .open(self.filters_open)
                    .on_open_change({
                        let view = view.clone();
                        move |open, _, cx| view.update(cx, |this, cx| {
                            this.filters_open = *open;
                            cx.notify();
                        })
                    })
                    .appearance(false)
                    .trigger(Trigger(
                        chip("filters-chip", label, on)
                            .role(gpui::Role::Button)
                            .aria_label("Filters")
                            .h(px(32.))
                            .max_w(px(200.))
                            .child(icon("list-filter").size(px(14.)))
                            .children(count.map(|n| badge(n, false))),
                        false,
                    ))
                    .content({
                        let years = self.years.clone();
                        move |_, _, cx| filters_panel(&years, cx)
                    }),
            )
            .when(on, |el| {
                el.child(small_button("clear-filters", "x", "Clear filters", false).on_click(|_, _, cx| {
                    list::show(cx, |v| v.filters = Filters::default())
                }))
            })
    }

    fn sort(&self, tight: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let sort = store::prefs(cx).sort;
        let up = sort.dir == SortDir::Asc;
        let groups = can_group(&store::list(cx).view);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .child(
                chip("sort", sort.key.label(), false)
                    .role(gpui::Role::Button)
                    .aria_label(format!("Sorted by {}", sort.key.label()))
                    .h(px(32.))
                    .w(px(if tight { 128. } else { 160. }))
                    .justify_between()
                    .child(icon("chevron-down").size(px(12.)))
                    .on_mouse_down(gpui::MouseButton::Left, |event, window, cx| {
                        popup::open(event.position, window, cx, sort_menu)
                    }),
            )
            .child(
                small_button(
                    "direction",
                    if up { "arrow-up-narrow-wide" } else { "arrow-down-wide-narrow" },
                    if up { "Ascending" } else { "Descending" },
                    false,
                )
                .on_click(|_, _, cx| {
                    prefs::edit(cx, |p| p.sort.dir = p.sort.dir.flipped());
                    refresh(cx);
                }),
            )
            .child(
                small_button("group", "list-tree", "Group by status", groups && sort.group)
                    .when(!groups, |el| el.opacity(0.4))
                    .when(groups, |el| {
                        el.on_click(|_, _, cx| {
                            prefs::edit(cx, |p| p.sort.group = !p.sort.group);
                            refresh(cx);
                        })
                    }),
            )
    }

    // -----------------------------------------------------------------------------------------------
    // Looks, and the rest

    fn views(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let now = mode(cx);
        let hints = store::nav(cx).held == Some(Held::Alt);
        let views = [
            (Mode::Grid, "layout-grid", "Posters", "view_grid"),
            (Mode::Compact, "rows-3", "Compact cards", "view_compact"),
            (Mode::Table, "table-2", "Table", "view_table"),
        ];
        let chosen = views.iter().position(|(view, ..)| *view == now);
        let mut bar = framed(px(10.)).flex_none().child(self.view_glide.back(chosen, c(ACCENT), px(9.)));
        for (i, (view, name, label, id)) in views.into_iter().enumerate() {
            bar = bar.child(
                segment(id, &self.view_glide, i, now == view)
                    .role(gpui::Role::Button)
                    .aria_label(label)
                    .px(px(8.))
                    .tooltip(move |window, cx| Tooltip::new(keymap::with_hint(label, id, cx)).build(window, cx))
                    .child(icon(name).size(px(14.)))
                    .when(hints, |el| el.children(key_badge(id, cx)))
                    .on_click(move |_, _, cx| set_mode(view, cx)),
            );
        }
        bar
    }

    /// How big the posters are and which kind of view.
    fn looks(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let posters = mode(cx) == Mode::Grid;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .child(
                // Always in place, so the bar never shifts
                div().w(px(90.)).px(px(6.)).when(!posters, |el| el.opacity(0.35)).child(
                    Slider::new(&self.size).disabled(!posters).accessibility_label("Poster size"),
                ),
            )
            .child(self.views(cx))
    }

    fn random(&self) -> impl IntoElement {
        small_button("random", "shuffle", "Random anime", false).on_click(|_, _, cx| {
            let ids = store::list(cx).shown_ids();
            if !ids.is_empty() {
                let id = ids[crate::model::dates::random(ids.len())];
                list::reveal(id, cx);
                nav::open_anime(id, false, cx);
            }
        })
    }

    fn sync(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let s = session(cx);
        let (syncing, signed_in, name) = (s.syncing, s.signed_in(), s.tracker_name());
        let tip: SharedString = if !signed_in {
            format!("Sign in to {name} to sync your list").into()
        } else if syncing {
            format!("Syncing with {name}").into()
        } else {
            let last = s.last_synced.map(|at| relative(at, crate::model::dates::now_unix(), false));
            format!("Sync from {name}{}", last.map(|l| format!(" · last synced {l}")).unwrap_or_default()).into()
        };
                div()
                    .id("sync")
                    .role(gpui::Role::Button)
                    .aria_label(tip.clone())
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(32.))
                    .rounded(px(9.))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .bg(c(BG_SECONDARY))
                    .text_color(c(TEXT_SECONDARY))
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .map(|el| {
                        if syncing {
                            el.child(gpui_component::spinner::Spinner::new().small())
                        } else {
                            el.child(icon("refresh-cw").size(px(14.)))
                        }
                    })
                    .map(|el| {
                        if signed_in && !syncing {
                            el.cursor_pointer()
                                .hover(|s| s.text_color(c(TEXT_PRIMARY)).border_color(ca(ACCENT, 0.5)))
                                .on_click(|_, _, cx| session::sync_now(cx))
                        } else {
                            el.opacity(0.6)
                        }
                    })
    }
}

/// The custom lists' place among the tabs
const LISTS: usize = Scope::TABS.len();
const LIST_IDS: [&str; 6] =
    ["list_watching", "list_planning", "list_completed", "list_paused", "list_dropped", "list_all"];

/// A row of segments. Its frame is a child of its own: an element's border is painted over its children, and
/// would cross out the key badges.
fn framed(radius: gpui::Pixels) -> gpui::Div {
    div().relative().flex().items_center().gap(px(2.)).p(px(4.)).rounded(radius).bg(c(BG_SECONDARY)).child(
        div().absolute().inset_0().rounded(radius).border_1().border_color(c(BORDER_SUBTLE)),
    )
}

/// A shortcut on the corner of what it opens: over it, so that nothing moves.
fn key_badge(id: &'static str, cx: &App) -> Option<impl IntoElement> {
    let text = keymap::held_hint(id, Held::Alt, cx)?;
    Some(
        keys(text)
            .absolute()
            .whitespace_nowrap()
            .top(px(-11.))
            .right(px(-3.))
            .bg(c(BG_ELEVATED))
            .border_1()
            .border_color(ca(ACCENT, 0.6))
            .text_color(c(TEXT_PRIMARY))
            .text_size(px(10.)),
    )
}

fn pick(scope: Scope, cx: &mut App) {
    list::show(cx, |v| {
        v.scope = scope;
        v.search.clear();
    });
}

fn sort_menu(mut menu: PopupMenu, _: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let now = store::prefs(cx).sort.key;
    for (i, (group, keys)) in SORT_GROUPS.into_iter().enumerate() {
        if i > 0 {
            menu = menu.separator();
        }
        menu = menu.label(group);
        for key in keys.iter().copied() {
            menu = menu.item(PopupMenuItem::new(key.label()).checked(key == now).on_click(move |_, _, cx| {
                if store::prefs(cx).sort.key != key {
                    prefs::edit(cx, |p| p.sort.pick(key));
                    refresh(cx);
                }
            }));
        }
    }
    menu.min_w(px(190.))
}

// ---------------------------------------------------------------------------------------------------
// Lists

/// A row as wide as the panel. `buttons` show while the pointer is on it, before the count.
fn list_row(
    id: String,
    name: String,
    count: Option<usize>,
    on: bool,
    buttons: Vec<gpui::AnyElement>,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(gpui::ElementId::Name(id.into()))
        .role(gpui::Role::Button)
        .aria_label(name.clone())
        .group("list-row")
        .flex()
        .items_center()
        .gap(px(8.))
        .flex_none()
        .h(px(28.))
        .px(px(12.))
        .cursor_pointer()
        .text_color(if on { c(ACCENT) } else { c(TEXT_SECONDARY) })
        .when(on, |el| el.font_weight(FontWeight::BOLD))
        .hover(move |s| s.bg(c(BG_TERTIARY)).text_color(if on { c(ACCENT) } else { c(TEXT_PRIMARY) }))
        .child(div().flex_1().min_w_0().truncate().child(name))
        .when(!buttons.is_empty(), |el| {
            let shown = div().flex().flex_none().gap(px(2.)).opacity(0.).group_hover("list-row", |s| s.opacity(1.));
            el.child(shown.children(buttons))
        })
        .children(count.map(|n| div().flex_none().text_size(px(10.)).text_color(c(TEXT_MUTED)).child(n.to_string())))
}

fn row_button(id: String, name: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    let (tint, back) = if name == "trash" { (c(ROSE_400), ca(ROSE_400, 0.12)) } else { (c(ACCENT), ca(ACCENT, 0.12)) };
    div()
        .id(gpui::ElementId::Name(id.into()))
        .role(gpui::Role::Button)
        .aria_label(label)
        .p(px(3.))
        .rounded(px(5.))
        .text_color(c(TEXT_MUTED))
        .hover(move |s| s.bg(back).text_color(tint))
        .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
        .child(icon(name).size(px(12.)))
}

fn lists_panel(toolbar: &Entity<Toolbar>, cx: &mut App) -> gpui::Div {
    let l = store::list(cx);
    let s = session(cx);
    // Only the tracker's own account can change the lists there
    let can_edit = s.signed_in();
    let supported = s.supports(TrackerFeature::CustomLists);
    let name = s.tracker_name();
    let close = {
        let toolbar = toolbar.clone();
        move |cx: &mut App| {
            toolbar.update(cx, |this, cx| {
                this.lists_open = false;
                cx.notify();
            })
        }
    };
    let mut rows = Vec::new();
    for list in &l.list_names {
        let on = l.view.scope == Scope::Custom(list.clone());
        let count = l.list_counts.get(list).copied().unwrap_or(0);
        let (picked, renamed, deleted) = (list.clone(), list.clone(), list.clone());
        let (close_a, close_b, close_c) = (close.clone(), close.clone(), close.clone());
        let mut buttons = Vec::new();
        if can_edit {
            let rename = row_button(format!("rename-{list}"), "pencil", "Rename list").on_click(move |_, window, cx| {
                cx.stop_propagation();
                close_b(cx);
                name_list(Some(renamed.clone()), window, cx);
            });
            let delete = row_button(format!("delete-{list}"), "trash", "Delete list").on_click(move |_, window, cx| {
                cx.stop_propagation();
                close_c(cx);
                delete_list(deleted.clone(), count, window, cx);
            });
            buttons = vec![rename.into_any_element(), delete.into_any_element()];
        }
        rows.push(list_row(format!("list-{list}"), list.clone(), Some(count), on, buttons).on_click(move |_, _, cx| {
            pick(Scope::Custom(picked.clone()), cx);
            close_a(cx);
        }));
    }
    let mut smart = Vec::new();
    for (i, saved) in store::prefs(cx).smart_lists.iter().enumerate() {
        let on = l.view.filters == saved.filters;
        let (filters, close) = (saved.filters.clone(), close.clone());
        let forget = row_button(format!("forget-{i}"), "trash", "Delete smart list").on_click(move |_, _, cx| {
            cx.stop_propagation();
            prefs::edit(cx, |p| {
                p.smart_lists.remove(i);
            });
        });
        let row = list_row(format!("smart-{i}"), saved.name.clone(), None, on, vec![forget.into_any_element()]);
        smart.push(row.on_click(move |_, _, cx| {
            let filters = filters.clone();
            list::show(cx, |v| {
                v.scope = Scope::All;
                v.search.clear();
                v.filters = filters;
            });
            close(cx);
        }));
    }
    let none = |text: String| div().px(px(12.)).py(px(6.)).text_color(c(TEXT_MUTED)).child(text);
    let section = |text: &'static str| heading(text).px(px(12.)).pt(px(4.)).pb(px(4.));
    let line = || div().flex_none().h(px(1.)).my(px(6.)).bg(c(BORDER_SUBTLE));
    // Only one kind of list needs no name
    let both = supported && !smart.is_empty();
    // The chip sits inside the bar's frame: the panel opens below that
    div().pt(px(8.)).child(
        panel(256.).py(px(6.)).child(
            div()
                .id("lists-scroll")
                .max_h(px(420.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .when(supported, |el| {
                    el.when(both, |el| el.child(section("Custom lists")))
                        .when(rows.is_empty(), |el| {
                            let text = if can_edit { "No custom lists yet".into() } else { format!("Sign in to {name} to make lists") };
                            el.child(none(text))
                        })
                        .children(rows)
                        .when(can_edit, |el| {
                            let close = close.clone();
                            el.child(line()).child(new_row().on_click(move |_, window, cx| {
                                close(cx);
                                name_list(None, window, cx);
                            }))
                        })
                })
                .when(both, |el| el.child(line()).child(section("Smart lists")))
                .when(!supported && smart.is_empty(), |el| {
                    el.child(none("Save a set of filters to find it here.".into()))
                })
                .children(smart),
        ),
    )
}

fn new_row() -> gpui::Stateful<gpui::Div> {
    div()
        .id("new-list")
        .role(gpui::Role::Button)
        .aria_label("New list")
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .h(px(28.))
        .px(px(12.))
        .cursor_pointer()
        .text_color(c(TEXT_SECONDARY))
        .hover(|s| s.bg(c(BG_TERTIARY)).text_color(c(TEXT_PRIMARY)))
        .child(icon("plus").size(px(14.)).text_color(c(ACCENT)))
        .child("New list…")
}

fn name_list(old: Option<String>, window: &mut Window, cx: &mut App) {
    let tracker = session(cx).tracker_name();
    let question = Prompt {
        value: old.clone().unwrap_or_default(),
        placeholder: "Name".into(),
        ..match &old {
            Some(old) => Prompt::new(format!("Rename {old}"), "Rename"),
            None => Prompt::new(format!("New list on {tracker}"), "Create"),
        }
    };
    prompt(
        question,
        move |text, _, cx| {
            let name = text.trim().to_string();
            if name.is_empty() {
                return Err("Type a name".into());
            }
            if old.as_ref() == Some(&name) {
                return Ok(());
            }
            let same = |n: &String| n.to_lowercase() == name.to_lowercase() && old.as_ref() != Some(n);
            if store::list(cx).list_names.iter().any(same) {
                return Err("That name is taken".into());
            }
            list::edit_list(
                match &old {
                    Some(old) => ListEdit::Rename(old.clone(), name),
                    None => ListEdit::Create(name),
                },
                cx,
            );
            Ok(())
        },
        window,
        cx,
    );
}

fn delete_list(name: String, count: usize, window: &mut Window, cx: &mut App) {
    let tracker = session(cx).tracker_name();
    ask(
        format!("Delete {name}?"),
        format!("It is also deleted on {tracker}, and this can't be undone. Its {count} anime stay on your list."),
        "Delete",
        true,
        move |cx| list::edit_list(ListEdit::Delete(name.clone()), cx),
        window,
        cx,
    );
}

// ---------------------------------------------------------------------------------------------------
// Filters

fn filters_panel(years: &[Entity<InputState>; 2], cx: &mut App) -> gpui::Div {
    let l = store::list(cx);
    let options = Options::of(l.all());
    let f = l.view.filters.clone();
    let format = session(cx).score_format;
    let shown = l.shown_count();
    let row = || div().flex().flex_wrap().gap(px(5.));
    let section = |name: &'static str, content: gpui::Div| {
        div().flex().flex_col().gap(px(6.)).child(heading(name)).child(content)
    };
    let set = |id: String, label: String, on: bool, change: Box<dyn Fn(&mut Filters)>| {
        chip(gpui::ElementId::Name(id.into()), label, on)
            .role(gpui::Role::CheckBox)
            .aria_toggled(if on { gpui::accesskit::Toggled::True } else { gpui::accesskit::Toggled::False })
            .h(px(24.))
            .px(px(8.))
            .on_click(move |_, _, cx| list::show(cx, |v| change(&mut v.filters)))
    };
    let genres = options.genres.iter().map(|g| {
        let value = g.clone();
        set(format!("genre-{g}"), g.clone(), f.genres.contains(g), Box::new(move |f| toggle(&mut f.genres, &value)))
    });
    let formats = options.formats.iter().map(|v| {
        let value = v.clone();
        let label = crate::model::anime::enum_label(v);
        set(format!("format-{v}"), label, f.formats.contains(v), Box::new(move |f| toggle(&mut f.formats, &value)))
    });
    let airing = [("RELEASING", "Airing"), ("FINISHED", "Finished"), ("NOT_YET_RELEASED", "Not yet aired")];
    let airing = airing.into_iter().map(|(v, label)| {
        set(format!("airing-{v}"), label.into(), f.airing.contains(v), Box::new(move |f| toggle(&mut f.airing, v)))
    });
    let disk = Disk::ALL.into_iter().enumerate().map(|(i, d)| {
        let on = f.disk == Some(d);
        set(format!("disk-{i}"), d.label().into(), on, Box::new(move |f| f.disk = if on { None } else { Some(d) }))
    });
    let mine = [90u32, 80, 70, 60, 50].into_iter().map(|v| {
        let on = f.min_score == Some(v);
        let label = format!("{} +", format.label_of(v as f64));
        set(format!("mine-{v}"), label, on, Box::new(move |f| f.min_score = if on { None } else { Some(v) }))
    });
    let average = [85u32, 80, 75, 70, 60].into_iter().map(|v| {
        let on = f.min_average == Some(v);
        set(format!("average-{v}"), format!("{v}% +"), on, Box::new(move |f| f.min_average = if on { None } else { Some(v) }))
    });
    let year = |i: usize| div().w(px(80.)).child(Input::new(&years[i]).small());
    let library = store::prefs(cx).library;
    panel(430.)
        .child(
            div()
                .id("filters-scroll")
                .max_h(px(520.))
                .overflow_y_scroll()
                .p(px(14.))
                .flex()
                .flex_col()
                .gap(px(14.))
                .when(library, |el| el.child(section("Files", row().children(disk))))
                .child(section("Airing", row().children(airing)))
                .child(section("Format", row().children(formats)))
                .child(section("Season year", div().flex().items_center().gap(px(8.)).child(year(0)).child("–").child(year(1))))
                .child(section("My score", row().children(mine)))
                .child(section("Average score", row().children(average)))
                .child(section("Genres (match all)", row().children(genres))),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .p(px(10.))
                .border_t_1()
                .border_color(c(BORDER_SUBTLE))
                .child(div().flex_1().text_color(c(TEXT_MUTED)).child(format!("{shown} anime")))
                .when(!f.is_empty(), |el| {
                    el.child(chip("save-smart", "Save as smart list…", false).on_click(|_, window, cx| save_smart(window, cx)))
                        .child(chip("reset-filters", "Clear", false).on_click(|_, _, cx| {
                            list::show(cx, |v| v.filters = Filters::default())
                        }))
                }),
        )
}

fn save_smart(window: &mut Window, cx: &mut App) {
    let filters = store::list(cx).view.filters.clone();
    let format = session(cx).score_format;
    let chips = filters.chips(|s| format.label_of(s));
    let question = Prompt {
        hint: "Updates as your list changes.".into(),
        value: chips.iter().take(3).cloned().collect::<Vec<_>>().join(", "),
        ..Prompt::new("Save as smart list", "Save")
    };
    prompt(
        question,
        move |text, _, cx| {
            let name = text.trim().to_string();
            if name.is_empty() {
                return Err("Type a name".into());
            }
            let filters = filters.clone();
            prefs::edit(cx, |p| {
                // The same name again: the new filters take its place
                p.smart_lists.retain(|s| s.name != name);
                p.smart_lists.push(SmartList { name, filters });
            });
            Ok(())
        },
        window,
        cx,
    );
}

impl Render for Toolbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = crate::app::shell::page_width(window, cx);
        let (room, roomy) = (room(width), width >= 1200.);
        let (short, tight) = (room <= Room::Narrow, room == Room::Tight);
        let table = mode(cx) == Mode::Table;
        let bar = div()
            .size_full()
            .flex()
            .px(px(PAD))
            .bg(c(BG_PRIMARY))
            // In the table its header is the line below
            .when(!table, |el| el.border_b_1().border_color(c(BORDER_SUBTLE)));
        if room == Room::OneLine {
            return bar
                .items_center()
                .gap(px(10.))
                .child(self.tabs(short, roomy, cx))
                .child(div().flex_1())
                .child(self.search())
                .child(self.filters(cx))
                .child(self.sort(tight, cx))
                .child(self.looks(cx))
                .child(self.random())
                .child(self.sync(cx));
        }
        bar.flex_col()
            .justify_center()
            .gap(px(8.))
            .child(div().flex().items_center().justify_between().gap(px(10.)).child(self.tabs(short, roomy, cx)).when(!tight, |el| el.child(self.looks(cx))))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(self.search())
                    .child(self.filters(cx))
                    .child(div().flex_1())
                    .child(self.sort(tight, cx))
                    .map(|el| {
                        if tight {
                            el.child(self.views(cx))
                        } else {
                            el.child(self.random()).child(self.sync(cx))
                        }
                    }),
            )
    }
}
