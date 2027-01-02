//! The performance window: memory and frames over time, above the other windows while Tora is used.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    canvas, div, fill, point, prelude::*, size, App, Bounds, Context, Div, FontWeight, Global, PathBuilder, Pixels,
    SharedString, Window, WindowBounds, WindowHandle, WindowKind, WindowOptions,
};
use gpui_component::TitleBar;

use crate::dev::probe;
use crate::model::format::bytes;
use crate::model::samples::{axis_end, Log, Sample};
use crate::store::{self, Store};
use crate::ui::scale::{dp, px};
use crate::ui::theme::*;
use crate::ui::widgets::{segmented, text_button};

const EVERY: Duration = Duration::from_millis(500);
const RANGES: [(u32, &str); 3] = [(30, "30 s"), (60, "1 min"), (300, "5 min")];
const KEEP: f32 = 300.;
const MB: f32 = 1024. * 1024.;
/// Room for the axis' numbers
const AXIS: f32 = 44.;
const CHART: f32 = 120.;

#[derive(Default)]
struct Open {
    window: Option<WindowHandle<Monitor>>,
    opening: bool,
}

impl Global for Open {}

pub struct Monitor {
    log: Log,
    range: u32,
    /// The pointer over a graph: how far along, 0 to 1
    at: Option<f32>,
    /// Where the graphs are
    plot: Rc<Cell<Bounds<Pixels>>>,
}

impl Drop for Monitor {
    fn drop(&mut self) {
        probe::watch(false);
    }
}

pub fn show(cx: &mut App) {
    let open = cx.default_global::<Open>();
    if open.opening {
        return;
    }
    if let Some(window) = open.window {
        if window.update(cx, |_, window, _| window.activate_window()).is_ok() {
            return;
        }
    }
    cx.default_global::<Open>().opening = true;
    let area = size(px(460.), px(500.));
    let mut options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, area, cx))),
        window_min_size: Some(size(px(360.), px(300.))),
        kind: if cfg!(target_os = "macos") { WindowKind::Floating } else { WindowKind::Normal },
        app_id: Some(super::identity::IDENTIFIER.into()),
        ..TitleBar::window_options()
    };
    if let Some(bar) = &mut options.titlebar {
        bar.title = Some("Tora performance".into());
    }
    let opened = cx.open_window(options, |window, cx| {
        on_top(window);
        cx.new(Monitor::new)
    });
    cx.spawn(async move |cx| {
        let opened = opened.await;
        cx.update(|cx| {
            let open = cx.default_global::<Open>();
            open.opening = false;
            match opened {
                Ok(window) => open.window = Some(window),
                Err(e) => log::warn!(target: "app", "the performance window could not be opened: {e:#}"),
            }
        });
    })
    .detach();
}

#[cfg(windows)]
fn on_top(window: &Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(RawWindowHandle::Win32(handle)) = HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        tora_core::system::keep_on_top(handle.hwnd.get());
    }
}

#[cfg(not(windows))]
fn on_top(_: &Window) {}

impl Monitor {
    fn new(cx: &mut Context<Self>) -> Self {
        store::follow(&[Store::Session, Store::Prefs], cx);
        probe::watch(true);
        let start = Instant::now();
        cx.spawn(async move |this, cx| loop {
            let memory = cx.background_executor().spawn(async { tora_core::system::memory_used() }).await;
            let added = this.update(cx, |this, cx| {
                let gaps = probe::take_gaps().iter().map(|gap| gap.as_secs_f32() * 1000.).collect();
                this.log.push(Sample { at: start.elapsed().as_secs_f32(), memory, gaps }, KEEP);
                cx.notify();
            });
            if added.is_err() {
                break;
            }
            cx.background_executor().timer(EVERY).await;
        })
        .detach();
        Self { log: Log::default(), range: RANGES[1].0, at: None, plot: Rc::default() }
    }

