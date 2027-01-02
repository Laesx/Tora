//! The details of one anime, on the right: its place in the user's list, its files, related anime. A sheet
//! over the list, or docked next to it. What is typed saves by itself when the field is left.

mod edit;
mod episodes;
mod hero;
pub mod related;

use gpui::{
    div, prelude::*, App, BoxShadow, Context, Div, Entity, FocusHandle, FontWeight, ScrollHandle, SharedString,
    Subscription, Task, UniformListScrollHandle, Window,
};
use gpui_component::input::{InputState, TextareaState};
use gpui_component::scroll::ScrollableElement as _;
use tora_core::db::{AnimeEntry, LocalEpisodeFile};
use tora_core::trackers::MediaRelation;

use crate::model::details::{split_relations, Field, Forms};
use crate::model::navigation::Tab;
use crate::model::releases::{group_releases, Release};
use crate::store::{self, actions, nav, session, Store};
use crate::ui::covers::{self, CoverCache};
use crate::ui::motion::{Clock, Spring, SETTLE, SHEET};
use crate::ui::scale::{dp, px};
use crate::ui::theme::*;
use crate::ui::widgets::icon;

pub const WIDTH: f32 = 460.;
/// Room for the shadow of the floating panel
const EDGE: f32 = 40.;
/// Narrower windows never dock it: the list would have no room
const DOCK_FROM: f32 = 1300.;

/// One line of text the user edits.
struct Line {
    field: Field,
    input: Entity<InputState>,
    /// What was put in it: another text is an edit
    loaded: String,
    error: Option<String>,
}

/// The parts of the details that keep something of their own: the fields being edited, the files, related
/// anime. The panel has one, and so does the anime page; whoever draws them observes them.
pub struct Panels {
    id: Option<i64>,
    /// Related anime are read by the panel itself (the page has them from its own request)
    reads_relations: bool,
    watched: Spring,
    clock: Clock,

    lines: Vec<Line>,
    notes: Entity<TextareaState>,
    notes_loaded: String,

    releases: Vec<Release>,
    /// The entry's files when they were read
    files_seen: Option<(i64, usize)>,
    /// Only this release's files
    release: Option<String>,
    page: Option<usize>,
    extras: bool,
    files_open: bool,
    files_scroll: UniformListScrollHandle,
    extras_scroll: UniformListScrollHandle,

    related: Vec<MediaRelation>,
    sources: Vec<MediaRelation>,
    fetch: Option<Task<()>>,
    synopsis_open: bool,
    calendar: Option<edit::OpenCalendar>,
    _subscriptions: Vec<Subscription>,
}

pub struct Drawer {
    open: bool,
    slide: Spring,
    clock: Clock,
    focus: FocusHandle,
    scroll: ScrollHandle,
    covers: Entity<CoverCache>,
    pub panels: Entity<Panels>,
}

/// Whether the details take their own room beside the list. Over another page they always float.
pub fn docked(window: &Window, cx: &App) -> bool {
    let nav = store::nav(cx);
    store::prefs(cx).drawer_docked && nav.tab == Tab::Watchlist && nav.sheet.is_none() && dp(window.viewport_size().width) >= DOCK_FROM
}

pub(super) fn section(name: &'static str) -> Div {
    div().text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c(TEXT_SECONDARY)).child(name)
}

pub(super) fn button(id: impl Into<gpui::ElementId>, name: &'static str, label: impl Into<SharedString>) -> gpui::Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(32.))
        .px(px(11.))
        .rounded(px(9.))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .bg(c(BG_TERTIARY))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(|s| s.border_color(ca(ACCENT, 0.5)))
        .child(icon(name).size(px(14.)))
        .child(label)
}

impl Panels {
    pub fn new(reads_relations: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (lines, notes, mut subscriptions) = edit::fields(window, cx);
        subscriptions.push(cx.observe_in(&store::list_entity(cx), window, |this, _, window, cx| {
            this.fill(window, cx);
            this.read_files(cx);
        }));
        Self {
            id: None,
            reads_relations,
            watched: Spring::at(0.),
            clock: Clock::default(),
            lines,
            notes,
            notes_loaded: String::new(),
            releases: Vec::new(),
            files_seen: None,
            release: None,
            page: None,
            extras: false,
            files_open: false,
            files_scroll: UniformListScrollHandle::new(),
            extras_scroll: UniformListScrollHandle::new(),
            related: Vec::new(),
            sources: Vec::new(),
            fetch: None,
            synopsis_open: false,
            calendar: None,
            _subscriptions: subscriptions,
        }
    }

