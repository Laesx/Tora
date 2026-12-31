//! Cards for running library scans and tracker pulls, in the corner of the window (port of
//! `src/app/ActivityToast.tsx`). `store::activity` decides which ones show, and for how long.

use std::time::Duration;

use gpui::{div, prelude::*, px, App, Context, Div, FontWeight, SharedString, Task, Window};
use gpui_component::spinner::Spinner;
use gpui_component::tooltip::Tooltip;
use gpui_component::Sizable as _;
use tora_core::library::progress::{FolderProgress, FolderState, ScanKind, ScanProgress, ScanStep};
use tora_core::sync::{SyncProgress, SyncStep};

use crate::model::format::{duration_ms, plural};
use crate::store::activity::Activity;
use crate::store::{self, activity_entity, Store};
use crate::ui::theme::*;
use crate::ui::widgets::icon;

/// Checked for longer than this, a folder is said not to answer
const SLOW_CHECK_MS: i64 = 3000;

fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(d);
    }
    out
}

fn files(n: usize) -> String {
    format!("{} file{}", thousands(n), if n == 1 { "" } else { "s" })
}

/// "0:07"
fn clock(started_ms: i64, now_ms: i64) -> String {
    let sec = ((now_ms - started_ms) / 1000).max(0);
    format!("{}:{:02}", sec / 60, sec % 60)
}

fn finished(state: FolderState) -> bool {
    matches!(state, FolderState::Done | FolderState::Offline | FolderState::Lost)
}

fn slow(f: &FolderProgress, now: i64) -> bool {
    f.state == FolderState::Checking && f.started_at_ms.is_some_and(|at| now - at > SLOW_CHECK_MS)
}

/// The scan's folders by drive, in the scan's order.
fn drives(progress: &ScanProgress) -> Vec<(&str, Vec<&FolderProgress>)> {
    let mut drives: Vec<(&str, Vec<&FolderProgress>)> = Vec::new();
    for f in &progress.folders {
        match drives.iter_mut().find(|(root, _)| root.eq_ignore_ascii_case(&f.drive_root)) {
            Some((_, folders)) => folders.push(f),
            None => drives.push((&f.drive_root, vec![f])),
        }
    }
    drives
}

/// A drive as a whole: done once its folders are, offline when none of them could be read.
fn drive_state(folders: &[&FolderProgress]) -> FolderState {
    let has = |state| folders.iter().any(|f| f.state == state);
    if folders.iter().all(|f| finished(f.state)) {
        return if has(FolderState::Done) { FolderState::Done } else { FolderState::Offline };
    }
    [FolderState::Reading, FolderState::Checking].into_iter().find(|s| has(*s)).unwrap_or(FolderState::Waiting)
}

type Status = (String, Option<String>);

fn of_total(done: usize, total: Option<usize>) -> Option<String> {
    total.map(|total| format!("{} / {}", thousands(done), thousands(total)))
}

fn scan_status(p: &ScanProgress, now: i64) -> Status {
    if let Some(result) = &p.result {
        let changes = store::events::scan_changes(result, p);
        let text = if changes.is_empty() { "No changes".into() } else { changes.join(" · ") };
        return (text, Some(files(result.files)));
    }
    match p.step {
        ScanStep::Parsing => return ("Parsing new files".into(), of_total(p.done, p.total)),
        ScanStep::Saving => return ("Saving".into(), None),
        ScanStep::Matching => return ("Matching to your list".into(), of_total(p.done, p.total)),
        ScanStep::Reading => {}
    }
    let mut open = p.folders.iter().filter(|f| !finished(f.state) && f.state != FolderState::Waiting).peekable();
    if let Some(first) = open.peek().map(|f| f.path.clone()) {
        if open.all(|f| slow(f, now)) {
            return (format!("Waiting for {first}"), None);
        }
    }
    let drives = drives(p);
    let count = Some(files(p.folders.iter().map(|f| f.files as usize).sum()));
    match &drives[..] {
        [] => ("Reading".into(), None),
        [(root, _)] => (format!("Reading · {root}"), count),
        _ => {
            let ready = drives.iter().filter(|(_, f)| drive_state(f) == FolderState::Done).count();
            (format!("Reading · {ready} of {} drives", drives.len()), count)
        }
    }
}

