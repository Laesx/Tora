//! Which release is picked, and which are never shown.

use std::rc::Rc;

use gpui::{div, prelude::*, px, App, Context, Div, Entity, FontWeight, SharedString, Stateful, Subscription, Window};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::menu::PopupMenuItem;
use gpui_component::switch::Switch;
use gpui_component::{Sizable as _, WindowExt as _};
use tora_core::torrents::config::{FilterAction, PriorityTier, TorrentFilter};

use super::query_editor::QueryEditor;
use super::Torrents;
use crate::features::nowplaying::dashboard::thumb;
use crate::features::pick_anime::pick_anime;
use crate::model::status::Status;
use crate::model::torrents::{describe, group_query, moved, only_group};
use crate::store::{self, torrents};
use crate::ui::dialogs::{ask, prompt, Prompt};
use crate::ui::popup;
use crate::ui::theme::*;
use crate::ui::widgets::{chip, icon, icon_button, segmented, tag, tip};

// ---------------------------------------------------------------------------------------------------------
// Parts of both pages

/// The lists whose rows can be dragged into another order.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum List {
    Feeds,
    Searches,
    Tiers,
}

#[derive(Clone)]
struct DragRow(List, usize);

struct Dragged(SharedString);

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(12.))
            .py(px(7.))
            .rounded(px(9.))
            .bg(c(BG_ELEVATED))
            .border_1()
            .border_color(c(ACCENT))
            .shadow_lg()
            .text_size(px(12.5))
            .text_color(c(TEXT_PRIMARY))
            .font_weight(FontWeight::SEMIBOLD)
            .child(self.0.clone())
    }
}

pub(super) fn column() -> Div {
    div().w_full().max_w(px(900.)).mx_auto().flex().flex_col().gap(px(18.)).p(px(24.)).pb(px(40.))
}

pub(super) fn card(name: &'static str, title: &'static str, hint: &'static str) -> Div {
    div()
        .rounded(px(14.))
        .bg(c(BG_SECONDARY))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .child(
            div()
                .px(px(16.))
                .py(px(12.))
                .flex()
                .flex_col()
                .gap(px(3.))
                .border_b_1()
                .border_color(c(BORDER_SUBTLE))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon(name).size(px(15.)).text_color(c(ACCENT)))
                        .child(div().text_size(px(14.)).font_weight(FontWeight::BOLD).child(title)),
                )
                .child(div().text_size(px(12.)).text_color(c(TEXT_MUTED)).child(hint)),
        )
}

pub(super) fn line(text: &'static str) -> Div {
    div().px(px(16.)).pt(px(12.)).text_size(px(12.)).text_color(c(TEXT_MUTED)).child(text)
}

fn plain_row(id: impl Into<gpui::ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(14.))
        .py(px(9.))
        .border_b_1()
        .border_color(c(BORDER_SUBTLE))
}

/// A row that can be dragged to another place of its list.
pub(super) fn drag_row(
    list: List,
    index: usize,
    label: String,
    put: impl Fn(usize, usize, &mut App) + 'static,
) -> Stateful<Div> {
    let label = SharedString::from(label);
    plain_row(("row", list as usize * 1000 + index))
        .child(icon("grip-vertical").flex_none().size(px(14.)).text_color(c(TEXT_MUTED)).cursor_grab())
        .on_drag(DragRow(list, index), move |_, _, _, cx| {
            let label = label.clone();
            cx.new(|_| Dragged(label))
        })
        .drag_over::<DragRow>(move |s, drag, _, _| if drag.0 == list { s.bg(ca(ACCENT, 0.14)) } else { s })
        .on_drop(move |drag: &DragRow, _, cx| {
            if drag.0 == list && drag.1 != index {
                put(drag.1, index, cx)
            }
        })
}

fn small(id: impl Into<gpui::ElementId>, name: &'static str, label: &'static str) -> Stateful<Div> {
    chip(id, "", false).role(gpui::Role::Button).aria_label(label).child(icon(name).size(px(12.))).child(label)
}

