//! Screen 2: the read-only anime drawer (`src/features/detail/`: `AnimeDetailModal`, `DetailHero`,
//! `UserStatePanel`), sliding in from the right over a dimmed overlay.
//!
//! Motion is layout and opacity only: the panel's `right` offset and the overlay's opacity, both
//! `with_animation`. Closing plays the same animation backwards under another id, then a timer drops
//! the drawer. Its own view, so its frames re-render the shell (every ancestor of an animating view
//! redraws) but not the grid, which the shell embeds as a cached view.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    div, ease_out_quint, img, linear_color_stop, linear_gradient, prelude::*, px, Animation,
    AnimationExt as _, Context, FontWeight, Hsla, ObjectFit, ScrollHandle, SharedString, Window,
};
use gpui_component::{
    button::{Button, ButtonVariants as _},
    h_flex,
    scroll::ScrollableElement as _,
    v_flex, IconName,
};
use tora_lib::db::AnimeEntry;

use crate::covers::optimized_cover_url;
use crate::probe;
use crate::theme::*;

const SLIDE: Duration = Duration::from_millis(220);
const MAX_WIDTH: f32 = 896.; // max-w-4xl

enum State {
    Closed,
    Open(usize),
    Closing(usize),
}

pub struct Drawer {
    entries: Arc<Vec<AnimeEntry>>,
    state: State,
    /// Each open / close gets new animation ids, so the animation starts over.
    generation: u64,
    scroll: ScrollHandle,
}

impl Drawer {
    pub fn new(entries: Arc<Vec<AnimeEntry>>) -> Self {
        Self { entries, state: State::Closed, generation: 0, scroll: ScrollHandle::new() }
    }

    pub fn open(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.generation += 1;
        self.state = State::Open(ix);
        self.scroll = ScrollHandle::new();
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        let State::Open(ix) = self.state else { return };
        self.generation += 1;
        self.state = State::Closing(ix);
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SLIDE).await;
            let _ = this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.state = State::Closed;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}

/// AniList descriptions are HTML: drop tags, keep line breaks, decode the usual entities.
fn plain_synopsis(html: &str) -> String {
    let text = html.replace("<br>", "\n").replace("<br/>", "\n").replace("<br />", "\n");
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for ch in text.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    let out = out
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ");
    // At most one empty line between paragraphs
    let mut result = String::new();
    let mut blank = 0;
    for line in out.lines() {
        if line.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        result.push_str(line.trim_end());
        result.push('\n');
    }
    result.trim().to_string()
}

fn chip(text: impl Into<SharedString>, bg: Hsla, fg: Hsla) -> impl IntoElement {
    div()
        .px(px(8.))
        .py(px(2.))
        .rounded(px(4.))
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .bg(bg)
        .text_color(fg)
        .child(text.into())
}

fn fact(label: &'static str, value: impl Into<SharedString>) -> impl IntoElement {
    v_flex()
        .gap(px(2.))
        .child(div().text_size(px(11.)).text_color(c(TEXT_MUTED)).child(label))
        .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(value.into()))
}

fn season_label(e: &AnimeEntry) -> Option<String> {
    let year = e.season_year?;
    Some(match &e.season {
        Some(s) if !s.is_empty() => {
            let mut s = s.to_lowercase();
            if let Some(first) = s.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
            format!("{s} {year}")
        }
        _ => year.to_string(),
    })
}

