//! Everything that can be done with one anime or a selection: the right-click menu of every list. The
//! palette offers the same actions.

use gpui::prelude::FluentBuilder as _;
use gpui::{App, Context, SharedString, Styled as _, Window};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use tora_core::db::BatchAnimeUpdatePatch;

use crate::app::keymap;
use crate::model::dates::today_iso;
use crate::model::format::plural;
use crate::model::navigation::Sheet;
use crate::model::status::Status;
use crate::store::{actions, list, nav, session};
use crate::ui::dialogs::{ask, prompt, Prompt};
use crate::ui::theme::*;
use crate::ui::widgets::icon;

/// The icon of a list status.
pub fn status_icon(status: Status) -> &'static str {
    match status {
        Status::Current => "tv",
        Status::Repeating => "rotate-ccw",
        Status::Planning => "clock",
        Status::Completed => "circle-check",
        Status::Paused => "circle-pause",
        Status::Dropped => "circle-x",
    }
}

/// An icon in its own color, the same ones as in the palette.
fn tinted(name: &'static str) -> gpui_component::Icon {
    let color = match name {
        "play" | "panel-right-open" | "list-checks" | "arrow-right-left" | "maximize-2" | "network" | "search" => c(ACCENT),
        "plus" | "circle-check-big" | "calendar" => c(EMERALD_400),
        "folder-open" | "star" | "sticky-note" => c(AMBER_400),
        "download" => c(SKY_400),
        _ => return icon(name),
    };
    icon(name).text_color(color)
}

fn item(
    name: &'static str,
    label: impl Into<SharedString>,
    act: impl Fn(&mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    PopupMenuItem::new(label).icon(tinted(name)).on_click(move |_, window, cx| act(window, cx))
}

/// A line with what it concerns or its keys on the right: "Play next episode   Ep 5 · on disk".
fn item_with(
    name: &'static str,
    label: &'static str,
    hint: String,
    act: impl Fn(&mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    use gpui::{div, prelude::*, px};
    PopupMenuItem::element(move |_, _| {
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_between()
            .gap(px(18.))
            .child(label)
            .child(div().text_size(px(11.)).text_color(c(TEXT_MUTED)).child(hint.clone()))
    })
    .icon(tinted(name))
    .accessibility_label(label)
    .on_click(move |_, window, cx| act(window, cx))
}

fn hint(id: &str, cx: &App) -> String {
    keymap::hint(id, cx).unwrap_or_default()
}

/// The menu for `ids`: one anime, or the selection.
pub fn build(ids: Vec<i64>, menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let menu = menu.min_w(gpui::px(230.)).max_h(gpui::px(620.));
    match ids[..] {
        [] => menu,
        [id] => single(id, menu, window, cx),
        _ => several(ids, menu, window, cx),
    }
}

/// The menu of an anime that may not be on the list (yet).
pub fn build_any(id: i64, title: String, menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    if crate::store::list(cx).get(id).is_some() {
        return build(vec![id], menu, window, cx);
    }
    let add = |status: Status, label: &'static str| {
        PopupMenuItem::new(label)
            .icon(icon(status_icon(status)).text_color(status_color(status.id())))
            .on_click(move |_, _, cx| list::add(id, status, cx))
    };
    let tracker = session(cx).tracker_name();
    let copied = title.clone();
    menu.min_w(gpui::px(230.))
        .label(title)
        .item(add(Status::Planning, "Add to Plan to Watch"))
        .item(add(Status::Current, "Add to Watching"))
        .item(add(Status::Completed, "Add as Completed"))
        .separator()
        .item(item("maximize-2", "Open Page", move |_, cx| nav::open_sheet(Sheet::Anime(id), cx)))
        .item(item("network", "View Saga", move |_, cx| nav::open_sheet(Sheet::Saga(id), cx)))
        .item(item("external-link", format!("Open on {tracker}"), move |_, cx| actions::open_page(id, cx)))
        .item(item("copy", "Copy Title", move |_, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(copied.clone()))
        }))
}

