//! Quick jump (Cmd / Ctrl+S): open an anime, run a command, or type an edit ("frieren score 8"). The right
//! arrow on an anime shows what can be done with it.

mod commands;

use gpui::{
    div, img, prelude::*, App, BoxShadow, Context, Div, Entity, FocusHandle, Focusable as _, FontWeight,
    HighlightStyle, ObjectFit, ScrollHandle, SharedString, Stateful, StyledText, Subscription, Window,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::WindowExt as _;

use crate::app::keymap::{PaletteDown, PaletteInto, PaletteOut, PaletteTab, PaletteUp};
use crate::model::edits::{self, Edit};
use crate::model::fuzzy::{match_ranges, search, Query, Record};
use crate::model::status::status_label;
use crate::store::{self, actions, nav, prefs, session, Store};
use crate::ui::covers::optimized_cover_url;
use crate::ui::scale::{dp, px};
use crate::ui::theme::*;
use crate::ui::widgets::{icon, keys, tag};
use commands::Command;

const WIDTH: f32 = 700.;
const ANIME_SHOWN: usize = 40;
const COMMANDS_UNDER_ANIME: usize = 5;
const RECENT: usize = 8;
const IDLE: usize = 20;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Anime,
    Commands,
}

#[derive(Clone)]
enum Item {
    Anime(i64),
    Command(Command),
    Edit(Edit, Vec<i64>),
}