fn sync_status(p: &SyncProgress, tracker: &str, now: i64) -> Status {
    if let Some(until) = p.waiting_until_ms {
        let seconds = ((until - now) as f64 / 1000.).ceil().max(0.);
        return (format!("{tracker} asked to wait"), Some(format!("{seconds} s")));
    }
    match p.step {
        SyncStep::Connecting => ("Connecting".into(), None),
        SyncStep::Sending => ("Sending your changes".into(), of_total(p.done, p.total)),
        SyncStep::Fetching => {
            ("Downloading your list".into(), (p.done > 0).then(|| format!("{} anime", thousands(p.done))))
        }
        SyncStep::Merging => {
            ("Comparing with your list".into(), p.total.map(|n| format!("{} anime", thousands(n))))
        }
        SyncStep::Details => ("Getting new anime".into(), of_total(p.done, p.total)),
    }
}

pub struct ActivityCards {
    /// Redraws the clocks every second while something shows
    clock: Option<Task<()>>,
}

struct CardParts {
    id: &'static str,
    title: String,
    time: Option<String>,
    status: Status,
    error: Option<String>,
    close_hint: &'static str,
    close: fn(&mut Activity),
}

fn card(parts: CardParts, details: Option<bool>, wide: bool) -> Div {
    let CardParts { id, title, time, status: (text, value), error, close_hint, close } = parts;
    let button = |name: &'static str, id: (&'static str, usize), hint: &'static str| {
        div()
            .id(id)
            .p(px(2.))
            .rounded(px(5.))
            .text_color(c(TEXT_MUTED))
            .cursor_pointer()
            .hover(|s| s.text_color(c(TEXT_PRIMARY)).bg(c(BG_TERTIARY)))
            .role(gpui::Role::Button)
            .aria_label(hint)
            .tooltip(move |window, cx| Tooltip::new(hint).build(window, cx))
            .child(icon(name).size(px(14.)))
    };
    div()
        .w(px(if wide { 384. } else { 320. }))
        .rounded(px(16.))
        .overflow_hidden()
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .bg(c(BG_SECONDARY))
        .shadow_lg()
        .occlude()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .px(px(14.))
                .py(px(12.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .when(error.is_some(), |el| {
                            el.child(icon("circle-alert").size(px(14.)).text_color(c(ROSE_400)))
                        })
                        .child(
                            div().flex_1().truncate().text_size(px(12.)).font_weight(FontWeight::BOLD).child(title),
                        )
                        .when_some(time, |el, time| {
                            el.child(div().text_size(px(11.)).text_color(c(TEXT_MUTED)).child(time))
                        })
                        .when_some(details, |el, open| {
                            let (name, hint) =
                                if open { ("chevron-up", "Hide drives") } else { ("chevron-down", "Show drives") };
                            el.child(button(name, (id, 1), hint).on_click(|_, _, cx| {
                                activity_entity(cx).update(cx, |a, cx| {
                                    a.toggle_details();
                                    cx.notify();
                                });
                            }))
                        })
                        .child(button("x", (id, 2), close_hint).on_click(move |_, _, cx| {
                            activity_entity(cx).update(cx, |a, cx| {
                                close(a);
                                cx.notify();
                            });
                        })),
                )
                .child(match error {
                    Some(e) => div().text_size(px(11.)).text_color(c(ROSE_400)).child(e),
                    None => div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(11.))
                        .child(div().flex_1().truncate().text_color(c(TEXT_SECONDARY)).child(text))
                        .when_some(value, |el, value| {
                            el.child(div().flex_none().font_weight(FontWeight::BOLD).text_color(c(ACCENT)).child(value))
                        }),
                }),
        )
}

fn folder_icon(state: FolderState, unreadable: u32) -> gpui::AnyElement {
    let small = |name, color| icon(name).size(px(14.)).text_color(color).into_any_element();
    match state {
        FolderState::Offline | FolderState::Lost => small("cloud-off", c(TEXT_MUTED)),
        FolderState::Done if unreadable > 0 => small("circle-alert", c(AMBER_400)),
        FolderState::Done => small("check", c(TEXT_MUTED)),
        FolderState::Reading => Spinner::new().xsmall().color(c(ACCENT)).into_any_element(),
        FolderState::Checking => small("circle-dashed", c(TEXT_MUTED)),
        FolderState::Waiting => small("circle", ca(TEXT_MUTED, 0.6)),
    }
}