/// The menu of anime found on the tracker, on the list or not. `aside`: "Not interested" is offered, or
/// taking it back.
pub fn build_mixed(
    ids: Vec<(i64, String)>,
    aside: Option<(bool, std::rc::Rc<dyn Fn(&mut App)>)>,
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let list = crate::store::list(cx);
    let (known, new): (Vec<_>, Vec<_>) = ids.into_iter().partition(|(id, _)| list.get(*id).is_some());
    let known: Vec<i64> = known.into_iter().map(|(id, _)| id).collect();
    let n = new.len();
    let put = aside.map(|(aside, act)| {
        let label = match (aside, n) {
            (true, 1) => "Not Interested".to_string(),
            (true, _) => format!("Not Interested ({n})"),
            (false, 1) => "Bring Back".into(),
            (false, _) => format!("Bring Back ({n})"),
        };
        item(if aside { "eye-off" } else { "eye" }, label, move |_, cx| act(cx))
    });
    if new.is_empty() {
        return build(known, menu, window, cx);
    }
    if let (1, true) = (n, known.is_empty()) {
        let (id, title) = new.into_iter().next().unwrap_or_default();
        let menu = build_any(id, title, menu, window, cx);
        return match put {
            Some(put) => menu.separator().item(put),
            None => menu,
        };
    }
    let new: Vec<i64> = new.into_iter().map(|(id, _)| id).collect();
    let add = |status: Status, label: String| {
        let new = new.clone();
        PopupMenuItem::new(label)
            .icon(icon(status_icon(status)).text_color(status_color(status.id())))
            .on_click(move |_, _, cx| list::add_many(new.clone(), status, cx))
    };
    let mut menu = menu
        .min_w(gpui::px(250.))
        .label(format!("{} anime · {} on your list", n + known.len(), known.len()))
        .item(add(Status::Current, format!("Add {n} to Watching")))
        .item(add(Status::Planning, format!("Add {n} to Plan to Watch")));
    if let Some(put) = put {
        menu = menu.item(put);
    }
    if !known.is_empty() {
        let label = format!("{} on your list", known.len());
        menu = menu.separator().submenu_with_icon(Some(tinted("list-checks")), label, window, cx, move |menu, window, cx| {
            build(known.clone(), menu, window, cx)
        });
    }
    menu
}

fn single(id: i64, menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let Some(a) = crate::store::list(cx).get(id).cloned() else { return menu };
    let next = actions::next_episode(id, cx).unwrap_or(1);
    let on_disk = a.available_episodes.contains(&next);
    let last = a.available_episodes.iter().max().copied();
    let tracker = session(cx).tracker_name();
    let quick = session(cx).settings.open_anime_with == "quick_edit";
    let details_key = if quick { "open" } else { "open_other" };
    let finished = a.episodes.is_some_and(|total| a.user_progress >= total);
    let (library, torrents) = (crate::store::prefs(cx).library, crate::store::prefs(cx).torrents);
    let mut menu = menu.label(actions::title(id, cx));
    if library {
        menu = menu.item(
            item_with(
                "play",
                "Play Next Episode",
                format!("Ep {next} · {}", if on_disk { "on disk" } else { "not on disk" }),
                move |_, cx| actions::play_episode(id, next, cx),
            )
            .disabled(!on_disk && a.local_episode_count == 0),
        );
    }
    let mut menu = menu
        .when_some(last.filter(|last| *last != next), |menu, last| {
            menu.item(item_with("skip-forward", "Play Last Episode", format!("Ep {last}"), move |_, cx| {
                actions::play_episode(id, last, cx)
            }))
        })
        .item(
            item_with("plus", "Watched One More", hint("plus_one", cx), move |_, cx| list::step(id, 1, cx))
                .disabled(finished),
        )
        .item(
            item_with("minus", "One Episode Back", hint("minus_one", cx), move |_, cx| list::step(id, -1, cx))
                .disabled(a.user_progress == 0),
        );
    if a.user_status == Status::Completed.id() {
        menu = menu.item(
            PopupMenuItem::new("Start Rewatch")
                .icon(icon(status_icon(Status::Repeating)).text_color(status_color(Status::Repeating.id())))
                .on_click(move |_, _, cx| list::set_status(vec![id], Status::Repeating.id(), cx)),
        );
    }
    menu = edits(vec![id], menu.separator(), window, cx);
    menu.separator()
        .item(item("maximize-2", "Open Page", move |_, cx| nav::open_sheet(Sheet::Anime(id), cx)))
        .item(item_with("panel-right-open", "Details and Editing", hint(details_key, cx), move |_, cx| {
            nav::open_drawer(id, cx)
        }))
        .item(item("network", "View Saga", move |_, cx| nav::open_sheet(Sheet::Saga(id), cx)))
        .when(torrents, |menu| {
            menu.item(item("download", "Search Torrents", move |_, cx| nav::search_torrents(id, cx)))
        })
        .when(library, |menu| {
            let show = item("folder-open", actions::OPEN_FOLDER, move |_, cx| actions::open_folder(id, cx));
            menu.item(show.disabled(!actions::has_folder(&a, cx)))
        })
        .item(item("external-link", format!("Open on {tracker}"), move |_, cx| actions::open_page(id, cx)))
        .item(item("copy", "Copy Title", move |_, cx| actions::copy_titles(&[id], cx)))
        .separator()
        .item(delete_item(vec![id]))
}

