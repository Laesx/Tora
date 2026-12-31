//! Now Playing: the anime page with the playback in its slots, a panel to link a file no anime of the list is
//! called like, and what to watch next while nothing plays.

pub mod banner;
pub mod dashboard;
mod link;
pub mod mini;

use std::time::Duration;

use gpui::{
    div, prelude::*, px, AnyElement, AnyView, App, Context, Div, Entity, FocusHandle, Focusable, FontWeight, Hsla, Stateful, Task, Window,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::switch::Switch;
use gpui_component::Sizable as _;
use tora_core::detection::anisthesia::DetectedMediaSession;

use crate::features::anime::hero::{badge, button, Slots};
use crate::features::anime::AnimePage;
use crate::model::dates::now_unix;
use crate::model::episodes::total_label;
use crate::model::playing::{clock, title, Update};
use crate::store::{self, list, playing, prefs, session, Store};
use crate::ui::theme::*;
use crate::ui::widgets::{icon, tip};
use dashboard::Dashboard;
use link::LinkPanel;

pub struct NowPlaying {
    page: Entity<AnimePage>,
    link: Entity<LinkPanel>,
    /// The user wants another anime for the matched file
    relinking: bool,
    /// The file it was asked for
    file: Option<String>,
    dashboard: Entity<Dashboard>,
    scroll: gpui::ScrollHandle,
    focus: FocusHandle,
}

/// Draws a view again every second while a countdown runs.
#[derive(Default)]
pub struct Ticker(Option<Task<()>>);

impl Ticker {
    pub fn run<V: 'static>(&mut self, on: bool, pick: fn(&mut V) -> &mut Ticker, cx: &mut Context<V>) {
        if !on {
            self.0 = None;
        } else if self.0.is_none() {
            self.0 = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let _ = this.update(cx, |this, cx| {
                    pick(this).0 = None;
                    cx.notify();
                });
            }));
        }
    }
}

pub fn update_of(s: &DetectedMediaSession, cx: &App) -> Update {
    Update::of(s, session(cx).settings.recognition_delay_seconds, now_unix())
}

/// A badge with its icon first.
fn marked(name: &'static str, text: String, color: Hsla) -> Div {
    badge("", color).child(icon(name).size(px(12.))).child(text)
}

fn strong(id: &'static str, name: &'static str, text: String) -> Stateful<Div> {
    marked(name, text.clone(), c(ON_ACCENT))
        .bg(c(ACCENT))
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(text)
        .cursor_pointer()
        .hover(|s| s.opacity(0.9))
}

/// Where the list update stands, or the button that makes it.
pub fn update_badge(s: &DetectedMediaSession, cx: &App) -> AnyElement {
    let plain = |name: &'static str, color: Hsla, text: String, hint: &'static str| {
        let el = marked(name, text, color).id("update-state");
        el.when(!hint.is_empty(), |el| el.tooltip(tip(hint))).into_any_element()
    };
    let amber = c(AMBER_400);
    match update_of(s, cx) {
        Update::Unmatched => plain("triangle-alert", amber, "Not on your list".into(), ""),
        Update::NoEpisode => {
            plain("circle-question-mark", c(TEXT_MUTED), "No episode number".into(), "The file's name has none, so your list isn't updated")
        }
        Update::Done => plain("circle-check", c(EMERALD_400), "Progress updated".into(), ""),
        Update::Seen => plain("eye", c(TEXT_MUTED), "Already watched".into(), "Your list stays as it is"),
        Update::Ask(episode) => strong("confirm-update", "check", format!("Update to episode {episode}"))
            .on_click(|_, _, cx| {
                cx.stop_propagation();
                playing::confirm(cx)
            })
            .into_any_element(),
        Update::OnClose => plain("clock", amber, "Updates when the player closes".into(), ""),
        Update::Counting(left) => plain("clock", amber, format!("Updates in {}", clock(left)), ""),
        Update::Paused(left) => {
            plain("circle-pause", amber, format!("{} left", clock(left)), "Counts on while the player is in front")
        }
    }
}

