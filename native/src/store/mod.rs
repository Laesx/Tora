//! Shared state: entities that every screen reads, fed by the engine's events and by the user's edits.
//!
//! A view reads them while it renders (`list(cx)`, `session(cx)`…) and calls [`follow`] when it is made, or it
//! isn't drawn again when they change. Edits go through the stores' methods; the engine's work runs on its own
//! threads ([`run`]).

pub mod actions;
pub mod activity;
pub mod events;
pub mod list;
pub mod nav;
pub mod playing;
pub mod prefs;
pub mod records;
pub mod session;
pub mod torrents;

use std::future::Future;
use std::sync::Arc;

use futures::channel::mpsc::UnboundedReceiver;
use gpui::{AnyWindowHandle, App, AppContext as _, Entity, Global};
use gpui_component::notification::Notification;
use gpui_component::WindowExt as _;
use tora_core::app::AppCore;
use tora_core::events::CoreEvent;

use crate::app::identity::Dirs;
use activity::Activity;
use list::ListStore;
use nav::Nav;
use playing::Playing;
use prefs::Prefs;
use records::Records;
use session::Session;
use torrents::Torrents;

pub struct Stores {
    pub core: Arc<AppCore>,
    pub list: Entity<ListStore>,
    pub session: Entity<Session>,
    pub activity: Entity<Activity>,
    pub nav: Entity<Nav>,
    pub playing: Entity<Playing>,
    pub records: Entity<Records>,
    pub torrents: Entity<Torrents>,
}

impl Global for Stores {}

/// The window that is open: toasts and dialogs go there. Apart from [`Stores`], which only exists once
/// the engine runs.
#[derive(Default)]
struct MainWindow(Option<AnyWindowHandle>);

impl Global for MainWindow {}

struct PrefsHandle(Entity<Prefs>);

impl Global for PrefsHandle {}

/// Before the first window: the preferences decide where it opens.
pub fn init_prefs(dirs: &Dirs, cx: &mut App) {
    let prefs = cx.new(|_| Prefs::load(&dirs.data));
    cx.set_global(PrefsHandle(prefs));
    cx.set_global(MainWindow::default());
}

/// Once the engine runs: the stores, their first load and the event loop.
pub fn init(core: Arc<AppCore>, events: UnboundedReceiver<CoreEvent>, cx: &mut App) {
    let stores = Stores {
        core,
        list: cx.new(|_| ListStore::default()),
        session: cx.new(|_| Session::default()),
        activity: cx.new(|_| Activity::default()),
        nav: cx.new(|_| Nav::default()),
        playing: cx.new(|_| Playing::default()),
        records: cx.new(|_| Records::default()),
        torrents: cx.new(|_| Torrents::default()),
    };
    cx.set_global(stores);
    events::listen(events, cx);
    session::load(cx);
    list::load(cx);
    playing::load(cx);
    records::load(cx);
}

pub fn ready(cx: &App) -> bool {
    cx.has_global::<Stores>()
}

pub fn core(cx: &App) -> Arc<AppCore> {
    cx.global::<Stores>().core.clone()
}

pub fn list(cx: &App) -> &ListStore {
    cx.global::<Stores>().list.read(cx)
}

pub fn list_entity(cx: &App) -> Entity<ListStore> {
    cx.global::<Stores>().list.clone()
}

pub fn session(cx: &App) -> &Session {
    cx.global::<Stores>().session.read(cx)
}

pub fn session_entity(cx: &App) -> Entity<Session> {
    cx.global::<Stores>().session.clone()
}

pub fn activity_entity(cx: &App) -> Entity<Activity> {
    cx.global::<Stores>().activity.clone()
}

pub fn nav(cx: &App) -> &Nav {
    cx.global::<Stores>().nav.read(cx)
}

pub fn playing(cx: &App) -> &Playing {
    cx.global::<Stores>().playing.read(cx)
}

pub fn playing_entity(cx: &App) -> Entity<Playing> {
    cx.global::<Stores>().playing.clone()
}

pub fn records(cx: &App) -> &Records {
    cx.global::<Stores>().records.read(cx)
}

pub fn records_entity(cx: &App) -> Entity<Records> {
    cx.global::<Stores>().records.clone()
}

pub fn torrents(cx: &App) -> &Torrents {
    cx.global::<Stores>().torrents.read(cx)
}

pub fn torrents_entity(cx: &App) -> Entity<Torrents> {
    cx.global::<Stores>().torrents.clone()
}

