//! Row inspector: every field of the selected row, the jsonb columns as code
//! blocks, and the foreign keys pointing at the row. In edit mode each
//! editable column gets an editor matching its kind ([`RowEditor`]).

use gpui_kit::assets::IconName;
use gpui_kit::component::Disableable;
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::DataView;
use strata_core::json;
use strata_core::table::{Column, ColumnKind, Row, RowKey, Value};
use crate::ui::*;

// ---------------------------------------------------------------- editor

/// The editor of one column, chosen from its kind.
enum FieldEditor {
    Text { column: usize, input: Entity<InputState> },
    /// An enum: one segmented button per label.
    Choice { column: usize, options: Vec<String>, value: String },
    /// jsonb: a code editor; the value is validated as you type.
    Json { column: usize, editor: Entity<EditorState> },
}

impl FieldEditor {
    fn column(&self) -> usize {
        match self {
            FieldEditor::Text { column, .. } | FieldEditor::Choice { column, .. } | FieldEditor::Json { column, .. } => {
                *column
            }
        }
    }

    /// The text currently in the editor.
    fn text(&self, cx: &App) -> String {
        match self {
            FieldEditor::Text { input, .. } => input.read(cx).value().to_string(),
            FieldEditor::Choice { value, .. } => value.clone(),
            FieldEditor::Json { editor, .. } => editor.read(cx).value().to_string(),
        }
    }
}

/// Edit state of the selected row while the inspector is in edit mode.
pub(super) struct RowEditor {
    pub key: RowKey,
    fields: Vec<FieldEditor>,
    _subscriptions: Vec<Subscription>,
}

impl RowEditor {
    /// Editors for the editable columns of `row` (drafts already applied).
    pub fn new(key: RowKey, row: &Row, columns: &[Column], window: &mut Window, cx: &mut Context<DataView>) -> Self {
        let mut fields = vec![];
        let mut subscriptions = vec![];
        for (i, col) in columns.iter().enumerate().filter(|(_, c)| c.editable) {
            let value = row.values[i].clone().unwrap_or_default();
            let field = match &col.kind {
                ColumnKind::Enum(options) => FieldEditor::Choice {
                    column: i,
                    options: options.clone(),
                    value,
                },
                ColumnKind::Json => {
                    let pretty = json::pretty(&value);
                    let editor = cx.new(|cx| EditorState::new(window, cx).language("json").default_value(pretty));
                    subscriptions.push(cx.subscribe(&editor, |_, _, _: &InputEvent, cx| cx.notify()));
                    FieldEditor::Json { column: i, editor }
                }
                _ => {
                    let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
                    subscriptions.push(cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify()));
                    FieldEditor::Text { column: i, input }
                }
            };
            fields.push(field);
        }
        Self {
            key,
            fields,
            _subscriptions: subscriptions,
        }
    }

    fn field(&self, column: usize) -> Option<&FieldEditor> {
        self.fields.iter().find(|f| f.column() == column)
    }

    fn set_choice(&mut self, column: usize, choice: String) {
        for f in &mut self.fields {
            if let FieldEditor::Choice { column: c, value, .. } = f {
                if *c == column {
                    *value = choice.clone();
                }
            }
        }
    }

    /// The value the editor would store for `column`, or why it can't.
    fn parsed(&self, column: usize, columns: &[Column], cx: &App) -> Option<Result<Value, String>> {
        let field = self.field(column)?;
        let text = field.text(cx);
        let col = &columns[column];
        Some(match &col.kind {
            ColumnKind::Json => json::compact(&text).map(Some).map_err(|e| format!("Invalid JSON: {e}")),
            ColumnKind::Number => {
                let t = text.trim();
                if t.parse::<f64>().is_ok() {
                    Ok(Some(t.to_string()))
                } else {
                    Err(format!("{} must be a number", col.name))
                }
            }
            _ => Ok(Some(text)),
        })
    }

    /// Every field's value, or the first validation error.
    pub fn draft(&self, columns: &[Column], cx: &App) -> Result<Vec<(String, Value)>, String> {
        self.fields
            .iter()
            .map(|f| {
                let i = f.column();
                let value = self.parsed(i, columns, cx).unwrap()?;
                Ok((columns[i].name.clone(), value))
            })
            .collect()
    }
}

// ---------------------------------------------------------------- panel