    /// The sample under the pointer.
    fn pointed(&self) -> Option<&Sample> {
        let range = self.range as f32;
        let at = self.log.end() - range * (1. - self.at?);
        let near = |s: &&Sample| (s.at - at).abs();
        self.log.last(range).min_by(|a, b| near(a).total_cmp(&near(b))).filter(|s| near(s) < 2.)
    }

    /// One graph: `value` of each sample, `None` leaves a gap in the line.
    fn graph(&self, id: &'static str, value: impl Fn(&Sample) -> Option<f32>, unit: &'static str, cx: &mut Context<Self>) -> impl IntoElement {
        let (range, end) = (self.range as f32, self.log.end());
        let points: Vec<Option<(f32, f32)>> =
            self.log.last(range).map(|s| value(s).map(|v| (1. - (end - s.at) / range, v))).collect();
        let top = axis_end(points.iter().flatten().map(|p| p.1).fold(0., f32::max));
        let pointed = self.pointed().map(|s| (1. - (end - s.at) / range, value(s)));
        let plot = self.plot.clone();
        let paint = move |area: Bounds<Pixels>, _: (), window: &mut Window, _: &mut App| {
            plot.set(area);
            let place = |(x, v): (f32, f32)| {
                point(area.left() + area.size.width * x, area.bottom() - area.size.height * (v / top).clamp(0., 1.))
            };
            for part in [0., 0.5, 1.] {
                let y = area.bottom() - area.size.height * part;
                window.paint_quad(fill(Bounds::new(point(area.left(), y), size(area.size.width, px(1.))), c(BORDER_SUBTLE)));
            }
            for run in points.split(Option::is_none).filter(|run| !run.is_empty()) {
                let run: Vec<_> = run.iter().flatten().copied().collect();
                if run.len() == 1 {
                    let at = place(run[0]);
                    let dot = Bounds::new(point(at.x - px(1.5), at.y - px(1.5)), size(px(3.), px(3.)));
                    window.paint_quad(fill(dot, c(ACCENT)).corner_radii(px(1.5)));
                    continue;
                }
                let mut line = PathBuilder::stroke(px(2.));
                let mut under = PathBuilder::fill();
                line.move_to(place(run[0]));
                under.move_to(point(place(run[0]).x, area.bottom()));
                for p in &run {
                    line.line_to(place(*p));
                    under.line_to(place(*p));
                }
                under.line_to(point(place(run[run.len() - 1]).x, area.bottom()));
                under.close();
                if let Ok(path) = under.build() {
                    window.paint_path(path, ca(ACCENT, 0.12));
                }
                if let Ok(path) = line.build() {
                    window.paint_path(path, c(ACCENT));
                }
            }
            if let Some((x, v)) = pointed {
                let at = area.left() + area.size.width * x;
                window.paint_quad(fill(Bounds::new(point(at, area.top()), size(px(1.), area.size.height)), c(TEXT_MUTED)));
                if let Some(v) = v {
                    let at = place((x, v));
                    let dot = Bounds::new(point(at.x - px(4.), at.y - px(4.)), size(px(8.), px(8.)));
                    window.paint_quad(fill(dot, c(ACCENT)).corner_radii(px(4.)).border_widths(px(2.)).border_color(c(BG_PRIMARY)));
                }
            }
        };
        let mark = |v: f32| div().text_size(px(11.)).line_height(px(12.)).text_color(c(TEXT_MUTED)).child(format!("{v:.0}"));
        div()
            .flex()
            .gap(px(6.))
            .child(
                div()
                    .w(px(AXIS - 6.))
                    .h(px(CHART))
                    .flex()
                    .flex_col()
                    .items_end()
                    .justify_between()
                    .child(mark(top))
                    .child(div().text_size(px(11.)).text_color(c(TEXT_MUTED)).child(unit))
                    .child(mark(0.)),
            )
            .child(
                div()
                    .id(id)
                    .flex_1()
                    .h(px(CHART))
                    .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                        let area = this.plot.get();
                        let along = dp(event.position.x - area.left()) / dp(area.size.width).max(1.);
                        this.at = Some(along.clamp(0., 1.));
                        cx.notify();
                    }))
                    .on_hover(cx.listener(|this, over: &bool, _, cx| {
                        if !over {
                            this.at = None;
                            cx.notify();
                        }
                    }))
                    .child(canvas(|_, _, _| (), paint).size_full()),
            )
    }
}

