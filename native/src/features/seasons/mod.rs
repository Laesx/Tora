//! The Seasons tab: what airs in a season, to go through and pick from.

mod toolbar;

use std::collections::HashSet;
use std::rc::Rc;

use gpui::{div, prelude::*, px, App, Context, Div, Entity, FocusHandle, Focusable, Stateful, Subscription, Window};
use gpui_component::input::{InputEvent, InputState};
use tora_core::db::AnimeEntry;
use tora_core::trackers::SeasonalAnime;

use crate::features::browse::{Field, FieldEvent, Shown};
use crate::model::dates::local;
use crate::model::dates::now_unix;
use crate::model::fuzzy::Record;
use crate::model::navigation::Tab;
use crate::model::season_list::{arrange, format_counts, tag_options, Part, Section, TagOption, Tags, Wanted, FORMATS};
use crate::model::seasons::{self, season_text, SeasonKey};
use crate::model::status::Status;
use crate::store::{self, list, nav, prefs, session, Store, Tone};
use crate::ui::theme::*;
use crate::ui::widgets::{empty, text_button};

/// An anime's season, a click opens it here.
pub fn link(a: &AnimeEntry) -> Stateful<Div> {
    let season = a.season.as_deref().and_then(seasons::Season::parse);
    let key = season.zip(a.season_year).map(|(season, year)| SeasonKey { year: year as i32, season });
    let text = season_text(a.season.as_deref(), a.season_year);
    div().id(("season", a.id as u64)).when_some(key, |el, key| {
        el.role(gpui::Role::Link).cursor_pointer().hover(|s| s.text_color(c(ACCENT)).underline()).on_click(move |_, _, cx| {
            cx.stop_propagation();
            nav::open_season(key, cx)
        })
    })
    .child(text)
}

/// A season as it was loaded.
struct Season {
    key: SeasonKey,
    fetched_at: i64,
    items: Rc<Vec<SeasonalAnime>>,
    records: Vec<Record>,
    formats: [usize; FORMATS.len()],
    options: [Vec<TagOption>; 2],
}

pub struct Seasons {
    field: Entity<Field>,
    text: Entity<InputState>,
    tag_text: Entity<InputState>,
    tags: Tags,
    season: Option<Season>,
    /// The one being loaded or shown, and for which account
    asked: Option<(SeasonKey, u64)>,
    /// Loads that may still answer
    busy: usize,
    error: Option<String>,
    cached: HashSet<SeasonKey>,
    not_interested: HashSet<i64>,
    picker: bool,
    /// The year the picker shows, and whether it shows years to choose from
    picker_year: i32,
    picker_years: bool,
    tags_open: bool,
    /// Something the arrangement depends on changed
    dirty: bool,
    fresh: bool,
    /// What is seen, of how many, and how many were put aside
    shown: (usize, usize),
    _subscriptions: Vec<Subscription>,
}

pub fn current() -> SeasonKey {
    SeasonKey::of(local(now_unix()).date())
}

/// The season the tab is on.
pub fn wanted(cx: &App) -> SeasonKey {
    store::nav(cx).pages.season.unwrap_or_else(current)
}

pub fn go(key: SeasonKey, cx: &mut App) {
    let key = (key != current()).then_some(key);
    nav::turn(Tab::Seasons, |p| p.season = key, cx);
}