/// A menu of the groups seen lately, or a name that is typed.
fn pick_group(
    at: gpui::Point<gpui::Pixels>,
    without: Vec<String>,
    act: impl Fn(String, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let has = |g: &str| without.iter().any(|w| w.eq_ignore_ascii_case(g));
    let groups: Vec<String> = store::torrents(cx)
        .board
        .as_ref()
        .map(|b| b.groups.iter().filter(|g| !has(g)).take(40).cloned().collect())
        .unwrap_or_default();
    let act = Rc::new(act);
    popup::open(at, window, cx, move |mut menu, _, _| {
        menu = menu.min_w(px(200.)).max_h(px(360.)).scrollable(true);
        let typed = act.clone();
        menu = menu.item(PopupMenuItem::new("Type a name…").icon(icon("pencil")).on_click(move |_, window, cx| {
            let act = typed.clone();
            let ask = Prompt { placeholder: "SubsPlease".into(), ..Prompt::new("Release group", "Add") };
            let accept = move |name: &str, _, cx: &mut App| {
                let name = name.trim().trim_matches(['[', ']']).trim();
                if name.is_empty() {
                    return Err("Type the name of a group".into());
                }
                act(name.to_string(), cx);
                Ok(())
            };
            prompt(ask, accept, window, cx)
        }));
        if !groups.is_empty() {
            menu = menu.separator();
        }
        for g in &groups {
            let (act, name) = (act.clone(), g.clone());
            menu = menu.item(PopupMenuItem::new(g.clone()).on_click(move |_, _, cx| act(name.clone(), cx)));
        }
        menu
    })
}

// ---------------------------------------------------------------------------------------------------------
// The page

pub fn view(cx: &mut Context<Torrents>) -> Div {
    column().child(priority(cx)).child(fansubs(cx)).child(filters(cx)).child(statuses(cx))
}

fn priority(cx: &App) -> Div {
    let base = card(
        "arrow-up-to-line",
        "Release priority",
        "For each new episode, the first rule that has a release picks it. Drag to change the order.",
    );
    let Some(rules) = store::torrents(cx).rules.clone() else { return base };
    let tiers = rules.priority.tiers.iter().enumerate().map(|(i, t)| {
        let (id, edited) = (t.id, t.clone());
        let group = only_group(&t.query).is_some();
        drag_row(List::Tiers, i, describe(&t.query), |from, to, cx| {
            torrents::priority(cx, |p| p.tiers = moved(std::mem::take(&mut p.tiers), from, to))
        })
        .child(div().flex_none().w(px(18.)).text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c(TEXT_MUTED)).child(format!("{}", i + 1)))
        .child(
            Switch::new(("tier-on", id as u64)).small().checked(t.enabled).accessibility_label(describe(&t.query)).on_change(
                move |on, _, cx| {
                    let on = *on;
                    torrents::priority(cx, |p| p.tiers.iter_mut().filter(|t| t.id == id).for_each(|t| t.enabled = on))
                },
            ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .when(!t.enabled, |el| el.opacity(0.5))
                .child(div().min_w_0().truncate().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(describe(&t.query)))
                .child(tag(if group { "Group" } else { "Rule" }, c(TEXT_SECONDARY))),
        )
        .child(icon_button(("edit-tier", id as u64), "pencil", "Edit").on_click(move |_, window, cx| edit_tier(edited.clone(), window, cx)))
        .child(icon_button(("drop-tier", id as u64), "trash", "Delete").on_click(move |_, _, cx| {
            torrents::priority(cx, |p| p.tiers.retain(|t| t.id != id))
        }))
    });
    let have: Vec<String> = rules.priority.tiers.iter().filter_map(|t| only_group(&t.query)).collect();
    let add = move |query: String, cx: &mut App| {
        torrents::priority(cx, |p| {
            let id = torrents::free_id(p.tiers.iter().map(|t| t.id));
            p.tiers.push(PriorityTier { id, query, enabled: true })
        })
    };
    base.children(tiers).when(rules.priority.tiers.is_empty(), |el| el.child(line("No rules: the best release is picked."))).child(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .p(px(12.))
            .child(small("add-group", "plus", "Release group").on_click(move |event, window, cx| {
                pick_group(event.position(), have.clone(), move |g, cx| add(group_query(&g), cx), window, cx)
            }))
            .child(small("add-rule", "plus", "Other rule").on_click(|_, window, cx| {
                edit_tier(PriorityTier { id: 0, query: String::new(), enabled: true }, window, cx)
            }))
            .child(div().flex_1())
            .child(div().text_size(px(12.)).text_color(c(TEXT_SECONDARY)).child("When no rule has one, pick the best of the rest"))
            .child(
                Switch::new("fallback")
                    .small()
                    .checked(rules.priority.fallback_to_best)
                    .accessibility_label("When no rule has one, pick the best of the rest")
                    .on_change(|on, _, cx| {
                        let on = *on;
                        torrents::priority(cx, |p| p.fallback_to_best = on)
                    }),
            ),
    )
}

fn fansubs(cx: &App) -> Div {
    let base = card(
        "pin",
        "Release groups for one anime",
        "Only these groups are used for the anime, the first one that has the episode. The priority above doesn't count for it.",
    );
    let Some(rules) = store::torrents(cx).rules.clone() else { return base };
    let titles = store::session(cx).titles();
    let rows = rules.fansubs.iter().map(|f| {
        let id = f.anime_id;
        let entry = store::list(cx).get(id);
        let title = entry.map_or(format!("Anime {id}, no longer on your list"), |a| titles.title(a).to_string());
        let chips = f.groups.iter().enumerate().map(|(i, g)| {
            let (groups, count) = (f.groups.clone(), f.groups.len());
            chip(("group", (id as usize) * 100 + i), if i == 0 { g.clone() } else { format!("then {g}") }, i == 0)
                .role(gpui::Role::Button)
                .tooltip(tip("Change the order, or remove it"))
                .on_click(move |event, window, cx| {
                    let groups = groups.clone();
                    popup::open(event.position(), window, cx, move |menu, _, _| {
                        let to = |to: usize| {
                            let groups = moved(groups.clone(), i, to);
                            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| torrents::set_fansubs(id, groups.clone(), cx)
                        };
                        let mut left = groups.clone();
                        left.remove(i);
                        menu.item(PopupMenuItem::new("Earlier").icon(icon("arrow-left")).disabled(i == 0).on_click(to(i.saturating_sub(1))))
                            .item(PopupMenuItem::new("Later").icon(icon("arrow-right")).disabled(i + 1 == count).on_click(to((i + 1).min(count - 1))))
                            .separator()
                            .item(PopupMenuItem::new("Remove").icon(icon("trash").text_color(c(ROSE_400))).on_click(move |_, _, cx| {
                                torrents::set_fansubs(id, left.clone(), cx)
                            }))
                    })
                })
        });
        let groups = f.groups.clone();
        plain_row(("fansub", id as u64))
            .children(entry.map(|a| thumb(a, 28., 39.)))
            .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().flex().flex_wrap().justify_end().gap(px(6.)).children(chips).child(
                chip(("more-groups", id as u64), "", false)
                    .role(gpui::Role::Button)
                    .aria_label("Add a group")
                    .tooltip(tip("Add a group"))
                    .child(icon("plus").size(px(12.)))
                    .on_click(move |event, window, cx| {
                        let groups = groups.clone();
                        let add = move |g: String, cx: &mut App| {
                            torrents::set_fansubs(id, groups.iter().cloned().chain([g]).collect(), cx)
                        };
                        pick_group(event.position(), f_groups(id, cx), add, window, cx)
                    }),
            ))
            .child(icon_button(("drop-fansub", id as u64), "trash", "Use the priority again").on_click(move |_, _, cx| {
                torrents::set_fansubs(id, Vec::new(), cx)
            }))
    });
    let none = rules.fansubs.is_empty();
    base.children(rows).when(none, |el| el.child(line("None: every anime follows the priority."))).child(
        div().flex().p(px(12.)).child(small("add-fansub", "plus", "Anime").on_click(|event, window, cx| {
            let at = event.position();
            pick_anime(
                "Which anime?",
                move |id, window, cx| {
                    let add = move |g: String, cx: &mut App| {
                        let groups = f_groups(id, cx).into_iter().chain([g]).collect();
                        torrents::set_fansubs(id, groups, cx)
                    };
                    pick_group(at, f_groups(id, cx), add, window, cx)
                },
                window,
                cx,
            )
        })),
    )
}