fn note(f: &FolderProgress, now: i64) -> Option<String> {
    match f.state {
        FolderState::Offline => Some("offline".into()),
        FolderState::Lost => Some("connection lost".into()),
        _ if slow(f, now) => Some("not answering".into()),
        FolderState::Done if f.unreadable > 0 => Some(format!("{} unreadable", f.unreadable)),
        _ => None,
    }
}

fn folder_tooltip(f: &FolderProgress) -> String {
    let mut lines = vec![f.path.clone()];
    if let Some(ms) = f.elapsed_ms.filter(|_| f.state == FolderState::Done) {
        lines.push(format!("Read in {}", duration_ms(ms)));
    }
    if f.last_files > 0 {
        lines.push(format!("Last scan: {}", files(f.last_files as usize)));
    }
    if matches!(f.state, FolderState::Offline | FolderState::Lost) {
        lines.push("Its files stay in the library".into());
    }
    lines.join("\n")
}

struct Row {
    id: usize,
    state: FolderState,
    name: String,
    files: usize,
    tooltip: String,
    unreadable: u32,
    note: Option<String>,
    nested: bool,
}

fn detail_row(row: Row) -> impl IntoElement {
    let active = matches!(row.state, FolderState::Reading | FolderState::Checking);
    let color = match row.state {
        _ if active => c(TEXT_PRIMARY),
        FolderState::Done => c(TEXT_SECONDARY),
        _ => c(TEXT_MUTED),
    };
    let tooltip: SharedString = row.tooltip.into();
    div()
        .id(("scan-row", row.id))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .h(px(24.))
        .when(row.nested, |el| el.pl(px(20.)))
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .child(folder_icon(row.state, row.unreadable))
        .child(
            div()
                .flex_1()
                .truncate()
                .text_color(color)
                .when(!row.nested, |el| el.font_weight(FontWeight::SEMIBOLD))
                .child(row.name),
        )
        .children(row.note.map(|note| div().flex_none().text_color(c(TEXT_MUTED)).child(note)))
        .when(matches!(row.state, FolderState::Reading | FolderState::Done), |el| {
            let color = if active { c(TEXT_PRIMARY) } else { c(TEXT_MUTED) };
            el.child(div().flex_none().text_color(color).child(thousands(row.files)))
        })
}

