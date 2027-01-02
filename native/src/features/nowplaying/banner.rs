//! What plays, over every page but Now Playing.

use gpui::{div, prelude::*, App, Context, FontWeight, Window};

use super::{update_badge, update_of, Ticker};
use crate::app::keymap;
use crate::model::navigation::Tab;
use crate::model::playing::Update;
use crate::store::{self, nav, playing, Store};
use crate::ui::scale::px;
use crate::ui::theme::*;
use crate::ui::widgets::{icon, icon_button, tip};

pub const HEIGHT: f32 = 42.;

/// Whether there is something to say here.
pub fn shown(cx: &App) -> bool {
    let (nav, playing) = (store::nav(cx), store::playing(cx));
    playing.session.is_some() && !playing.hidden && (nav.tab != Tab::NowPlaying || nav.sheet.is_some())
}

pub struct Banner {
    ticker: Ticker,
}

impl Banner {
    pub fn new(cx: &mut Context<Self>) -> Self {
        store::follow(&[Store::Playing, Store::Session, Store::List], cx);
        Self { ticker: Ticker::default() }
    }
}

impl Render for Banner {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(s) = store::playing(cx).session.clone() else { return div().into_any_element() };
        let update = update_of(&s, cx);
        self.ticker.run(update.ticks() && shown(cx), |this| &mut this.ticker, cx);
        let episode = s.parsed.episode_number.map_or(String::new(), |n| format!(" · Episode {n}"));
        let what = format!("{}{episode}", playing::name(&s, cx));
        div()
            .id("banner")
            .role(gpui::Role::Button)
            .aria_label(format!("Now playing: {what}"))
            .size_full()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(16.))
            .bg(c(BG_SECONDARY))
            .border_b_1()
            .border_color(ca(ACCENT, 0.4))
            .cursor_pointer()
            .hover(|s| s.bg(c(BG_TERTIARY)))
            .tooltip(tip(keymap::with_hint("Show Now Playing", "tab_now_playing", cx)))
            .on_click(|_, _, cx| nav::open_tab(Tab::NowPlaying, cx))
            .child(icon("circle-play").size(px(17.)).text_color(c(ACCENT)))
            .child(div().min_w_0().truncate().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(what))
            .child(div().flex_none().text_size(px(11.5)).text_color(c(TEXT_MUTED)).child(s.player_name.clone()))
            .child(div().flex_1())
            .child(if update == Update::Unmatched {
                super::strong("link-banner", "link-2", "Link to an anime".into())
                    .on_click(|_, _, cx| nav::open_tab(Tab::NowPlaying, cx))
                    .into_any_element()
            } else {
                update_badge(&s, cx)
            })
            .child(icon_button("hide-banner", "x", "Hide for now").on_click(|_, _, cx| {
                cx.stop_propagation();
                playing::hide(cx)
            }))
            .into_any_element()
    }
}
