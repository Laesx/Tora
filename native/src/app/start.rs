//! Starting the engine, and the pages shown instead of the app: the first run and problems.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::channel::mpsc::unbounded;
use gpui::{div, prelude::*, App, ClipboardItem, Context, FontWeight, Global, PathPromptOptions, Window};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, Icon};
use tora_core::app::{AppCore, CoreConfig};

use super::identity::{self, Dirs};
use super::import;
use super::tray;
use super::window::{self, set_stage, Stage};
use crate::model::format::plural;
use crate::store::{self, nav, session, Tone};
use crate::ui::scale::px;
use crate::ui::theme::*;
use crate::ui::widgets::{icon, mark};

/// What starting needs, before there are stores.
#[derive(Clone)]
pub struct Launch {
    pub dirs: Dirs,
    pub runtime: tokio::runtime::Handle,
    /// Started with the computer: the settings say whether a window opens
    pub quiet: bool,
}

impl Global for Launch {}

/// Starts the engine and shows the app, or the welcome page when there is no library yet.
pub fn begin(cx: &mut App) {
    let launch = cx.global::<Launch>().clone();
    if !launch.dirs.has_library() {
        return set_stage(Stage::Welcome, cx);
    }
    set_stage(Stage::Opening, cx);
    let (tx, rx) = unbounded();
    let config = CoreConfig { data_dir: launch.dirs.data.clone(), log_dir: launch.dirs.logs.clone() };
    let handle = launch.runtime.clone();
    // Opening the database may migrate it
    let started = launch.runtime.spawn_blocking(move || {
        let events = Arc::new(move |event| {
            let _ = tx.unbounded_send(event);
        });
        let core = AppCore::start_with_source(config, handle, events, tora_core::detection::source::for_this_system())?;
        // Known before anything shows: the theme, and whether a window opens at all
        let settings = core.db.get_settings().map_err(|e| e.to_string())?;
        Ok((core, settings))
    });
    cx.spawn(async move |cx| {
        let started = started.await.unwrap_or_else(|e| Err(format!("It stopped unexpectedly: {e}")));
        cx.update(|cx| match started {
            Ok((core, settings)) => {
                store::init(core, rx, cx);
                session::set_settings(settings.clone(), cx);
                tray::init(&settings, cx);
                restore_page(cx);
                set_stage(Stage::Running, cx);
                session::startup_scan(cx);
                if cx.global::<Launch>().quiet && !tray::starts_hidden(&settings) {
                    window::show(cx);
                }
            }
            Err(e) => {
                log::error!(target: "app", "Tora can't start: {e}");
                set_stage(Stage::Problem { title: "Tora can't open its library".into(), details: e, can_start: true }, cx);
                window::show(cx);
            }
        });
    })
    .detach();
}

/// Where Tora was closed.
fn restore_page(cx: &mut App) {
    let p = store::prefs(cx);
    if p.reopen {
        let location = p.location.clone();
        // The drawer's anime is only known once the list is loaded: the page without it
        nav::show(crate::model::navigation::Location { drawer: None, ..location }, cx);
    }
}

pub struct Welcome {
    /// What is being done; the buttons wait for it
    busy: Option<&'static str>,
    error: Option<String>,
}

impl Welcome {
    pub fn new() -> Self {
        Self { busy: None, error: None }
    }

    fn work<T: Send + 'static>(
        &mut self,
        busy: &'static str,
        work: impl FnOnce(&Path) -> Result<T, String> + Send + 'static,
        told: impl FnOnce(T) -> Option<String> + 'static,
        cx: &mut Context<Self>,
    ) {
        self.busy = Some(busy);
        self.error = None;
        cx.notify();
        let launch = cx.global::<Launch>().clone();
        let task = launch.runtime.spawn_blocking(move || work(&launch.dirs.data));
        cx.spawn(async move |this, cx| {
            let result = task.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                match result {
                    Ok(value) => {
                        let text = told(value);
                        cx.defer(move |cx| {
                            begin(cx);
                            if let Some(text) = text {
                                store::toast(cx, Tone::Success, text);
                            }
                        });
                    }
                    Err(e) => {
                        log::warn!(target: "app", "first run: {e}");
                        this.error = Some(e);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn import(&mut self, source: PathBuf, cx: &mut Context<Self>) {
        self.work(
            "Copying your library…",
            move |data| import::import(&source, data),
            |done| {
                let accounts = if done.accounts > 1 { format!(" and {}", plural(done.accounts, "account")) } else { String::new() };
                let next = if done.signed_in { "" } else { ". Sign in to sync again" };
                Some(format!("Imported {} anime{accounts}{next}", done.anime))
            },
            cx,
        );
    }

    fn choose(&mut self, files: bool, cx: &mut Context<Self>) {
        let prompt = if files { "Choose a library file (.db)" } else { "Choose a Tora data folder" };
        let options =
            PathPromptOptions { files, directories: !files, multiple: false, prompt: Some(prompt.into()) };
        let chosen = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update(cx, |this, cx| this.import(path, cx));
                }
            }
        })
        .detach();
    }
}