impl DataView {
    pub(super) fn render_inspector(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(data) = self.data.as_ref() else {
            return div().into_any_element();
        };
        let columns = &data.columns;
        // The selected row, or the first one when the selection is filtered out.
        let key = self
            .selected
            .clone()
            .filter(|k| self.stored_row(k).is_some())
            .or_else(|| (!data.rows.is_empty()).then(|| data.key_at(0)));
        let Some(key) = key else {
            return div().into_any_element();
        };
        let stored = self.stored_row(&key).unwrap();
        let mut shown = stored.clone();
        let drafted = self.changes.apply_to(&key, &mut shown, columns);
        let deleted = self.changes.is_deleted(&key);
        let editor = self.editor.as_ref().filter(|e| e.key == key);
        let editing = editor.is_some();
        let has_errors = editor.is_some_and(|e| e.draft(columns, cx).is_err());

        // Whether column `i` differs from the stored row (in the editor or the draft).
        let changed = |i: usize, cx: &App| match editor.and_then(|e| e.parsed(i, columns, cx)) {
            Some(Ok(v)) => v != stored.values[i],
            Some(Err(_)) => true,
            None => drafted.contains(&i),
        };

        let fields: Vec<AnyElement> = columns
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.is_json())
            .map(|(i, col)| {
                let is_changed = changed(i, cx);
                let value_el: AnyElement = match editor.and_then(|e| e.field(i)) {
                    Some(FieldEditor::Choice { options, value, .. }) => seg_group()
                        .border_color(if is_changed { ca(0x8B93E88C) } else { c(CONTROL) })
                        .children(options.iter().map(|opt| {
                            let o = opt.clone();
                            seg(SharedString::from(format!("choice-{i}-{opt}")), opt.clone(), value == opt).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    if let Some(e) = this.editor.as_mut() {
                                        e.set_choice(i, o.clone());
                                    }
                                    cx.notify();
                                }),
                            )
                        }))
                        .into_any_element(),
                    Some(FieldEditor::Text { input, .. }) => Input::new(input)
                        .h(px(28.))
                        .font_family(mono())
                        .text_size(px(11.5))
                        .into_any_element(),
                    _ => {
                        let v = &shown.values[i];
                        let color = if deleted || (editing && !col.editable) {
                            GONE
                        } else if drafted.contains(&i) {
                            ACCENT_SOFT
                        } else if v.is_none() {
                            FAINT
                        } else {
                            BRIGHT
                        };
                        div()
                            .pt(px(6.))
                            .text_color(c(color))
                            .when(v.is_none(), |d| d.italic())
                            .when(deleted, |d| d.line_through())
                            .child(v.clone().unwrap_or_else(|| "NULL".into()))
                            .into_any_element()
                    }
                };
                let error = editor.and_then(|e| e.parsed(i, columns, cx)).and_then(|r| r.err());
                let was = (editing && is_changed && error.is_none())
                    .then(|| stored.values[i].clone().unwrap_or_else(|| "NULL".into()));
                div()
                    .flex()
                    .gap(px(10.))
                    .py(px(7.))
                    .border_b_1()
                    .border_color(c(HAIR))
                    .font_family(mono())
                    .text_size(px(11.5))
                    .child(field_label(&col.name, is_changed).w(px(104.)).h(px(22.)).pt(px(6.)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(px(4.))
                            .child(value_el)
                            .children(error.map(|e| text(e, 11., RED_SOFT)))
                            .children(was.map(|w| {
                                div()
                                    .flex()
                                    .gap(px(4.))
                                    .text_size(px(11.))
                                    .text_color(c(GONE))
                                    .child("was:")
                                    .child(div().line_through().child(w))
                            })),
                    )
                    .into_any_element()
            })
            .collect();

        // jsonb columns: a code block, or a JSON editor while editing.
        let json_blocks: Vec<AnyElement> = columns
            .iter()
            .enumerate()
            .filter(|(_, c)| c.is_json())
            .map(|(i, col)| {
                let is_changed = changed(i, cx);
                let body: AnyElement = match editor.and_then(|e| e.field(i)) {
                    Some(FieldEditor::Json { editor: state, .. }) => {
                        let lines = state.read(cx).value().lines().count().max(1);
                        let invalid = matches!(editor.and_then(|e| e.parsed(i, columns, cx)), Some(Err(_)));
                        div()
                            .h(px((lines as f32 * 19.5 + 20.).clamp(96., 300.)))
                            .py(px(10.))
                            .rounded(px(6.))
                            .bg(c(BG))
                            .border_1()
                            .border_color(if invalid {
                                ca(0xEB575799)
                            } else if is_changed {
                                ca(0x8B93E88C)
                            } else {
                                c(CONTROL)
                            })
                            .child(Editor::new(state).appearance(false).h_full().font_family(mono()).text_size(px(11.5)))
                            .into_any_element()
                    }
                    _ => code_block()
                        .when(drafted.contains(&i) && !deleted, |d| d.text_color(c(ACCENT_SOFT)))
                        .when(deleted, |d| d.text_color(c(GONE)))
                        .child(json::pretty(shown.values[i].as_deref().unwrap_or("null")))
                        .into_any_element(),
                };
                let note = match editor.and_then(|e| e.parsed(i, columns, cx)) {
                    Some(Err(e)) => Some(text(e, 11.5, RED_SOFT)),
                    Some(Ok(_)) if is_changed => Some(text("Saved compact, key order kept.", 11.5, SUBTLE)),
                    _ => None,
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        field_label(&col.name, is_changed)
                            .font_family(mono())
                            .text_size(px(11.5))
                            .child(div().text_color(c(FAINT)).child(col.ty.clone())),
                    )
                    .child(body)
                    .children(note)
                    .into_any_element()
            })
            .collect();

        let references = self
            .references
            .as_ref()
            .filter(|(k, _)| *k == key)
            .map(|(_, refs)| refs.clone())
            .unwrap_or_default();

        let references_error = self.references_error.as_ref().filter(|(k, _)| *k == key).map(|(_, e)| e.clone());
        let read_only = data.read_only_reason();
        // `id = 42`, or the row's position when it has no single-column key.
        let title = match data.single_key() {
            Some(k) => format!("{} = {key}", data.columns[k].name),
            None => key.strip_prefix('#').and_then(|i| i.parse::<usize>().ok()).map_or(key.clone(), |i| format!("#{}", i + 1)),
        };
        let (k_del, k_restore) = (key.clone(), key.clone());
        div()
            .id("inspector")
            .w(px(340.))
            .flex_none()
            .h_full()
            .px(px(18.))
            .py(px(16.))
            .border_l_1()
            .border_color(c(DIVIDER))
            .bg(c(PANEL))
            .flex()
            .flex_col()
            .gap(px(16.))
            .overflow_y_scrollbar()
            // Title and row actions
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().text_color(c(STRONG)).font_weight(FontWeight::MEDIUM).child("Row"))
                    .child(mono_text(title, 13., CELL))
                    .child(
                        div()
                            .ml_auto()
                            .flex()
                            .gap(px(2.))
                            .when(!deleted && read_only.is_none(), |d| {
                                d.child(
                                    row_icon_btn("insp-edit", IconName::Pencil, false)
                                        .on_click(cx.listener(|this, _, window, cx| this.start_edit(window, cx))),
                                )
                                .child(
                                    row_icon_btn("insp-del", IconName::Trash, true)
                                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_delete(&k_del, cx))),
                                )
                            })
                            .when(deleted && read_only.is_none(), |d| {
                                d.child(
                                    row_icon_btn("insp-restore", IconName::Undo2, false)
                                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_delete(&k_restore, cx))),
                                )
                            }),
                    )
                    .child(icon_btn("insp-close", IconName::X).on_click(cx.listener(|this, _, _, cx| {
                        this.inspector_open = false;
                        cx.notify();
                    }))),
            )
            .when(editing, |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .h(px(22.))
                                .px(px(8.))
                                .flex()
                                .items_center()
                                .rounded(px(5.))
                                .bg(ca(0x5E6AD21F))
                                .text_size(px(12.))
                                .text_color(c(ACCENT_SOFT))
                                .child("Editing"),
                        )
                        .child(text("Changes stay in draft until you hit Apply.", 12., SUBTLE)),
                )
            })
            .child(div().flex().flex_col().children(fields))
            .children(json_blocks)
            .when(editing, |el| {
                el.child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(
                            btn_primary("save-draft", "Save as draft  ⌘↵")
                                .disabled(has_errors)
                                .on_click(cx.listener(|this, _, _, cx| this.save_draft(cx))),
                        )
                        .child(btn("cancel-edit", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                            this.editor = None;
                            cx.notify();
                        }))),
                )
            })
            .children(references_error.map(|e| {
                div()
                    .id("references-error")
                    .test_support()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(text("Foreign keys pointing here", 12., SUBTLE))
                    .child(text(format!("Couldn't load them: {e}"), 12., RED_SOFT))
            }))
            .when(!references.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(text("Foreign keys pointing here", 12., SUBTLE))
                        .children(references.into_iter().map(|r| {
                            div()
                                .id(SharedString::from(format!("fk-{}", r.source)))
                                .flex()
                                .justify_between()
                                .py(px(7.))
                                .font_family(mono())
                                .text_size(px(11.5))
                                .cursor_pointer()
                                .text_color(c(ACCENT2))
                                .hover(|s| s.text_color(c(0xB4BAF2)))
                                .child(div().text_color(c(CELL)).child(r.source))
                                .child(format!("{} →", r.count))
                        })),
                )
            })
            .into_any_element()
    }
}

/// Field name with the dot marking a changed value.
fn field_label(name: &str, changed: bool) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_color(c(if changed { ACCENT_SOFT } else { SUBTLE }))
        .child(div().size(px(5.)).rounded_full().bg(if changed { c(ACCENT2) } else { ca(0) }))
        .child(name.to_string())
}