fn several(ids: Vec<i64>, menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let step = |delta: i32| {
        let ids = ids.clone();
        move |_: &mut Window, cx: &mut App| {
            let label = if delta > 0 { "one more episode" } else { "one episode back" };
            list::batch(BatchAnimeUpdatePatch { progress_delta: Some(delta), ..list::patch(ids.clone()) }, label, cx)
        }
    };
    let all = ids.clone();
    let menu = menu
        .label(list::selection_summary(&ids, cx))
        .item(item("plus", "Watched One More", step(1)))
        .item(item("minus", "One Episode Back", step(-1)))
        .item(item("circle-check-big", "Watched All Episodes", move |_, cx| {
            let patch = BatchAnimeUpdatePatch {
                user_status: Some(Status::Completed.id().into()),
                mark_completed_progress: Some(true),
                ..list::patch(all.clone())
            };
            list::batch(patch, "completed", cx)
        }));
    let copied = ids.clone();
    edits(ids.clone(), menu.separator(), window, cx)
        .separator()
        .item(item("copy", "Copy Titles", move |_, cx| actions::copy_titles(&copied, cx)))
        .separator()
        .item(delete_item(ids))
}

fn delete_item(ids: Vec<i64>) -> PopupMenuItem {
    item("trash", "Delete from List…", move |window, cx| confirm_delete(ids.clone(), window, cx)).danger()
}

pub fn confirm_delete(ids: Vec<i64>, window: &mut Window, cx: &mut App) {
    if ids.is_empty() {
        return;
    }
    let what = if let [id] = ids[..] { actions::title(id, cx) } else { format!("{} anime", ids.len()) };
    let where_ = match session(cx).tracker_name().as_str() {
        tracker if session(cx).signed_in() => format!("your list here and on {tracker}"),
        _ => "your list".to_string(),
    };
    ask(
        format!("Delete {what}?"),
        format!("This removes the progress, score, dates and notes from {where_}. Files on this computer stay."),
        "Delete",
        true,
        move |cx| list::delete(ids.clone(), cx),
        window,
        cx,
    );
}

/// What applies to one anime or many: status, lists, score, dates, notes.
fn edits(ids: Vec<i64>, menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let to = ids.clone();
    let scored = ids.clone();
    let mut menu = menu
        .submenu_with_icon(Some(tinted("arrow-right-left")), "Move to", window, cx, move |menu, _, cx| {
            statuses(&to, menu, cx)
        })
        .submenu_with_icon(Some(tinted("star")), "Score", window, cx, move |menu, _, cx| scores(&scored, menu, cx));
    if session(cx).supports(tora_core::trackers::TrackerFeature::CustomLists) {
        let listed = ids.clone();
        menu = menu.submenu_with_icon(Some(tinted("list-checks")), "Custom Lists", window, cx, move |menu, _, cx| {
            custom_lists(&listed, menu, cx)
        });
    }
    let (progress, started, completed, notes) = (ids.clone(), ids.clone(), ids.clone(), ids);
    menu.submenu_with_icon(Some(tinted("calendar")), "Dates", window, cx, move |menu, _, _| {
        let (from, to) = (started.clone(), completed.clone());
        let (from_today, to_today) = (started.clone(), completed.clone());
        menu.item(PopupMenuItem::new("Started Today").on_click(move |_, _, cx| {
            set_date(&from_today, Date::Started, today_iso(), cx)
        }))
        .item(PopupMenuItem::new("Started on…").on_click(move |_, window, cx| ask_date(from.clone(), Date::Started, window, cx)))
        .separator()
        .item(PopupMenuItem::new("Completed Today").on_click(move |_, _, cx| {
            set_date(&to_today, Date::Completed, today_iso(), cx)
        }))
        .item(PopupMenuItem::new("Completed on…").on_click(move |_, window, cx| {
            ask_date(to.clone(), Date::Completed, window, cx)
        }))
    })
    .item(item("list-ordered", "Set Episode…", move |window, cx| ask_progress(progress.clone(), window, cx)))
    .item(item("sticky-note", "Notes…", move |window, cx| ask_notes(notes.clone(), window, cx)))
}

