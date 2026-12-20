//! Row details: the selected row titled by one of its text columns, with
//! three tabs. Fields lists every column grouped by kind (keys, columns,
//! timestamps, JSON); JSON shows the whole row as one object; Related lists
//! the foreign keys pointing at the row and opens them side by side. In
//! edit mode each editable column gets an editor matching its kind
//! ([`RowEditor`]).

use gpui_kit::assets::IconName;
use gpui_kit::component::{Disableable, Icon};
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use std::time::{SystemTime, UNIX_EPOCH};

use super::{DataEvent, DataView};
use super::tabs::Side;
use strata_core::catalog;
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
            if let FieldEditor::Choice { column: c, value, .. } = f
                && *c == column
            {
                *value = choice.clone();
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

/// The tabs of the row details.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InspectorTab {
    Fields,
    Json,
    Related,
}

/// How the Fields tab groups columns, in display order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Keys,
    Columns,
    Timestamps,
    Json,
}

impl Group {
    fn of(col: &Column) -> Self {
        if col.primary_key || col.unique {
            Group::Keys
        } else {
            match col.kind {
                ColumnKind::Timestamp => Group::Timestamps,
                ColumnKind::Json => Group::Json,
                _ => Group::Columns,
            }
        }
    }

    fn label(self) -> &'static str {
        match self {
            Group::Keys => "Keys",
            Group::Columns => "Columns",
            Group::Timestamps => "Timestamps",
            Group::Json => "JSON",
        }
    }
}

impl DataView {
    /// The text column whose value titles the row: the one picked, else a
    /// `name`, `title` or `label` column, else the first text column.
    fn title_column_index(&self, columns: &[Column]) -> Option<usize> {
        let picked = self
            .title_column
            .as_ref()
            .and_then(|n| (0..columns.len()).find(|&i| columns[i].kind == ColumnKind::Text && columns[i].name == *n));
        picked.or_else(|| strata_core::graph::title_column(columns))
    }

    /// Use the next text column as the title.
    fn cycle_title(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.data.as_ref() else { return };
        let candidates: Vec<&Column> = data.columns.iter().filter(|c| c.kind == ColumnKind::Text).collect();
        let Some(current) = self.title_column_index(&data.columns) else { return };
        let at = candidates.iter().position(|c| c.name == data.columns[current].name).unwrap_or(0);
        self.title_column = Some(candidates[(at + 1) % candidates.len()].name.clone());
        cx.notify();
    }

    /// Select the row `delta` places away in the loaded rows.
    fn step_row(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(data) = self.data.as_ref() else { return };
        let Some(key) = self.selected.as_ref() else { return };
        let Some(pos) = (0..data.rows.len()).position(|i| data.key_at(i) == *key) else { return };
        let next = pos as isize + delta;
        if next < 0 || next as usize >= data.rows.len() {
            return;
        }
        let key = data.key_at(next as usize);
        self.grid_scroll.scroll_to_item(next as usize, ScrollStrategy::Center);
        self.select(key, cx);
    }

    /// Open the table holding the foreign key `source` (`table.column`) in
    /// the right pane, narrowed to the rows pointing at the selected row.
    fn open_related(&mut self, source: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((name, _)) = source.rsplit_once('.') else { return };
        let name = name.rsplit('.').next().unwrap_or(name);
        let Some(path) = catalog::locate(&self.catalog, &self.table) else {
            self.toast = Some(super::Toast::Error(format!("Can't find {name} in the explorer.")));
            cx.notify();
            return;
        };
        let Some(table) = catalog::schema_tables(path.schema).into_iter().find(|e| e.table.name == name).map(|e| e.table.clone()) else {
            return;
        };
        self.tabs.show_right(table);
        self.tabs.focus = Side::Left;
        self.follow = true;
        self.inspector_open = false;
        self.sync_tabs(window, cx);
    }

    /// `json::pretty(value)`, computed once per distinct value.
    fn pretty_json(&self, value: &str) -> SharedString {
        use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
        let hash = BuildHasherDefault::<DefaultHasher>::default().hash_one(value);
        let mut cache = self.pretty_json.borrow_mut();
        if let Some(shown) = cache.get(&hash) {
            return shown.clone();
        }
        // A handful of rows' worth: enough for the selection and its
        // neighbours, never the whole table.
        if cache.len() >= 64 {
            cache.clear();
        }
        let shown = SharedString::from(json::pretty(value));
        cache.insert(hash, shown.clone());
        shown
    }

