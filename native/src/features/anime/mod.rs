//! Everything about one anime: the page over a tab, and what Now Playing shows under its playback.

pub mod hero;
mod sections;

use std::collections::{HashMap, HashSet};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{div, prelude::*, App, Bounds, Context, Entity, FocusHandle, Focusable, Pixels, RenderImage, ScrollHandle, UniformListScrollHandle, Window};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::spinner::Spinner;
use tora_core::db::{AnimeEntry, TimelineEpisode};
use tora_core::sync::{AnimePageData, AnimePageRequest};
use tora_core::trackers::{FollowingPage, MediaDetails, MediaMetadata, MediaRelation, TrackerFeature};

use hero::Slots;

use crate::features::detail::Panels;
use crate::features::nowplaying::{self, NowPlaying};
use crate::model::anime_page::{columns, Section};
use crate::model::details::split_relations;
use crate::store::{self, nav, session, Store, Tone};
use crate::ui::covers::{self, optimized_cover_url, CoverCache};
use crate::ui::motion::{Clock, Spring, REFLOW};
use crate::ui::scale::px;
use crate::ui::theme::*;
use crate::ui::widgets::{empty, text_button};

const PAD: f32 = 24.;
const GAP: f32 = 16.;
/// Pages kept for Back and Forward
const KEPT: usize = 12;

/// The anime as the page shows it: the list entry, else what the tracker says.
pub struct Anime {
    pub entry: AnimeEntry,
    pub in_list: bool,
    pub metadata: Option<MediaMetadata>,
    pub popularity: Option<u32>,
    pub details: Option<MediaDetails>,
    pub following: Option<FollowingPage>,
    pub related: Vec<MediaRelation>,
    pub sources: Vec<MediaRelation>,
}

/// What is asked for again although it is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refresh {
    No,
    Details,
    Following,
}

/// Parts shown in full.
#[derive(Default)]
struct Open {
    synopsis: bool,
    characters: bool,
    staff: bool,
    following: bool,
    related: bool,
    /// People whose notes are shown
    notes: HashSet<i64>,
}

/// The cover flying in from a list.
struct Flight {
    from: Bounds<Pixels>,
    way: Spring,
    image: Option<Arc<RenderImage>>,
}

pub struct AnimePage {
    /// Also while it fades out, once `left`
    id: Option<i64>,
    left: bool,
    /// Where the cover was last painted
    cover_at: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Shown by Now Playing: its playback is in the hero, its link panel below
    playing: Option<Entity<NowPlaying>>,
    /// Newest last
    pages: Vec<(i64, AnimePageData)>,
    /// The account they belong to
    epoch: u64,
    /// The request on its way (recommendations, following)
    asking: Option<(i64, bool, bool)>,
    /// The last one that was answered, per anime
    answered: HashMap<i64, (bool, bool)>,
    loading_more: bool,
    characters_scroll: UniformListScrollHandle,
    watched: Vec<TimelineEpisode>,
    /// Whose history `watched` is, and the progress it had
    watched_of: Option<(i64, u32, u32)>,
    open: Open,
    spoilers: bool,
    glide: Option<Flight>,
    clock: Clock,
    panels: Entity<Panels>,
    covers: Entity<CoverCache>,
    scroll: ScrollHandle,
    focus: FocusHandle,
}

impl AnimePage {
    pub fn new(playing: Option<Entity<NowPlaying>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Playing too: the episode is marked
        store::follow(&[Store::List, Store::Session, Store::Playing], cx);
        // A section that was opened may need something that wasn't fetched
        cx.observe(&store::prefs_entity(cx), |this, _, cx| {
            this.fetch(Refresh::No, cx);
            cx.notify();
        })
        .detach();
        cx.observe(&store::list_entity(cx), |this, _, cx| this.read_history(cx)).detach();
        let panels = cx.new(|cx| Panels::new(false, window, cx));
        cx.observe(&panels, |_, _, cx| cx.notify()).detach();
        Self {
            id: None,
            left: false,
            cover_at: Rc::default(),
            playing,
            pages: Vec::new(),
            epoch: 0,
            asking: None,
            answered: HashMap::new(),
            loading_more: false,
            characters_scroll: UniformListScrollHandle::new(),
            watched: Vec::new(),
            watched_of: None,
            open: Open::default(),
            spoilers: false,
            glide: None,
            clock: Clock::default(),
            panels,
            covers: covers::shared(cx),
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
        }
    }

