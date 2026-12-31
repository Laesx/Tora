//! The top of the details: banner, cover, titles, and what can be done right away.

use gpui::{
    div, img, linear_color_stop, linear_gradient, prelude::*, px, Context, Div, FontWeight, Hsla, ObjectFit,
    SharedString, Stateful,
};
use gpui_component::tooltip::Tooltip;
use tora_core::db::AnimeEntry;

use super::{button, Drawer};
use crate::app::keymap;
use crate::features::anime_menu;
use crate::model::anime::enum_label;
use crate::model::dates::now_unix;
use crate::model::format::countdown;
use crate::model::seasons::season_text;
use crate::store::{actions, nav, prefs, session};
use crate::ui::covers::optimized_cover_url;
use crate::ui::popup;
use crate::ui::theme::*;
use crate::ui::widgets::icon;

fn badge(text: impl Into<SharedString>, bg: Hsla, fg: Hsla) -> Div {
    div()
        .flex_none()
        .px(px(7.))
        .py(px(1.))
        .rounded(px(5.))
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .bg(bg)
        .text_color(fg)
        .child(text.into())
}

/// A round button on the banner.
fn corner(id: &'static str, name: &'static str, label: SharedString) -> Stateful<Div> {
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .flex()
        .items_center()
        .justify_center()
        .size(px(32.))
        .rounded(px(9.))
        .bg(ca(0x000000, 0.6))
        .text_color(gpui::white())
        .cursor_pointer()
        .hover(|s| s.bg(c(ACCENT)).text_color(c(ON_ACCENT)))
        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
        .child(icon(name).size(px(16.)))
}

impl Drawer {
    pub(super) fn hero(&self, a: &AnimeEntry, docked: bool, cx: &mut Context<Self>) -> Div {
        let s = session(cx);
        let titles = s.titles();
        let tracker = s.tracker_name();
        let id = a.id;
        let now = now_unix();
        let others = titles.others(a).join(" · ");
        let mut facts = vec![season_text(a.season.as_deref(), a.season_year), a.studios.join(", ")];
        facts.extend(a.episodes.map(|n| crate::model::format::plural(n as usize, "episode")));
        facts.extend(a.duration.map(|n| format!("{n} min")));
        facts.retain(|f| !f.is_empty() && f != "—");
        let banner = a.banner_image.clone().filter(|b| !b.is_empty());
        let back = banner.unwrap_or_else(|| optimized_cover_url(&a.cover_image, true));
        let next = a.next_airing_episode.zip(a.next_airing_at.filter(|at| *at > now));
        div()
            .relative()
            .h(px(206.))
            .w_full()
            .flex_none()
            .bg(c(BG_TERTIARY))
            .overflow_hidden()
            .when(!back.is_empty(), |el| {
                el.child(img(SharedString::from(back)).size_full().object_fit(ObjectFit::Cover).opacity(0.42))
            })
            .child(div().absolute().inset_0().bg(linear_gradient(
                0.,
                linear_color_stop(c(BG_SECONDARY), 0.),
                linear_color_stop(ca(BG_SECONDARY, 0.05), 1.),
            )))
            .child(
                div()
                    .absolute()
                    .top(px(12.))
                    .right(px(14.))
                    .flex()
                    .gap(px(6.))
                    .child(
                        corner(
                            "dock",
                            if docked { "panel-right-close" } else { "panel-right" },
                            keymap::with_hint(if docked { "Float over the list" } else { "Dock beside the list" }, "dock", cx),
                        )
                        .on_click(|_, _, cx| prefs::edit(cx, |p| p.drawer_docked = !p.drawer_docked)),
                    )
                    .child(corner("menu", "ellipsis", "More actions".into()).on_click(move |event, window, cx| {
                        popup::open(event.position(), window, cx, move |menu, window, cx| {
                            anime_menu::build(vec![id], menu, window, cx)
                        })
                    }))
                    .child(corner("close", "x", "Close (Esc)".into()).on_click(|_, _, cx| nav::close_drawer(cx))),
            )
            .child(
                div()
                    .absolute()
                    .bottom(px(4.))
                    .left(px(18.))
                    .right(px(18.))
                    .flex()
                    .items_end()
                    .gap(px(14.))
                    .child(
                        div()
                            .id("details-cover")
                            .role(gpui::Role::Link)
                            .aria_label(format!("Open on {tracker}"))
                            .w(px(92.))
                            .h(px(132.))
                            .flex_none()
                            .rounded(px(10.))
                            .bg(c(BG_ELEVATED))
                            .shadow_lg()
                            .cursor_pointer()
                            .tooltip(move |window, cx| Tooltip::new(format!("Open on {tracker}")).build(window, cx))
                            .on_click(move |_, _, cx| actions::open_page(id, cx))
                            .child(
                                img(SharedString::from(optimized_cover_url(&a.cover_image, true)))
                                    .size_full()
                                    .rounded(px(10.))
                                    .object_fit(ObjectFit::Cover),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .pb(px(4.))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(5.))
                                    .child(badge(enum_label(&a.format), c(ACCENT), c(ON_ACCENT)))
                                    .child(badge(enum_label(&a.airing_status), ca(BG_ELEVATED, 0.9), c(TEXT_SECONDARY)))
                                    .children(a.average_score.map(|s| badge(format!("★ {s}%"), ca(AMBER_500, 0.2), c(AMBER_400))))
                                    .children(next.map(|(ep, at)| {
                                        let text = format!("Ep {ep} in {}", countdown(at, now));
                                        badge(text, ca(EMERALD_500, 0.2), c(EMERALD_400))
                                    })),
                            )
                            .child(
                                div()
                                    .text_size(px(17.))
                                    .line_height(px(22.))
                                    .font_weight(FontWeight::BOLD)
                                    .line_clamp(2)
                                    .child(titles.title(a).to_string()),
                            )
                            .when(!others.is_empty(), |el| {
                                el.child(div().text_size(px(12.)).text_color(c(TEXT_SECONDARY)).truncate().child(others))
                            })
                            .child(div().text_size(px(12.)).text_color(c(TEXT_SECONDARY)).truncate().child(facts.join(" · "))),
                    ),
            )
    }

    pub(super) fn actions(&self, a: &AnimeEntry, cx: &mut Context<Self>) -> Div {
        let id = a.id;
        let next = actions::next_episode(id, cx).unwrap_or(1);
        let ready = a.available_episodes.contains(&next);
        let again = a.episodes.is_some_and(|total| a.user_progress >= total);
        let has_files = a.local_episode_count > 0 || a.custom_folder.is_some();
        let label = if again { "Play from the start".to_string() } else { format!("Play episode {next}") };
        let page = format!("Open on {}", session(cx).tracker_name());
        div()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .child(
                button("play-next", "play", if ready { label } else { format!("Episode {next} is not on disk") }).map(|el| {
                    if ready {
                        el.bg(c(ACCENT))
                            .border_color(c(ACCENT))
                            .text_color(c(ON_ACCENT))
                            .on_click(move |_, _, cx| actions::play_episode(id, next, cx))
                    } else {
                        el.text_color(c(TEXT_MUTED)).cursor_default()
                    }
                }),
            )
            .when(has_files, |el| {
                el.child(button("folder", "folder-open", actions::OPEN_FOLDER).on_click(move |_, _, cx| actions::open_folder(id, cx)))
            })
            .child(button("page", "external-link", page).on_click(move |_, _, cx| actions::open_page(id, cx)))
    }
}
