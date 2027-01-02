//! A rule about releases, as conditions or as text: both are the same thing.

use gpui::{div, prelude::*, App, Context, Div, Entity, Subscription, Window};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::PopupMenuItem;
use gpui_component::Sizable as _;
use tora_core::torrents::query::{Op, ParsedQuery, Query, QueryRow};

use crate::model::torrents::{field_info, rows_to_query, Kind, FIELDS, OPS};
use crate::ui::popup;
use crate::ui::scale::px;
use crate::ui::theme::*;
use crate::ui::widgets::{chip, icon, icon_button, segmented, text_button};

struct Condition {
    row: QueryRow,
    /// Where a text or number is typed
    input: Option<Entity<InputState>>,
    _typed: Option<Subscription>,
}

pub struct QueryEditor {
    conditions: Vec<Condition>,
    any: bool,
    as_text: bool,
    text: Entity<InputState>,
    _typed: Subscription,
}

fn blank() -> QueryRow {
    QueryRow { field: "group".into(), op: Op::Is, value: String::new(), negate: false }
}

impl QueryEditor {
    pub fn new(query: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = cx.new(|cx| {
            InputState::new(window, cx).placeholder("group:Judas res>=1080 -trusted:no").default_value(query.to_string())
        });
        let _typed = cx.subscribe(&text, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let mut editor = Self { conditions: Vec::new(), any: false, as_text: false, text, _typed };
        if !editor.read(query, window, cx) {
            editor.as_text = true;
        }
        editor
    }

    /// Takes a query as conditions; false when it can't be read.
    fn read(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Ok(q) = Query::parse(query) else { return false };
        let form = ParsedQuery::from(&q);
        self.any = form.any;
        let rows = if form.rows.is_empty() { vec![blank()] } else { form.rows };
        self.conditions = rows.into_iter().map(|row| self.condition(row, window, cx)).collect();
        true
    }

    fn condition(&self, row: QueryRow, window: &mut Window, cx: &mut Context<Self>) -> Condition {
        let info = field_info(&row.field);
        if matches!(info.kind, Kind::Choice(_)) {
            return Condition { row, input: None, _typed: None };
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(info.example).default_value(row.value.clone()));
        let _typed = cx.subscribe(&input, |this, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                let text = input.read(cx).value().to_string();
                if let Some(c) = this.conditions.iter_mut().find(|c| c.input.as_ref() == Some(&input)) {
                    c.row.value = text;
                }
                cx.notify();
            }
        });
        Condition { row, input: Some(input), _typed: Some(_typed) }
    }

    fn written(&self, cx: &App) -> String {
        if self.as_text {
            return self.text.read(cx).value().trim().to_string();
        }
        let rows: Vec<_> = self.conditions.iter().map(|c| c.row.clone()).collect();
        rows_to_query(&rows, self.any)
    }

    /// The rule, or what is wrong with it.
    pub fn query(&self, cx: &App) -> Result<String, String> {
        let text = self.written(cx);
        if text.is_empty() {
            return Err("Add a condition first".into());
        }
        Query::parse(&text).map(|_| text)
    }

    fn turn(&mut self, as_text: bool, window: &mut Window, cx: &mut Context<Self>) {
        if as_text == self.as_text {
            return;
        }
        let now = self.written(cx);
        if as_text {
            self.text.update(cx, |text, cx| text.set_value(now, window, cx));
            self.as_text = true;
        } else if self.read(&now, window, cx) {
            self.as_text = false;
        }
        cx.notify();
    }

    fn set_field(&mut self, i: usize, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(old) = self.conditions.get(i) else { return };
        let (was, info) = (field_info(&old.row.field).kind, field_info(id));
        // A text stays a text; anything else starts over
        let value = match info.kind {
            Kind::Choice(all) => all[0].0.to_string(),
            kind if kind == was => old.row.value.clone(),
            _ => String::new(),
        };
        let row = QueryRow { field: info.id.into(), op: Op::Is, value, negate: old.row.negate };
        self.conditions[i] = self.condition(row, window, cx);
        cx.notify();
    }

    fn line(&self, i: usize, cx: &mut Context<Self>) -> Div {
        let condition = &self.conditions[i];
        let row = &condition.row;
        let info = field_info(&row.field);
        let view = cx.entity();
        let pick = |id: &'static str, label: String| {
            chip((id, i), label, false).role(gpui::Role::Button).h(px(30.)).child(icon("chevron-down").size(px(12.)))
        };
        let field = pick("field", info.label.into()).w(px(164.)).justify_between().on_click({
            let view = view.clone();
            move |event, window, cx| {
                let view = view.clone();
                popup::open(event.position(), window, cx, move |mut menu, _, _| {
                    menu = menu.max_h(px(340.)).scrollable(true);
                    for f in &FIELDS {
                        let view = view.clone();
                        menu = menu.item(PopupMenuItem::new(f.label).checked(f.id == info.id).on_click(move |_, window, cx| {
                            view.update(cx, |this, cx| this.set_field(i, f.id, window, cx))
                        }));
                    }
                    menu
                })
            }
        });
        let number = info.kind == Kind::Number;
        let (op, negate) = (row.op, row.negate);
        let named = |op: Op, not: bool| {
            let word = OPS.iter().find(|(o, _)| *o == op).map_or("is", |(_, label)| label);
            match (word, not) {
                ("is", true) => "isn't".to_string(),
                (word, true) => format!("not {word}"),
                (word, false) => word.to_string(),
            }
        };
        let is = pick("op", named(op, negate)).w(px(94.)).justify_between().on_click({
            let view = view.clone();
            move |event, window, cx| {
                let view = view.clone();
                popup::open(event.position(), window, cx, move |mut menu, _, _| {
                    let mut choices = vec![(Op::Is, false), (Op::Is, true)];
                    if number {
                        choices.extend(OPS[1..].iter().map(|(op, _)| (*op, false)));
                    }
                    for (to, not) in choices {
                        let view = view.clone();
                        menu = menu.item(PopupMenuItem::new(named(to, not)).checked((to, not) == (op, negate)).on_click(
                            move |_, _, cx| {
                                view.update(cx, |this, cx| {
                                    if let Some(c) = this.conditions.get_mut(i) {
                                        (c.row.op, c.row.negate) = (to, not);
                                    }
                                    cx.notify();
                                })
                            },
                        ));
                    }
                    menu
                })
            }
        });
        let value = match (info.kind, &condition.input) {
            (Kind::Choice(all), _) => {
                let now = row.value.clone();
                let label = all.iter().find(|(id, _)| *id == now).map_or(now.as_str(), |(_, label)| label).to_string();
                pick("value", label).w_full().justify_between().on_click(move |event, window, cx| {
                    let (view, now) = (view.clone(), now.clone());
                    popup::open(event.position(), window, cx, move |mut menu, _, _| {
                        for (id, label) in all {
                            let view = view.clone();
                            menu = menu.item(PopupMenuItem::new(*label).checked(*id == now).on_click(move |_, _, cx| {
                                view.update(cx, |this, cx| {
                                    if let Some(c) = this.conditions.get_mut(i) {
                                        c.row.value = id.to_string();
                                    }
                                    cx.notify();
                                })
                            }));
                        }
                        menu
                    })
                })
                .into_any_element()
            }
            (_, Some(input)) => Input::new(input).small().h(px(30.)).aria_label(info.label).into_any_element(),
            _ => div().into_any_element(),
        };
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(field)
            .child(is)
            .child(div().flex_1().min_w_0().child(value))
            .child(icon_button(("remove", i), "x", "Remove").on_click(cx.listener(move |this, _, window, cx| {
                this.conditions.remove(i);
                if this.conditions.is_empty() {
                    let first = this.condition(blank(), window, cx);
                    this.conditions.push(first);
                }
                cx.notify();
            })))
    }
}