enum Row {
    Heading(&'static str),
    Item(Item),
}

/// The anime whose actions are listed, and what was typed before.
struct Acting {
    id: i64,
    query: String,
    row: usize,
}

pub struct Palette {
    open: bool,
    tab: Tab,
    input: Entity<InputState>,
    acting: Option<Acting>,
    rows: Vec<Row>,
    /// Among the items, headings not counted
    selected: usize,
    scroll: ScrollHandle,
    /// What had the keyboard before
    before: Option<FocusHandle>,
    _subscriptions: Vec<Subscription>,
}

impl Palette {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        store::follow(&[Store::Session], cx);
        let input = cx.new(|cx| InputState::new(window, cx));
        let subscriptions = vec![
            cx.observe_in(&store::nav_entity(cx), window, |this, _, window, cx| this.follow(window, cx)),
            // +1 and typed edits show at once
            cx.observe(&store::list_entity(cx), |this, _, cx| {
                if this.open {
                    this.refresh(cx);
                }
            }),
            cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
                InputEvent::Change => {
                    this.selected = 0;
                    this.refresh(cx);
                    this.scroll_to_top();
                }
                InputEvent::PressEnter { .. } => this.run(this.selected, window, cx),
                _ => {}
            }),
        ];
        Self {
            open: false,
            tab: Tab::Anime,
            input,
            acting: None,
            rows: Vec::new(),
            selected: 0,
            scroll: ScrollHandle::new(),
            before: None,
            _subscriptions: subscriptions,
        }
    }

    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = store::nav(cx).palette;
        if open == self.open {
            return;
        }
        self.open = open;
        cx.notify();
        if !open {
            self.rows.clear();
            // Back to where the keyboard was, unless something else took it
            let ours = self.input.focus_handle(cx).is_focused(window) || window.focused(cx).is_none();
            if let Some(before) = self.before.take().filter(|_| ours) {
                window.focus(&before, cx);
            }
            return;
        }
        self.before = window.focused(cx);
        // The last search is still there, selected: typing replaces it
        if let Some(acting) = self.acting.take() {
            self.input.update(cx, |input, cx| input.set_value(acting.query, window, cx));
        }
        self.tab = Tab::Anime;
        self.selected = 0;
        self.placeholder(window, cx);
        self.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        self.refresh(cx);
    }

    fn placeholder(&self, window: &mut Window, cx: &mut Context<Self>) {
        let text = match (&self.acting, self.tab) {
            (Some(_), _) => "Action, “score 8”, “episode 5”…",
            (_, Tab::Anime) => "Anime, or “frieren score 8”…",
            (_, Tab::Commands) => "Command or setting…",
        };
        self.input.update(cx, |input, cx| input.set_placeholder(text, window, cx));
    }

    fn query(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_string()
    }

    /// Works out the rows for what is typed.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let text = self.query(cx);
        self.rows = match &self.acting {
            Some(acting) => action_rows(acting.id, &text, cx),
            None if self.tab == Tab::Anime => anime_rows(&text, cx),
            None => command_rows(&text, cx),
        };
        self.selected = self.selected.min(self.items().count().saturating_sub(1));
        cx.notify();
    }

    fn items(&self) -> impl Iterator<Item = (usize, &Item)> {
        self.rows.iter().enumerate().filter_map(|(i, row)| match row {
            Row::Item(item) => Some((i, item)),
            Row::Heading(_) => None,
        })
    }

    fn scroll_to_top(&self) {
        self.scroll.set_offset(gpui::point(px(0.), px(0.)));
    }

    fn pick(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.items().count();
        if count == 0 {
            return;
        }
        self.selected = (self.selected as isize + delta).rem_euclid(count as isize) as usize;
        // The ends scroll all the way, so the space around the rows (and the first heading) shows
        if self.selected == 0 {
            self.scroll_to_top();
        } else if self.selected == count - 1 {
            self.scroll.scroll_to_bottom();
        } else if let Some((row, _)) = self.items().nth(self.selected) {
            self.scroll.scroll_to_item(row);
        }
        cx.notify();
    }

    fn run(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.items().nth(index).map(|(_, item)| item.clone()) else { return };
        if let Item::Command(command) = &item {
            if command.stay {
                return (command.run)(window, cx);
            }
        }
        let remembered = match (&item, &self.acting) {
            (Item::Anime(id), _) => Some(*id),
            (_, Some(acting)) => Some(acting.id),
            _ => None,
        };
        prefs::note(cx, |p| {
            if let Some(id) = remembered {
                p.recent.retain(|r| *r != id);
                p.recent.insert(0, id);
                p.recent.truncate(RECENT);
            }
            if let Item::Command(command) = &item {
                if !command.id.is_empty() {
                    p.recent_commands.retain(|r| *r != command.id);
                    p.recent_commands.insert(0, command.id.clone());
                    p.recent_commands.truncate(RECENT);
                }
            }
        });
        nav::set_palette(false, cx);
        // Once the palette has given the keyboard back: what runs may take it
        window.defer(cx, move |window, cx| match item {
            Item::Anime(id) => commands::open(id, false, cx),
            Item::Command(command) => (command.run)(window, cx),
            Item::Edit(edit, ids) => commands::apply(&edit, ids, cx),
        });
    }

    /// Right arrow at the end of the text: what can be done with the anime.
    fn into(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.input.read(cx);
        let at_end = input.cursor() == input.value().len();
        let id = match self.items().nth(self.selected) {
            Some((_, Item::Anime(id))) if at_end && self.acting.is_none() => *id,
            _ => return cx.propagate(),
        };
        self.act_on(id, window, cx);
    }

    fn act_on(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.acting = Some(Acting { id, query: self.query(cx), row: self.selected });
        self.selected = 0;
        self.input.update(cx, |input, cx| input.set_value("", window, cx));
        self.placeholder(window, cx);
        self.refresh(cx);
        self.scroll_to_top();
    }

    /// Back from the actions to the anime. Returns whether there was something to go back from.
    pub fn out(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(acting) = self.acting.take() else { return false };
        self.input.update(cx, |input, cx| input.set_value(acting.query, window, cx));
        self.selected = acting.row;
        self.placeholder(window, cx);
        self.refresh(cx);
        true
    }

    fn switch(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.acting = None;
        self.tab = tab;
        self.selected = 0;
        self.placeholder(window, cx);
        self.refresh(cx);
        self.scroll_to_top();
    }

    // -----------------------------------------------------------------------------------------------

    fn row(&self, index: usize, item: &Item, q: &Query, cx: &mut Context<Self>) -> Stateful<Div> {
        let on = index == self.selected;
        let danger = matches!(item, Item::Command(command) if command.danger);
        let marked = |text: SharedString| {
            let style = HighlightStyle { color: Some(c(ACCENT)), font_weight: Some(FontWeight::BOLD), ..Default::default() };
            let ranges = match_ranges(q, &text);
            StyledText::new(text).with_highlights(ranges.into_iter().map(|r| (r, style)))
        };
        let label = |content: StyledText| div().flex_1().min_w_0().truncate().text_size(px(15.)).child(content);
        let el = div()
            .id(("row", index))
            .role(gpui::Role::ListBoxOption)
            .aria_selected(on)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .mx(px(8.))
            .px(px(10.))
            .rounded(px(9.))
            .cursor_pointer()
            .border_1()
            .border_color(match (on, danger) {
                (true, true) => ca(RED_500, 0.4),
                (true, false) => ca(ACCENT, 0.4),
                _ => gpui::transparent_black(),
            })
            .when(on, |el| el.bg(if danger { ca(RED_500, 0.15) } else { ca(ACCENT, 0.16) }))
            .when(danger, |el| el.text_color(c(RED_400)))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.selected != index {
                    this.selected = index;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| this.run(index, window, cx)));
        match item {
            Item::Anime(id) => {
                let id = *id;
                let Some(a) = store::list(cx).get(id) else { return el };
                let s = session(cx);
                let titles = s.titles();
                let title: SharedString = titles.title(a).to_string().into();
                // Found by another of its names: that one is shown too
                let other = (match_ranges(q, &title).is_empty() && !q.is_empty())
                    .then(|| titles.others(a).into_iter().chain(a.synonyms.iter().map(String::as_str)).find(|t| !match_ranges(q, t).is_empty()))
                    .flatten()
                    .map(|t| SharedString::from(t.to_string()));
                let total = a.episodes.map_or("?".to_string(), |n| n.to_string());
                let (badge, text) = status_badge(&a.user_status);
                let next = a.available_episodes.contains(&(a.user_progress + 1));
                el.h(px(58.))
                    .aria_label(title.clone())
                    .child(
                        img(SharedString::from(optimized_cover_url(&a.cover_image, false)))
                            .w(px(33.))
                            .h(px(46.))
                            .flex_none()
                            .rounded(px(5.))
                            .object_fit(ObjectFit::Cover),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().flex().child(label(marked(title))))
                            .children(other.map(|t| {
                                div().text_size(px(12.5)).text_color(c(TEXT_MUTED)).truncate().child(marked(t))
                            })),
                    )
                    .when(next, |el| el.child(icon("play").size(px(12.)).text_color(c(EMERALD_400))))
                    .child(div().text_size(px(12.5)).text_color(c(TEXT_MUTED)).child(format!("{}/{total}", a.user_progress)))
                    .child(tag(status_label(&a.user_status).to_string(), text).bg(badge))
                    .child(
                        div()
                            .id(("into", index))
                            .role(gpui::Role::Button)
                            .aria_label("Actions")
                            .p(px(4.))
                            .rounded(px(6.))
                            .text_color(if on { c(TEXT_SECONDARY) } else { gpui::transparent_black() })
                            .hover(|s| s.bg(c(BG_ELEVATED)))
                            .child(icon("chevron-right").size(px(14.)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.act_on(id, window, cx)
                            })),
                    )
            }
            Item::Command(command) => el
                .h(px(44.))
                .aria_label(command.label.clone())
                .child(icon(command.icon).size(px(18.)).text_color(match command.color {
                    _ if danger => c(RED_400),
                    Some(color) => color,
                    None if on => c(ACCENT),
                    None => c(TEXT_SECONDARY),
                }))
                .child(label(marked(command.label.clone())))
                .children(command.hint.clone().map(keys)),
            Item::Edit(edit, ids) => {
                let who = if let [id] = ids[..] { actions::title(id, cx) } else { format!("{} anime", ids.len()) };
                let what = edit.label(session(cx).score_format);
                el.h(px(46.))
                    .aria_label(format!("{what}: {who}"))
                    .child(icon("pencil").size(px(15.)).text_color(c(ACCENT)))
                    .child(div().flex_none().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(what))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(13.5)).text_color(c(TEXT_SECONDARY)).child(who))
            }
        }
    }

    fn head(&self, cx: &mut Context<Self>) -> Div {
        let tab = |tab: Tab, id: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .role(gpui::Role::Tab)
                .aria_label(label)
                .aria_selected(on)
                .px(px(9.))
                .py(px(3.))
                .rounded(px(7.))
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .map(|el| if on { el.bg(ca(ACCENT, 0.16)).text_color(c(ACCENT)) } else { el.text_color(c(TEXT_MUTED)) })
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| this.switch(tab, window, cx)))
        };
        let left = match &self.acting {
            Some(acting) => div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .id("out")
                        .role(gpui::Role::Button)
                        .aria_label("Back")
                        .cursor_pointer()
                        .child(icon("arrow-left").size(px(14.)))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.out(window, cx);
                        })),
                )
                .child(div().truncate().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(actions::title(acting.id, cx))),
            None => div()
                .flex()
                .gap(px(4.))
                .child(tab(Tab::Anime, "tab-anime", "Anime", self.tab == Tab::Anime))
                .child(tab(Tab::Commands, "tab-commands", "Commands", self.tab == Tab::Commands)),
        };
        let help = |key: &'static str, what: &'static str| {
            div().flex().flex_none().items_center().gap(px(4.)).child(keys(key)).child(what)
        };
        let right = div().flex().flex_none().gap(px(10.)).text_size(px(12.5)).text_color(c(TEXT_MUTED));
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .h(px(46.))
            .px(px(14.))
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .child(left)
            .child(match self.acting {
                Some(_) => right.child(help("←", "back")),
                None => right.child(help("Tab", "switch")).child(help("→", "actions")),
            })
    }
}