fn details(p: &ScanProgress, now: i64) -> impl IntoElement {
    let folder = |f: &FolderProgress, name: &str, nested| Row {
        id: f.folder_id as usize + 1000,
        state: f.state,
        name: name.to_string(),
        files: f.files as usize,
        tooltip: folder_tooltip(f),
        unreadable: f.unreadable,
        note: note(f, now),
        nested,
    };
    let mut rows = Vec::new();
    for (i, (root, folders)) in drives(p).into_iter().enumerate() {
        if let [only] = &folders[..] {
            rows.push(folder(only, &only.path, false));
            continue;
        }
        let read = folders.iter().filter(|f| finished(f.state)).count();
        rows.push(Row {
            id: i,
            state: drive_state(&folders),
            name: root.to_string(),
            files: folders.iter().map(|f| f.files as usize).sum(),
            tooltip: format!("{read} of {} read", plural(folders.len(), "folder")),
            unreadable: 0,
            note: None,
            nested: false,
        });
        rows.extend(folders.iter().map(|f| folder(f, if f.label.is_empty() { &f.path } else { &f.label }, true)));
    }
    div()
        .id("scan-details")
        .max_h(px(256.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .border_t_1()
        .border_color(c(BORDER_SUBTLE))
        .px(px(14.))
        .py(px(8.))
        .text_size(px(11.))
        .children(rows.into_iter().map(detail_row))
}

impl ActivityCards {
    pub fn new(cx: &mut Context<Self>) -> Self {
        store::follow(&[Store::Activity, Store::Session], cx);
        Self { clock: None }
    }

    fn scan(&self, now: i64, cx: &App) -> Option<Div> {
        let activity = activity_entity(cx).read(cx);
        let scan = activity.scan.as_ref().filter(|s| s.visible())?;
        let p = &scan.progress;
        let title = match (&scan.error, &p.result, p.kind) {
            (Some(_), ..) => "Library scan failed",
            (_, Some(_), _) => "Library up to date",
            (.., ScanKind::Full) => "Rescanning library",
            (.., ScanKind::Repair) => "Updating library matches",
            _ => "Checking library folders",
        };
        let time = match &p.result {
            Some(result) => duration_ms(result.elapsed_ms),
            None => clock(p.started_at_ms, now),
        };
        let parts = CardParts {
            id: "scan",
            title: title.into(),
            time: Some(time),
            status: scan_status(p, now),
            error: scan.error.clone(),
            close_hint: if p.result.is_some() { "Close" } else { "Hide (the scan goes on)" },
            close: Activity::close_scan,
        };
        let has_details = !p.folders.is_empty();
        let open = activity.details && has_details;
        Some(card(parts, has_details.then_some(open), open).when(open, |el| el.child(details(p, now))))
    }

    fn sync(&self, now: i64, cx: &App) -> Option<Div> {
        let activity = activity_entity(cx).read(cx);
        let sync = activity.sync.as_ref().filter(|s| s.card.visible())?;
        let tracker = store::session(cx).tracker_name();
        let (p, error) = (&sync.card.progress, &sync.card.error);
        let title = match (error, &sync.done) {
            (Some(_), _) => format!("{tracker} sync failed"),
            (_, Some(_)) => format!("Synced with {tracker}"),
            _ => format!("Syncing with {tracker}"),
        };
        let time = match (error, &sync.done) {
            (Some(_), _) => None,
            (_, Some(done)) => Some(duration_ms(done.elapsed_ms.max(0) as u64)),
            _ => Some(clock(p.started_at_ms, now)),
        };
        let status = match &sync.done {
            Some(done) => (done.text.clone(), sync.entries.map(|n| format!("{} anime", thousands(n)))),
            None => sync_status(p, &tracker, now),
        };
        let ended = error.is_some() || sync.done.is_some();
        let parts = CardParts {
            id: "sync",
            title,
            time,
            status,
            error: error.clone(),
            close_hint: if ended { "Close" } else { "Hide (the sync goes on)" },
            close: Activity::close_sync,
        };
        Some(card(parts, None, false))
    }
}

impl Render for ActivityCards {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = chrono::Utc::now().timestamp_millis();
        let (scan, sync) = (self.scan(now, cx), self.sync(now, cx));
        self.clock = (scan.is_some() || sync.is_some()).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
        });
        div().flex().flex_col().items_start().gap(px(8.)).children(scan).children(sync)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(id: i64, drive: &str, state: FolderState, files: u32) -> FolderProgress {
        FolderProgress {
            folder_id: id,
            label: String::new(),
            path: format!("{drive}/{id}"),
            drive_root: drive.into(),
            state,
            files,
            last_files: 0,
            unreadable: 0,
            started_at_ms: Some(0),
            elapsed_ms: None,
        }
    }

    fn scan(folders: Vec<FolderProgress>) -> ScanProgress {
        let (kind, step) = (ScanKind::Full, ScanStep::Reading);
        ScanProgress { id: 1, kind, step, started_at_ms: 0, done: 0, total: None, folders, result: None }
    }

    #[test]
    fn the_line_says_what_is_read() {
        let one = scan(vec![folder(1, "D:", FolderState::Reading, 1200)]);
        assert_eq!(scan_status(&one, 0), ("Reading · D:".into(), Some("1,200 files".into())));
        let two = scan(vec![folder(1, "D:", FolderState::Done, 1), folder(2, "E:", FolderState::Reading, 0)]);
        assert_eq!(scan_status(&two, 0).0, "Reading · 1 of 2 drives");
    }

    #[test]
    fn a_folder_that_does_not_answer_is_named() {
        let p = scan(vec![folder(1, "N:", FolderState::Checking, 0)]);
        assert_eq!(scan_status(&p, 1000).0, "Reading · N:");
        assert_eq!(scan_status(&p, 5000).0, "Waiting for N:/1");
    }

    #[test]
    fn a_drive_is_offline_when_none_of_its_folders_could_be_read() {
        let (a, b) = (folder(1, "N:", FolderState::Offline, 0), folder(2, "N:", FolderState::Done, 3));
        assert_eq!(drive_state(&[&a]), FolderState::Offline);
        assert_eq!(drive_state(&[&a, &b]), FolderState::Done);
    }

    #[test]
    fn times() {
        assert_eq!((clock(0, 7_400), clock(0, 65_000)), ("0:07".into(), "1:05".into()));
    }
}
