//! `--tour`: the same walk every time, fed to the window as synthetic input (`Window::dispatch_event`),
//! with the frame probe reporting each phase. Used to read frame costs without a person at the mouse,
//! and as a repeatable script for memory readings (each phase prints its start time).
//!
//! 1. startup: 3 s for the first covers;
//! 2. hover: the pointer sweeps across the first two rows of cards (a move every 8 ms);
//! 3. scroll: 90 wheel notches down All Anime, one every 50 ms;
//! 4. reflow: tab and sort changes that move every card, the last ones faster than the cards settle;
//! 5. drawer: opens and closes the drawer on the first 4 cards;
//! 6. saga, with 40 and 120 made-up anime: open, fit, zoom in and out twice by wheel, pan, change the
//!    order, close;
//! 7. idle: nothing more; the window stays as it is (`--tour-quit` closes it).

use std::time::{Duration, Instant};

use gpui::{
    point, px, Context, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, ScrollDelta,
    ScrollEvent, Window,
};

use crate::probe;
use crate::saga::SagaView;
use crate::saga_layout::Order;
use crate::watchlist::{card_row_center_y, TOOLBAR_HEIGHT};
use crate::Shell;

pub fn start(window: &mut Window, cx: &mut Context<Shell>) {
    probe::start_tour();
    let t0 = Instant::now();
    let stamp = move |phase: &str| eprintln!("[tour] {:>6.1} s  {phase}", t0.elapsed().as_secs_f64());
    cx.spawn_in(window, async move |this, cx| {
        let executor = cx.background_executor().clone();
        let pause = |ms: u64| executor.timer(Duration::from_millis(ms));
        // One notch of the wheel, as Windows sends it
        let notch = |at: gpui::Point<gpui::Pixels>, dir: f32, cx: &mut gpui::AsyncWindowContext| {
            let event = PlatformInput::Scroll(ScrollEvent {
                position: at,
                delta: ScrollDelta::Lines(point(0., 3. * dir)),
                ..Default::default()
            });
            let _ = cx.update(|window, cx| window.dispatch_event(event, cx));
        };
        stamp("startup (3 s for the first covers)");
        pause(3000).await;
        probe::report("startup");

        stamp("hover sweep");
        let width = cx.update(|window, _| f32::from(window.viewport_size().width)).unwrap_or(1400.);
        for _pass in 0..1 {
            for row in 0..2 {
                let y = TOOLBAR_HEIGHT + card_row_center_y(width, row);
                let mut x = 4.;
                while x < width - 4. {
                    let event = PlatformInput::MouseMove(MouseMoveEvent {
                        position: point(px(x), px(y)),
                        pressed_button: None,
                        modifiers: Modifiers::default(),
                    });
                    let _ = cx.update(|window, cx| window.dispatch_event(event, cx));
                    pause(8).await;
                    x += 6.;
                }
            }
        }
        probe::report("hover");

        stamp("scroll: 90 wheel notches (All Anime)");
        let Ok(scroll) = this.update(cx, |shell, cx| shell.watchlist.read(cx).scroll_handle()) else { return };
        let choose = |tab: usize, sort: usize, cx: &mut gpui::AsyncWindowContext| {
            let _ = this.update(cx, |shell, cx| shell.toolbar.update(cx, |t, cx| t.choose(tab, sort, cx)));
        };
        choose(5, 0, cx);
        pause(1500).await;
        probe::report("(settle)");
        for _ in 0..90 {
            notch(point(px(width / 2.), px(400.)), -1., cx);
            pause(50).await;
        }
        pause(600).await;
        let (y, max) = (scroll.offset().y, scroll.max_offset().y);
        eprintln!("[tour]          scrolled {:.0} of {:.0} px", -f32::from(y), f32::from(max));
        probe::report("scroll");

        stamp("reflow: tabs and sorts, one every 0.7 s, then three quick ones");
        for (tab, sort, ms) in [
            (5, 1, 700), (5, 2, 700), (5, 0, 700), (0, 0, 700), (2, 0, 700), (2, 1, 700), (5, 1, 700), (1, 1, 700),
            (5, 2, 120), (5, 1, 120), (0, 0, 900),
        ] {
            choose(tab, sort, cx);
            pause(ms).await;
        }
        probe::report("reflow");

        stamp("drawer x4");
        for n in 0..4 {
            let _ = this.update(cx, |shell, cx| shell.open_nth(n, cx));
            pause(900).await;
            let _ = this.update(cx, |shell, cx| shell.drawer.update(cx, |d, cx| d.close(cx)));
            pause(500).await;
        }
        probe::report("drawer");

        for n in [40usize, 120] {
            stamp(&format!("saga of {n}: open"));
            let saga = |cx: &mut gpui::AsyncWindowContext, f: &dyn Fn(&mut SagaView, &mut Context<SagaView>)| {
                let _ = this.update(cx, |shell, cx| shell.saga.update(cx, |s, cx| f(s, cx)));
            };
            let middle = point(px(width / 2.), px(450.));
            saga(cx, &move |s, cx| s.open_made_up(n, cx));
            pause(1800).await;
            probe::report("open");
            saga(cx, &|s, cx| s.fit(cx));
            pause(1000).await;
            probe::report("fit");
            // In and out twice, a notch every 60 ms, as a hand on the wheel does
            for round in 0..4 {
                for _ in 0..14 {
                    notch(middle, if round % 2 == 0 { 1. } else { -1. }, cx);
                    pause(60).await;
                }
            }
            pause(400).await;
            probe::report("zoom");
            saga(cx, &|s, cx| s.fit(cx));
            pause(800).await;
            probe::report("(settle)");
            for step in 0..160 {
                let t = step as f32 / 160. * std::f32::consts::TAU * 2.;
                let at = point(middle.x + px(260. * t.sin()), middle.y + px(160. * (t * 1.5).sin()));
                let event = if step == 0 {
                    PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: at, click_count: 1, ..Default::default() })
                } else {
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position: at,
                        pressed_button: Some(MouseButton::Left),
                        modifiers: Modifiers::default(),
                    })
                };
                let _ = cx.update(|window, cx| window.dispatch_event(event, cx));
                pause(8).await;
            }
            let up = MouseUpEvent { button: MouseButton::Left, position: middle, click_count: 1, ..Default::default() };
            let _ = cx.update(|window, cx| window.dispatch_event(PlatformInput::MouseUp(up), cx));
            probe::report("pan");
            for order in [Order::Release, Order::Story, Order::Release] {
                saga(cx, &move |s, cx| s.set_order(order, cx));
                pause(900).await;
            }
            probe::report("reorder");
            saga(cx, &|s, cx| s.close(cx));
            pause(700).await;
            probe::report("close");
        }
        stamp("idle (tour done)");
        if std::env::args().any(|a| a == "--tour-quit") {
            let _ = cx.update(|_, cx| cx.quit());
        }
    })
    .detach();
}
