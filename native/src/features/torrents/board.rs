//! The releases, an anime at a time.

use gpui::{div, prelude::*, px, AnyElement, App, Context, Div, FontWeight, MouseButton, SharedString, Stateful, Window};
use gpui_component::spinner::Spinner;
use tora_core::torrents::board::{AnimeReleaseCard, BoardRelease};

use super::{feed_name, menu, show, Torrents};
use crate::app::shell::page_width;
use crate::features::nowplaying::dashboard::cover;
use crate::features::watchlist::cards::{airing_dot, Style};
use crate::model::dates::now_unix;
use crate::model::format::plural;
use crate::model::rows::PAD;
use crate::model::status::status_label;
use crate::model::torrents::{age, episode_label, lines, request, Line, Part, TorrentsPage};
use crate::store::{self, nav, torrents};
use crate::ui::scroller;
use crate::ui::theme::*;
use crate::ui::widgets::{empty, icon, tag, tip};

const CARD: f32 = 84.;
pub(super) const RELEASE: f32 = 36.;
/// In a narrow window the badges go under the name
const TALL: f32 = 54.;
const OTHERS: f32 = 32.;

/// A tick: all, none, or some of them (`None`).
fn check(on: Option<bool>) -> Div {
    div()
        .flex_none()
        .size(px(16.))
        .rounded(px(5.))
        .border_1()
        .flex()
        .items_center()
        .justify_center()
        .map(|el| match on {
            Some(false) => el.border_color(c(TEXT_MUTED)),
            _ => el.bg(c(ACCENT)).border_color(c(ACCENT)).text_color(c(ON_ACCENT)),
        })
        .when(on != Some(false), |el| el.child(icon(if on.is_some() { "check" } else { "minus" }).size(px(12.))))
}

fn badges(r: &BoardRelease, tiers: &[String]) -> Div {
    let t = &r.traits;
    let muted = || c(TEXT_SECONDARY);
    let mut all: Vec<AnyElement> = Vec::new();
    if let Some(group) = &r.group {
        let tier = r.tier.and_then(|i| tiers.get(i));
        let el = tag(group.clone(), if tier.is_some() { c(ACCENT) } else { muted() }).id("group");
        all.push(match tier {
            Some(name) => el.tooltip(tip(format!("Your priority: {name}"))).into_any_element(),
            None => el.into_any_element(),
        });
    }
    let mut add = |text: String| all.push(tag(text, muted()).into_any_element());
    if let Some(res) = t.resolution {
        add(format!("{res}p"));
    }
    if let Some(codec) = &t.codec {
        add(codec.to_uppercase());
    }
    if t.bit_depth == Some(10) {
        add("10bit".into());
    }
    if let Some(source) = &t.source {
        add(source.to_uppercase());
    }
    for audio in t.audio.iter().filter(|a| *a != "aac") {
        add(audio.to_uppercase());
    }
    if t.dual_audio {
        add("Dual audio".into());
    }
    if t.batch {
        all.push(tag("Batch", c(SKY_400)).into_any_element());
    }
    if r.remake {
        all.push(tag("Remake", c(ROSE_400)).into_any_element());
    }
    if let Some(filter) = &r.selected_by {
        all.push(tag(format!("Picked by {filter}"), c(EMERALD_400)).into_any_element());
    }
    div().flex().flex_none().items_center().gap(px(4.)).children(all)
}

/// Where the release stands, in a word.
fn state(r: &BoardRelease) -> (SharedString, gpui::Hsla, SharedString) {
    if let Some(filter) = &r.discarded_by {
        ("Hidden".into(), c(TEXT_MUTED), format!("By the filter “{filter}”").into())
    } else if r.sent {
        ("Sent".into(), c(SKY_400), "Sent to your torrent app since Tora was started".into())
    } else if r.on_disk {
        ("On disk".into(), c(EMERALD_400), "In your library".into())
    } else if r.watched {
        ("Watched".into(), c(TEXT_MUTED), "Up to your progress".into())
    } else {
        ("New".into(), c(ACCENT), "Not watched and not on disk".into())
    }
}