    /// Copy row `key`, drafts included, as JSON.
    fn copy_row_json(&self, key: &str, cx: &mut Context<Self>) {
        let (Some(data), Some(stored)) = (self.data.as_ref(), self.stored_row(key)) else {
            return;
        };
        let mut shown = stored.clone();
        self.changes.apply_to(key, &mut shown, &data.columns);
        cx.write_to_clipboard(ClipboardItem::new_string(row_json(&data.columns, &shown)));
    }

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
        let read_only = data.read_only_reason();
        let tab = if editing { InspectorTab::Fields } else { self.inspector_tab };

        // Whether column `i` differs from the stored row (in the editor or the draft).
        let changed = |i: usize, cx: &App| match editor.and_then(|e| e.parsed(i, columns, cx)) {
            Some(Ok(v)) => v != stored.values[i],
            Some(Err(_)) => true,
            None => drafted.contains(&i),
        };
        let changed_count = (0..columns.len()).filter(|&i| editor.is_some_and(|e| e.field(i).is_some()) && changed(i, cx)).count();

        let references = self
            .references
            .as_ref()
            .filter(|(k, _)| *k == key)
            .map(|(_, refs)| refs.clone())
            .unwrap_or_default();
        let references_error = self.references_error.as_ref().filter(|(k, _)| *k == key).map(|(_, e)| e.clone());
        let related_total: u64 = references.iter().map(|r| r.count).sum();