    pub fn show(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let glide = store::nav_entity(cx).update(cx, |nav, _| nav.glide.take()).filter(|g| g.id == id);
        if self.id == Some(id) && !self.left {
            return;
        }
        self.id = Some(id);
        self.left = false;
        self.cover_at.set(None);
        let epoch = store::core(cx).db.account_epoch();
        if epoch != self.epoch {
            self.epoch = epoch;
            self.pages.clear();
        }
        self.glide = glide.filter(|_| !cx.reduce_motion()).map(|g| Flight {
            from: g.from,
            way: Spring::from_to(0., 1.),
            image: g.image,
        });
        self.open = Open::default();
        self.spoilers = false;
        self.loading_more = false;
        self.characters_scroll = UniformListScrollHandle::new();
        self.scroll.set_offset(gpui::Point::default());
        self.answered.remove(&id);
        self.panels.update(cx, |p, cx| p.show(id, window, cx));
        self.watched.clear();
        self.watched_of = None;
        self.read_history(cx);
        self.fetch(Refresh::No, cx);
        cx.notify();
    }

    /// Saves what was typed; the page is closing.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        self.panels.update(cx, |p, cx| p.save(cx));
        self.left = true;
    }

    /// The cover, if it is on screen: it flies back to its card when the page closes.
    pub fn lift_cover(&self, cx: &App) -> Option<nav::Glide> {
        let from = self.cover_at.get().filter(|at| at.intersects(&self.scroll.bounds()))?;
        let url = optimized_cover_url(&self.anime(cx)?.entry.cover_image, true);
        let image = self.covers.read(cx).ready(&url).or_else(|| self.glide.as_ref()?.image.clone())?;
        Some(nav::Glide { id: self.id?, from, image: Some(image) })
    }

    pub fn panels(&self) -> &Entity<Panels> {
        &self.panels
    }

    fn loading(&self) -> bool {
        self.asking.is_some()
    }

    fn data(&self) -> Option<&AnimePageData> {
        let id = self.id?;
        self.pages.iter().find(|(of, _)| *of == id).map(|(_, data)| data)
    }

    /// Asks for what the open sections need and isn't there: at most one request to the tracker.
    fn fetch(&mut self, refresh: Refresh, cx: &mut Context<Self>) {
        let Some(id) = self.id.filter(|_| !self.left) else { return };
        let s = session(cx);
        let choices = &store::prefs(cx).sections;
        let recommendations = Section::Recommendations.open(choices) && s.supports(TrackerFeature::Recommendations);
        let following = Section::Following.open(choices) && s.supports(TrackerFeature::Following) && s.signed_in();
        let answered = self.answered.get(&id);
        let has = answered.is_some_and(|(r, f)| (*r || !recommendations) && (*f || !following));
        let now = (id, recommendations, following);
        if refresh == Refresh::No && (has || self.asking == Some(now)) {
            return;
        }
        self.asking = Some(now);
        let request = AnimePageRequest {
            refresh_details: refresh == Refresh::Details,
            recommendations,
            following,
            refresh_following: refresh == Refresh::Following,
            pinned_users: store::prefs(cx).pinned_users.clone(),
        };
        let this = cx.weak_entity();
        store::run(cx, move |core| async move { core.sync.anime_page(id, request).await }, move |result, cx| {
            let _ = this.update(cx, |this, cx| {
                if this.asking == Some(now) {
                    this.asking = None;
                }
                this.answered.insert(id, (recommendations, following));
                match result {
                    Ok(data) => {
                        let before = this.pages.iter().position(|(of, _)| *of == id).map(|i| this.pages.remove(i).1);
                        this.pages.push((id, merged(before, data)));
                        if this.pages.len() > KEPT {
                            this.pages.remove(0);
                        }
                    }
                    Err(e) => {
                        log::warn!(target: "app", "anime page {id}: {e}");
                        if refresh != Refresh::No {
                            store::toast(cx, Tone::Error, format!("Refresh failed: {e}"));
                        }
                    }
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn more_characters(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.id.filter(|_| !self.loading_more) else { return };
        self.loading_more = true;
        cx.notify();
        let this = cx.weak_entity();
        store::run(cx, move |core| async move { core.sync.load_more_characters(id).await }, move |result, cx| {
            let _ = this.update(cx, |this, cx| {
                // After a failure the list waits until it is opened again
                match result {
                    Ok(details) => {
                        if let Some((_, page)) = this.pages.iter_mut().find(|(of, _)| *of == id) {
                            page.details = Some(details);
                        }
                    }
                    Err(e) => {
                        if this.id == Some(id) {
                            this.open.characters = false;
                        }
                        store::toast(cx, Tone::Error, format!("Couldn't load more characters: {e}"));
                    }
                }
                this.loading_more = false;
                cx.notify();
            });
        });
    }

    /// Again whenever the progress changed.
    fn read_history(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.id else { return };
        let (progress, repeats) = store::list(cx).get(id).map_or((0, 0), |a| (a.user_progress, a.user_repeats));
        let of = Some((id, progress, repeats));
        if self.watched_of == of {
            return;
        }
        self.watched_of = of;
        let this = cx.weak_entity();
        store::run(
            cx,
            move |core| async move { core.blocking(move |db| db.history_timeline(id)).await },
            move |found, cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.id == Some(id) {
                        this.watched = found.unwrap_or_default();
                        cx.notify();
                    }
                });
            },
        );
    }

    fn anime(&self, cx: &App) -> Option<Anime> {
        let entry = store::list(cx).get(self.id?).cloned();
        let data = self.data();
        let media = data.and_then(|d| d.media.as_ref());
        let in_list = entry.is_some();
        let entry = entry.or_else(|| media.map(|m| m.entry.clone()))?;
        let metadata = media.map(|m| m.metadata.clone());
        let relations = metadata.as_ref().and_then(|m| m.relations.clone()).unwrap_or_default();
        let (related, sources) = split_relations(relations);
        Some(Anime {
            entry,
            in_list,
            popularity: media.and_then(|m| m.popularity),
            metadata,
            details: data.and_then(|d| d.details.clone()),
            following: data.and_then(|d| d.following.clone()),
            related,
            sources,
        })
    }
}

/// What a request left out (a closed section) stays as it was.
fn merged(before: Option<AnimePageData>, mut data: AnimePageData) -> AnimePageData {
    if let Some(before) = before {
        data.media = data.media.or(before.media);
        data.details = data.details.or(before.details);
        data.following = data.following.or(before.following.filter(|_| data.signed_in));
    }
    data
}

impl Focusable for AnimePage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for AnimePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(flight) = &mut self.glide {
            let dt = self.clock.tick();
            if flight.way.step(&REFLOW, dt, 0.002) {
                window.request_animation_frame();
            } else {
                self.glide = None;
                self.clock.stop();
            }
        }
        let frame = div()
            .image_cache(self.covers.clone())
            .id("anime-page")
            .key_context("AnimePage")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .bg(c(BG_PRIMARY));
        let Some(anime) = self.anime(cx) else {
            let error = self.data().and_then(|d| d.error.clone());
            let content = if self.loading() || self.id.is_none() {
                div().size_full().flex().items_center().justify_center().child(Spinner::new()).into_any_element()
            } else {
                let tracker = session(cx).tracker_name();
                let hint = error
                    .map(|e| crate::model::format::unreachable(&e).unwrap_or(e))
                    .unwrap_or_else(|| format!("{tracker} has no such anime."));
                div()
                    .size_full()
                    .relative()
                    .child(empty("cloud-off", "Couldn't load this anime", hint))
                    .child(div().absolute().bottom(px(80.)).left_0().right_0().flex().justify_center().child(
                        text_button("retry", "Try again").on_click(cx.listener(|this, _, _, cx| {
                            if let Some(id) = this.id {
                                this.answered.remove(&id);
                            }
                            this.fetch(Refresh::No, cx)
                        })),
                    ))
                    .into_any_element()
            };
            return frame.child(content);
        };
        let (slots, below, footer) = match &self.playing {
            Some(playing) => (nowplaying::slots(cx), playing.read(cx).link_panel(), nowplaying::window_title(cx)),
            None => (Slots::default(), None, None),
        };
        let width = crate::app::shell::page_width(window, cx);
        let inner = width - PAD * 2.;
        let hero = self.hero(&anime, width, slots, window, cx);
        let related = self.related(&anime, inner, cx);
        let layout = columns(width);
        let fixed: f32 = layout.iter().filter_map(|(w, _)| *w).sum();
        let rest = inner - fixed - GAP * (layout.len() as f32 - 1.);
        let mut columns = Vec::new();
        for (column, sections) in layout {
            let column = column.unwrap_or(rest);
            let cards: Vec<_> =
                sections.into_iter().filter_map(|s| self.section(s, &anime, column - 30., window, cx)).collect();
            columns.push(div().w(px(column)).flex_none().flex().flex_col().gap(px(GAP)).children(cards));
        }
        let stale = self.data().and_then(|d| d.error.as_ref()).map(|_| {
            div()
                .text_size(px(12.))
                .text_color(c(TEXT_MUTED))
                .child(format!("{} can't be reached. Showing saved data.", session(cx).tracker_name()))
        });
        frame
            .child(
                div()
                    .id("anime-page-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        div().flex().flex_col().gap(px(20.)).pb(px(36.)).child(hero).child(
                            div()
                                .px(px(PAD))
                                .flex()
                                .flex_col()
                                .gap(px(GAP))
                                .children(below)
                                .children(stale)
                                .children(related)
                                .child(div().flex().items_start().gap(px(GAP)).children(columns))
                                .children(footer),
                        ),
                    ),
            )
            .vertical_scrollbar(&self.scroll)
    }
}
