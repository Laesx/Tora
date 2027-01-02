//! The parts of an anime's page below its top.

use std::rc::Rc;

use gpui::{div, img, prelude::*, uniform_list, AnyElement, App, Context, Div, FontWeight, ObjectFit, SharedString, Stateful};
use gpui_component::menu::PopupMenuItem;
use tora_core::trackers::{CharacterRole, FollowingEntry, StaffRole, TrackerFeature};

use super::{Anime, AnimePage};
use crate::features::detail::related::source_chips;
use crate::features::media_card::{self, media_card};
use crate::model::anime::enum_label;
use crate::model::anime_page::{
    best_rankings, episodes_label, languages, ordered, per_row, watch_through_label, watch_throughs, Section,
};
use crate::model::dates::{local, now_unix};
use crate::model::details::relation_label;
use crate::model::format::{grouped, relative};
use crate::model::navigation::Sheet;
use crate::model::seasons::season_text;
use crate::model::status::{status_label, Status};
use crate::store::{self, nav, prefs, session};
use crate::ui::popup;
use crate::ui::scale::px;
use crate::ui::scroller;
use crate::ui::theme::*;
use crate::ui::widgets::{icon, icon_button, open_link, tag, text_button, tip};

/// Shown before "Show all"
const PREVIEW: usize = 9;
const PEOPLE: usize = 5;
const CHARACTER_H: f32 = 76.;
const ROW_GAP: f32 = 8.;
const LIST_MAX: f32 = 600.;
/// The next characters are fetched when the last loaded row is this close
const LOAD_AHEAD: usize = 4;

fn section_icon(section: Section) -> &'static str {
    match section {
        Section::Entry => "list-checks",
        Section::Info => "info",
        Section::Episodes => "tv",
        Section::Synopsis => "book-open",
        Section::Characters => "users",
        Section::Staff => "clapperboard",
        Section::Recommendations => "thumbs-up",
        Section::Following => "user-check",
        Section::History => "clock",
        Section::More => "sticky-note",
    }
}

fn quiet(text: impl Into<SharedString>) -> Div {
    div().text_size(px(12.)).text_color(c(TEXT_MUTED)).child(text.into())
}

fn picture(url: Option<&str>, w: f32) -> Div {
    div().w(px(w)).h_full().flex_none().rounded(px(6.)).bg(c(BG_ELEVATED)).when_some(url, |el, url| {
        el.child(img(SharedString::from(url.to_string())).size_full().rounded(px(6.)).object_fit(ObjectFit::Cover))
    })
}

/// Opens a tracker's page about `id`.
fn link(template: Option<String>, id: impl std::fmt::Display) -> Option<String> {
    template.filter(|t| !t.is_empty()).map(|t| t.replace("{id}", &id.to_string()).replace("{name}", &id.to_string()))
}

#[derive(Clone, Default)]
struct PeopleLinks {
    character: Option<String>,
    staff: Option<String>,
}

fn character_card(who: &CharacterRole, language: &str, links: &PeopleLinks) -> Div {
    let role = enum_label(&who.role);
    let mut actors = who.voice_actors.iter().filter(|v| v.language == language);
    let actor = actors.next();
    let others = actors.count();
    let named = |name: &str, native: &Option<String>| match native {
        Some(native) => format!("{name} ({native})"),
        None => name.to_string(),
    };
    let side = |id: SharedString, hint: String, url: Option<String>| {
        div()
            .id(id)
            .flex()
            .flex_1()
            .min_w_0()
            .gap(px(8.))
            .tooltip(tip(hint))
            .when_some(url, |el, url| {
                el.cursor_pointer().hover(|s| s.text_color(c(ACCENT))).on_click(move |_, _, cx| open_link(&url, cx))
            })
    };
    let words = |name: String, below: String| {
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .justify_between()
            .py(px(2.))
            .child(div().text_size(px(12.)).line_height(px(16.)).font_weight(FontWeight::SEMIBOLD).line_clamp(2).text_ellipsis().child(name))
            .child(div().text_size(px(10.5)).text_color(c(TEXT_MUTED)).truncate().child(below))
    };
    div()
        .flex()
        .gap(px(8.))
        .h(px(CHARACTER_H))
        .p(px(6.))
        .flex_1()
        .min_w_0()
        .rounded(px(11.))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .bg(ca(BG_PRIMARY, 0.55))
        .child(
            side(format!("character-{}", who.id).into(), named(&who.name, &who.name_native), link(links.character.clone(), who.id))
                .child(picture(who.image.as_deref(), 46.))
                .child(words(who.name.clone(), role)),
        )
        .children(actor.map(|v| {
            let below = if others > 0 { format!("{} · +{others}", v.language) } else { v.language.clone() };
            side(format!("actor-{}-{}", who.id, v.id).into(), named(&v.name, &v.name_native), link(links.staff.clone(), v.id))
                .text_color(c(TEXT_SECONDARY))
                .child(words(v.name.clone(), below).text_right())
                .child(picture(v.image.as_deref(), 46.))
        }))
}