fn f_groups(id: i64, cx: &App) -> Vec<String> {
    store::torrents(cx).fansubs(id).to_vec()
}

fn filters(cx: &App) -> Div {
    let base = card("funnel", "Filters", "Hide releases, or always pick them, even if the list or the priority says otherwise.");
    let Some(rules) = store::torrents(cx).rules.clone() else { return base };
    let titles = store::session(cx).titles();
    let rows = rules.filters.iter().map(|f| {
        let (id, edited, name) = (f.id, f.clone(), f.name.clone());
        let hide = f.action == FilterAction::Discard;
        let scope: Vec<String> = f
            .anime_ids
            .iter()
            .map(|id| store::list(cx).get(*id).map_or("another anime".into(), |a| titles.title(a).to_string()))
            .collect();
        let what = describe(&f.query);
        let about = if scope.is_empty() { what } else { format!("{what} · only {}", scope.join(", ")) };
        plain_row(("filter", id as u64))
            .child(
                Switch::new(("filter-on", id as u64)).small().checked(f.enabled).accessibility_label(f.name.clone()).on_change(
                    move |on, _, cx| {
                        let on = *on;
                        torrents::filters(cx, |all| all.iter_mut().filter(|f| f.id == id).for_each(|f| f.enabled = on))
                    },
                ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(!f.enabled, |el| el.opacity(0.5))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().min_w_0().truncate().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(f.name.clone()))
                            .child(if hide { tag("Hide", c(ROSE_400)) } else { tag("Pick", c(EMERALD_400)) }),
                    )
                    .child(div().truncate().text_size(px(11.5)).text_color(c(TEXT_MUTED)).child(about)),
            )
            .child(icon_button(("edit-filter", id as u64), "pencil", "Edit").on_click(move |_, window, cx| edit_filter(edited.clone(), window, cx)))
            .child(icon_button(("drop-filter", id as u64), "trash", "Delete").on_click(move |_, window, cx| {
                let act = move |cx: &mut App| torrents::filters(cx, |all| all.retain(|f| f.id != id));
                ask(format!("Delete “{name}”?"), "Its releases are treated like any other again.", "Delete", true, act, window, cx)
            }))
    });
    base.children(rows).when(rules.filters.is_empty(), |el| el.child(line("No filters yet."))).child(
        div().flex().p(px(12.)).child(small("add-filter", "plus", "Filter").on_click(|_, window, cx| {
            let blank = TorrentFilter {
                id: 0,
                name: String::new(),
                enabled: true,
                action: FilterAction::Discard,
                query: String::new(),
                anime_ids: Vec::new(),
            };
            edit_filter(blank, window, cx)
        })),
    )
}

