//! The top of an anime's page: a band that fades into it, the cover, titles, progress and what can be done.
//! Now Playing puts its playback in the slots.

use gpui::{
    canvas, deferred, div, img, linear_color_stop, linear_gradient, prelude::*, AnyElement, Bounds, Context, Corners,
    Div, FontWeight, Hsla, ObjectFit, Pixels, SharedString, Stateful, Window,
};
use tora_core::trackers::MediaMetadata;

use super::{Anime, AnimePage};
use crate::features::watchlist::cards::{airing_dot, progress_bar, Face, Style};
use crate::model::anime::enum_label;
use crate::model::anime_page::top_tags;
use crate::model::dates::now_unix;
use crate::model::episodes::total_label;
use crate::model::format::{countdown, plural};
use crate::model::navigation::Sheet;
use crate::model::status::{status_label, Status};
use crate::store::{self, actions, list, nav, session};
use crate::ui::covers::{optimized_cover_url, paint_cover, Cover};
use crate::ui::scale::px;
use crate::ui::theme::*;
use crate::ui::widgets::{icon, open_link, tip};

pub const COVER_W: f32 = 160.;
pub const COVER_H: f32 = 236.;
const BAND: f32 = 300.;

/// What Now Playing shows of its own.
#[derive(Default)]
pub struct Slots {
    /// Before the list status
    pub badges: Vec<AnyElement>,
    /// Instead of the progress line
    pub line: Option<AnyElement>,
    /// Instead of "Play episode N"
    pub actions: Option<Vec<AnyElement>>,
}

pub fn badge(text: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.))
        .h(px(23.))
        .px(px(8.))
        .rounded(px(7.))
        .bg(color.opacity(0.16))
        .text_color(color)
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .children(Some(text.into()).filter(|t: &SharedString| !t.is_empty()))
}

/// The one thing to do (`strong`), or the others next to it.
pub fn button(id: &'static str, name: &'static str, label: impl Into<SharedString>, strong: bool) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(7.))
        .h(px(34.))
        .px(px(13.))
        .rounded(px(10.))
        .text_size(px(12.))
        .font_weight(if strong { FontWeight::BOLD } else { FontWeight::SEMIBOLD })
        .cursor_pointer()
        .map(|el| {
            if strong {
                el.bg(c(ACCENT)).text_color(c(ON_ACCENT)).hover(|s| s.opacity(0.9))
            } else {
                el.bg(ca(BG_TERTIARY, 0.9))
                    .text_color(c(TEXT_SECONDARY))
                    .hover(|s| s.bg(c(BG_ELEVATED)).text_color(c(TEXT_PRIMARY)))
            }
        })
        .child(icon(name).size(px(14.)))
        .child(label)
}

pub fn lerp(a: Bounds<Pixels>, b: Bounds<Pixels>, t: f32) -> Bounds<Pixels> {
    let l = |a: Pixels, b: Pixels| a + (b - a) * t;
    Bounds::new(
        gpui::point(l(a.origin.x, b.origin.x), l(a.origin.y, b.origin.y)),
        gpui::size(l(a.size.width, b.size.width), l(a.size.height, b.size.height)),
    )
}