fn staff_card(who: &StaffRole, index: usize, url: Option<String>) -> Stateful<Div> {
    div()
        .id(("staff", index))
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(56.))
        .p(px(6.))
        .rounded(px(11.))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .bg(ca(BG_PRIMARY, 0.55))
        .child(picture(who.image.as_deref(), 34.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).truncate().child(who.name.clone()))
                .child(div().text_size(px(10.5)).text_color(c(TEXT_MUTED)).truncate().child(who.role.clone())),
        )
        .tooltip(tip(format!("{}\n{}", who.name, who.role)))
        .when_some(url, |el, url| {
            el.cursor_pointer().hover(|s| s.border_color(ca(ACCENT, 0.6))).on_click(move |_, _, cx| open_link(&url, cx))
        })
}

/// Rows of equal cards.
fn grid(columns: usize, cards: Vec<AnyElement>) -> Div {
    div().grid().grid_cols(columns as u16).gap(px(ROW_GAP)).children(cards)
}

impl AnimePage {
    /// A card with its title; the title folds it.
    fn card(section: Section, aside: Vec<AnyElement>, body: Option<AnyElement>, cx: &App) -> Div {
        let open = section.open(&store::prefs(cx).sections);
        div()
            .flex()
            .flex_col()
            .rounded(px(14.))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .bg(c(BG_SECONDARY))
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(44.))
                    .pr(px(10.))
                    .child(
                        div()
                            .id(section.id())
                            .role(gpui::Role::Button)
                            .aria_label(section.title())
                            .aria_expanded(open)
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .pl(px(14.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .cursor_pointer()
                            .text_size(px(13.))
                            .font_weight(FontWeight::BOLD)
                            .hover(|s| s.text_color(c(ACCENT)))
                            .child(icon(section_icon(section)).size(px(15.)).text_color(c(ACCENT)))
                            .child(section.title())
                            .child(
                                icon(if open { "chevron-down" } else { "chevron-right" })
                                    .size(px(13.))
                                    .text_color(c(TEXT_MUTED)),
                            )
                            .on_click(move |_, _, cx| {
                                prefs::edit(cx, |p| {
                                    p.sections.insert(section.id().into(), !open);
                                })
                            }),
                    )
                    .when(open, |el| el.children(aside)),
            )
            .children(body.filter(|_| open).map(|body| div().px(px(14.)).pb(px(14.)).child(body)))
    }

