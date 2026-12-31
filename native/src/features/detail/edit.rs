//! The user's own fields: status, progress, score, dates, notes. Each saves when it is left.

use chrono::{Datelike as _, NaiveDate};
use gpui::{div, prelude::*, px, App, Context, Div, Entity, Focusable as _, FontWeight, SharedString, Subscription, Window};
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::calendar::{Calendar, CalendarEvent, CalendarState, Date};
use gpui_component::tooltip::Tooltip;
use gpui_component::Sizable as _;
use tora_core::db::AnimeEntry;
use tora_core::sync::{ChangeSource, UserStateChange};

use super::{button, section, Line, Panels};
use crate::features::anime_menu::{confirm_delete, status_icon};
use crate::model::dates::{parse_iso, today_iso};
use crate::model::details::Field;
use crate::model::status::Status;
use crate::store::{self, actions, list, session, Tone};
use crate::ui::theme::*;
use crate::ui::widgets::{chip, icon};

/// A date being picked.
pub struct OpenCalendar {
    field: Field,
    state: Entity<CalendarState>,
    _picked: Subscription,
}

const LINES: [Field; 7] = [
    Field::Progress, Field::Score, Field::Rewatches, Field::Started, Field::Completed, Field::Aliases, Field::Folder,
];

pub(super) fn fields(
    window: &mut Window,
    cx: &mut Context<Panels>,
) -> (Vec<Line>, Entity<TextareaState>, Vec<Subscription>) {
    let mut subscriptions = Vec::new();
    let lines = LINES
        .into_iter()
        .map(|field| {
            let input = cx.new(|cx| InputState::new(window, cx));
            subscriptions.push(cx.subscribe(&input, |this, _, event, cx| this.typed(event, cx)));
            Line { field, input, loaded: String::new(), error: None }
        })
        .collect();
    let notes = cx.new(|cx| TextareaState::new(window, cx).rows(4).placeholder("Notes…"));
    subscriptions.push(cx.subscribe(&notes, |this, _, event, cx| {
        // Enter is a new line here
        if !matches!(event, InputEvent::PressEnter { secondary: false, .. }) {
            this.typed(event, cx)
        }
    }));
    (lines, notes, subscriptions)
}

impl Panels {
    fn typed(&mut self, event: &InputEvent, cx: &mut Context<Self>) {
        match event {
            InputEvent::Blur | InputEvent::PressEnter { .. } => self.save(cx),
            // Quitting saves what is still being typed
            InputEvent::Change => {
                let draft = self.edited(cx).map(|(change, _)| change);
                list::set_draft(draft, cx);
            }
            InputEvent::Focus => {}
        }
    }

    /// Whether one of the text fields has the keyboard.
    pub fn typing(&self, window: &Window, cx: &App) -> bool {
        self.notes.focus_handle(cx).is_focused(window)
            || self.lines.iter().any(|l| l.input.focus_handle(cx).is_focused(window))
    }

    /// Esc closes an open calendar before anything else.
    pub fn close_calendar(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.calendar.take().is_some();
        if open {
            cx.notify();
        }
        open
    }