/// A store a view can follow.
#[derive(Clone, Copy)]
pub enum Store {
    List,
    Session,
    Nav,
    Prefs,
    Activity,
    Playing,
    Records,
    Torrents,
}

/// Redraws the view when one of the stores changes. Reading a store while rendering is not enough: a
/// cached view is only drawn again when it is notified itself.
pub fn follow<V: 'static>(stores: &[Store], cx: &mut gpui::Context<V>) {
    for store in stores {
        match store {
            Store::List => cx.observe(&list_entity(cx), |_, _, cx| cx.notify()),
            Store::Session => cx.observe(&session_entity(cx), |_, _, cx| cx.notify()),
            Store::Nav => cx.observe(&nav_entity(cx), |_, _, cx| cx.notify()),
            Store::Prefs => cx.observe(&prefs_entity(cx), |_, _, cx| cx.notify()),
            Store::Activity => cx.observe(&activity_entity(cx), |_, _, cx| cx.notify()),
            Store::Playing => cx.observe(&playing_entity(cx), |_, _, cx| cx.notify()),
            Store::Torrents => cx.observe(&torrents_entity(cx), |_, _, cx| cx.notify()),
            Store::Records => cx.observe(&records_entity(cx), |_, _, cx| cx.notify()),
        }
        .detach();
    }
}

pub fn nav_entity(cx: &App) -> Entity<Nav> {
    cx.global::<Stores>().nav.clone()
}

pub fn prefs(cx: &App) -> &Prefs {
    cx.global::<PrefsHandle>().0.read(cx)
}

pub fn prefs_entity(cx: &App) -> Entity<Prefs> {
    cx.global::<PrefsHandle>().0.clone()
}

/// Runs the engine's `work` on its threads, then `done` with the result on the main one.
pub fn run<T, Fut>(
    cx: &mut App,
    work: impl FnOnce(Arc<AppCore>) -> Fut,
    done: impl FnOnce(Result<T, String>, &mut App) + 'static,
) where
    T: Send + 'static,
    Fut: Future<Output = Result<T, String>> + Send + 'static,
{
    let core = core(cx);
    let task = core.runtime().spawn(work(core.clone()));
    cx.spawn(async move |cx| {
        let result = task.await.unwrap_or_else(|e| Err(format!("It stopped unexpectedly: {e}")));
        cx.update(|cx| done(result, cx));
    })
    .detach();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Info,
    Success,
    Error,
}

pub fn set_window(window: Option<AnyWindowHandle>, cx: &mut App) {
    cx.global_mut::<MainWindow>().0 = window;
}

pub fn main_window(cx: &App) -> Option<AnyWindowHandle> {
    cx.try_global::<MainWindow>()?.0
}

/// Runs `f` in the main window once the current update is over (a window can't be updated from within).
pub fn in_window(cx: &mut App, f: impl FnOnce(&mut gpui::Window, &mut App) + 'static) {
    let Some(window) = main_window(cx) else { return };
    cx.defer(move |cx| {
        let _ = window.update(cx, |_, window, cx| f(window, cx));
    });
}

/// A short message in the corner of the window; a new one replaces the last.
pub fn toast(cx: &mut App, tone: Tone, text: impl Into<gpui::SharedString>) {
    let text = text.into();
    push(cx, move || match tone {
        Tone::Info => Notification::info(text),
        Tone::Success => Notification::success(text),
        Tone::Error => Notification::error(crate::model::format::unreachable(&text).map_or(text, Into::into)),
    });
}

/// A message with a button ("Undo").
pub fn toast_with(
    cx: &mut App,
    text: impl Into<gpui::SharedString>,
    button: &'static str,
    act: impl Fn(&mut App) + 'static,
) {
    use gpui_component::button::{Button, ButtonVariants as _};
    use gpui_component::Sizable as _;
    let text = text.into();
    let act = std::rc::Rc::new(act);
    push(cx, move || {
        Notification::success(text)
            .action(move |_, _, cx| {
                let act = act.clone();
                Button::new("toast-action").small().ghost().label(button).on_click(cx.listener(
                    move |this, _, window, cx| {
                        act(cx);
                        this.dismiss(window, cx);
                    },
                ))
            })
            // One with a button stays for good otherwise
            .autohide(true)
    });
}

struct Toast;

fn push(cx: &mut App, build: impl FnOnce() -> Notification + 'static) {
    in_window(cx, move |window, cx| {
        window.remove_notification::<Toast>(cx);
        window.push_notification(build().id::<Toast>(), cx);
    });
}