fn statuses(cx: &App) -> Div {
    let base = card("list-filter", "Leave out by list status", "Releases of anime in these lists aren't shown, unless you search for the anime.");
    let Some(rules) = store::torrents(cx).rules.clone() else { return base };
    let chips = Status::ALL.into_iter().map(|status| {
        let id = status.id();
        let on = rules.options.hidden_statuses.iter().any(|s| s == id);
        chip(status.label(), status.label(), on)
            .role(gpui::Role::CheckBox)
            .aria_selected(on)
            .on_click(move |_, _, cx| {
                torrents::options(cx, |o| {
                    if on {
                        o.hidden_statuses.retain(|s| s != id)
                    } else {
                        o.hidden_statuses.push(id.to_string())
                    }
                })
            })
    });
    base.child(div().flex().flex_wrap().gap(px(8.)).p(px(14.)).children(chips))
}

// ---------------------------------------------------------------------------------------------------------
// Dialogs

fn edit_tier(tier: PriorityTier, window: &mut Window, cx: &mut App) {
    let title = if tier.id == 0 { "Add a rule" } else { "Edit the rule" };
    open_dialog(title, Edited::Tier(tier), window, cx)
}

/// `id` 0: a new one.
pub fn edit_filter(filter: TorrentFilter, window: &mut Window, cx: &mut App) {
    let title = if filter.id == 0 { "New filter" } else { "Edit the filter" };
    open_dialog(title, Edited::Filter(filter), window, cx)
}

fn open_dialog(title: &'static str, edited: Edited, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| RuleDialog::new(edited, window, cx));
    window.open_dialog(cx, move |dialog, _, _| dialog.title(title).w(px(600.)).child(view.clone()));
}

enum Edited {
    Tier(PriorityTier),
    Filter(TorrentFilter),
}

struct RuleDialog {
    edited: Edited,
    name: Entity<InputState>,
    query: Entity<QueryEditor>,
    error: Option<String>,
    _changed: Subscription,
}