fn badges(s: &DetectedMediaSession, cx: &App) -> Vec<AnyElement> {
    let mut all = vec![
        marked("play", s.player_name.clone(), c(ON_ACCENT)).bg(c(ACCENT)).into_any_element(),
        update_badge(s, cx),
    ];
    all.extend(s.parsed.video_resolution.clone().map(|r| badge(r, c(EMERALD_400)).into_any_element()));
    all.extend(s.parsed.release_group.clone().map(|g| badge(g, c(TEXT_SECONDARY)).into_any_element()));
    all
}

fn episode_line(episode: Option<u32>, total: Option<String>, progress: Option<u32>) -> Div {
    let episode = episode.map_or("?".to_string(), |n| n.to_string());
    div()
        .flex()
        .items_baseline()
        .gap(px(6.))
        .child(div().text_size(px(18.)).font_weight(FontWeight::BOLD).text_color(c(ACCENT)).child(format!("Episode {episode}")))
        .children(total.map(|total| {
            div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(c(TEXT_MUTED)).child(format!("/ {total}"))
        }))
        .children(progress.map(|n| {
            div().pl(px(6.)).text_size(px(12.)).text_color(c(TEXT_MUTED)).child(format!("Your progress: {n}"))
        }))
}

fn mini_button(cx: &App) -> Stateful<Div> {
    let on = prefs(cx).mini_player;
    button("mini", "picture-in-picture-2", if on { "Close small window" } else { "Small window" }, false)
        .tooltip(tip("A small window that stays over the others while something plays"))
        .on_click(|_, _, cx| mini::toggle(cx))
}

/// The playback in the hero of the anime page.
pub fn slots(cx: &App) -> Slots {
    let Some(s) = store::playing(cx).session.as_ref() else { return Slots::default() };
    let Some(a) = s.matched_anime_id.and_then(|id| list(cx).get(id)) else { return Slots::default() };
    let line = episode_line(s.parsed.episode_number, Some(total_label(a, now_unix())), Some(a.user_progress));
    let relink = button("relink", "link-2", "Change linked anime", false).on_click(|_, _, cx| {
        if let Some(view) = cx.try_global::<View>().map(|v| v.0.clone()) {
            view.update(cx, |this, cx| {
                this.relinking = !this.relinking;
                cx.notify();
            })
        }
    });
    Slots {
        badges: badges(s, cx),
        line: Some(line.into_any_element()),
        actions: Some(vec![relink.into_any_element(), mini_button(cx).into_any_element()]),
    }
}

/// What the player says, under everything.
pub fn window_title(cx: &App) -> Option<AnyElement> {
    let text = store::playing(cx).session.as_ref()?.raw_window_title.clone();
    Some(div().text_size(px(11.)).text_color(c(TEXT_MUTED)).truncate().child(text).into_any_element())
}

/// The one of the window, for the buttons in the page's slots
struct View(Entity<NowPlaying>);

impl gpui::Global for View {}