impl Render for QueryEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let modes = [(false, "Conditions".into()), (true, "Text".into())];
        let problem = Query::parse(&self.written(cx)).err();
        let several = self.conditions.len() > 1;
        let head = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(segmented("query-mode", modes, &self.as_text, {
                let view = view.clone();
                move |as_text, cx: &mut App| {
                    let view = view.clone();
                    // The fields need the window
                    crate::store::in_window(cx, move |window, cx| view.update(cx, |this, cx| this.turn(as_text, window, cx)))
                }
            }))
            .when(!self.as_text && several, |el| {
                el.child(segmented(
                    "query-any",
                    [(false, "All of them".into()), (true, "Any of them".into())],
                    &self.any,
                    move |any, cx: &mut App| {
                        view.update(cx, |this, cx| {
                            this.any = any;
                            cx.notify();
                        })
                    },
                ))
            });
        let body = if self.as_text {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(Input::new(&self.text).aria_label("The rule as text"))
                .child(div().text_size(px(11.5)).text_color(c(TEXT_MUTED)).child(
                    "A space means “and”, OR means “or”, a - in front means “not”. For example: group:Judas res>=1080 -batch:yes",
                ))
        } else {
            let lines: Vec<_> = (0..self.conditions.len()).map(|i| self.line(i, cx)).collect();
            div().flex().flex_col().gap(px(6.)).children(lines).child(
                div().flex().child(text_button("add-condition", "Add a condition").on_click(cx.listener(|this, _, window, cx| {
                    let next = this.condition(blank(), window, cx);
                    this.conditions.push(next);
                    cx.notify();
                }))),
            )
        };
        div().flex().flex_col().gap(px(10.)).child(head).child(body).children(
            problem.map(|e| div().text_size(px(11.5)).text_color(c(ROSE_400)).child(e)),
        )
    }
}