impl Drawer {
    fn hero(&self, e: &AnimeEntry, cx: &mut Context<Self>) -> impl IntoElement {
        let (status_bg, status_fg) = status_badge(&e.user_status);
        let alternatives: Vec<String> =
            [&e.title_english, &e.title_native].into_iter().flatten().filter(|t| !t.is_empty()).cloned().collect();
        let mut meta: Vec<String> = Vec::new();
        if let Some(s) = season_label(e) {
            meta.push(s);
        }
        if !e.studios.is_empty() {
            meta.push(e.studios.join(", "));
        }
        if let Some(n) = e.episodes {
            meta.push(format!("{n} episodes"));
        }
        if let Some(d) = e.duration {
            meta.push(format!("{d} min"));
        }
        let banner = e.banner_image.clone().filter(|b| !b.is_empty());
        div()
            .relative()
            .h(px(192.))
            .w_full()
            .flex_shrink_0()
            .bg(c(BG_TERTIARY))
            .overflow_hidden()
            .when_some(banner, |hero, url| {
                hero.child(img(SharedString::from(url)).size_full().object_fit(ObjectFit::Cover).opacity(0.45))
            })
            .child(div().absolute().inset_0().bg(linear_gradient(
                0.,
                linear_color_stop(c(BG_SECONDARY), 0.),
                linear_color_stop(ca(BG_SECONDARY, 0.), 1.),
            )))
            .child(
                div().absolute().top(px(12.)).right(px(12.)).child(
                    Button::new("close")
                        .ghost()
                        .icon(IconName::Close)
                        .tooltip("Close (Esc)")
                        .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                ),
            )
            .child(
                h_flex()
                    .absolute()
                    .bottom(px(12.))
                    .left(px(24.))
                    .right(px(24.))
                    .items_end()
                    .gap(px(20.))
                    .child(
                        div()
                            .w(px(96.))
                            .h(px(144.))
                            .flex_shrink_0()
                            .rounded(px(12.))
                            .overflow_hidden()
                            .border_2()
                            .border_color(c(BORDER_SUBTLE))
                            .bg(c(BG_TERTIARY))
                            .child(
                                img(SharedString::from(optimized_cover_url(&e.cover_image, true)))
                                    .size_full()
                                    .rounded(px(11.))
                                    .object_fit(ObjectFit::Cover),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .pb(px(4.))
                            .gap(px(4.))
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .gap(px(8.))
                                    .child(chip(status_label(&e.user_status), status_bg, status_fg))
                                    .child(chip(e.format.replace('_', " "), c(BG_ELEVATED), c(TEXT_SECONDARY)))
                                    .when_some(e.average_score, |row, s| {
                                        row.child(chip(format!("★ {s}%"), ca(AMBER_500, 0.2), c(AMBER_400)))
                                    })
                                    .when(e.airing_status == "RELEASING", |row| {
                                        row.child(chip("Airing", ca(EMERALD_500, 0.2), c(EMERALD_400)))
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .font_weight(FontWeight::BOLD)
                                    .truncate()
                                    .child(e.title_romaji.clone()),
                            )
                            .when(!alternatives.is_empty(), |col| {
                                col.child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(c(TEXT_SECONDARY))
                                        .truncate()
                                        .child(alternatives.join(" • ")),
                                )
                            })
                            .when(!meta.is_empty(), |col| {
                                col.child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(c(TEXT_SECONDARY))
                                        .truncate()
                                        .child(meta.join(" · ")),
                                )
                            }),
                    ),
            )
    }

