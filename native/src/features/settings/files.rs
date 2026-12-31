//! Every file of the library, and what each belongs to.

use std::rc::Rc;

use gpui::{div, prelude::*, px, uniform_list, App, Context, Entity, FontWeight, SharedString, Stateful, Subscription, Window};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::PopupMenuItem;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::Sizable as _;
use tora_core::db::LocalEpisodeFile;

use crate::features::pick_anime::pick_anime;
use crate::model::files::{matched_by, shown, Which};
use crate::model::format::bytes;
use crate::store::{self, actions, list, nav, toast, Store, Tone};
use crate::ui::popup;
use crate::ui::theme::*;
use crate::ui::widgets::{icon, icon_button, segmented, tag, tip};

const ROW: f32 = 46.;

pub struct Files {
    text: Entity<InputState>,
    which: Which,
    all: Rc<Vec<LocalEpisodeFile>>,
    /// Lowercase names and titles of `all`, to search in
    words: Vec<String>,
    shown: Rc<Vec<usize>>,
    loaded: bool,
    /// The list they were read with
    revision: u64,
    scroll: gpui::UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl Files {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        store::follow(&[Store::Session], cx);
        let text = cx.new(|cx| InputState::new(window, cx).placeholder("Search names, titles and groups"));
        let subscriptions = vec![
            cx.subscribe(&text, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.filter(cx);
                }
            }),
            cx.observe(&store::list_entity(cx), |this, list, cx| {
                if list.read(cx).revision != this.revision {
                    this.load(cx);
                }
            }),
        ];
        let mut files = Self {
            text,
            which: Which::All,
            all: Rc::default(),
            words: Vec::new(),
            shown: Rc::default(),
            loaded: false,
            revision: 0,
            scroll: gpui::UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        files.load(cx);
        files
    }

    pub fn load(&mut self, cx: &mut Context<Self>) {
        self.revision = store::list(cx).revision;
        let view = cx.weak_entity();
        store::run(cx, |core| async move { core.blocking(|db| db.list_local_episodes(None)).await }, move |files, cx| {
            let _ = view.update(cx, |this, cx| {
                this.loaded = true;
                match files {
                    Ok(files) => {
                        this.words = files.iter().map(crate::model::files::words).collect();
                        this.all = Rc::new(files);
                        this.filter(cx);
                    }
                    Err(e) => toast(cx, Tone::Error, format!("The files could not be read: {e}")),
                }
            });
        });
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        let text = self.text.read(cx).value().to_string();
        self.shown = Rc::new(shown(&self.all, &self.words, &text, self.which));
        cx.notify();
    }
}

/// Every file with this title belongs to the anime from now on.
fn link(title: String, anime: i64, cx: &mut App) {
    let name = title.clone();
    store::run(cx, |core| async move { core.blocking(move |db| db.bind_title_alias(&name, anime)).await }, move |linked, cx| {
        match linked {
            Ok(_) => {
                let to = actions::title(anime, cx);
                toast(cx, Tone::Success, format!("Files called “{title}” now belong to {to}"));
                // Which entries lost or got files isn't known
                list::load(cx);
            }
            Err(e) => toast(cx, Tone::Error, format!("The files could not be linked: {e}")),
        }
    });
}