    fn entry<'a>(&self, cx: &'a App) -> Option<&'a AnimeEntry> {
        store::list(cx).get(self.id?)
    }

    fn forms(&self, cx: &App) -> Forms {
        let s = session(cx);
        Forms { scores: s.score_format, dates: s.dates() }
    }

    /// Belongs to another anime from now on; what was typed for the last one is saved.
    pub fn show(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.id == Some(id) {
            return;
        }
        self.save(cx);
        self.id = Some(id);
        self.releases.clear();
        self.files_seen = None;
        (self.release, self.page) = (None, None);
        (self.extras, self.files_open, self.synopsis_open) = (false, false, false);
        (self.files_scroll, self.extras_scroll) = (UniformListScrollHandle::new(), UniformListScrollHandle::new());
        self.related.clear();
        self.sources.clear();
        self.calendar = None;
        self.reset(window, cx);
        self.read_files(cx);
        if self.reads_relations {
            self.read_relations(cx);
        }
    }

    /// The watched part of the bar, on its way to where it belongs.
    fn step_bar(&mut self, a: &AnimeEntry, window: &mut Window, cx: &App) {
        let total = a.episodes.unwrap_or(0).max(a.user_progress).max(1) as f32;
        self.watched.to((a.user_progress as f32 / total).min(1.));
        let dt = if cx.reduce_motion() { 10. } else { self.clock.tick() };
        if self.watched.step(&SETTLE, dt, 0.001) {
            window.request_animation_frame();
        } else {
            self.clock.stop();
        }
    }

    fn read_files(&mut self, cx: &mut Context<Self>) {
        let Some(a) = self.entry(cx) else { return };
        let (id, total) = (a.id, a.episodes);
        let seen = Some((id, a.local_episode_count as usize));
        if self.files_seen == seen {
            return;
        }
        self.files_seen = seen;
        let this = cx.weak_entity();
        actions::files(id, cx, move |files: Vec<LocalEpisodeFile>, cx| {
            let _ = this.update(cx, |this, cx| {
                if this.id == Some(id) {
                    this.releases = group_releases(&files, total);
                    cx.notify();
                }
            });
        });
    }

    /// Related anime come from what is stored, or once from the tracker. Not while the arrow keys only pass by.
    fn read_relations(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.id else { return };
        self.fetch = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(350)).await;
            cx.update(|cx| {
                store::run(cx, move |core| async move { core.sync.media_metadata(id).await }, move |found, cx| {
                    let relations = match found {
                        Ok(found) => found.and_then(|m| m.metadata.relations).unwrap_or_default(),
                        Err(e) => return log::warn!(target: "app", "related anime of {id}: {e}"),
                    };
                    let _ = this.update(cx, |this, cx| {
                        if this.id == Some(id) {
                            (this.related, this.sources) = split_relations(relations);
                            cx.notify();
                        }
                    });
                })
            });
        }));
    }

    fn synopsis(&self, a: &AnimeEntry, cx: &mut Context<Self>) -> Div {
        let text = crate::model::anime::plain_text(&a.synopsis);
        let long = text.len() > 320;
        let open = self.synopsis_open || !long;
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(section("Synopsis"))
            .child(
                div()
                    .text_size(px(12.5))
                    .line_height(px(19.))
                    .text_color(c(TEXT_SECONDARY))
                    .when(!open, |el| el.line_clamp(5).text_ellipsis())
                    .child(if text.is_empty() { "No synopsis available.".to_string() } else { text }),
            )
            .when(long, |el| {
                el.child(
                    div()
                        .id("more")
                        .role(gpui::Role::Button)
                        .text_size(px(12.))
                        .text_color(c(ACCENT))
                        .cursor_pointer()
                        .child(if open { "Show less" } else { "Read more" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.synopsis_open = !this.synopsis_open;
                            cx.notify();
                        })),
                )
            })
            .child(div().flex().flex_wrap().gap(px(6.)).children(a.genres.iter().map(|genre| {
                let wanted = genre.clone();
                crate::ui::widgets::chip(SharedString::from(format!("genre-{genre}")), genre.clone(), false)
                    .h(px(24.))
                    .tooltip(|window, cx| {
                        gpui_component::tooltip::Tooltip::new("Show this genre on your list").build(window, cx)
                    })
                    .on_click(move |_, _, cx| {
                        nav::to_list(cx);
                        store::list::show(cx, |v| {
                            v.scope = crate::model::watchlist::Scope::All;
                            v.search.clear();
                            v.filters = Default::default();
                            v.filters.genres.insert(wanted.clone());
                        })
                    })
            })))
    }
}