impl Seasons {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        store::follow(&[Store::Nav, Store::Session], cx);
        let field = cx.new(|cx| Field::new(Tab::Seasons, true, cx));
        let text = cx.new(|cx| InputState::new(window, cx).placeholder("Filter this season"));
        let tag_text = cx.new(|cx| InputState::new(window, cx).placeholder("Find a genre or tag"));
        let subscriptions = vec![
            cx.subscribe(&text, |this, text, event, cx| match event {
                InputEvent::Change => this.changed(cx),
                InputEvent::PressEnter { .. } => {
                    let query = text.read(cx).value().trim().to_string();
                    if !query.is_empty() {
                        nav::search(query, cx);
                    }
                }
                _ => {}
            }),
            cx.subscribe(&tag_text, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe(&field, |this, _, event, cx| match event {
                FieldEvent::Tag(name) => {
                    this.tags.cycle(name);
                    this.changed(cx);
                }
                FieldEvent::NotInterested(ids, aside) => this.put_aside(ids.clone(), *aside, cx),
                FieldEvent::Turn(by) => go(wanted(cx).shift(*by), cx),
            }),
            cx.observe(&store::list_entity(cx), |this, _, cx| this.changed(cx)),
            cx.observe(&store::prefs_entity(cx), |this, _, cx| this.changed(cx)),
        ];
        Self {
            field,
            text,
            tag_text,
            tags: Tags::default(),
            season: None,
            asked: None,
            busy: 0,
            error: None,
            cached: HashSet::new(),
            not_interested: HashSet::new(),
            picker: false,
            picker_year: current().year,
            picker_years: false,
            tags_open: false,
            dirty: false,
            fresh: false,
            shown: (0, 0),
            _subscriptions: subscriptions,
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        cx.notify();
    }

    /// Asks for the season the tab is on, once.
    fn ensure(&mut self, cx: &mut Context<Self>) {
        let ask = (wanted(cx), store::list(cx).account);
        if self.asked == Some(ask) {
            return;
        }
        if self.asked.is_none_or(|(_, account)| account != ask.1) {
            // Another account, maybe another tracker with ids of its own
            self.season = None;
            self.tags.clear();
            self.not_interested.clear();
            self.read_marks(cx);
        }
        self.asked = Some(ask);
        self.error = None;
        self.load(false, cx);
    }

    fn read_marks(&mut self, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        store::run(
            cx,
            |core| async move { core.blocking(|db| Ok((db.not_interested_ids()?, db.list_cached_seasons()?))).await },
            move |marks, cx| {
                let Ok((ids, seasons)) = marks else { return };
                let _ = view.update(cx, |this, cx| {
                    this.not_interested = ids.into_iter().collect();
                    this.cached = seasons
                        .into_iter()
                        .filter_map(|s| {
                            let season = crate::model::seasons::Season::parse(&s.season)?;
                            Some(SeasonKey { year: s.year as i32, season })
                        })
                        .collect();
                    this.changed(cx);
                });
            },
        );
    }

    /// `force`: from the tracker, whatever is stored.
    fn load(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(ask @ (key, _)) = self.asked else { return };
        self.busy += 1;
        let view = cx.weak_entity();
        store::run(
            cx,
            move |core| async move { core.sync.fetch_season(key.season.name(), key.year as u32, force).await },
            move |result, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.busy -= 1;
                    cx.notify();
                    if this.asked != Some(ask) {
                        return;
                    }
                    match result {
                        Ok(result) => {
                            let stale = result.stale && !force;
                            this.take(key, result.fetched_at, result.items, cx);
                            if stale {
                                this.load(true, cx);
                            }
                        }
                        Err(e) => {
                            let e = crate::model::format::unreachable(&e).unwrap_or(e);
                            if this.season.as_ref().is_some_and(|s| s.key == key) {
                                store::toast(cx, Tone::Error, format!("{} could not be refreshed: {e}", key.label()));
                            } else {
                                this.error = Some(e);
                            }
                        }
                    }
                });
            },
        );
    }

    fn take(&mut self, key: SeasonKey, fetched_at: i64, items: Vec<SeasonalAnime>, cx: &mut Context<Self>) {
        list::found(items.iter().map(|a| a.entry.clone()), cx);
        self.error = None;
        self.cached.insert(key);
        self.fresh |= self.season.as_ref().is_none_or(|s| s.key != key);
        self.season = Some(Season {
            key,
            fetched_at,
            records: items.iter().map(|a| Record::anime(&a.entry)).collect(),
            formats: format_counts(&items),
            options: tag_options(&items),
            items: Rc::new(items),
        });
        self.changed(cx);
    }

    /// Only on this device: the tracker knows nothing about it.
    fn put_aside(&mut self, ids: Vec<i64>, aside: bool, cx: &mut Context<Self>) {
        for id in &ids {
            if aside { self.not_interested.insert(*id) } else { self.not_interested.remove(id) };
        }
        self.changed(cx);
        store::run(
            cx,
            move |core| async move { core.blocking(move |db| db.set_not_interested(&ids, aside)).await },
            |saved, cx| {
                if let Err(e) = saved {
                    store::toast(cx, Tone::Error, format!("“Not interested” could not be saved: {e}"));
                }
            },
        );
    }

    /// Gives the field what the filters let through.
    fn arrange(&mut self, cx: &mut Context<Self>) {
        let Some(season) = &self.season else { return };
        let prefs = store::prefs(cx).seasons.clone();
        let text = self.text.read(cx).value().to_string();
        let l = store::list(cx);
        let status = |id: i64| l.get(id).and_then(|a| Status::parse(&a.user_status));
        let sections: Vec<Section> = arrange(&season.items, &season.records, &Wanted {
            prefs: &prefs,
            text: &text,
            tags: &self.tags,
            not_interested: &self.not_interested,
            status: &status,
            titles: session(cx).titles(),
        });
        let count = |aside: bool| {
            sections.iter().filter(|s| (s.part == Part::NotInterested) == aside).map(|s| s.items.len()).sum::<usize>()
        };
        self.shown = (count(false), count(true));
        let shown = Shown {
            items: season.items.clone(),
            sections,
            extended: prefs.extended,
            tags: self.tags.clone(),
            aside: self.not_interested.clone(),
        };
        let fresh = std::mem::take(&mut self.fresh);
        self.field.update(cx, |field, cx| field.set(shown, fresh, cx));
    }

    pub fn focus_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.text.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
    }

    /// Esc: what it closes first. False when there is nothing left.
    pub fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.picker || self.tags_open {
            (self.picker, self.tags_open) = (false, false);
            cx.notify();
            return true;
        }
        if self.field.update(cx, |f, cx| f.deselect(cx)) {
            return true;
        }
        if !self.text.read(cx).value().is_empty() {
            self.text.update(cx, |input, cx| input.set_value("", window, cx));
            self.changed(cx);
            return true;
        }
        false
    }

    pub fn selected(&self, cx: &App) -> Vec<i64> {
        self.field.read(cx).selection.ids().to_vec()
    }

    /// Down from the filter goes into the cards.
    pub fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.field.focus_handle(cx), cx);
        self.field.update(cx, |f, cx| f.arrow(crate::model::selection::Move::Down, false, cx));
    }

    fn filtered(&self, cx: &App) -> bool {
        !self.tags.is_empty() || !self.text.read(cx).value().is_empty() || store::prefs(cx).seasons.not_on_list
    }

    fn body(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let key = wanted(cx);
        if let Some(error) = &self.error {
            return empty("cloud-off", format!("{} could not be loaded", key.label()), error.clone())
                .child(text_button("retry", "Try again").on_click(cx.listener(|this, _, _, cx| {
                    this.error = None;
                    this.load(true, cx)
                })))
                .into_any_element();
        }
        let Some(season) = &self.season else {
            return empty("sparkles", format!("Loading {}", key.label()), "The first time takes a few seconds.")
                .into_any_element();
        };
        if self.shown == (0, 0) {
            let (title, hint) = if season.items.is_empty() {
                (format!("Nothing in {} yet", key.label()), "The tracker doesn't list anything for this season.")
            } else {
                ("Nothing matches the filters".to_string(), "Remove one of them, or show more formats, to see more.")
            };
            return empty("list-filter", title, hint)
                .when(self.filtered(cx), |el| {
                    el.child(text_button("reset", "Remove the filters").on_click(cx.listener(|this, _, window, cx| {
                        this.tags.clear();
                        this.text.update(cx, |input, cx| input.set_value("", window, cx));
                        prefs::edit(cx, |p| p.seasons.not_on_list = false);
                    })))
                })
                .into_any_element();
        }
        div().size_full().child(self.field.clone()).into_any_element()
    }
}

impl Focusable for Seasons {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl Render for Seasons {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure(cx);
        if std::mem::take(&mut self.dirty) {
            self.arrange(cx);
        }
        let old = self.season.as_ref().is_some_and(|s| s.key != wanted(cx));
        self.field.update(cx, |field, cx| {
            if field.dim != old {
                field.dim = old;
                cx.notify();
            }
        });
        let width = crate::app::shell::page_width(window, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.toolbar(width, cx))
            .child(div().flex_1().min_h(px(0.)).child(self.body(cx)))
    }
}