    /// One section, `width` wide inside; `None` when there is nothing to show in it.
    pub(super) fn section(
        &mut self,
        section: Section,
        anime: &Anime,
        width: f32,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = section.open(&store::prefs(cx).sections);
        let supports = |feature| session(cx).supports(feature);
        let a = &anime.entry;
        let mut aside = Vec::new();
        let body = match section {
            Section::Entry | Section::Episodes | Section::More if !anime.in_list => return None,
            Section::Entry => {
                let panels = self.panels.clone();
                panels.update(cx, |p, cx| {
                    let lists = p.custom_lists(a, cx);
                    let state = p.state(a, true, window, cx);
                    div().flex().flex_col().gap(px(14.)).child(state).children(lists).into_any_element()
                })
            }
            Section::Episodes if !store::prefs(cx).library => return None,
            Section::Episodes => {
                let across = per_row(width, 42., 5.).clamp(6, 24) as u16;
                self.panels.update(cx, |p, cx| p.episodes(a, across, false, cx)).into_any_element()
            }
            Section::More => self.panels.update(cx, |p, cx| p.more(a, false, cx)).into_any_element(),
            Section::Synopsis => self.synopsis(anime, cx),
            Section::Info => self.info(anime, cx),
            Section::Characters if !supports(TrackerFeature::Characters) => return None,
            Section::Characters => {
                aside = self.characters_aside(anime, cx);
                self.characters(anime, width, cx)?
            }
            Section::Staff if !supports(TrackerFeature::Staff) => return None,
            Section::Staff => self.staff(anime, width, cx)?,
            Section::Recommendations if !supports(TrackerFeature::Recommendations) => return None,
            Section::Recommendations => self.recommendations(anime, width, cx),
            Section::Following if !supports(TrackerFeature::Following) || !session(cx).signed_in() => return None,
            Section::Following => {
                aside = vec![icon_button("refresh-following", "refresh-cw", "Refresh")
                    .on_click(cx.listener(|this, _, _, cx| this.fetch(super::Refresh::Following, cx)))
                    .into_any_element()];
                self.following(anime, cx)
            }
            Section::History => self.history(cx)?,
        };
        Some(Self::card(section, aside, open.then_some(body), cx).into_any_element())
    }