fn row(i: usize, f: &LocalEpisodeFile, cx: &App) -> Stateful<gpui::Div> {
    let entry = f.matched_anime_id.and_then(|id| store::list(cx).get(id));
    let title = match entry {
        Some(a) => Some(store::session(cx).titles().title(a).to_string()),
        None => f.matched_anime_title.clone(),
    };
    let matched = f.matched_anime_id.is_some();
    let number = f.episode_number.map(|n| format!("Ep {n}")).or(f.extra_kind.clone()).unwrap_or_default();
    let mut about = Vec::new();
    about.extend(f.release_group.clone());
    about.extend(f.resolution.clone());
    about.push(bytes(f.file_size));
    let (path, play, open) = (f.file_path.clone(), f.file_path.clone(), entry.map(|a| a.id));
    let asked = f.parsed_title.clone();
    let link_it = move |window: &mut Window, cx: &mut App| {
        let title = asked.clone();
        pick_anime("Which anime is it?", move |id, _, cx| link(title.clone(), id, cx), window, cx)
    };
    let menu_link = link_it.clone();
    let (menu_path, menu_play) = (path.clone(), path.clone());
    let (name, menu_name) = (f.file_name.clone(), f.file_name.clone());
    div()
        .id(("file", i))
        .w_full()
        .h(px(ROW))
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(8.))
        .rounded(px(8.))
        .hover(|s| s.bg(c(BG_TERTIARY)))
        .child(
            div()
                .id("name")
                .flex_1()
                .min_w_0()
                .child(div().truncate().text_size(px(12.)).child(f.file_name.clone()))
                .child(div().truncate().text_size(px(10.5)).text_color(c(TEXT_MUTED)).child(about.join(" · ")))
                .tooltip(tip(path)),
        )
        .child(
            div()
                .flex_none()
                .w(px(230.))
                .flex()
                .flex_col()
                .child(match title {
                    Some(title) => div()
                        .id("anime")
                        .truncate()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title)
                        .when_some(open, |el, id| {
                            el.role(gpui::Role::Button).cursor_pointer().hover(|s| s.text_color(c(ACCENT))).on_click(move |_, _, cx| {
                                nav::close_settings(cx);
                                nav::open_drawer(id, cx)
                            })
                        }),
                    None => div().id("anime").text_size(px(12.)).text_color(c(AMBER_400)).child("Belongs to nothing"),
                })
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .text_size(px(10.5))
                        .text_color(c(TEXT_MUTED))
                        .child(if matched { number } else { format!("Read as “{}” {number}", f.parsed_title) })
                        .children(f.match_kind.as_deref().and_then(matched_by).map(|by| div().child(by))),
                ),
        )
        .child(div().flex_none().w(px(40.)).when(f.watched, |el| el.child(tag("Seen", c(TEXT_SECONDARY)))))
        .child(
            icon_button("play", "play", "Play it")
                .on_click(move |_, _, cx| actions::play_file(play.clone(), name.clone(), cx)),
        )
        .child(
            icon_button("link", "link-2", if matched { "Belongs to another anime…" } else { "Say which anime it is…" })
                .when(!matched, |el| el.text_color(c(ACCENT)))
                .on_click(move |_, window, cx| link_it(window, cx)),
        )
        .on_mouse_down(gpui::MouseButton::Right, move |event, window, cx| {
            cx.stop_propagation();
            let (path, play, name, link_it) = (menu_path.clone(), menu_play.clone(), menu_name.clone(), menu_link.clone());
            popup::open(event.position, window, cx, move |menu, _, _| {
                let (path, play, name, link_it) = (path.clone(), play.clone(), name.clone(), link_it.clone());
                menu.item(PopupMenuItem::new("Play it").icon(icon("play")).on_click(move |_, _, cx| actions::play_file(play.clone(), name.clone(), cx)))
                    .item(PopupMenuItem::new("Show it in its folder").icon(icon("folder-open")).on_click(move |_, _, cx| actions::reveal(path.clone(), cx)))
                    .item(PopupMenuItem::new("Say which anime it is…").icon(icon("link-2")).on_click(move |_, window, cx| link_it(window, cx)))
            })
        })
}

impl Render for Files {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let unknown = self.all.iter().filter(|f| f.matched_anime_id.is_none()).count();
        let which: [(Which, SharedString); 3] = [
            (Which::All, format!("All {}", self.all.len()).into()),
            (Which::Known, format!("Known {}", self.all.len() - unknown).into()),
            (Which::Unknown, format!("Unknown {unknown}").into()),
        ];
        let view = cx.entity();
        let (all, seen) = (self.all.clone(), self.shown.clone());
        let nothing = seen.is_empty();
        let text = match (self.loaded, self.all.is_empty()) {
            (false, _) => "Reading the files…",
            (_, true) => "No files yet.",
            _ if self.which == Which::Unknown && unknown == 0 => "Every file belongs to an anime.",
            _ => "No file is called that.",
        };
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.text).small().cleanable(true).aria_label("Search the files")))
                    .child(segmented("files-which", which, &self.which, move |which, cx: &mut App| {
                        view.update(cx, |this, cx| {
                            this.which = which;
                            this.filter(cx);
                        })
                    })),
            )
            .child(
                div().relative().h(px(ROW * 7.5)).map(|el| {
                    if nothing {
                        return el
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.))
                            .text_color(c(TEXT_MUTED))
                            .child(text);
                    }
                    el.child(
                        uniform_list("files", seen.len(), move |range, _, cx| {
                            range.map(|i| row(i, &all[seen[i]], cx)).collect::<Vec<_>>()
                        })
                        .track_scroll(&self.scroll)
                        .size_full(),
                    )
                    .vertical_scrollbar(&self.scroll)
                }),
            )
    }
}