impl Render for Welcome {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let existing = identity::existing_tora();
        let busy = self.busy.is_some();
        let small = |text: String| div().text_size(px(13.)).text_color(c(TEXT_SECONDARY)).child(text);
        div().id("welcome").size_full().overflow_y_scroll().flex().items_center().justify_center().child(
            div()
                .w(px(520.))
                .p(px(32.))
                .flex()
                .flex_col()
                .gap(px(18.))
                .child(mark(px(72.)))
                .child(div().text_size(px(26.)).font_weight(FontWeight::BOLD).child("Welcome to Tora Preview"))
                .child(small(
                    "This is Tora's new native interface. It keeps its own library, so the Tora you use now is not \
                     changed."
                        .into(),
                ))
                .when_some(existing, |el, folder| {
                    let shown = folder.display().to_string();
                    el.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .p(px(16.))
                            .rounded(px(12.))
                            .bg(c(BG_SECONDARY))
                            .border_1()
                            .border_color(ca(ACCENT, 0.5))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child("Import your current Tora"))
                            .child(small(format!(
                                "Copies everything from {shown}: lists, history, library folders, settings and your sign-in."
                            )))
                            .child(
                                Button::new("import")
                                    .primary()
                                    .icon(icon("import"))
                                    .label("Import from Tora")
                                    .disabled(busy)
                                    .on_click(cx.listener(move |this, _, _, cx| this.import(folder.clone(), cx))),
                            ),
                    )
                })
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(8.))
                        .child(
                            Button::new("folder")
                                .icon(icon("folder-open"))
                                .label("Import a folder…")
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| this.choose(false, cx))),
                        )
                        .child(
                            Button::new("file")
                                .icon(icon("database"))
                                .label("Import a file…")
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| this.choose(true, cx))),
                        )
                        .child(Button::new("empty").ghost().label("Start empty").disabled(busy).on_click(cx.listener(
                            |this, _, _, cx| this.work("Preparing…", import::start_empty, |()| None, cx),
                        ))),
                )
                .child(small(
                    "Player detection and automatic downloads stay as they are there. Close the other Tora while you \
                     use this one, or both update your list and download."
                        .into(),
                ))
                .when_some(self.busy, |el, text| el.child(div().text_color(c(ACCENT)).child(text)))
                .when_some(self.error.clone(), |el, e| el.child(div().text_color(c(ROSE_400)).child(e))),
        )
    }
}

pub struct Problem {
    pub title: String,
    pub details: String,
    pub can_start: bool,
}

impl Render for Problem {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let details = self.details.clone();
        let logs = cx.global::<Launch>().dirs.logs.clone();
        div()
            .size_full()
            .p(px(40.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(Icon::from(icon("triangle-alert")).size(px(26.)).text_color(c(ROSE_400)))
                    .child(div().text_size(px(22.)).font_weight(FontWeight::BOLD).child(self.title.clone())),
            )
            .child(
                div()
                    .id("details")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(14.))
                    .rounded(px(10.))
                    .bg(c(BG_SECONDARY))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .text_size(px(12.))
                    .text_color(c(TEXT_SECONDARY))
                    .child(self.details.clone()),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .when(self.can_start, |el| {
                        el.child(
                            Button::new("open")
                                .primary()
                                .label("Open Tora")
                                .on_click(|_, _, cx| cx.defer(begin)),
                        )
                    })
                    .child(Button::new("copy").icon(icon("copy")).label("Copy details").on_click(
                        move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(details.clone())),
                    ))
                    .child(Button::new("logs").icon(icon("folder-open")).label("Open log folder").on_click(
                        move |_, _, cx| {
                            let logs = logs.clone();
                            // Not on the UI thread, as `open_link`
                            let open = async move {
                                if let Err(e) = tora_core::system::open_path(&logs) {
                                    log::warn!(target: "app", "log folder: {e}");
                                }
                            };
                            cx.background_executor().spawn(open).detach();
                        },
                    )),
            )
    }
}