    fn user_state(&self, e: &AnimeEntry) -> impl IntoElement {
        let total = e.episodes.unwrap_or(0).max(e.user_progress).max(1) as f32;
        let watched = (e.user_progress as f32 / total).min(1.);
        let episodes = e.episodes.map(|n| n.to_string()).unwrap_or_else(|| "?".into());
        let date = |d: &Option<String>| d.clone().filter(|d| !d.is_empty()).unwrap_or_else(|| "—".into());
        v_flex()
            .gap(px(16.))
            .p(px(16.))
            .rounded(px(12.))
            .bg(c(BG_TERTIARY))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .child(
                h_flex()
                    .gap(px(32.))
                    .flex_wrap()
                    .child(fact("Status", status_label(&e.user_status)))
                    .child(fact("Progress", format!("{} / {episodes}", e.user_progress)))
                    .child(fact(
                        "Score",
                        if e.user_score > 0. { format!("{}", (e.user_score / 10.).round() as i64) } else { "—".into() },
                    ))
                    .child(fact("Rewatches", e.user_repeats.to_string()))
                    .child(fact("Started", date(&e.user_started_at)))
                    .child(fact("Completed", date(&e.user_completed_at))),
            )
            .child(
                div()
                    .relative()
                    .h(px(8.))
                    .w_full()
                    .rounded(px(4.))
                    .bg(c(BG_ELEVATED))
                    .overflow_hidden()
                    .child(div().absolute().top_0().bottom_0().left_0().w(gpui::relative(watched)).bg(c(ACCENT))),
            )
            .child(div().text_size(px(12.)).text_color(c(TEXT_MUTED)).child(format!(
                "{} episode(s) on disk{}",
                e.local_episode_count,
                if e.available_episodes.is_empty() {
                    String::new()
                } else {
                    format!(" (episodes {})", short_ranges(&e.available_episodes))
                }
            )))
    }
}

/// `1-3, 5, 7-12`
fn short_ranges(eps: &[u32]) -> String {
    let mut sorted = eps.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut parts = Vec::new();
    let mut i = 0;
    while i < sorted.len() {
        let start = sorted[i];
        let mut end = start;
        while i + 1 < sorted.len() && sorted[i + 1] == end + 1 {
            i += 1;
            end = sorted[i];
        }
        parts.push(if start == end { start.to_string() } else { format!("{start}-{end}") });
        i += 1;
    }
    parts.join(", ")
}

impl Render for Drawer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (ix, closing) = match self.state {
            State::Closed => return div().into_any_element(),
            State::Open(ix) => (ix, false),
            State::Closing(ix) => (ix, true),
        };
        probe::drawer_rendered();
        let e = &self.entries[ix];
        let width = (f32::from(window.viewport_size().width) - 80.).clamp(320., MAX_WIDTH);
        let animation = Animation::new(SLIDE).with_easing(ease_out_quint());
        let generation = self.generation;
        let shown = move |d: f32| if closing { 1. - d } else { d };

        let synopsis = plain_synopsis(&e.synopsis);
        let genres = e.genres.clone();
        let body = v_flex()
            .id("drawer-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(self.hero(e, cx))
            .child(
                v_flex()
                    .p(px(24.))
                    .gap(px(20.))
                    .child(self.user_state(e))
                    .when(!synopsis.is_empty(), |col| {
                        col.child(
                            v_flex()
                                .gap(px(8.))
                                .child(div().text_size(px(13.)).font_weight(FontWeight::BOLD).child("Synopsis"))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .line_height(px(20.))
                                        .text_color(c(TEXT_SECONDARY))
                                        .child(synopsis),
                                ),
                        )
                    })
                    .when(!genres.is_empty(), |col| {
                        col.child(h_flex().flex_wrap().gap(px(6.)).children(
                            genres.into_iter().map(|g| chip(g, c(BG_ELEVATED), c(TEXT_SECONDARY))),
                        ))
                    }),
            );

        div()
            .size_full()
            .child(
                div()
                    .id("drawer-overlay")
                    .absolute()
                    .inset_0()
                    .bg(ca(0x000000, 0.55))
                    .occlude()
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
                    .with_animation(("overlay", generation), animation.clone(), move |el, d| el.opacity(shown(d))),
            )
            .child(
                v_flex()
                    .id("drawer-panel")
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(px(width))
                    .bg(c(BG_SECONDARY))
                    .border_l_1()
                    .border_color(c(BORDER_SUBTLE))
                    .shadow_2xl()
                    .occlude()
                    .child(body)
                    .vertical_scrollbar(&self.scroll)
                    .with_animation(("panel", generation), animation, move |el, d| {
                        el.right(px(-width * (1. - shown(d))))
                    }),
            )
            .into_any_element()
    }
}