    fn synopsis(&self, anime: &Anime, cx: &mut Context<Self>) -> AnyElement {
        let text = crate::model::anime::plain_text(&anime.entry.synopsis);
        if text.is_empty() {
            return quiet("No synopsis available.").into_any_element();
        }
        let long = text.len() > 520;
        let open = self.open.synopsis || !long;
        div()
            .id("synopsis-text")
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .text_color(c(TEXT_SECONDARY))
                    .when(!open, |el| el.line_clamp(5).text_ellipsis())
                    .child(text),
            )
            .when(long, |el| {
                el.cursor_pointer()
                    .child(text_button("synopsis-more", if open { "Show less" } else { "Read more" }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open.synopsis = !this.open.synopsis;
                        cx.notify();
                    }))
            })
            .into_any_element()
    }

    fn info(&self, anime: &Anime, cx: &mut Context<Self>) -> AnyElement {
        let a = &anime.entry;
        let s = session(cx);
        let dates = s.dates();
        let links = s.descriptor().map(|t| t.links.clone());
        let studio = links.as_ref().and_then(|l| l.studio.clone());
        let meta = anime.metadata.clone().unwrap_or_default();
        let text = |t: String| div().child(t).into_any_element();
        let percent = |n: Option<u32>| n.filter(|n| *n > 0).map(|n| text(format!("{n}%")));
        let thousands = |n: Option<u32>| n.map(|n| text(grouped(n as u64)));
        let companies = |main: bool| {
            let all: Vec<_> = meta.studios.iter().filter(|x| x.is_animation_studio == main).collect();
            (!all.is_empty()).then(|| {
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(8.))
                    .children(all.into_iter().map(|x| {
                        div()
                            .id(("studio", x.id as u64))
                            .max_w_full()
                            .text_color(if main { c(ACCENT) } else { c(TEXT_SECONDARY) })
                            .child(x.name.clone())
                            .when_some(link(studio.clone(), x.id), |el, url| {
                                el.cursor_pointer().hover(|s| s.underline()).on_click(move |_, _, cx| open_link(&url, cx))
                            })
                    }))
                    .into_any_element()
            })
        };
        let season = season_text(a.season.as_deref(), a.season_year);
        let aired = a.start_date.as_deref().map(|from| {
            let to = a.end_date.as_deref().map(|to| dates.fuzzy(to));
            text(if a.episodes == Some(1) { dates.fuzzy(from) } else { format!("{} – {}", dates.fuzzy(from), to.unwrap_or("?".into())) })
        });
        let sources = source_chips(&anime.sources, cx);
        let source = if sources.is_empty() {
            a.source_material.as_deref().filter(|m| !m.is_empty()).map(|m| text(enum_label(m)))
        } else {
            Some(div().flex().flex_wrap().gap(px(5.)).children(sources).into_any_element())
        };
        let rows = [
            ("Type", Some(text(enum_label(&a.format)))),
            ("Episodes", Some(text(a.episodes.map_or("?".into(), |n| n.to_string())))),
            ("Duration", a.duration.map(|n| text(format!("{n} min")))),
            ("Status", Some(text(enum_label(&a.airing_status)))),
            ("Season", (!season.is_empty()).then(|| div().flex().child(crate::features::seasons::link(a)).into_any_element())),
            ("Aired", aired),
            ("Source", source),
            ("Studios", companies(true).or_else(|| (!a.studios.is_empty()).then(|| text(a.studios.join(", "))))),
            ("Producers", companies(false)),
            ("Average score", percent(a.average_score)),
            ("Mean score", percent(meta.mean_score)),
            ("Popularity", thousands(anime.popularity)),
            ("Favourites", thousands(meta.favourites)),
        ];
        let rows = rows.into_iter().filter_map(|(label, value)| {
            let value = div().flex_1().min_w_0().child(value?);
            Some(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(div().w(px(92.)).flex_none().text_color(c(TEXT_MUTED)).child(label))
                    .child(value),
            )
        });
        let rankings = best_rankings(&meta.rankings);
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .text_size(px(12.))
            .children(rows)
            .when(!rankings.is_empty(), |el| {
                el.child(div().h(px(1.)).my(px(4.)).bg(c(BORDER_SUBTLE))).children(rankings.into_iter().map(|r| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(11.))
                        .text_color(c(TEXT_SECONDARY))
                        .child(icon("star").size(px(11.)).text_color(c(AMBER_400)))
                        .child(r)
                }))
            })
            .into_any_element()
    }

    /// The voice actors' language and a refresh.
    fn characters_aside(&self, anime: &Anime, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(details) = &anime.details else { return Vec::new() };
        let all = languages(&details.characters);
        let mut aside = Vec::new();
        if all.len() > 1 {
            let now = self.language(&all, cx);
            aside.push(
                text_button("voice-language", now.clone())
                    .aria_label("Voice actor language")
                    .mr(px(6.))
                    .child(icon("chevron-down").size(px(12.)))
                    .on_click(move |event, window, cx| {
                        let (all, now) = (all.clone(), now.clone());
                        popup::open(event.position(), window, cx, move |mut menu, _, _| {
                            for language in &all {
                                let pick = language.clone();
                                menu = menu.item(PopupMenuItem::new(language.clone()).checked(*language == now).on_click(
                                    move |_, _, cx| prefs::edit(cx, |p| p.voice_language = pick.clone()),
                                ));
                            }
                            menu
                        })
                    })
                    .into_any_element(),
            );
        }
        aside.push(
            icon_button("refresh-details", "refresh-cw", "Refresh")
                .on_click(cx.listener(|this, _, _, cx| this.fetch(super::Refresh::Details, cx)))
                .into_any_element(),
        );
        aside
    }

    /// The chosen language, or the first there is.
    fn language(&self, all: &[String], cx: &App) -> String {
        let chosen = &store::prefs(cx).voice_language;
        all.iter().find(|l| *l == chosen).or(all.first()).cloned().unwrap_or_else(|| chosen.clone())
    }

    fn characters(&mut self, anime: &Anime, width: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(details) = &anime.details else {
            return self.loading().then(|| quiet("Loading characters…").into_any_element());
        };
        let count = details.characters.len();
        if count == 0 {
            return None;
        }
        let language = self.language(&languages(&details.characters), cx);
        let links = session(cx).descriptor().map(|t| PeopleLinks {
            character: Some(t.links.character.clone()),
            staff: Some(t.links.staff.clone()),
        });
        let links = links.unwrap_or_default();
        let columns = per_row(width, 280., ROW_GAP).min(3);
        let more = details.characters_has_more;
        let open = self.open.characters;
        let cards = if open {
            let rows = count.div_ceil(columns);
            let height = (rows as f32 * (CHARACTER_H + ROW_GAP)).min(LIST_MAX);
            let all: Rc<Vec<CharacterRole>> = Rc::new(details.characters.clone());
            let page = cx.weak_entity();
            let list = uniform_list("characters-all", rows, move |range, _, cx| {
                if more && range.end + LOAD_AHEAD >= rows {
                    let page = page.clone();
                    cx.defer(move |cx| {
                        let _ = page.update(cx, |page, cx| page.more_characters(cx));
                    });
                }
                let row = |row: usize| {
                    let from = row * columns;
                    let cards = all[from..(from + columns).min(all.len())].iter();
                    let cards: Vec<_> = cards.map(|who| character_card(who, &language, &links)).collect();
                    let missing = columns - cards.len();
                    div()
                        .w_full()
                        .h(px(CHARACTER_H + ROW_GAP))
                        .pb(px(ROW_GAP))
                        .flex()
                        .gap(px(ROW_GAP))
                        .children(cards)
                        .children((0..missing).map(|_| div().flex_1()))
                };
                range.map(row).collect::<Vec<_>>()
            })
            .h(px(height))
            .w_full();
            scroller::inner(&self.characters_scroll, list).into_any_element()
        } else {
            let shown = details.characters.iter().take(PREVIEW);
            grid(columns, shown.map(|who| character_card(who, &language, &links).into_any_element()).collect()).into_any_element()
        };
        let note = match (open, self.loading_more) {
            (_, true) => "Loading more characters…".to_string(),
            (true, _) => format!("{count}{} characters", if more { "+" } else { "" }),
            _ => String::new(),
        };
        let foot = (count > PREVIEW || more).then(|| {
            div().flex().items_center().justify_between().child(quiet(note)).child(
                text_button("characters-toggle", if open { "Show fewer" } else { "Show all" }).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.open.characters = !this.open.characters;
                        cx.notify();
                    },
                )),
            )
        });
        Some(div().flex().flex_col().gap(px(10.)).child(cards).children(foot).into_any_element())
    }

    fn staff(&self, anime: &Anime, width: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let details = anime.details.as_ref()?;
        if details.staff.is_empty() {
            return None;
        }
        let s = session(cx);
        let links = s.descriptor().map(|t| t.links.clone());
        let tracker = s.tracker_name();
        let person = links.as_ref().map(|l| l.staff.clone());
        let open = self.open.staff;
        let shown = if open { details.staff.len() } else { PREVIEW };
        let cards = details.staff.iter().take(shown).enumerate();
        let cards = cards.map(|(i, who)| staff_card(who, i, link(person.clone(), who.id)).into_any_element()).collect();
        let all = link(links.and_then(|l| l.anime_staff), anime.entry.id).filter(|_| open && details.staff_has_more);
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(grid(per_row(width, 200., ROW_GAP), cards))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(16.))
                        .children(all.map(|url| {
                            text_button("staff-page", format!("More on {tracker}")).on_click(move |_, _, cx| open_link(&url, cx))
                        }))
                        .when(details.staff.len() > PREVIEW, |el| {
                            el.child(text_button("staff-toggle", if open { "Show fewer" } else { "Show all" }).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.open.staff = !this.open.staff;
                                    cx.notify();
                                }),
                            ))
                        }),
                )
                .into_any_element(),
        )
    }

    fn recommendations(&self, anime: &Anime, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let fetched = anime.details.as_ref().filter(|d| d.recommendations_fetched || !d.recommendations.is_empty());
        let Some(details) = fetched else {
            return quiet(if self.loading() { "Loading recommendations…" } else { "No recommendations to show." }).into_any_element();
        };
        let cards: Vec<_> = details
            .recommendations
            .iter()
            .filter(|r| r.media.media_type == "ANIME")
            .map(|r| {
                let label = if r.rating > 0 { format!("Recommended by {}", r.rating) } else { "Recommended".into() };
                media_card(&r.media, label, cx).into_any_element()
            })
            .collect();
        if cards.is_empty() {
            return quiet("No recommendations yet.").into_any_element();
        }
        grid(per_row(width, media_card::MIN_WIDTH, ROW_GAP), cards).into_any_element()
    }

    fn following(&self, anime: &Anime, cx: &mut Context<Self>) -> AnyElement {
        let Some(page) = &anime.following else {
            return quiet(if self.loading() { "Loading…" } else { "Couldn't load the people you follow." }).into_any_element();
        };
        if page.entries.is_empty() {
            return quiet("Nobody you follow has this on their list.").into_any_element();
        }
        let pins = store::prefs(cx).pinned_users.clone();
        let all = ordered(&page.entries, &pins);
        let open = self.open.following;
        let hidden = all.len().saturating_sub(PEOPLE);
        let shown: Vec<_> = all.into_iter().take(if open { usize::MAX } else { PEOPLE }).collect();
        let rows: Vec<_> = shown.into_iter().map(|e| self.person(e, anime, pins.contains(&e.user_id), cx)).collect();
        let id = anime.entry.id;
        let s = session(cx);
        let more = page.has_more && open;
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .children(rows)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .pt(px(6.))
                    .when(hidden > 0, |el| {
                        let label = if open { "Show fewer".to_string() } else { format!("Show {hidden} more") };
                        el.child(text_button("following-toggle", label).on_click(cx.listener(|this, _, _, cx| {
                            this.open.following = !this.open.following;
                            cx.notify();
                        })))
                    })
                    .when(more, |el| {
                        el.child(
                            text_button("following-page", format!("More on {}", s.tracker_name()))
                                .on_click(move |_, _, cx| store::actions::open_page(id, cx)),
                        )
                    }),
            )
            .into_any_element()
    }

    fn person(&self, e: &FollowingEntry, anime: &Anime, pinned: bool, cx: &mut Context<Self>) -> Div {
        let s = session(cx);
        let format = s.score_format;
        let url = link(s.descriptor().map(|t| t.links.user.clone()), &e.user_name);
        let user = e.user_id;
        let (badge, fg) = status_badge(&e.status);
        let progress = (e.status != Status::Completed.id() || e.repeat > 0)
            .then(|| format!("{}/{}", e.progress, anime.entry.episodes.map_or("?".into(), |n| n.to_string())));
        let noted = self.open.notes.contains(&user);
        let notes = e.notes.clone().filter(|n| !n.trim().is_empty());
        let group = SharedString::from(format!("person-{user}"));
        let row = div()
            .id(("person", user as u64))
            .group(group.clone())
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(5.))
            .py(px(5.))
            .rounded(px(8.))
            .hover(|s| s.bg(ca(BG_TERTIARY, 0.5)))
            .child(div().size(px(32.)).flex_none().rounded_full().bg(c(BG_ELEVATED)).when_some(e.avatar.clone(), |el, url| {
                el.child(img(SharedString::from(url)).size_full().rounded_full().object_fit(ObjectFit::Cover))
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .id(("person-name", user as u64))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(div().truncate().child(e.user_name.clone()))
                            .when(pinned, |el| el.child(icon("pin").size(px(11.)).text_color(c(ACCENT))))
                            .when_some(url, |el, url| {
                                el.cursor_pointer().hover(|s| s.text_color(c(ACCENT))).on_click(move |_, _, cx| open_link(&url, cx))
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(10.5))
                            .text_color(c(TEXT_MUTED))
                            .child(tag(status_label(&e.status).to_string(), fg).bg(badge).text_size(px(10.5)))
                            .children(progress.map(|p| div().flex_none().text_color(c(TEXT_SECONDARY)).child(p)))
                            .children(e.updated_at.map(|at| div().truncate().child(relative(at, now_unix(), true)))),
                    ),
            )
            .when(e.score > 0., |el| {
                el.child(
                    div()
                        .flex_none()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(AMBER_400))
                        .child(format.label(e.score)),
                )
            })
            .child(
                icon_button(("pin-person", user as u64), if pinned { "pin-off" } else { "pin" }, if pinned { "Unpin" } else { "Pin" })
                    .size(px(22.))
                    .invisible()
                    .group_hover(group, |s| s.visible())
                    .on_click(move |_, _, cx| {
                        prefs::edit(cx, |p| {
                            if pinned { p.pinned_users.retain(|id| *id != user) } else { p.pinned_users.push(user) }
                        })
                    }),
            )
            .when(notes.is_some(), |el| {
                el.child(
                    icon_button(("person-notes", user as u64), "sticky-note", if noted { "Hide notes" } else { "Show notes" })
                        .size(px(22.))
                        .when(noted, |el| el.text_color(c(ACCENT)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.open.notes.remove(&user) {
                                this.open.notes.insert(user);
                            }
                            cx.notify();
                        })),
                )
            });
        div().child(row).children(notes.filter(|_| noted).map(|text| {
            div().pl(px(45.)).pr(px(8.)).pb(px(8.)).text_size(px(11.5)).text_color(c(TEXT_SECONDARY)).child(text)
        }))
    }

    fn history(&self, cx: &App) -> Option<AnyElement> {
        let passes = watch_throughs(&self.watched);
        if passes.is_empty() {
            return None;
        }
        let dates = session(cx).dates();
        let day = |at: i64| dates.fuzzy(&local(at).date().to_string());
        let rows = passes.iter().enumerate().rev().map(|(i, pass)| {
            let (first, last) = (day(pass[0].timestamp_unix), day(pass[pass.len() - 1].timestamp_unix));
            let when = if first == last { first } else { format!("{first} – {last}") };
            div()
                .text_size(px(12.))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(px(8.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(watch_through_label(i)))
                        .child(div().text_size(px(11.)).text_color(c(TEXT_MUTED)).child(when)),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(c(TEXT_SECONDARY))
                        .truncate()
                        .child(episodes_label(pass.iter().map(|e| e.episode))),
                )
        });
        let rows: Vec<_> = rows.collect();
        let open = self.anime(cx).map(|a| (a.entry.id, session(cx).titles().title(&a.entry).to_string()));
        let open = open.map(|(id, title)| {
            text_button("open-history", "Open in History")
                .on_click(move |_, _, cx| crate::features::history::open_anime(id, title.clone(), cx))
        });
        Some(div().flex().flex_col().gap(px(9.)).children(rows).child(div().flex().children(open)).into_any_element())
    }

    /// Related anime in one row across the page; the rest behind "+N more".
    pub(super) fn related(&self, anime: &Anime, width: f32, cx: &mut Context<Self>) -> Option<Div> {
        if anime.related.is_empty() {
            return None;
        }
        let columns = per_row(width, media_card::MIN_WIDTH, media_card::GAP);
        let over = anime.related.len() > columns;
        let open = self.open.related;
        let shown = if over && !open { columns - 1 } else { anime.related.len() };
        let id = anime.entry.id;
        let mut cards: Vec<AnyElement> = anime.related[..shown.max(1).min(anime.related.len())]
            .iter()
            .map(|r| media_card(r, relation_label(&r.relation_type), cx).into_any_element())
            .collect();
        let hidden = anime.related.len() - cards.len();
        if over {
            let label = if open { "Show fewer".to_string() } else { format!("+{hidden} more") };
            cards.push(
                div()
                    .id("related-more")
                    .role(gpui::Role::Button)
                    .aria_label(label.clone())
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(14.))
                    .h(px(media_card::HEIGHT))
                    .rounded(px(11.))
                    .border_1()
                    .border_dashed()
                    .border_color(c(BORDER_SUBTLE))
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(TEXT_SECONDARY))
                    .cursor_pointer()
                    .hover(|s| s.border_color(c(ACCENT)).text_color(c(ACCENT)))
                    .child(label)
                    .child(text_button("view-saga", "View saga").on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        nav::open_sheet(Sheet::Saga(id), cx)
                    }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open.related = !this.open.related;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        Some(grid(columns, cards))
    }
}