    /// Puts another anime's values into the fields.
    pub(super) fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for line in &mut self.lines {
            line.loaded = line.input.read(cx).value().to_string();
            line.error = None;
        }
        self.notes_loaded = self.notes.read(cx).value().to_string();
        self.fill(window, cx);
    }

    /// The entry changed: fields follow it, except those the user is editing.
    pub(super) fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(a) = self.entry(cx).cloned() else { return };
        let forms = self.forms(cx);
        for line in &mut self.lines {
            let text = line.field.text(&a, &forms);
            if line.loaded != text && line.input.read(cx).value() == line.loaded.as_str() {
                line.loaded = text.clone();
                line.input.update(cx, |input, cx| input.set_value(text, window, cx));
            }
        }
        let notes = Field::Notes.text(&a, &forms);
        if self.notes_loaded != notes && self.notes.read(cx).value() == self.notes_loaded.as_str() {
            self.notes_loaded = notes.clone();
            self.notes.update(cx, |input, cx| input.set_value(notes, window, cx));
        }
        cx.notify();
    }

    /// What was typed and isn't saved, in one change; fields that make no sense say so and are left out.
    fn edited(&mut self, cx: &App) -> Option<(UserStateChange, Vec<Field>)> {
        let a = self.entry(cx)?.clone();
        let forms = self.forms(cx);
        let mut change = UserStateChange::new(a.id, ChangeSource::Manual);
        let mut fields = Vec::new();
        for line in &mut self.lines {
            let text = line.input.read(cx).value().to_string();
            line.error = None;
            if text == line.loaded {
                continue;
            }
            match line.field.read(&text, &a, &forms, &mut change) {
                Ok(()) => fields.push(line.field),
                Err(e) => line.error = Some(e),
            }
        }
        let notes = self.notes.read(cx).value().to_string();
        if notes != self.notes_loaded && Field::Notes.read(&notes, &a, &forms, &mut change).is_ok() {
            fields.push(Field::Notes);
        }
        (!fields.is_empty()).then_some((change, fields))
    }

    pub fn save(&mut self, cx: &mut Context<Self>) {
        let edited = self.edited(cx);
        list::set_draft(None, cx);
        cx.notify();
        let Some((change, fields)) = edited else { return };
        for line in self.lines.iter_mut().filter(|l| fields.contains(&l.field)) {
            line.loaded = line.input.read(cx).value().to_string();
        }
        if fields.contains(&Field::Notes) {
            self.notes_loaded = self.notes.read(cx).value().to_string();
        }
        let names: Vec<String> = fields.iter().map(|f| f.label().to_lowercase()).collect();
        let label = format!("{}: {} changed", actions::title(change.anime_id, cx), names.join(", "));
        list::change(change, label, cx);
    }

    fn set(&mut self, label: &str, edit: impl FnOnce(&mut UserStateChange), cx: &mut Context<Self>) {
        let Some(id) = self.id else { return };
        self.save(cx);
        let mut change = UserStateChange::new(id, ChangeSource::Manual);
        edit(&mut change);
        let label = format!("{}: {label}", actions::title(id, cx));
        list::change(change, label, cx);
    }

    fn set_date(&mut self, field: Field, iso: String, cx: &mut Context<Self>) {
        self.calendar = None;
        let started = field == Field::Started;
        let label = if started { "start date set" } else { "completion date set" };
        self.set(label, |c| if started { c.started_at = Some(iso) } else { c.completed_at = Some(iso) }, cx);
    }

    fn toggle_calendar(&mut self, field: Field, a: &AnimeEntry, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if self.calendar.take().is_some_and(|open| open.field == field) {
            return;
        }
        let date = if field == Field::Started { &a.user_started_at } else { &a.user_completed_at };
        let date = date.as_deref().and_then(parse_iso);
        let state = cx.new(|cx| CalendarState::new(window, cx));
        if let Some(date) = date.and_then(to_kit) {
            state.update(cx, |s, cx| s.set_date(Date::Single(Some(date)), window, cx));
        }
        let picked = cx.subscribe(&state, move |this: &mut Self, _, event, cx| {
            let CalendarEvent::Selected(Date::Single(Some(date))) = event else { return };
            let iso = format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day());
            this.set_date(field, iso, cx);
        });
        self.calendar = Some(OpenCalendar { field, state, _picked: picked });
    }

    // -----------------------------------------------------------------------------------------------

    fn line(&self, field: Field) -> &Line {
        self.lines.iter().find(|l| l.field == field).expect("every field has its line")
    }

    fn input(&self, field: Field) -> Input {
        Input::new(&self.line(field).input).aria_label(field.label()).small()
    }

    /// A field with its name over it and what is wrong with it below.
    fn labelled(&self, field: Field, extra: Option<gpui::AnyElement>, content: impl IntoElement) -> Div {
        let error = self.lines.iter().find(|l| l.field == field).and_then(|l| l.error.clone());
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(16.))
                    .text_size(px(11.))
                    .text_color(c(TEXT_MUTED))
                    .child(field.label())
                    .children(extra),
            )
            .child(content)
            .children(error.map(|e| div().text_size(px(11.)).text_color(c(ROSE_400)).child(e)))
    }

    fn square(id: &'static str, name: &'static str, label: &'static str, on: bool) -> gpui::Stateful<Div> {
        div()
            .id(id)
            .role(gpui::Role::Button)
            .aria_label(label)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(28.))
            .rounded(px(8.))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .bg(c(BG_PRIMARY))
            .text_color(c(TEXT_SECONDARY))
            .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
            .map(|el| {
                if on {
                    el.cursor_pointer().hover(|s| s.border_color(ca(ACCENT, 0.5)).text_color(c(TEXT_PRIMARY)))
                } else {
                    el.opacity(0.4)
                }
            })
            .child(icon(name).size(px(13.)))
    }

    /// Status, progress, score and dates. `narrow`: in a column of the anime page.
    pub fn state(&mut self, a: &AnimeEntry, narrow: bool, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let id = a.id;
        self.step_bar(a, window, cx);
        let format = session(cx).score_format;
        let total = a.episodes.filter(|n| *n > 0);
        let statuses = Status::ALL.into_iter().map(|status| {
            let on = a.user_status == status.id();
            let (bg, fg) = status_badge(status.id());
            div()
                .id(status.id())
                .role(gpui::Role::RadioButton)
                .aria_label(status.label())
                .aria_selected(on)
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .h(px(32.))
                .rounded(px(8.))
                .border_1()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .map(|el| {
                    if on {
                        el.bg(bg).text_color(fg).border_color(fg.opacity(0.5))
                    } else {
                        el.bg(c(BG_PRIMARY))
                            .text_color(c(TEXT_SECONDARY))
                            .border_color(c(BORDER_SUBTLE))
                            .hover(|s| s.text_color(c(TEXT_PRIMARY)).border_color(ca(ACCENT, 0.4)))
                    }
                })
                .child(icon(status_icon(status)).size(px(13.)))
                .child(status.label())
                .when(!on, |el| {
                    el.on_click(cx.listener(move |this, _, _, cx| {
                        this.save(cx);
                        list::set_status(vec![id], status.id(), cx)
                    }))
                })
        });
        let watched = self.watched.get().clamp(0., 1.);
        let progress = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                Self::square("minus", "minus", "One episode back", a.user_progress > 0)
                    .on_click(move |_, _, cx| list::step(id, -1, cx)),
            )
            .child(div().w(px(58.)).child(self.input(Field::Progress)))
            .child(div().text_size(px(12.)).text_color(c(TEXT_MUTED)).child(format!(
                "/ {}",
                total.map_or("?".to_string(), |n| n.to_string())
            )))
            .child(
                Self::square("plus", "plus", "Watched one more", total.is_none_or(|n| a.user_progress < n))
                    .on_click(move |_, _, cx| list::step(id, 1, cx)),
            );
        let scale = format.scale();
        let score = if scale.numeric {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().w(px(64.)).child(self.input(Field::Score)))
                .child(div().text_size(px(12.)).text_color(c(TEXT_MUTED)).child(scale.suffix))
        } else {
            // Stars and smileys are picked; the one that is set, again: no score
            let now = format.value(a.user_score);
            div().flex().gap(px(4.)).children(format.choices().into_iter().rev().enumerate().map(|(i, value)| {
                chip(("score", i), format.value_label(value), now == value).h(px(28.)).px(px(7.)).on_click(move |_, _, cx| {
                    list::set_score(vec![id], if now == value { 0. } else { format.stored(value) }, cx)
                })
            }))
        };
        let dates = [Field::Started, Field::Completed].map(|field| {
            let date = if field == Field::Started { &a.user_started_at } else { &a.user_completed_at };
            let today = today_iso();
            let is_today = date.as_deref() == Some(today.as_str());
            let entry = a.clone();
            let ids = if field == Field::Started { ("started-today", "started-pick") } else { ("completed-today", "completed-pick") };
            let set_today = (!is_today).then(|| {
                div()
                    .id(ids.0)
                    .role(gpui::Role::Button)
                    .aria_label(format!("{} today", field.label()))
                    .text_color(c(ACCENT))
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .child("Today")
                    .on_click(cx.listener(move |this, _, _, cx| this.set_date(field, today_iso(), cx)))
                    .into_any_element()
            });
            let row = div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().flex_1().min_w_0().child(self.input(field)))
                .child(
                    Self::square(ids.1, "calendar-days", "Pick a date", true)
                        .on_click(cx.listener(move |this, _, window, cx| this.toggle_calendar(field, &entry, window, cx))),
                );
            self.labelled(field, set_today, row)
        });
        let monday = crate::model::dates::week_starts_monday(&session(cx).dates());
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .when(!narrow, |el| {
                el.p(px(14.)).rounded(px(12.)).bg(ca(BG_TERTIARY, 0.45)).border_1().border_color(c(BORDER_SUBTLE))
            })
            .child(div().id("statuses").role(gpui::Role::RadioGroup).grid().grid_cols(if narrow { 2 } else { 3 }).gap(px(6.)).children(statuses))
            .child(
                div().relative().h(px(5.)).w_full().rounded(px(3.)).bg(c(BG_ELEVATED)).child(
                    div().absolute().top_0().bottom_0().left_0().w(gpui::relative(watched)).rounded(px(3.)).bg(c(ACCENT)),
                ),
            )
            .child(
                div()
                    .flex()
                    .when(narrow, |el| el.flex_col())
                    .gap(px(12.))
                    .child(self.labelled(Field::Progress, None, progress))
                    .child(self.labelled(Field::Score, None, score)),
            )
            .child(div().flex().when(narrow, |el| el.flex_col()).gap(px(12.)).children(dates))
            .children(self.calendar.as_ref().map(|open| {
                let first = if monday { jiff::civil::Weekday::Monday } else { jiff::civil::Weekday::Sunday };
                div().flex().justify_center().child(Calendar::new(&open.state).first_day_of_week(first).small())
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(11.))
                    .text_color(c(TEXT_MUTED))
                    .child("Watched again")
                    .child(div().w(px(48.)).child(self.input(Field::Rewatches)))
                    .child("times")
                    .children(self.line(Field::Rewatches).error.clone().map(|e| div().text_color(c(ROSE_400)).child(e))),
            )
    }

    pub fn custom_lists(&self, a: &AnimeEntry, cx: &mut Context<Self>) -> Option<Div> {
        let l = store::list(cx);
        if l.list_names.is_empty() {
            return None;
        }
        let id = a.id;
        let on = l.membership(id);
        let hidden = on.hidden;
        let chips = l.list_names.iter().map(|name| {
            let (is_on, list_name) = (on.lists.contains(name), name.clone());
            chip(SharedString::from(format!("list-{name}")), name.clone(), is_on)
                .role(gpui::Role::CheckBox)
                .on_click(move |_, _, cx| list::toggle_list(&[id], &list_name, !is_on, cx))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(section("Custom lists"))
                .child(div().flex().flex_wrap().gap(px(6.)).children(chips))
                .when(hidden || !on.lists.is_empty(), |el| {
                    el.child(div().flex().child(
                        chip("hidden", "Hide from the status lists", hidden)
                            .role(gpui::Role::CheckBox)
                            .on_click(move |_, _, cx| list::set_hidden(&[id], !hidden, cx)),
                    ))
                }),
        )
    }

    /// Names, folder, notes, and taking the anime off the list.
    pub fn more(&self, a: &AnimeEntry, titled: bool, cx: &mut Context<Self>) -> Div {
        let id = a.id;
        let tracker = session(cx).tracker_name();
        let folder = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().flex_1().min_w_0().child(self.input(Field::Folder)))
            .child(Self::square("browse", "folder-open", "Choose the folder", true).on_click(cx.listener(
                |this, _, _, cx| this.browse(cx),
            )));
        let library = store::prefs(cx).library;
        let remove = || {
            div().flex().child(
                button("remove", "trash", "Delete from list…")
                    .text_color(c(ROSE_400))
                    .on_click(move |_, window, cx| confirm_delete(vec![id], window, cx)),
            )
        };
        let hint = |text: String| div().text_size(px(11.)).text_color(c(TEXT_MUTED)).child(text);
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .when(titled, |el| el.child(section(if store::prefs(cx).library { "Notes and files" } else { "Notes" })))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(Textarea::new(&self.notes).aria_label("Notes"))
                    .child(hint(format!("Synced with {tracker}"))),
            )
            .when(!library, |el| el.child(remove()))
            .when(library, |el| el
            .child(self.labelled(Field::Aliases, None, self.input(Field::Aliases)))
            .child(hint("Names your files use, separated by commas. Files with one of them belong to this anime.".into()))
            .child(self.labelled(Field::Folder, None, folder))
            .child(hint("Files in this folder belong to this anime when their name says nothing else.".into()))
            .child(remove()))
    }

    fn browse(&mut self, cx: &mut Context<Self>) {
        let options = gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Choose".into()) };
        let picked = cx.prompt_for_paths(options);
        let id = self.id;
        cx.spawn(async move |this, cx| {
            let paths = match picked.await {
                Ok(Ok(Some(paths))) => paths,
                Ok(Err(e)) => return cx.update(|cx| store::toast(cx, Tone::Error, format!("{e}"))),
                _ => return,
            };
            let Some(path) = paths.first().map(|p| p.to_string_lossy().into_owned()) else { return };
            let _ = this.update(cx, |this, cx| {
                if this.id == id {
                    this.set("folder set", |c| c.custom_folder = Some(Some(path)), cx);
                }
            });
        })
        .detach();
    }
}

fn to_kit(date: NaiveDate) -> Option<jiff::civil::Date> {
    jiff::civil::Date::new(date.year() as i16, date.month() as i8, date.day() as i8).ok()
}