fn matching(all: Vec<Command>, text: &str) -> Vec<Item> {
    let records: Vec<Record> = all.iter().map(Command::record).collect();
    search(&records, &Query::new(text)).into_iter().map(|(i, _)| Item::Command(all[i].clone())).collect()
}

fn section(rows: &mut Vec<Row>, name: &'static str, items: Vec<Item>) {
    if !items.is_empty() {
        rows.push(Row::Heading(name));
        rows.extend(items.into_iter().map(Row::Item));
    }
}

fn anime_rows(text: &str, cx: &App) -> Vec<Row> {
    let l = store::list(cx);
    let mut rows = Vec::new();
    if text.is_empty() {
        let recent: Vec<i64> = store::prefs(cx).recent.iter().copied().filter(|id| l.get(*id).is_some()).collect();
        let mut updated: Vec<_> = l.all().iter().filter(|a| !recent.contains(&a.id)).collect();
        updated.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
        updated.truncate(IDLE);
        let updated = updated.into_iter().map(|a| Item::Anime(a.id)).collect();
        section(&mut rows, "Recent", recent.into_iter().map(Item::Anime).collect());
        section(&mut rows, "Recently updated", updated);
        return rows;
    }
    let format = session(cx).score_format;
    let hits = |text: &str| search(l.records(), &Query::new(text));
    let found = hits(text);
    // "score 8": the selection, or the anime in the details
    let mut targets = l.selection.ids().to_vec();
    if targets.is_empty() {
        targets.extend(store::nav(cx).drawer);
    }
    let here = targets.first().and_then(|id| edits::parse(text, l.get(*id)?, format)).map(|edit| (edit, targets.clone()));
    // "frieren score 8"
    let named = || {
        edits::splits(text).into_iter().find_map(|(title, edit)| {
            let a = &l.all()[hits(title).first()?.0];
            Some((edits::parse(edit, a, format)?, vec![a.id]))
        })
    };
    let edit = here.or_else(named).map(|(edit, ids)| Row::Item(Item::Edit(edit, ids)));
    // An anime called that comes first: Enter opens it, it doesn't edit
    let (before, after) = if found.is_empty() { (edit, None) } else { (None, edit) };
    rows.extend(before);
    let anime = found.iter().take(ANIME_SHOWN).map(|(i, _)| Item::Anime(l.all()[*i].id)).collect();
    section(&mut rows, "Your list", anime);
    if let Some(edit) = after {
        rows.push(Row::Heading("Edit"));
        rows.push(edit);
    }
    section(&mut rows, "Not on your list?", vec![Item::Command(commands::search_tracker(text, cx))]);
    let mut commands = matching(commands::all(cx), text);
    commands.truncate(COMMANDS_UNDER_ANIME);
    section(&mut rows, "Commands", commands);
    rows
}