fn statuses(ids: &[i64], mut menu: PopupMenu, cx: &App) -> PopupMenu {
    let l = crate::store::list(cx);
    for status in Status::ALL {
        let all_there = ids.iter().filter_map(|id| l.get(*id)).all(|a| a.user_status == status.id());
        let ids = ids.to_vec();
        menu = menu.item(
            PopupMenuItem::new(status.label())
                .icon(icon(status_icon(status)).text_color(status_color(status.id())))
                .disabled(all_there)
                .on_click(move |_, _, cx| list::set_status(ids.clone(), status.id(), cx)),
        );
    }
    menu
}

pub fn scores(ids: &[i64], mut menu: PopupMenu, cx: &App) -> PopupMenu {
    let format = session(cx).score_format;
    let l = crate::store::list(cx);
    let mut current = ids.iter().filter_map(|id| l.get(*id)).map(|a| a.user_score);
    let first = current.next().unwrap_or(0.);
    let shared = current.all(|s| s == first).then_some(first);
    let picked = shared.filter(|s| *s > 0.).map(|s| format.value(s));
    for value in format.choices() {
        let ids = ids.to_vec();
        menu = menu.item(
            PopupMenuItem::new(format!("{}{}", format.value_label(value), format.scale().suffix))
                .checked(picked == Some(value))
                .on_click(move |_, _, cx| list::set_score(ids.clone(), format.stored(value), cx)),
        );
    }
    let (other, clear) = (ids.to_vec(), ids.to_vec());
    menu = menu.separator();
    if format.scale().numeric {
        menu = menu.item(PopupMenuItem::new("Other…").on_click(move |_, window, cx| ask_score(other.clone(), window, cx)));
    }
    menu.item(
        PopupMenuItem::new("No Score")
            .disabled(shared == Some(0.))
            .on_click(move |_, _, cx| list::set_score(clear.clone(), 0., cx)),
    )
}

fn custom_lists(ids: &[i64], mut menu: PopupMenu, cx: &App) -> PopupMenu {
    let l = crate::store::list(cx);
    let members: Vec<_> = ids.iter().map(|id| l.membership(*id)).collect();
    if l.list_names.is_empty() {
        menu = menu.label("No custom lists yet");
    }
    for name in l.list_names.clone() {
        let on = members.iter().all(|m| m.lists.contains(&name));
        let ids = ids.to_vec();
        menu = menu.item(
            PopupMenuItem::new(name.clone())
                .checked(on)
                .on_click(move |_, _, cx| list::toggle_list(&ids, &name, !on, cx)),
        );
    }
    let hidden = members.iter().all(|m| m.hidden);
    let ids = ids.to_vec();
    menu.separator().item(
        PopupMenuItem::new("Hide from Status Lists")
            .checked(hidden)
            .on_click(move |_, _, cx| list::set_hidden(&ids, !hidden, cx)),
    )
}

// ---------------------------------------------------------------------------------------------------
// Values that are typed

/// "Frieren" or "12 anime", for a prompt's title.
fn who(ids: &[i64], cx: &App) -> String {
    if let [id] = ids { actions::title(*id, cx) } else { format!("{} anime", ids.len()) }
}

fn ask_score(ids: Vec<i64>, window: &mut Window, cx: &mut App) {
    let format = session(cx).score_format;
    let max = format.scale().max;
    let now = ids.first().and_then(|id| crate::store::list(cx).get(*id)).map_or(0., |a| a.user_score);
    let question = Prompt {
        value: if now > 0. && ids.len() == 1 { format.value_label(format.value(now)) } else { String::new() },
        placeholder: format!("0 to {max}").into(),
        ..Prompt::new(format!("Score for {}", who(&ids, cx)), "Save")
    };
    prompt(
        question,
        move |text, _, cx| {
            let value: f64 = text.trim().replace(',', ".").parse().map_err(|_| format!("Type a number from 0 to {max}"))?;
            if !(0. ..=max).contains(&value) {
                return Err(format!("Type a number from 0 to {max}"));
            }
            list::set_score(ids.clone(), format.stored(value), cx);
            Ok(())
        },
        window,
        cx,
    );
}