impl Drawer {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        store::follow(&[Store::List, Store::Session, Store::Nav, Store::Prefs], cx);
        cx.observe_in(&store::nav_entity(cx), window, |this, _, window, cx| this.follow(window, cx)).detach();
        let panels = cx.new(|cx| Panels::new(true, window, cx));
        cx.observe(&panels, |_, _, cx| cx.notify()).detach();
        let mut this = Self {
            open: false,
            slide: Spring::at(0.),
            clock: Clock::default(),
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            covers: covers::shared(cx),
            panels,
        };
        this.follow(window, cx);
        this
    }

    /// The page says which anime is open.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = store::nav(cx).drawer;
        let shown = self.panels.read(cx).id;
        if self.open && wanted == shown || !self.open && wanted.is_none() {
            return;
        }
        // Before the fields belong to another anime
        self.panels.update(cx, |p, cx| p.save(cx));
        store::list::save_steps(cx);
        self.open = wanted.is_some();
        self.slide.to(if self.open { 1. } else { 0. });
        if let Some(id) = wanted.filter(|id| Some(*id) != shown) {
            self.scroll.set_offset(gpui::Point::default());
            self.panels.update(cx, |p, cx| p.show(id, window, cx));
        }
        cx.notify();
    }
}

impl Render for Drawer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::dev::probe::drawer_rendered();
        let docked = docked(window, cx);
        if docked || cx.reduce_motion() {
            let to = self.slide.target();
            self.slide.snap(to);
        }
        let entry = self.panels.read(cx).entry(cx).cloned();
        let Some(a) = entry.filter(|_| self.open || !self.slide.resting()) else {
            self.clock.stop();
            return div().into_any_element();
        };
        let dt = self.clock.tick();
        // Closed: one more frame takes the panel out
        if self.slide.step(&SHEET, dt, 0.0008) | !self.open {
            window.request_animation_frame();
        } else {
            self.clock.stop();
        }
        let away = (1. - self.slide.get().clamp(0., 1.)) * (WIDTH + EDGE);
        let gap = |el: Div| div().px(px(18.)).child(el);
        let top = [hero::hero(&a, docked, cx), gap(hero::actions(&a, cx))];
        let panels = self.panels.clone();
        let parts = panels.update(cx, |p, cx| {
            let parts = [
                Some(p.state(&a, false, window, cx)),
                p.custom_lists(&a, cx),
                store::prefs(cx).library.then(|| p.episodes(&a, 10, true, cx)),
                p.relations(cx),
                Some(p.synopsis(&a, cx)),
                Some(p.more(&a, true, cx)),
            ];
            parts.into_iter().flatten().map(gap).collect::<Vec<_>>()
        });
        let body = div()
            .id("details-body")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(20.))
                    .pb(px(28.))
                    .children(top)
                    .children(parts),
            );
        div()
            .image_cache(self.covers.clone())
            .id("details")
            .track_focus(&self.focus)
            .key_context("Details")
            .role(gpui::Role::Complementary)
            .aria_label("Details")
            .absolute()
            .top_0()
            .bottom_0()
            .right(px(-away))
            .w(px(WIDTH))
            .occlude()
            .bg(c(BG_SECONDARY))
            .border_l_1()
            .border_color(c(BORDER_SUBTLE))
            .when(!docked, |el| {
                el.shadow(vec![BoxShadow {
                    color: ca(0x000000, 0.45),
                    offset: gpui::point(px(-6.), px(0.)),
                    blur_radius: px(24.),
                    spread_radius: px(0.),
                    inset: false,
                }])
            })
            .child(body)
            .vertical_scrollbar(&self.scroll)
            .into_any_element()
    }
}