impl AnimePage {
    /// The cover, or on its way here from the list it was opened in.
    fn cover(&mut self, anime: &Anime, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let a = &anime.entry;
        let url = optimized_cover_url(&a.cover_image, true);
        let Cover { mut image, mut alpha } = self.covers.update(cx, |covers, cx| covers.cover(&url, window, cx));
        let glide = self.glide.as_ref().map(|g| (g.from, g.way.get().clamp(0., 1.)));
        if let Some(from_list) = self.glide.as_ref().and_then(|g| g.image.clone()) {
            if image.is_none() || alpha < 1. {
                (image, alpha) = (Some(from_list), 1.);
            }
        }
        if image.is_some() && alpha < 1. {
            window.request_animation_frame();
        }
        let behind = a.cover_color.as_deref().and_then(parse_hex).map_or(c(BG_TERTIARY), |hex| ca(hex, 0.35));
        let corners = Corners::all(px(12.));
        // It flies back to its card
        let gone = self.left && store::nav(cx).landing.as_ref().is_some_and(|l| l.id == a.id && l.to.get().is_some());
        let cover_at = self.cover_at.clone();
        let picture = image.filter(|_| !gone).map(|image| {
            let paint = canvas(
                |_, _, _| (),
                move |b, _, window, _| {
                    let b = glide.map_or(b, |(from, t)| lerp(from, b, t));
                    cover_at.set(Some(b));
                    paint_cover(b, &image, corners, 1., window)
                },
            )
            .size_full();
            let paint = div().absolute().inset_0().opacity(alpha).child(paint);
            // Over the text it flies past
            if glide.is_some() { deferred(paint).with_priority(1).into_any_element() } else { paint.into_any_element() }
        });
        let tracker = session(cx).tracker_name();
        let id = a.id;
        div()
            .id("page-cover")
            .group("cover")
            .role(gpui::Role::Link)
            .aria_label(format!("Open on {tracker}"))
            .relative()
            .flex_none()
            .w(px(COVER_W))
            .h(px(COVER_H))
            .rounded(px(12.))
            .when(glide.is_none() && !gone, |el| el.bg(behind).shadow_lg())
            .cursor_pointer()
            .children(picture)
            .children(airing_dot(a, 11., &Style::now(cx)).map(|d| div().absolute().top(px(8.)).left(px(8.)).child(d)))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(12.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(6.))
                    .bg(ca(0x000000, 0.55))
                    .text_color(gpui::white())
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .invisible()
                    .group_hover("cover", |s| s.visible())
                    .child(icon("external-link").size(px(15.)))
                    .child(tracker),
            )
            .on_click(move |_, _, cx| actions::open_page(id, cx))
    }

    fn band(anime: &Anime) -> Div {
        let a = &anime.entry;
        let banner = a.banner_image.clone().filter(|b| !b.is_empty());
        let (url, strength) = match banner {
            Some(banner) => (banner, 0.6),
            None => (optimized_cover_url(&a.cover_image, false), 0.22),
        };
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(BAND))
            .overflow_hidden()
            .when(!url.is_empty(), |el| {
                el.child(img(SharedString::from(url)).size_full().object_fit(ObjectFit::Cover).opacity(strength))
            })
            .child(div().absolute().inset_0().bg(linear_gradient(
                0.,
                linear_color_stop(c(BG_PRIMARY), 0.),
                linear_color_stop(ca(BG_PRIMARY, 0.12), 1.),
            )))
            .child(div().absolute().inset_0().bg(linear_gradient(
                90.,
                linear_color_stop(ca(BG_PRIMARY, 0.7), 0.),
                linear_color_stop(ca(BG_PRIMARY, 0.), 0.7),
            )))
    }

    pub(super) fn hero(
        &mut self,
        anime: &Anime,
        width: f32,
        slots: Slots,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let a = &anime.entry;
        let id = a.id;
        let in_list = anime.in_list;
        let cover = self.cover(anime, window, cx);
        let s = session(cx);
        let titles = s.titles();
        let format = s.score_format;
        let tracker = s.tracker_name();
        let now = now_unix();
        let others = titles.others(a).join(" · ");
        let next_airing = a.next_airing_episode.zip(a.next_airing_at.filter(|at| *at > now));

        let badges = div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .children(slots.badges)
            .when(in_list, |el| {
                let (bg, fg) = status_badge(&a.user_status);
                el.child(badge(status_label(&a.user_status).to_string(), fg).bg(bg))
            })
            .child(badge(enum_label(&a.format), c(TEXT_SECONDARY)).bg(ca(BG_TERTIARY, 0.9)))
            .children(a.average_score.filter(|n| *n > 0).map(|n| {
                badge("", c(AMBER_400)).child(icon("star").size(px(11.)).text_color(c(AMBER_400))).child(format!("{n}%"))
            }));

        let line = slots.line.unwrap_or_else(|| {
            if in_list {
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(5.))
                    .child(div().text_size(px(18.)).font_weight(FontWeight::BOLD).text_color(c(ACCENT)).child(a.user_progress.to_string()))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_MUTED))
                            .child(format!("/ {}", total_label(a, now))),
                    )
                    .child(div().text_size(px(12.)).text_color(c(TEXT_MUTED)).child("episodes watched"))
                    .into_any_element()
            } else {
                let episodes = a.episodes.map_or("Episodes unknown".to_string(), |n| plural(n as usize, "episode"));
                div()
                    .text_size(px(13.))
                    .text_color(c(TEXT_SECONDARY))
                    .child(format!("{episodes} · {}", enum_label(&a.airing_status)))
                    .into_any_element()
            }
        });
        let line = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(16.))
            .child(line)
            .when(in_list && a.user_score > 0., |el| {
                el.child(
                    div()
                        .id("your-score")
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_size(px(12.))
                        .text_color(c(TEXT_SECONDARY))
                        .tooltip(tip("Your score"))
                        .child(icon("star").size(px(13.)).text_color(c(AMBER_400)))
                        .child(format.label(a.user_score)),
                )
            })
            .children(next_airing.map(|(ep, at)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px(12.))
                    .text_color(c(EMERALD_400))
                    .child(icon("clock").size(px(13.)))
                    .child(format!("Ep {ep} in {}", countdown(at, now)))
            }));

        let style = Style::now(cx);
        let watched = crate::model::episodes::EpisodeBar::new(a, now).watched;
        let bar_width = (width - COVER_W - 24. * 3.).clamp(120., 448.);
        let bar = in_list.then(|| {
            let face = Face { a, cover: Cover { image: None, alpha: 0. }, selected: false, hover: 0., watched, style: &style };
            progress_bar(&face, bar_width, 10., 5.)
        });

        let next = actions::next_episode(id, cx).unwrap_or(1);
        let ready = in_list && a.available_episodes.contains(&next) && a.episodes.is_none_or(|t| a.user_progress < t);
        let mut buttons: Vec<AnyElement> = Vec::new();
        match slots.actions {
            Some(own) => buttons.extend(own),
            None if ready => buttons.push(
                button("play-next", "play", format!("Play episode {next}"), true)
                    .on_click(move |_, _, cx| actions::play_episode(id, next, cx))
                    .into_any_element(),
            ),
            None => {}
        }
        if in_list {
            if actions::has_folder(a, cx) {
                buttons.push(
                    button("folder", "folder-open", actions::OPEN_FOLDER, false)
                        .on_click(move |_, _, cx| actions::open_folder(id, cx))
                        .into_any_element(),
                );
            }
        } else {
            for (key, name, label, status, strong) in [
                ("add-watching", "play", "Add to Watching", Status::Current, true),
                ("add-planning", "plus", "Add to Plan to Watch", Status::Planning, false),
            ] {
                buttons.push(
                    button(key, name, label, strong).on_click(move |_, _, cx| list::add(id, status, cx)).into_any_element(),
                );
            }
        }
        let relations = anime.metadata.as_ref().and_then(|m| m.relations.as_ref());
        if relations.is_some_and(|r| r.iter().any(|r| r.media_type == "ANIME")) {
            buttons.push(
                button("saga", "network", "Saga", false)
                    .tooltip(tip("Everything in this franchise"))
                    .on_click(move |_, _, cx| nav::open_sheet(Sheet::Saga(id), cx))
                    .into_any_element(),
            );
        }
        if in_list && crate::store::prefs(cx).torrents {
            buttons.push(
                button("torrents", "magnet", "Torrents", false)
                    .tooltip(tip("Search torrents"))
                    .on_click(move |_, _, cx| nav::search_torrents(id, cx))
                    .into_any_element(),
            );
        }
        if in_list {
            buttons.push(
                button("details", "panel-right-open", "Open details", false)
                    .on_click(move |_, _, cx| nav::open_drawer(id, cx))
                    .into_any_element(),
            );
        }

        let title = titles.title(a).to_string();
        div().relative().child(Self::band(anime)).child(
            div()
                .relative()
                .flex()
                .items_start()
                .gap(px(24.))
                .px(px(24.))
                .pt(px(if self.playing.is_some() { 64. } else { 104. }))
                .child(cover)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(11.))
                        .child(badges)
                        .child(
                            div()
                                .child(
                                    div()
                                        .id("page-title")
                                        .role(gpui::Role::Link)
                                        .text_size(px(25.))
                                        .line_height(px(31.))
                                        .font_weight(FontWeight::EXTRA_BOLD)
                                        .cursor_pointer()
                                        .hover(|s| s.text_color(c(ACCENT)))
                                        .tooltip(tip(format!("Open on {tracker}")))
                                        .child(title)
                                        .on_click(move |_, _, cx| actions::open_page(id, cx)),
                                )
                                .when(!others.is_empty(), |el| {
                                    el.child(div().mt(px(2.)).text_size(px(13.5)).text_color(c(TEXT_SECONDARY)).child(others))
                                }),
                        )
                        .child(line)
                        .children(bar)
                        .child(div().flex().flex_wrap().gap(px(8.)).pt(px(3.)).children(buttons))
                        .children(self.words(anime, cx)),
                ),
        )
    }

    /// Genres and tags.
    fn words(&self, anime: &Anime, cx: &mut Context<Self>) -> Option<Div> {
        let none = MediaMetadata::default();
        let all = anime.metadata.as_ref().unwrap_or(&none);
        let tags = top_tags(&all.tags, self.spoilers);
        if anime.entry.genres.is_empty() && tags.is_empty() {
            return None;
        }
        let links = session(cx).descriptor().map(|t| t.links.clone());
        let link = |template: Option<&String>, name: &str| {
            let name: String = url_part(name);
            template.map(|t| t.replace("{name}", &name).replace("{id}", &name))
        };
        let word = |id: SharedString, text: String, color: Hsla, bg: Hsla, url: Option<String>, hint: Option<String>| {
            div()
                .id(id)
                .h(px(21.))
                .flex()
                .items_center()
                .px(px(8.))
                .rounded(px(6.))
                .bg(bg)
                .text_color(color)
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .child(text)
                .when_some(url, |el, url| {
                    el.cursor_pointer().hover(|s| s.bg(ca(ACCENT, 0.25))).on_click(move |_, _, cx| open_link(&url, cx))
                })
                .when_some(hint, |el, hint| el.tooltip(tip(hint)))
        };
        let genres = anime.entry.genres.iter().map(|g| {
            let url = link(links.as_ref().and_then(|l| l.genre.as_ref()), g);
            word(format!("genre-{g}").into(), g.clone(), c(ACCENT), ca(ACCENT, 0.15), url, None)
        });
        let tags = tags.into_iter().map(|t| {
            let url = link(links.as_ref().and_then(|l| l.tag.as_ref()), &t.name);
            let color = if t.is_spoiler { c(ROSE_400) } else { c(TEXT_SECONDARY) };
            let hint = t.rank.map(|r| format!("{r}% relevance"));
            word(format!("tag-{}", t.name).into(), t.name.clone(), color, ca(BG_TERTIARY, 0.9), url, hint)
        });
        let spoilers = all.tags.iter().any(|t| t.is_spoiler);
        let shown = self.spoilers;
        Some(div().flex().flex_wrap().gap(px(5.)).pt(px(2.)).children(genres).children(tags).when(spoilers, |el| {
            el.child(
                div()
                    .id("spoilers")
                    .role(gpui::Role::Button)
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .h(px(21.))
                    .px(px(6.))
                    .text_size(px(11.))
                    .text_color(c(TEXT_MUTED))
                    .cursor_pointer()
                    .hover(|s| s.text_color(c(TEXT_PRIMARY)))
                    .child(icon(if shown { "eye-off" } else { "eye" }).size(px(12.)))
                    .child(if shown { "Hide spoilers" } else { "Show spoilers" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.spoilers = !this.spoilers;
                        cx.notify();
                    })),
            )
        }))
    }
}

/// A name inside a link.
fn url_part(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out += &format!("%{b:02X}"),
        }
    }
    out
}