impl RuleDialog {
    fn new(edited: Edited, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (name, query) = match &edited {
            Edited::Tier(t) => (String::new(), t.query.clone()),
            Edited::Filter(f) => (f.name.clone(), f.query.clone()),
        };
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Named after the rule when empty").default_value(name));
        let query = cx.new(|cx| QueryEditor::new(&query, window, cx));
        let _changed = cx.observe(&query, |this, _, cx| {
            this.error = None;
            cx.notify();
        });
        Self { edited, name, query, error: None, _changed }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = match self.query.read(cx).query(cx) {
            Ok(query) => query,
            Err(e) => {
                self.error = Some(e);
                return cx.notify();
            }
        };
        match &self.edited {
            Edited::Tier(tier) => {
                let mut tier = PriorityTier { query, ..tier.clone() };
                torrents::priority(cx, |p| match p.tiers.iter_mut().find(|t| t.id == tier.id) {
                    Some(old) => *old = tier,
                    None => {
                        tier.id = torrents::free_id(p.tiers.iter().map(|t| t.id));
                        p.tiers.push(tier);
                    }
                });
            }
            Edited::Filter(filter) => {
                let name = self.name.read(cx).value().trim().to_string();
                let verb = if filter.action == FilterAction::Discard { "Hide" } else { "Pick" };
                let name = if name.is_empty() { format!("{verb} {}", describe(&query)) } else { name };
                let mut filter = TorrentFilter { name, query, ..filter.clone() };
                torrents::filters(cx, |all| match all.iter_mut().find(|f| f.id == filter.id) {
                    Some(old) => *old = filter,
                    None => {
                        filter.id = torrents::free_id(all.iter().map(|f| f.id));
                        all.push(filter);
                    }
                });
            }
        }
        window.close_dialog(cx);
    }

    fn filter(&mut self, change: impl FnOnce(&mut TorrentFilter), cx: &mut Context<Self>) {
        if let Edited::Filter(f) = &mut self.edited {
            change(f);
            cx.notify();
        }
    }

    /// What a filter does, and for which anime.
    fn scope(&self, f: &TorrentFilter, cx: &mut Context<Self>) -> Div {
        let view = cx.entity();
        let actions = [(FilterAction::Discard, "Hide them".into()), (FilterAction::Select, "Always pick them".into())];
        let titles = store::session(cx).titles();
        let named: Vec<_> = f
            .anime_ids
            .iter()
            .map(|id| (*id, store::list(cx).get(*id).map_or("Another anime".into(), |a| titles.title(a).to_string())))
            .collect();
        let all = named.is_empty();
        let chips = named.into_iter().map(|(id, title)| {
            chip(("scope", id as u64), title, true)
                .role(gpui::Role::Button)
                .tooltip(tip("Remove"))
                .child(icon("x").size(px(11.)))
                .on_click(cx.listener(move |this, _, _, cx| this.filter(|f| f.anime_ids.retain(|a| *a != id), cx)))
        });
        let chips: Vec<_> = chips.collect();
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(segmented("filter-action", actions, &f.action, {
                let view = view.clone();
                move |action, cx: &mut App| view.update(cx, |this, cx| this.filter(|f| f.action = action, cx))
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .text_color(c(TEXT_SECONDARY))
                    .child(if all { "For every anime" } else { "Only for" })
                    .children(chips)
                    .child(small("scope-anime", "plus", if all { "Only for one anime" } else { "Anime" }).on_click(move |_, window, cx| {
                        let view = view.clone();
                        let pick = move |id: i64, _: &mut Window, cx: &mut App| {
                            view.update(cx, |this, cx| {
                                this.filter(
                                    |f| {
                                        if !f.anime_ids.contains(&id) {
                                            f.anime_ids.push(id)
                                        }
                                    },
                                    cx,
                                )
                            })
                        };
                        pick_anime("Which anime?", pick, window, cx)
                    })),
            )
    }
}

impl Render for RuleDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let filter = match &self.edited {
            Edited::Filter(f) => Some(f.clone()),
            Edited::Tier(_) => None,
        };
        let scope = filter.map(|f| self.scope(&f, cx));
        let is_filter = scope.is_some();
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .when(is_filter, |el| el.child(Input::new(&self.name).aria_label("Name")))
            .child(self.query.clone())
            .children(scope)
            .children(self.error.clone().map(|e| div().text_size(px(12.)).text_color(c(ROSE_400)).child(e)))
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