impl NowPlaying {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        store::follow(&[Store::Session, Store::List, Store::Prefs], cx);
        cx.observe_in(&store::playing_entity(cx), window, |this, _, window, cx| this.follow(window, cx)).detach();
        let this = cx.entity();
        cx.set_global(View(this.clone()));
        let page = cx.new(|cx| AnimePage::new(Some(this), window, cx));
        let mut this = Self {
            page,
            link: cx.new(|cx| LinkPanel::new(window, cx)),
            relinking: false,
            file: None,
            dashboard: cx.new(|cx| Dashboard::new(cx)),
            scroll: gpui::ScrollHandle::new(),
            focus: cx.focus_handle(),
        };
        this.follow(window, cx);
        this
    }

    pub fn page(&self) -> &Entity<AnimePage> {
        &self.page
    }

    fn matched(cx: &App) -> Option<i64> {
        let id = store::playing(cx).session.as_ref()?.matched_anime_id?;
        list(cx).get(id).map(|a| a.id)
    }

    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = store::playing(cx).session.as_ref();
        // Linked, or another file: the panel closes
        let file = s.map(|s| format!("{}\n{:?}", s.cleaned_media_title, s.matched_anime_id));
        if self.file != file {
            self.file = file;
            self.relinking = false;
            let title = s.map(|s| s.parsed.anime_title.clone()).unwrap_or_default();
            let now = s.and_then(|s| s.matched_anime_id);
            self.link.update(cx, |l, cx| l.reset(title, now, window, cx));
        }
        match Self::matched(cx) {
            Some(id) => self.page.update(cx, |p, cx| p.show(id, window, cx)),
            None => self.page.update(cx, |p, cx| p.leave(cx)),
        }
        cx.notify();
    }

    /// The panel, while it is asked for.
    pub fn link_panel(&self) -> Option<AnyView> {
        self.relinking.then(|| self.link.clone().into())
    }

    /// Esc: closes what is open. Whether there was anything.
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        let was = std::mem::take(&mut self.relinking);
        if was {
            cx.notify();
        }
        was
    }

    /// A file no anime of the list is called like.
    fn unmatched(&self, s: &DetectedMediaSession, cx: &App) -> Div {
        let name = title(s).to_string();
        let words = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(11.))
            // Room for the switch in the corner
            .child(div().flex().flex_wrap().gap(px(6.)).pr(px(170.)).children(badges(s, cx)))
            .child(div().text_size(px(24.)).line_height(px(30.)).font_weight(FontWeight::EXTRA_BOLD).child(name))
            .child(episode_line(s.parsed.episode_number, s.matched_total_episodes.map(|n| n.to_string()), None))
            .child(div().flex().flex_wrap().gap(px(8.)).pt(px(3.)).child(mini_button(cx)));
        div()
            .flex()
            .flex_col()
            .gap(px(18.))
            .px(px(24.))
            .py(px(24.))
            .child(
                div()
                    .flex()
                    .gap(px(24.))
                    .p(px(22.))
                    .rounded(px(16.))
                    .bg(c(BG_SECONDARY))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .child(
                        div()
                            .flex_none()
                            .w(px(130.))
                            .h(px(190.))
                            .rounded(px(12.))
                            .border_1()
                            .border_dashed()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(c(TEXT_MUTED))
                            .child(icon("file-question-mark").size(px(30.))),
                    )
                    .child(words),
            )
            .child(self.link.clone())
            .children(window_title(cx))
    }
}

/// Player detection, off or on.
pub fn detection_switch(cx: &App) -> Stateful<Div> {
    let on = session(cx).settings.recognition_enabled;
    let hint = if cfg!(target_os = "macos") {
        "Experimental on the Mac: sees the video files that IINA, VLC, mpv and other known players have open"
    } else {
        "Watches your video players and updates your list"
    };
    div()
        .id("detection")
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(32.))
        .px(px(11.))
        .rounded(px(10.))
        .bg(ca(BG_SECONDARY, 0.92))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .tooltip(tip(hint))
        .child(Switch::new("detection-switch").small().checked(on).on_click(|_, _, cx| playing::toggle_detection(cx)))
        .child("Player detection")
}

impl Focusable for NowPlaying {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for NowPlaying {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = div().id("now-playing").track_focus(&self.focus).relative().size_full();
        let switch = div().absolute().top(px(14.)).right(px(18.)).child(detection_switch(cx));
        let s = store::playing(cx).session.clone();
        match s {
            Some(_) if Self::matched(cx).is_some() => frame.child(self.page.clone()).child(switch),
            Some(s) => frame
                .child(
                    div()
                        .id("unmatched")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .child(self.unmatched(&s, cx)),
                )
                .vertical_scrollbar(&self.scroll)
                .child(div().absolute().top(px(38.)).right(px(40.)).child(detection_switch(cx))),
            None => frame.child(self.dashboard.clone()),
        }
    }
}
