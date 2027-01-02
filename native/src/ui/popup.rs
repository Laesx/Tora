//! The right-click menu: one for the window, drawn over everything by the shell.

use gpui::{
    anchored, deferred, div, prelude::*, App, Context, DismissEvent, Entity, FocusHandle, Focusable as _, Global,
    Pixels, Point, Subscription, Window,
};
use gpui_component::menu::PopupMenu;
use crate::ui::scale::px;

/// As the kit's own menus (`gpui_base::POPUP_PRIORITY`)
const POPUP_PRIORITY: usize = 100;

struct Open {
    at: Point<Pixels>,
    menu: Entity<PopupMenu>,
    /// What had the focus before
    focus: Option<FocusHandle>,
    _closed: Subscription,
}

#[derive(Default)]
pub struct PopupHost {
    open: Option<Open>,
}

struct Host(Entity<PopupHost>);

impl Global for Host {}

/// The view the shell draws last.
pub fn host(cx: &mut App) -> Entity<PopupHost> {
    let host = cx.new(|_| PopupHost::default());
    cx.set_global(Host(host.clone()));
    host
}

/// Opens a menu at `at` in place of the one that is open.
pub fn open(
    at: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
    build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
) {
    let host = cx.global::<Host>().0.clone();
    let focus = host.update(cx, |h, _| h.open.take().and_then(|o| o.focus)).or_else(|| window.focused(cx));
    let menu = PopupMenu::build(window, cx, build);
    window.focus(&menu.focus_handle(cx), cx);
    host.update(cx, |host, cx| {
        let closed = cx.subscribe_in(&menu, window, |host: &mut PopupHost, menu, _: &DismissEvent, window, cx| {
            if host.open.as_ref().is_some_and(|o| o.menu == *menu) {
                if let Some(focus) = host.open.take().and_then(|o| o.focus) {
                    // Unless the chosen item gave it to something else
                    if menu.focus_handle(cx).contains_focused(window, cx) || window.focused(cx).is_none() {
                        window.focus(&focus, cx);
                    }
                }
                cx.notify();
            }
        });
        host.open = Some(Open { at, menu, focus, _closed: closed });
        cx.notify();
    });
}

impl PopupHost {
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }
}

impl Render for PopupHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().children(self.open.as_ref().map(|open| {
            deferred(anchored().position(open.at).snap_to_window_with_margin(px(8.)).child(open.menu.clone()))
                .with_priority(POPUP_PRIORITY)
        }))
    }
}