impl Torrents {
    pub(super) fn releases(&mut self, page: &TorrentsPage, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = store::torrents(cx);
        let Some(board) = t.board.clone() else {
            return match &t.error {
                Some(e) => empty("circle-alert", "The releases could not be read", e.clone()).into_any_element(),
                None => div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(12.))
                    .text_size(px(12.5))
                    .text_color(c(TEXT_MUTED))
                    .child(Spinner::new())
                    .child(if page.search.is_some() { "Searching…" } else { "Reading the feeds…" })
                    .into_any_element(),
            };
        };
        let focus = page.search.as_ref().and_then(|s| s.anime);
        let all = lines(&board, &t.choices, focus);
        let mut notes: Vec<AnyElement> = Vec::new();
        if !board.errors.is_empty() {
            let text = board.errors.iter().map(|e| torrents::short(e)).collect::<Vec<_>>().join(" · ");
            notes.push(note("circle-alert", c(ROSE_400), text));
        }
        if !board.unfetched.is_empty() && !board.cards.is_empty() {
            notes.push(note("info", c(TEXT_MUTED), format!("Not fetched yet: {}. Refresh gets them.", board.unfetched.join(", "))));
        }
        let body = if all.is_empty() { self.nothing(page, cx) } else { self.lines(&board, all, window, cx) };
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(notes)
            .child(div().flex_1().min_h(px(0.)).child(body))
            .into_any_element()
    }

    fn nothing(&self, page: &TorrentsPage, cx: &App) -> AnyElement {
        let t = store::torrents(cx);
        let unfetched = t.board.as_ref().is_some_and(|b| !b.unfetched.is_empty());
        let none = t.rules.as_ref().is_some_and(|r| match &page.feeds {
            Some(ids) => ids.iter().all(|id| feed_name(&r.feeds, *id).is_none()),
            None => !r.feeds.iter().any(|f| f.enabled),
        });
        let elsewhere = t.board.as_ref().is_some_and(|b| !b.cards.is_empty());
        let (title, hint, button): (String, &str, Option<Stateful<Div>>) = if let Some(search) = &page.search {
            (format!("No releases for “{}”", search.text), if elsewhere { "Some are of anime that aren't on your list, or hidden by a filter." } else { "Fewer words find more." }, None)
        } else if none {
            let add = super::action("to-feeds", "plus", "Add a feed".into(), true);
            ("No feed is on".into(), "Feeds list the newest releases of a site.", Some(add.on_click(|_, _, cx| show(|p| p.part = Part::Feeds, cx))))
        } else if unfetched && !t.loading {
            let get = super::action("first-refresh", "refresh-cw", "Refresh the feeds".into(), true);
            ("The feeds aren't fetched yet".into(), "Tora asks the sites only when you say so, or as often as the settings say.", Some(get.on_click(|_, _, cx| torrents::load(true, cx))))
        } else if t.loading {
            ("Fetching the feeds…".into(), "", None)
        } else {
            ("Nothing for your list".into(), if elsewhere { "The feeds have releases of other anime, or your filters hide them." } else { "The feeds have no releases right now." }, None)
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(14.))
            .child(empty("download", title, hint).h_auto().w_full())
            .children(button)
            .into_any_element()
    }

    fn lines(&mut self, board: &tora_core::torrents::board::TorrentBoard, all: Vec<Line>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let wide = page_width(window, cx) >= 1080.;
        let release = if wide { RELEASE } else { TALL };
        let (top, view) = (self.scroller.top(), self.scroller.view());
        let (mut y, mut seen) = (4., Vec::new());
        for (i, line) in all.iter().enumerate() {
            let h = match line {
                Line::Card(_) => CARD,
                Line::Release(..) => release,
                Line::Others(..) => OTHERS,
                Line::Nothing(_) => RELEASE,
            };
            if y + h >= top - 200. && y <= top + view + 200. {
                seen.push((i, y, h));
            }
            y += h;
        }
        let lines: Vec<_> = seen
            .into_iter()
            .map(|(i, y, h)| {
                let el = div().absolute().left(px(PAD)).right(px(PAD)).top(px(y)).h(px(h));
                match all[i] {
                    Line::Card(n) => el.child(self.card(&board.cards[n], n, cx)),
                    Line::Release(n, r) => el.child(self.release(&board.cards[n], r, (n, wide), &board.tier_labels, cx)),
                    Line::Others(n, count) => el.child(self.others(&board.cards[n], n, count, cx)),
                    Line::Nothing(_) => el.child(
                        div().pl(px(68.)).text_size(px(12.)).text_color(c(TEXT_MUTED)).child("No releases of it here"),
                    ),
                }
            })
            .collect();
        let content = div().relative().w_full().h(px(y + 28.)).children(lines);
        scroller::page("board", &self.scroller.handle, content, cx)
    }

    fn card(&self, card: &AnimeReleaseCard, n: usize, cx: &App) -> Div {
        let entry = card.anime_id.and_then(|id| store::list(cx).get(id));
        let style = Style::now(cx);
        let title = entry.map_or(card.title.clone(), |a| style.titles.title(a).to_string());
        let choices = &store::torrents(cx).choices;
        let shown: Vec<&BoardRelease> = choices.releases(card).filter(|r| !r.outside_tier || choices.on(r)).collect();
        let on = shown.iter().filter(|r| choices.on(r)).count();
        let ticked = match on {
            0 => Some(false),
            n if n == shown.len() => Some(true),
            _ => None,
        };
        let keys: Vec<String> = shown.iter().map(|r| r.key.clone()).collect();
        let mut facts = Vec::new();
        if let Some(status) = &card.status {
            facts.push(status_label(status).to_string());
        }
        if card.status.is_some() {
            facts.push(format!("Ep {}/{}", card.progress, card.episodes.map_or("?".into(), |n| n.to_string())));
        }
        if card.on_disk_count > 0 {
            facts.push(format!("{} on disk", card.on_disk_count));
        }
        if entry.is_none() {
            facts.push("Not on your list".into());
        }
        let id = entry.map(|a| a.id);
        let opens = move |el: Stateful<Div>, title: &str| match id {
            Some(id) => el
                .role(gpui::Role::Button)
                .aria_label(format!("Details of {title}"))
                .cursor_pointer()
                .on_click(move |_, _, cx| nav::open_drawer(id, cx)),
            None => el,
        };
        div()
            .size_full()
            .flex()
            .items_end()
            .gap(px(12.))
            .pb(px(8.))
            .child(opens(div().id(("card-cover", n)), &title).child(cover(&card.cover, 42., 58.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pb(px(6.))
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        opens(div().id(("card-title", n)), &title)
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(14.5))
                            .font_weight(FontWeight::BOLD)
                            .child(div().min_w_0().truncate().child(title.clone()))
                            .children(entry.and_then(|a| airing_dot(a, 7., &style))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(11.5))
                            .text_color(c(TEXT_MUTED))
                            .child(facts.join(" · "))
                            .when_some(card.fansub_override.as_ref().filter(|g| !g.is_empty()), |el, groups| {
                                el.child(
                                    div()
                                        .id(("only", n))
                                        .flex()
                                        .items_center()
                                        .gap(px(5.))
                                        .text_color(c(ACCENT))
                                        .child(icon("pin").size(px(11.)))
                                        .child(groups.join(" → "))
                                        .tooltip(tip("Only these release groups are used for this anime, in this order")),
                                )
                            }),
                    ),
            )
            .when(!keys.is_empty(), |el| {
                let text = if on > 0 { format!("{on} ticked") } else { plural(shown.len(), "release") };
                el.child(
                    div()
                        .id(("card-all", n))
                        .role(gpui::Role::CheckBox)
                        .aria_label(format!("Every release of {title}"))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(8.))
                        .mb(px(6.))
                        .px(px(10.))
                        .h(px(28.))
                        .rounded(px(8.))
                        .text_size(px(11.5))
                        .text_color(c(TEXT_SECONDARY))
                        .cursor_pointer()
                        .hover(|s| s.bg(c(BG_TERTIARY)))
                        .child(text)
                        .child(check(ticked))
                        .on_click(move |_, _, cx| {
                            let to = ticked != Some(true);
                            torrents::choose(cx, |c| c.ticked.extend(keys.iter().map(|k| (k.clone(), to))));
                        }),
                )
            })
    }

    fn others(&self, card: &AnimeReleaseCard, n: usize, count: usize, cx: &App) -> Stateful<Div> {
        let open = store::torrents(cx).choices.open.contains(&card.key);
        let key = card.key.clone();
        div()
            .id(("others", n))
            .role(gpui::Role::Button)
            .aria_label(format!("{count} other releases"))
            .aria_expanded(open)
            .size_full()
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(54.))
            .text_size(px(11.5))
            .text_color(c(TEXT_MUTED))
            .cursor_pointer()
            .hover(|s| s.text_color(c(TEXT_PRIMARY)))
            .child(icon(if open { "chevron-down" } else { "chevron-right" }).size(px(13.)))
            .child(plural(count, "other release"))
            .tooltip(tip("They don't match the rule that picked the ones above"))
            .on_click(move |_, _, cx| {
                torrents::choose(cx, |c| {
                    if !c.open.remove(&key) {
                        c.open.insert(key.clone());
                    }
                })
            })
    }

    fn release(
        &self,
        card: &AnimeReleaseCard,
        index: usize,
        (n, wide): (usize, bool),
        tiers: &[String],
        cx: &App,
    ) -> Stateful<Div> {
        let r = &card.releases[index];
        let on = store::torrents(cx).choices.on(r);
        let (word, color, why) = state(r);
        let id = SharedString::from(format!("release-{n}-{index}"));
        let group = SharedString::from(format!("r-{n}-{index}"));
        let peers = if r.peers_known {
            div()
                .flex()
                .justify_end()
                .gap(px(8.))
                .child(div().text_color(c(EMERALD_400)).child(format!("↑{}", r.seeders)))
                .child(div().text_color(c(ROSE_400)).child(format!("↓{}", r.leechers)))
        } else {
            div().flex().justify_end().child("–")
        };
        let key = r.key.clone();
        let (get, middle) = (request(r, card), request(r, card));
        let name = div().min_w_0().truncate().text_size(px(12.)).text_color(c(TEXT_SECONDARY)).child(r.title.clone());
        let trusted = r.trusted.then(|| icon("shield-check").flex_none().size(px(13.)).text_color(c(EMERALD_400)));
        let what = if wide {
            div().flex_1().min_w_0().flex().items_center().gap(px(8.)).child(badges(r, tiers)).children(trusted).child(name)
        } else {
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(name)
                .child(div().flex().items_center().gap(px(6.)).child(badges(r, tiers)).children(trusted))
        };
        let menu_of = (card.clone_head(), r.clone());
        div()
            .id(id)
            .group(group.clone())
            .role(gpui::Role::CheckBox)
            .aria_label(r.title.clone())
            .aria_selected(on)
            .size_full()
            .flex()
            .items_center()
            .gap(px(12.))
            .pl(px(12.))
            .pr(px(8.))
            .rounded(px(9.))
            .cursor_pointer()
            .when(on, |el| el.bg(ca(ACCENT, 0.09)))
            .hover(|s| s.bg(if on { ca(ACCENT, 0.15) } else { c(BG_TERTIARY) }))
            .when(r.discarded_by.is_some(), |el| el.opacity(0.55))
            .child(check(Some(on)))
            .child(
                div()
                    .flex_none()
                    .w(px(58.))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::BOLD)
                    .child(episode_label(&r.traits)),
            )
            .child(what)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .text_size(px(11.5))
                    .text_color(c(TEXT_MUTED))
                    .child(div().w(px(76.)).text_right().child(r.size_label.clone()))
                    .child(div().w(px(92.)).child(peers))
                    .child(div().w(px(44.)).text_right().child(age(r.pub_unix, now_unix()))),
            )
            .child(
                div()
                    .relative()
                    .flex_none()
                    .w(px(68.))
                    .h(px(24.))
                    .child(
                        div()
                            .id("state")
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_end()
                            .group_hover(group.clone(), |s| s.invisible())
                            .child(tag(word, color))
                            .tooltip(tip(why)),
                    )
                    .child(
                        div()
                            .id("get")
                            .role(gpui::Role::Button)
                            .aria_label("Download now")
                            .absolute()
                            .inset_0()
                            .invisible()
                            .group_hover(group, |s| s.visible())
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(5.))
                            .rounded(px(7.))
                            .bg(c(ACCENT))
                            .text_color(c(ON_ACCENT))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::BOLD)
                            .child(icon("download").size(px(12.)))
                            .child("Get")
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                torrents::download(vec![get.clone()], cx)
                            }),
                    ),
            )
            .on_click(move |_, _, cx| {
                torrents::choose(cx, |c| {
                    c.ticked.insert(key.clone(), !on);
                })
            })
            .on_mouse_down(MouseButton::Middle, move |_, _, cx| {
                cx.stop_propagation();
                torrents::download(vec![middle.clone()], cx)
            })
            .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                cx.stop_propagation();
                menu::open(event.position, menu_of.0.clone(), menu_of.1.clone(), window, cx)
            })
    }
}

/// A card without its releases, for what outlives the drawing.
trait Head {
    fn clone_head(&self) -> AnimeReleaseCard;
}

impl Head for AnimeReleaseCard {
    fn clone_head(&self) -> AnimeReleaseCard {
        AnimeReleaseCard {
            key: self.key.clone(),
            title: self.title.clone(),
            cover: self.cover.clone(),
            status: self.status.clone(),
            fansub_override: self.fansub_override.clone(),
            releases: Vec::new(),
            ..*self
        }
    }
}

fn note(name: &'static str, color: gpui::Hsla, text: String) -> AnyElement {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(PAD))
        .py(px(7.))
        .border_b_1()
        .border_color(c(BORDER_SUBTLE))
        .text_size(px(12.))
        .text_color(c(TEXT_SECONDARY))
        .child(icon(name).flex_none().size(px(14.)).text_color(color))
        .child(div().min_w_0().truncate().child(text))
        .into_any_element()
}