fn command_rows(text: &str, cx: &App) -> Vec<Row> {
    let all = commands::all(cx);
    if !text.is_empty() {
        return matching(all, text).into_iter().map(Row::Item).collect();
    }
    let recent = &store::prefs(cx).recent_commands;
    let mut rows = Vec::new();
    let known = recent.iter().filter_map(|id| all.iter().find(|c| c.id == *id)).cloned().map(Item::Command).collect();
    section(&mut rows, "Recent", known);
    let others = all.into_iter().filter(|c| !recent.contains(&c.id)).map(Item::Command).collect();
    section(&mut rows, "All commands", others);
    rows
}

fn action_rows(id: i64, text: &str, cx: &App) -> Vec<Row> {
    let all = commands::for_anime(id, cx);
    if text.is_empty() {
        return all.into_iter().map(|c| Row::Item(Item::Command(c))).collect();
    }
    let edit = store::list(cx).get(id).and_then(|a| edits::parse(text, a, session(cx).score_format));
    let edit = edit.map(|edit| Row::Item(Item::Edit(edit, vec![id])));
    edit.into_iter().chain(matching(all, text).into_iter().map(Row::Item)).collect()
}

impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        let q = Query::new(&self.query(cx));
        let mut index = 0;
        let mut rows = Vec::new();
        for row in &self.rows {
            rows.push(match row {
                Row::Heading(name) => div()
                    .flex_none()
                    .px(px(18.))
                    .pt(px(10.))
                    .pb(px(4.))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(c(TEXT_MUTED))
                    .child(*name)
                    .into_any_element(),
                Row::Item(item) => {
                    index += 1;
                    self.row(index - 1, item, &q, cx).into_any_element()
                }
            });
        }
        let nothing = rows.is_empty();
        let height = (dp(window.viewport_size().height) - 250.).clamp(200., 620.);
        let panel = div()
            .id("palette")
            .role(gpui::Role::Dialog)
            .aria_label("Quick jump")
            .key_context("Palette")
            .on_action(cx.listener(|this, _: &PaletteUp, _, cx| this.pick(-1, cx)))
            .on_action(cx.listener(|this, _: &PaletteDown, _, cx| this.pick(1, cx)))
            .on_action(cx.listener(|this, _: &PaletteInto, window, cx| this.into(window, cx)))
            .on_action(cx.listener(|this, _: &PaletteOut, window, cx| {
                // Left moves in the text while there is any
                if !this.query(cx).is_empty() || !this.out(window, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &PaletteTab, window, cx| {
                this.switch(if this.tab == Tab::Anime { Tab::Commands } else { Tab::Anime }, window, cx)
            }))
            .w(px(WIDTH))
            .max_w_full()
            .rounded(px(16.))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .bg(c(BG_SECONDARY))
            .shadow(vec![BoxShadow {
                color: ca(0x000000, 0.5),
                offset: gpui::point(px(0.), px(12.)),
                blur_radius: px(40.),
                spread_radius: px(0.),
                inset: false,
            }])
            .overflow_hidden()
            .occlude()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(58.))
                    .px(px(14.))
                    .child(icon("search").size(px(19.)).text_color(c(TEXT_MUTED)))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.input).text_size(px(17.)).line_height(px(25.)).h(px(40.)).appearance(false).aria_label("Quick jump"))),
            )
            .child(self.head(cx))
            .child(
                div()
                    .relative()
                    .child(
                        div()
                            .id("palette-rows")
                            .role(gpui::Role::ListBox)
                            .flex()
                            .flex_col()
                            .max_h(px(height))
                            .py(px(6.))
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .children(rows)
                            .when(nothing, |el| {
                                el.child(
                                    div()
                                        .py(px(28.))
                                        .text_center()
                                        .text_size(px(15.))
                                        .text_color(c(TEXT_MUTED))
                                        .child("Nothing matches"),
                                )
                            }),
                    )
                    .vertical_scrollbar(&self.scroll),
            );
        div()
            .id("palette-back")
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(70.))
            .px(px(24.))
            .bg(ca(0x000000, 0.45))
            .occlude()
            .on_click(|_, _, cx| nav::set_palette(false, cx))
            .child(div().id("palette-panel").max_w_full().on_click(|_, _, cx| cx.stop_propagation()).child(panel))
            .into_any_element()
    }
}

/// Opens the palette unless a question is waiting for an answer.
pub fn toggle(window: &mut Window, cx: &mut App) {
    if !window.has_active_dialog(cx) {
        nav::set_palette(!store::nav(cx).palette, cx);
    }
}