fn head(name: &'static str, value: SharedString) -> Div {
    div()
        .flex()
        .items_baseline()
        .justify_between()
        .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(c(TEXT_SECONDARY)).child(name))
        .child(div().text_size(px(20.)).font_weight(FontWeight::BOLD).child(value))
}

fn facts(all: [(&'static str, String); 3]) -> Div {
    div().pl(px(AXIS)).flex().gap(px(18.)).text_size(px(12.5)).children(all.map(|(name, value)| {
        div()
            .flex()
            .gap(px(5.))
            .child(div().text_color(c(TEXT_MUTED)).child(name))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(value))
    }))
}

impl Render for Monitor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let range = self.range as f32;
        let (memory, frames) = (self.log.memory(range), self.log.frames(range));
        let pointed = self.pointed();
        let none = || "–".to_string();
        let fps = |v: Option<f32>| v.map_or("idle".to_string(), |v| format!("{v:.0} fps"));
        let memory_now = match pointed {
            Some(s) => s.memory.map_or(none(), bytes),
            None => memory.map_or(none(), |m| bytes(m.now)),
        };
        let frames_now = match pointed {
            Some(s) => fps(s.fps()),
            None => fps(frames.and_then(|f| f.now)),
        };
        // GPUI draws a window in the background at 30 fps: not a slow Tora
        let behind = cx.active_window().is_none_or(|w| w.window_id() == window.window_handle().window_id());
        let when = match pointed {
            Some(s) => format!("{:.0} s ago", self.log.end() - s.at),
            None if behind => "In the background: 30 fps at most".into(),
            None => String::new(),
        };
        let of = |get: fn(crate::model::samples::Memory) -> u64| memory.map_or(none(), |m| bytes(get(m)));
        let memory_facts = [("Average", of(|m| m.average)), ("Lowest", of(|m| m.min)), ("Highest", of(|m| m.max))];
        let frame_facts = [
            ("Average", frames.map_or(none(), |f| format!("{:.0} fps", f.average))),
            ("1% low", frames.map_or(none(), |f| format!("{:.0} fps", f.low))),
            ("Longest frame", frames.map_or(none(), |f| format!("{:.0} ms", f.longest))),
        ];
        let memory_graph = self.graph("memory", |s| s.memory.map(|n| n as f32 / MB), "MB", cx).into_any_element();
        let frame_graph = self.graph("frames", Sample::fps, "fps", cx).into_any_element();
        let view = cx.entity();
        let ranges = segmented("range", RANGES.map(|(n, label)| (n, label.into())), &self.range, move |n, cx: &mut App| {
            view.update(cx, |this, cx| {
                this.range = n;
                cx.notify();
            })
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(c(BG_PRIMARY))
            .text_color(c(TEXT_PRIMARY))
            .text_size(px(14.))
            .child(TitleBar::new().child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child("Performance")))
            .child(
                div()
                    .id("performance")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(7.))
                    .child(head("Memory", memory_now.into()))
                    .child(memory_graph)
                    .child(facts(memory_facts))
                    .child(div().h(px(6.)))
                    .child(head("Frames", frames_now.into()))
                    .child(frame_graph)
                    .child(facts(frame_facts))
                    .child(
                        div()
                            .flex_none()
                            .pt(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(ranges)
                            .child(text_button("clear", "Clear").on_click(cx.listener(|this, _, _, cx| {
                                this.log.clear();
                                cx.notify();
                            })))
                            .child(div().flex_1())
                            .child(div().text_size(px(12.5)).text_color(c(TEXT_MUTED)).child(when)),
                    ),
            )
    }
}