        // ---- header strip: table · key, position, previous / next, close
        let key_label = match data.single_key() {
            Some(k) => format!("{} {key}", columns[k].name),
            None => key.strip_prefix('#').and_then(|i| i.parse::<usize>().ok()).map_or(key.clone(), |i| format!("row {}", i + 1)),
        };
        let pos = data.position_of(&key);
        let total = data.rows.len();
        let pk_text = key.clone();
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .h(px(40.))
            .pl(px(16.))
            .pr(px(8.))
            .border_b_1()
            .border_color(c(DIVIDER))
            .child(
                div()
                    .flex()
                    .gap(px(5.))
                    .min_w_0()
                    .font_family(mono())
                    .text_size(px(11.5))
                    .child(div().text_color(c(SUBTLE)).child(self.table.name.clone()))
                    .child(div().text_color(c(FAINT)).child("·"))
                    .child(div().truncate().text_color(c(CELL)).child(key_label)),
            )
            .when(data.single_key().is_some(), |d| {
                d.child(
                    row_icon_btn("insp-copy-key", IconName::Copy, false)
                        .tooltip(tip("Copy the primary key"))
                        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(pk_text.clone()))),
                )
            })
            .child(div().ml_auto().flex_none().text_size(px(11.5)).text_color(c(DIM)).children(pos.map(|p| format!("{} of {total}", p + 1))))
            .child(
                row_icon_btn("insp-prev", IconName::ChevronUp, false)
                    .when(pos.is_none_or(|p| p == 0), |d| d.opacity(0.35))
                    .tooltip(tip("Previous row"))
                    .on_click(cx.listener(|this, _, _, cx| this.step_row(-1, cx))),
            )
            .child(
                row_icon_btn("insp-next", IconName::ChevronDown, false)
                    .when(pos.is_none_or(|p| p + 1 >= total), |d| d.opacity(0.35))
                    .tooltip(tip("Next row"))
                    .on_click(cx.listener(|this, _, _, cx| this.step_row(1, cx))),
            )
            .child(row_icon_btn("insp-close", IconName::X, false).tooltip(tip("Close (Esc)")).on_click(cx.listener(|this, _, _, cx| {
                this.inspector_open = false;
                cx.notify();
            })));

        // ---- title, badges, actions
        let title_index = self.title_column_index(columns);
        let title = title_index
            .and_then(|i| shown.values[i].clone().filter(|v| !v.is_empty()))
            .unwrap_or_else(|| format!("Row {key}"));
        let can_cycle = columns.iter().filter(|c| c.kind == ColumnKind::Text).count() > 1;
        let nulls = shown.values.iter().filter(|v| v.is_none()).count();
        let mut badges: Vec<(String, u32, u32, bool)> = vec![(format!("{} columns", columns.len()), CELL, HOVER, false)];
        if nulls > 0 {
            badges.push((format!("{nulls} NULL"), MUTED, HOVER, false));
        }
        if !drafted.is_empty() {
            badges.push((format!("{} edited", drafted.len()), ACCENT_SOFT, ACCENT_WASH, true));
        }
        if !references.is_empty() {
            let n = references.len();
            badges.push((format!("Referenced by {n} table{}", if n > 1 { "s" } else { "" }), MUTED, HOVER, false));
        }
        // Only the JSON tab shows it; the copy buttons build it on click.
        let copy_json = key.clone();
        let copy_json_body = key.clone();
        let (k_del, k_restore) = (key.clone(), key.clone());
        let chip = |id: &'static str| {
            div()
                .id(id)
                .h(px(28.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(6.))
                .border_1()
                .border_color(c(LINE))
                .text_color(c(TEXT))
                .cursor_pointer()
                .hover(|s| s.bg(c(CHIP_HOVER)))
        };
        let summary = div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(12.))
            .px(px(16.))
            .pt(px(16.))
            .pb(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .size(px(40.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(10.))
                            .bg(c(SEL))
                            .border_1()
                            .border_color(c(LINE))
                            .child(icon(IconName::Table2, 16., ACCENT2)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .id("insp-title")
                                    .truncate()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(if deleted { GONE } else { STRONG }))
                                    .when(deleted, |d| d.line_through())
                                    .child(title),
                            )
                            .children(title_index.map(|i| {
                                div()
                                    .id("insp-title-column")
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .h(px(20.))
                                    .ml(px(-5.))
                                    .px(px(5.))
                                    .rounded(px(4.))
                                    .text_size(px(11.5))
                                    .text_color(c(SUBTLE))
                                    .child("Title from")
                                    .child(div().font_family(mono()).text_color(c(CELL)).child(columns[i].name.clone()))
                                    .when(can_cycle, |d| {
                                        d.cursor_pointer()
                                            .hover(|s| s.bg(c(HOVER)))
                                            .child(icon(IconName::ChevronDown, 9., SUBTLE))
                                            .tooltip(tip("Column used as the title. Click to change."))
                                            .on_click(cx.listener(|this, _, _, cx| this.cycle_title(cx)))
                                    })
                            })),
                    ),
            )
            .child(div().flex().flex_wrap().gap(px(6.)).children(badges.into_iter().map(|(label, fg, bg, dot)| {
                div()
                    .h(px(22.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .rounded(px(11.))
                    .bg(if bg > 0xFFFFFF { ca(bg) } else { c(bg) })
                    .text_size(px(11.5))
                    .text_color(c(fg))
                    .when(dot, |d| d.child(div().size(px(6.)).rounded_full().bg(c(fg))))
                    .child(label)
            })))
            .when(deleted, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .px(px(10.))
                        .py(px(9.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(ca(RED_EDGE))
                        .bg(ca(RED_WASH))
                        .text_size(px(12.))
                        .text_color(c(RED_SOFT))
                        .child(div().flex_1().child("Marked for deletion. It goes away when you apply."))
                        .when(read_only.is_none(), |d| {
                            d.child(
                                chip("insp-restore")
                                    .child(icon(IconName::Undo2, 13., TEXT))
                                    .child("Restore")
                                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_delete(&k_restore, cx))),
                            )
                        }),
                )
            })
            .when(!editing && !deleted, |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .when(read_only.is_none(), |d| {
                            d.child(
                                chip("insp-edit")
                                    .child(icon(IconName::Pencil, 13., TEXT))
                                    .child("Edit")
                                    .on_click(cx.listener(|this, _, window, cx| this.start_edit(window, cx))),
                            )
                        })
                        .child(
                            chip("insp-copy")
                                .child(icon(IconName::Copy, 12., TEXT))
                                .child("Copy as JSON")
                                .on_click(cx.listener(move |this, _, _, cx| this.copy_row_json(&copy_json, cx))),
                        )
                        .child(
                            chip("insp-graph")
                                .child(icon(IconName::Network, 12., TEXT))
                                .child("Graph")
                                .tooltip(tip("This row's parents and children, through foreign keys"))
                                .on_click(cx.listener({
                                    let key = key.clone();
                                    move |this, _, _, cx| {
                                        cx.emit(DataEvent::OpenGraph {
                                            table: this.table.clone(),
                                            key: key.clone(),
                                        })
                                    }
                                })),
                        )
                        .when(read_only.is_none(), |d| {
                            d.child(
                                div()
                                    .id("insp-del")
                                    .ml_auto()
                                    .size(px(28.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(c(LINE))
                                    .text_color(c(MUTED))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(CHIP_HOVER)).text_color(c(RED)))
                                    .tooltip(tip("Delete this row"))
                                    .child(Icon::new(IconName::Trash).size(px(13.)))
                                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_delete(&k_del, cx))),
                            )
                        }),
                )
            })
            .when(editing, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(12.))
                        .child(
                            div()
                                .h(px(22.))
                                .px(px(8.))
                                .flex()
                                .items_center()
                                .rounded(px(5.))
                                .bg(ca(ACCENT_WASH))
                                .text_color(c(ACCENT_SOFT))
                                .child("Editing"),
                        )
                        .child(text("Saved as a draft. Nothing is sent until Apply.", 12., SUBTLE)),
                )
            });

        // ---- tabs
        let tab_bar = div()
            .flex()
            .flex_none()
            .gap(px(4.))
            .px(px(12.))
            .border_b_1()
            .border_color(c(DIVIDER))
            .children([(InspectorTab::Fields, "Fields", "fields"), (InspectorTab::Json, "JSON", "json"), (InspectorTab::Related, "Related", "related")].into_iter().map(
                |(t, label, id)| {
                    let on = t == tab;
                    div()
                        .id(SharedString::from(format!("itab-{id}")))
                        .test_support()
                        .h(px(34.))
                        .px(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .border_b_2()
                        .border_color(if on { c(ACCENT) } else { ca(0) })
                        .text_size(px(12.5))
                        .text_color(c(if on { STRONG } else { SUBTLE }))
                        .when(on, |d| d.font_weight(FontWeight::MEDIUM))
                        .cursor_pointer()
                        .when(!on, |d| d.hover(|s| s.text_color(c(STRONG))))
                        .child(label)
                        .when(t == InspectorTab::Related && related_total > 0, |d| d.child(text(related_total.to_string(), 11., DIM)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.inspector_tab = t;
                            this.editor = None;
                            cx.notify();
                        }))
                },
            ));

        // ---- tab content
        let body: AnyElement = match tab {
            InspectorTab::Fields => {
                let mut order: Vec<usize> = (0..columns.len()).collect();
                order.sort_by_key(|&i| Group::of(&columns[i]));
                let mut rows: Vec<AnyElement> = vec![];
                let mut last_group = None;
                for i in order {
                    let col = &columns[i];
                    let group = Group::of(col);
                    if last_group != Some(group) {
                        last_group = Some(group);
                        rows.push(lab(group.label()).px(px(16.)).pt(px(14.)).pb(px(4.)).into_any_element());
                    }
                    rows.push(self.render_field(i, col, stored, &shown, &drafted, deleted, editor, changed(i, cx), cx));
                }
                div().flex().flex_col().children(rows).into_any_element()
            }
            InspectorTab::Json => div()
                .relative()
                .mx(px(16.))
                .mt(px(12.))
                .child(code_block().px(px(14.)).py(px(12.)).line_height(px(19.5)).child(row_json(columns, &shown)))
                .child(
                    div().absolute().top(px(6.)).right(px(6.)).child(
                        row_icon_btn("insp-copy-json", IconName::Copy, false)
                            .tooltip(tip("Copy the JSON"))
                            .on_click(cx.listener(move |this, _, _, cx| this.copy_row_json(&copy_json_body, cx))),
                    ),
                )
                .into_any_element(),
            InspectorTab::Related => {
                let key_for_where = key.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .px(px(16.))
                    .pt(px(12.))
                    .child(text("Read from the foreign keys that reference this table", 12., SUBTLE))
                    .children(references_error.map(|e| {
                        div()
                            .id("references-error")
                            .test_support()
                            .child(text(format!("Couldn't load them: {e}"), 12., RED_SOFT))
                    }))
                    .when(references.is_empty() && self.references_error.as_ref().is_none_or(|(k, _)| *k != key), |d| {
                        d.child(text("No other table points at this row.", 12., MUTED))
                    })
                    .children(references.into_iter().map(|r| {
                        let (table, column) = r.source.rsplit_once('.').map(|(t, c)| (t.to_string(), c.to_string())).unwrap_or((r.source.clone(), String::new()));
                        let source = r.source.clone();
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .p(px(12.))
                            .rounded(px(10.))
                            .border_1()
                            .border_color(c(BORDER))
                            .bg(c(WELL))
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap(px(8.))
                                    .child(mono_text(table, 12.5, STRONG))
                                    .child(mono_text(format!(".{column}"), 11., DIM))
                                    .child(
                                        div()
                                            .ml_auto()
                                            .text_size(px(18.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(c(STRONG))
                                            .child(super::thousands(r.count)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("fk-{}", r.source)))
                                            .h(px(26.))
                                            .px(px(9.))
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .rounded(px(6.))
                                            .border_1()
                                            .border_color(c(LINE))
                                            .text_color(c(TEXT))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(CHIP_HOVER)))
                                            .child(icon(IconName::Columns2, 12., TEXT))
                                            .child("Open side by side")
                                            .on_click(cx.listener(move |this, _, window, cx| this.open_related(&source, window, cx))),
                                    )
                                    .child(mono_text(format!("WHERE {column} = {key_for_where}"), 10.5, FAINT).truncate()),
                            )
                    }))
                    .into_any_element()
            }
        };

        // ---- edit footer
        let footer = editing.then(|| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .px(px(16.))
                .py(px(12.))
                .border_t_1()
                .border_color(c(DIVIDER))
                .child(btn("cancel-edit", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                    this.editor = None;
                    cx.notify();
                })))
                .child(div().ml_auto().child(text(
                    match changed_count {
                        0 => "No change yet".to_string(),
                        1 => "1 field changed".to_string(),
                        n => format!("{n} fields changed"),
                    },
                    11.5,
                    DIM,
                )))
                .child(
                    btn_primary("save-draft", "Save as draft  ⌘↵")
                        .disabled(has_errors)
                        .on_click(cx.listener(|this, _, _, cx| this.save_draft(cx))),
                )
        });

        div()
            .id("inspector")
            .w(px(360.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(c(DIVIDER))
            .bg(c(PANEL))
            .child(header)
            .child(summary)
            .child(tab_bar)
            .child(div().id("insp-body").flex_1().min_h_0().pb(px(12.)).overflow_y_scrollbar().child(body))
            .children(footer)
            .into_any_element()
    }

    /// One line of the Fields tab: the column's name, key badge and type,
    /// then its value (or its editor).
    #[allow(clippy::too_many_arguments)]
    fn render_field(
        &self,
        i: usize,
        col: &Column,
        stored: &Row,
        shown: &Row,
        drafted: &[usize],
        deleted: bool,
        editor: Option<&RowEditor>,
        is_changed: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let editing = editor.is_some();
        let error = editor.and_then(|e| e.parsed(i, &self.data.as_ref().unwrap().columns, cx)).and_then(|r| r.err());
        let value = &shown.values[i];
        let value_el: AnyElement = match editor.and_then(|e| e.field(i)) {
            Some(FieldEditor::Choice { options, value, .. }) => seg_group()
                .border_color(if is_changed { ca(ACCENT_EDGE) } else { c(CONTROL) })
                .children(options.iter().map(|opt| {
                    let o = opt.clone();
                    seg(SharedString::from(format!("choice-{i}-{opt}")), opt.clone(), value == opt).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(e) = this.editor.as_mut() {
                            e.set_choice(i, o.clone());
                        }
                        cx.notify();
                    }))
                }))
                .into_any_element(),
            Some(FieldEditor::Text { input, .. }) => Input::new(input)
                .h(px(30.))
                .font_family(mono())
                .text_size(px(12.))
                .when(is_changed, |i| i.border_color(ca(ACCENT_EDGE)))
                .into_any_element(),
            Some(FieldEditor::Json { editor: state, .. }) => {
                let lines = state.read(cx).value().lines().count().max(1);
                div()
                    .w_full()
                    .h(px((lines as f32 * 19.5 + 20.).clamp(96., 300.)))
                    .py(px(10.))
                    .rounded(px(6.))
                    .bg(c(WELL))
                    .border_1()
                    .border_color(if error.is_some() {
                        ca(0xE5352B99)
                    } else if is_changed {
                        ca(ACCENT_EDGE)
                    } else {
                        c(CONTROL)
                    })
                    .child(Editor::new(state).appearance(false).h_full().font_family(mono()).text_size(px(11.5)))
                    .into_any_element()
            }
            None => {
                let color = if deleted || (editing && !col.editable) {
                    GONE
                } else if drafted.contains(&i) {
                    ACCENT_SOFT
                } else if value.is_none() {
                    FAINT
                } else {
                    BRIGHT
                };
                match value {
                    Some(v) if col.is_json() => code_block()
                        .w_full()
                        .px(px(10.))
                        .py(px(8.))
                        .text_color(c(if color == BRIGHT { CELL } else { color }))
                        .child(self.pretty_json(v))
                        .into_any_element(),
                    _ => {
                        let (nice, raw) = display_value(col, value.as_deref());
                        let copied = value.clone().unwrap_or_else(|| "NULL".into());
                        let group = SharedString::from(format!("frow-{i}"));
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .group(group.clone())
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(12.5))
                                            .text_color(c(color))
                                            .when(value.is_none(), |d| d.italic())
                                            .when(deleted, |d| d.line_through())
                                            .child(nice),
                                    )
                                    .child(
                                        div()
                                            .invisible()
                                            .group_hover(group, |s| s.visible())
                                            .child(
                                                row_icon_btn(SharedString::from(format!("copy-{}", col.name)), IconName::Copy, false)
                                                    .size(px(20.))
                                                    .tooltip(tip("Copy"))
                                                    .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))),
                                            ),
                                    ),
                            )
                            .children(raw.map(|r| text(r, 11., DIM)))
                            .into_any_element()
                    }
                }
            }
        };
        let was = (editing && is_changed && error.is_none()).then(|| stored.values[i].clone().unwrap_or_else(|| "NULL".into()));
        let label_color = if is_changed { ACCENT_SOFT } else { SUBTLE };
        div()
            .flex()
            .gap(px(12.))
            .px(px(16.))
            .py(px(7.))
            .border_l_2()
            .border_color(if is_changed { c(ACCENT2) } else { ca(0) })
            .font_family(mono())
            .child(
                div()
                    .w(px(112.))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .pt(px(if editor.and_then(|e| e.field(i)).is_some() { 7. } else { 1. }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .min_w_0()
                            .text_size(px(12.))
                            .text_color(c(label_color))
                            .child(div().truncate().child(col.name.clone()))
                            .children(key_badge(col)),
                    )
                    .child(div().text_size(px(10.)).text_color(c(FAINT)).child(col.ty.clone())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(3.))
                    .child(value_el)
                    .children(error.map(|e| text(e, 11., RED_SOFT)))
                    .children(was.map(|w| {
                        div()
                            .flex()
                            .gap(px(4.))
                            .text_size(px(11.))
                            .text_color(c(GONE))
                            .child(div().font_family(sans()).child("was"))
                            .child(div().line_through().child(w))
                    })),
            )
            .into_any_element()
    }
}

