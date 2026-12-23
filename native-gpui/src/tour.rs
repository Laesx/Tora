//! `--tour`: the same walk every time, fed to the window as synthetic input (`Window::dispatch_event`),
//! with the frame probe reporting each phase. Used to read frame costs without a person at the mouse,
//! and as a repeatable script for memory readings (each phase prints its start time).
//!
//! 1. startup: 5 s for the first covers;
//! 2. hover: the pointer sweeps across the first two rows of cards, 3 times (a move every 8 ms);
//! 3. scroll: wheel steps of 120 px every 16 ms (Windows timers: ~30 ms) down to the end of the list;
//! 4. drawer: opens and closes the drawer on the first 5 cards (0.9 s open, 0.5 s closed);
//! 5. idle: nothing more; the window stays as it is.

use std::time::{Duration, Instant};

use gpui::{point, px, Context, Modifiers, MouseMoveEvent, PlatformInput, ScrollDelta, ScrollEvent, Window};

use crate::probe;
use crate::watchlist::{card_row_center_y, TOOLBAR_HEIGHT};
use crate::Shell;

pub fn start(window: &mut Window, cx: &mut Context<Shell>) {
    probe::start_tour();
    let t0 = Instant::now();
    let stamp = move |phase: &str| eprintln!("[tour] {:>6.1} s  {phase}", t0.elapsed().as_secs_f64());
    cx.spawn_in(window, async move |this, cx| {
        let executor = cx.background_executor().clone();
        let pause = |ms: u64| executor.timer(Duration::from_millis(ms));
        stamp("startup (5 s for the first covers)");
        pause(5000).await;
        probe::report("startup");

        stamp("hover sweep");
        let width = cx.update(|window, _| f32::from(window.viewport_size().width)).unwrap_or(1400.);
        for _pass in 0..3 {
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

        stamp("scroll to the end");
        let Ok(scroll) = this.update(cx, |shell, cx| shell.watchlist.read(cx).scroll_handle()) else { return };
        let mut still = 0;
        let mut steps = 0;
        let mut last = px(f32::NAN);
        let started = Instant::now();
        while still < 15 && started.elapsed() < Duration::from_secs(180) {
            let event = PlatformInput::Scroll(ScrollEvent {
                position: point(px(width / 2.), px(400.)),
                delta: ScrollDelta::Pixels(point(px(0.), px(-120.))),
                ..Default::default()
            });
            let _ = cx.update(|window, cx| window.dispatch_event(event, cx));
            steps += 1;
            pause(16).await;
            let y = scroll.0.borrow().base_handle.offset().y;
            if y == last {
                still += 1;
            } else {
                still = 0;
                last = y;
            }
        }
        let (y, max) = {
            let state = scroll.0.borrow();
            (state.base_handle.offset().y, state.base_handle.max_offset().y)
        };
        eprintln!(
            "[tour]          {steps} wheel steps, scrolled {:.0} of {:.0} px",
            -f32::from(y),
            f32::from(max)
        );
        probe::report("scroll");

        stamp("drawer x5");
        for n in 0..5 {
            let _ = this.update(cx, |shell, cx| shell.open_nth(n, cx));
            pause(900).await;
            let _ = this.update(cx, |shell, cx| shell.drawer.update(cx, |d, cx| d.close(cx)));
            pause(500).await;
        }
        probe::report("drawer");
        stamp("idle (tour done)");
    })
    .detach();
}