fn ask_progress(ids: Vec<i64>, window: &mut Window, cx: &mut App) {
    let one = if let [id] = ids[..] { crate::store::list(cx).get(id).cloned() } else { None };
    let total = one.as_ref().and_then(|a| a.episodes);
    let question = Prompt {
        value: one.as_ref().map(|a| a.user_progress.to_string()).unwrap_or_default(),
        hint: match total {
            Some(total) => format!("Of {}.", plural(total as usize, "episode")),
            None if one.is_none() => "Anime with fewer episodes are set to their last one.".into(),
            None => String::new(),
        }
        .into(),
        ..Prompt::new(format!("Last watched episode of {}", who(&ids, cx)), "Save")
    };
    prompt(
        question,
        move |text, _, cx| {
            let episode: u32 = text.trim().parse().map_err(|_| "Type an episode number".to_string())?;
            if let Some(total) = total.filter(|total| episode > *total) {
                return Err(format!("It has {}", plural(total as usize, "episode")));
            }
            let patch = BatchAnimeUpdatePatch { user_progress: Some(episode), ..list::patch(ids.clone()) };
            list::batch(patch, &format!("episode {episode}"), cx);
            Ok(())
        },
        window,
        cx,
    );
}

fn ask_notes(ids: Vec<i64>, window: &mut Window, cx: &mut App) {
    let one = if let [id] = ids[..] { crate::store::list(cx).get(id).map(|a| a.user_notes.clone()) } else { None };
    let several = ids.len() > 1;
    let question = Prompt {
        value: one.unwrap_or_default(),
        multi_line: true,
        other: several.then_some("Add to the notes"),
        ..Prompt::new(format!("Notes for {}", who(&ids, cx)), if several { "Replace the notes" } else { "Save" })
    };
    prompt(
        question,
        move |text, append, cx| {
            if append && text.trim().is_empty() {
                return Err("There is nothing to add".into());
            }
            let patch = BatchAnimeUpdatePatch {
                user_notes: Some(text.trim().to_string()),
                notes_mode: Some(if append { "append" } else { "replace" }.into()),
                ..list::patch(ids.clone())
            };
            list::batch(patch, "notes saved", cx);
            Ok(())
        },
        window,
        cx,
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Date {
    Started,
    Completed,
}

fn set_date(ids: &[i64], which: Date, iso: String, cx: &mut App) {
    let shown = session(cx).dates().iso(&iso);
    let mut patch = list::patch(ids.to_vec());
    let label = match (which, iso.is_empty()) {
        (Date::Started, true) => "start date cleared".to_string(),
        (Date::Completed, true) => "completion date cleared".to_string(),
        (Date::Started, false) => format!("started on {shown}"),
        (Date::Completed, false) => format!("completed on {shown}"),
    };
    match which {
        Date::Started => patch.user_started_at = Some(iso),
        Date::Completed => patch.user_completed_at = Some(iso),
    }
    list::batch(patch, &label, cx);
}

fn ask_date(ids: Vec<i64>, which: Date, window: &mut Window, cx: &mut App) {
    let style = session(cx).dates();
    let now = if let [id] = ids[..] {
        crate::store::list(cx).get(id).and_then(|a| match which {
            Date::Started => a.user_started_at.clone(),
            Date::Completed => a.user_completed_at.clone(),
        })
    } else {
        None
    };
    let verb = if which == Date::Started { "Started" } else { "Completed" };
    let question = Prompt {
        value: now.map(|iso| style.iso(&iso)).unwrap_or_default(),
        placeholder: style.placeholder().into(),
        hint: "Leave it empty to clear the date.".into(),
        ..Prompt::new(format!("{verb} {} on", who(&ids, cx)), "Save")
    };
    prompt(
        question,
        move |text, _, cx| {
            let iso = style.parse_field(text).ok_or_else(|| format!("Type a date like {}", style.iso(&today_iso())))?;
            set_date(&ids, which, iso, cx);
            Ok(())
        },
        window,
        cx,
    );
}