/// `PK` or `UQ` next to a key column's name.
fn key_badge(col: &Column) -> Option<Div> {
    let (label, fg, bg) = if col.primary_key {
        ("PK", YELLOW, YELLOW_WASH)
    } else if col.unique {
        ("UQ", ACCENT2, ACCENT_WASH)
    } else {
        return None;
    };
    Some(
        div()
            .flex_none()
            .px(px(3.))
            .rounded(px(3.))
            .bg(ca(bg))
            .text_color(c(fg))
            .font_family(sans())
            .text_size(px(9.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(label),
    )
}

/// The row as one JSON object, columns in table order: numbers and JSON
/// columns unquoted, everything else as strings.
fn shown_json(columns: &[Column], row: &Row) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    for (col, value) in columns.iter().zip(&row.values) {
        let v = match value {
            None => serde_json::Value::Null,
            Some(v) if col.is_json() || col.is_number() => serde_json::from_str(v).unwrap_or_else(|_| serde_json::Value::String(v.clone())),
            Some(v) => serde_json::Value::String(v.clone()),
        };
        map.insert(col.name.clone(), v);
    }
    serde_json::Value::Object(map)
}

fn copy_json_tab(value: &serde_json::Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

fn row_json(columns: &[Column], row: &Row) -> String {
    copy_json_tab(&shown_json(columns, row))
}

/// How a value reads in the Fields tab, and the raw form under it when
/// that differs: `12,000` over `raw 12000`, `15 Mar 2026, 10:34` over
/// `8 months ago`.
fn display_value(col: &Column, value: Option<&str>) -> (String, Option<String>) {
    let Some(v) = value else { return ("NULL".into(), None) };
    match col.kind {
        ColumnKind::Number if !col.primary_key && !col.unique => match v.parse::<u64>() {
            Ok(n) if n >= 10_000 => (super::thousands(n), Some(format!("raw {v}"))),
            _ => (v.to_string(), None),
        },
        ColumnKind::Timestamp => match parse_timestamp(v) {
            Some((y, m, d, hm)) => {
                const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
                let nice = match hm {
                    Some((h, min)) => format!("{d} {} {y}, {h:02}:{min:02}", MONTHS[m as usize - 1]),
                    None => format!("{d} {} {y}", MONTHS[m as usize - 1]),
                };
                (nice, Some(relative_days(days_from_civil(y, m, d))))
            }
            None => (v.to_string(), None),
        },
        _ => (v.to_string(), None),
    }
}

/// Year, month, day and, when present, hour and minute.
type DateParts = (i64, u32, u32, Option<(u32, u32)>);

/// `2026-03-15 10:34:58+01` → its [`DateParts`].
fn parse_timestamp(v: &str) -> Option<DateParts> {
    let (date, rest) = v.split_at_checked(10)?;
    let mut parts = date.split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let d: u32 = parts.next()?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let time = rest.trim_start_matches([' ', 'T']);
    let hm = (time.len() >= 5 && time.as_bytes()[2] == b':')
        .then(|| Some((time[0..2].parse().ok()?, time[3..5].parse().ok()?)))
        .flatten();
    Some((y, m, d, hm))
}

/// Days since 1970-01-01 of a calendar date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `today`, `3 days ago`, `in 2 months`…, from today's date.
fn relative_days(days: i64) -> String {
    let today = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64 / 86_400);
    relative_from(days - today)
}

fn relative_from(delta: i64) -> String {
    let n = delta.abs();
    let amount = match n {
        0 => return "today".into(),
        1 => return if delta < 0 { "yesterday".into() } else { "tomorrow".into() },
        2..=29 => format!("{n} days"),
        30..=364 => {
            let m = n / 30;
            format!("{m} month{}", if m > 1 { "s" } else { "" })
        }
        _ => {
            let y = n / 365;
            format!("{y} year{}", if y > 1 { "s" } else { "" })
        }
    };
    if delta < 0 { format!("{amount} ago") } else { format!("in {amount}") }
}

#[cfg(test)]
mod tests {
    use super::{days_from_civil, parse_timestamp, relative_from};

    #[test]
    fn reads_timestamps() {
        assert_eq!(parse_timestamp("2026-03-15 10:34:58+01"), Some((2026, 3, 15, Some((10, 34)))));
        assert_eq!(parse_timestamp("2026-03-15"), Some((2026, 3, 15, None)));
        assert_eq!(parse_timestamp("infinity"), None);
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(relative_from(-1), "yesterday");
        assert_eq!(relative_from(-45), "1 month ago");
        assert_eq!(relative_from(800), "in 2 years");
    }
}
