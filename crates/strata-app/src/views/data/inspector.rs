//! Row details, in a pane beside the grid. The panel is built
//! from the table's schema: keys first, then the other columns, timestamps
//! and JSON, and the tables whose foreign keys point at the row.
//!
//! Fields are always live: each one gets an editor matching its kind
//! ([`RowEditor`]) and what is typed goes straight to the changeset, as a
//! draft. Nothing is sent before the review.

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::tabs::Side;
use super::{DataEvent, DataView};
use crate::ui::*;
use strata_core::catalog;
use strata_core::changeset::{NewRow, is_new_key};
use strata_core::json;
use strata_core::table::{Column, ColumnKind, ReadOnly, Row, RowKey, TableRef, Value};

// ---------------------------------------------------------------- editor

/// Text longer than this gets a field that grows instead of one line.
const ONE_LINE_CHARS: usize = 34;

/// The editor of one column, chosen from its kind.
enum FieldEditor {
    Text(Entity<InputState>),
    /// Long or multi-line text.
    Long(Entity<TextareaState>),
    /// An enum: one segmented button per label.
    Choice { options: Vec<String>, value: String },
    /// jsonb: a code editor; the value is validated as you type.
    Json(Entity<EditorState>),
}

struct Field {
    column: usize,
    /// The value in the database, and how the editor writes it: a field
    /// still showing it is unchanged (a `NULL` isn't an empty string).
    stored: Value,
    stored_text: String,
    editor: FieldEditor,
}

impl Field {
    /// The text currently in the editor.
    fn text(&self, cx: &App) -> String {
        match &self.editor {
            FieldEditor::Text(input) => input.read(cx).value().to_string(),
            FieldEditor::Long(input) => input.read(cx).value().to_string(),
            FieldEditor::Choice { value, .. } => value.clone(),
            FieldEditor::Json(editor) => editor.read(cx).value().to_string(),
        }
    }
}

/// How an editor writes `value`.
fn editor_text(col: &Column, value: &Value) -> String {
    match value {
        Some(v) if col.is_json() => json::pretty(v),
        Some(v) => v.clone(),
        None => String::new(),
    }
}

/// Whether an empty string is a value of the column's type. For the others
/// (numbers, dates, uuid, bool…), an emptied field means `NULL`.
fn holds_empty_text(col: &Column) -> bool {
    col.kind == ColumnKind::Text && ["text", "varchar", "bpchar", "char", "citext", "name"].iter().any(|t| col.ty.split('(').next() == Some(t))
}

/// The value typed as `text` in the field of `col`, or why it can't be one.
fn parse(col: &Column, text: &str, stored: &Value, stored_text: &str) -> Result<Value, String> {
    if text == stored_text {
        return Ok(stored.clone());
    }
    parse_text(col, text)
}

/// The value `text` is for `col`, or why it can't be one.
pub(super) fn parse_text(col: &Column, text: &str) -> Result<Value, String> {
    if text.trim().is_empty() && !holds_empty_text(col) {
        return Ok(None);
    }
    match &col.kind {
        ColumnKind::Json => json::compact(text).map(Some).map_err(|e| format!("Invalid JSON: {e}")),
        // Postgres files these with the numbers, but writes them otherwise
        // (`$1,234.50`, `public.users`): it is the judge of them.
        ColumnKind::Number if col.ty == "money" || col.ty.starts_with("reg") => Ok(Some(text.trim().to_string())),
        ColumnKind::Number => {
            let t = text.trim();
            if t.parse::<f64>().is_ok() {
                Ok(Some(t.to_string()))
            } else {
                Err(format!("{} must be a number", col.name))
            }
        }
        _ => Ok(Some(text.to_string())),
    }
}

/// What an empty field stands for. `given` is the draft of a new row's
/// column: left out, or a value.
fn placeholder(col: &Column, stored: &Value, given: Option<Option<&Value>>) -> SharedString {
    match given {
        Some(None) => col.when_omitted().into(),
        Some(Some(None)) => "NULL".into(),
        Some(Some(Some(_))) => "empty".into(),
        None if stored.is_none() || !holds_empty_text(col) => "NULL".into(),
        None => "empty".into(),
    }
}

/// The editors of the row in the inspector.
pub(super) struct RowEditor {
    pub key: RowKey,
    fields: Vec<Field>,
    _subscriptions: Vec<Subscription>,
}

impl RowEditor {
    /// Editors for the editable columns of a row, showing `shown` (drafts
    /// applied) over `stored`. A new row (`new`) has one for every column
    /// Postgres lets it set, its key included.
    fn new(key: RowKey, new: Option<&NewRow>, stored: &Row, shown: &Row, columns: &[Column], window: &mut Window, cx: &mut Context<DataView>) -> Self {
        let mut fields = vec![];
        let mut subscriptions = vec![];
        for (i, col) in columns.iter().enumerate().filter(|(_, c)| if new.is_some() { !c.generated } else { c.editable }) {
            let text = editor_text(col, &shown.values[i]);
            let placeholder = placeholder(col, &stored.values[i], new.map(|row| row.cells.get(&col.name)));
            let on_change = move |this: &mut DataView, event: &InputEvent, window: &mut Window, cx: &mut Context<DataView>| {
                if matches!(event, InputEvent::Change) {
                    this.stage_field(i, cx);
                    this.sync_placeholder(i, window, cx);
                }
            };
            let editor = match &col.kind {
                ColumnKind::Enum(options) => FieldEditor::Choice { options: options.clone(), value: text },
                ColumnKind::Json => {
                    let editor = cx.new(|cx| EditorState::new(window, cx).language("json").line_number(false).indent_guides(false).default_value(text));
                    subscriptions.push(cx.subscribe_in(&editor, window, move |this, _, e: &InputEvent, window, cx| on_change(this, e, window, cx)));
                    FieldEditor::Json(editor)
                }
                ColumnKind::Text if text.contains('\n') || text.chars().count() > ONE_LINE_CHARS => {
                    let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 8).placeholder(placeholder).default_value(text));
                    subscriptions.push(cx.subscribe_in(&input, window, move |this, _, e: &InputEvent, window, cx| on_change(this, e, window, cx)));
                    FieldEditor::Long(input)
                }
                _ => {
                    let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(text));
                    subscriptions.push(cx.subscribe_in(&input, window, move |this, _, e: &InputEvent, window, cx| on_change(this, e, window, cx)));
                    FieldEditor::Text(input)
                }
            };
            fields.push(Field {
                column: i,
                stored: stored.values[i].clone(),
                stored_text: editor_text(col, &stored.values[i]),
                editor,
            });
        }
        Self { key, fields, _subscriptions: subscriptions }
    }

    fn field(&self, column: usize) -> Option<&Field> {
        self.fields.iter().find(|f| f.column == column)
    }

    /// The value typed for `column`, or why it can't be one.
    fn parsed(&self, column: usize, columns: &[Column], cx: &App) -> Option<Result<Value, String>> {
        let field = self.field(column)?;
        Some(parse(&columns[column], &field.text(cx), &field.stored, &field.stored_text))
    }

    /// The first field that can't be drafted as typed, and why.
    pub fn error(&self, columns: &[Column], cx: &App) -> Option<String> {
        self.fields.iter().find_map(|f| self.parsed(f.column, columns, cx)?.err())
    }

    #[cfg(test)]
    pub fn text_input(&self, column: usize) -> Entity<InputState> {
        match self.field(column).map(|f| &f.editor) {
            Some(FieldEditor::Text(input)) => input.clone(),
            _ => panic!("column {column} has no one-line field"),
        }
    }

    /// Put the cursor in the field of `column`, if it takes text.
    pub(super) fn focus_column(&self, column: usize, window: &mut Window, cx: &mut App) {
        match self.field(column).map(|f| &f.editor) {
            Some(FieldEditor::Text(input)) => input.update(cx, |s, cx| s.focus(window, cx)),
            Some(FieldEditor::Long(input)) => input.update(cx, |s, cx| s.focus(window, cx)),
            Some(FieldEditor::Json(editor)) => editor.update(cx, |s, cx| s.focus(window, cx)),
            _ => {}
        }
    }

    /// Put the cursor in the first field that takes text.
    fn focus(&self, window: &mut Window, cx: &mut App) {
        for f in &self.fields {
            match &f.editor {
                FieldEditor::Text(input) => return input.update(cx, |s, cx| s.focus(window, cx)),
                FieldEditor::Long(input) => return input.update(cx, |s, cx| s.focus(window, cx)),
                _ => {}
            }
        }
    }
}

// ---------------------------------------------------------------- panel

/// How the panel groups columns, in display order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Keys,
    Fields,
    Timestamps,
    Json,
}

impl Group {
    const ALL: [Group; 4] = [Group::Keys, Group::Fields, Group::Timestamps, Group::Json];

    fn of(col: &Column) -> Self {
        if col.primary_key || col.foreign_key.is_some() {
            return Group::Keys;
        }
        match col.kind {
            ColumnKind::Timestamp => Group::Timestamps,
            ColumnKind::Json => Group::Json,
            _ => Group::Fields,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Group::Keys => "Keys",
            Group::Fields => "Fields",
            Group::Timestamps => "Timestamps",
            Group::Json => "JSON",
        }
    }
}

/// What the fields of one row are drawn from.
struct Shown<'a> {
    key: &'a RowKey,
    columns: &'a [Column],
    stored: &'a Row,
    /// `stored` with the drafts applied.
    row: Row,
    drafted: Vec<usize>,
    deleted: bool,
    /// Not stored yet.
    new: bool,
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
        let Some(pos) = self.selected.as_ref().and_then(|key| self.position_of(key)) else { return };
        let Some(next) = pos.checked_add_signed(delta).filter(|&i| i < self.row_count()) else { return };
        let Some(key) = self.key_at(next) else { return };
        self.grid_scroll.scroll_to_item(next, ScrollStrategy::Center);
        self.select(key, cx);
    }

    /// The row the inspector shows: the selected one, or the first when the
    /// selection is filtered out.
    pub(super) fn shown_key(&self) -> Option<RowKey> {
        self.data.as_ref()?;
        self.selected
            .clone()
            .filter(|k| self.stored_row(k).is_some())
            .or_else(|| self.key_at(0))
    }

    /// Keep the editors in step with the row on screen. Rows that can't be
    /// edited, are marked for deletion or are being applied have none.
    pub(super) fn sync_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self
            .shown_key()
            .filter(|k| self.inspector_open && self.read_only().is_none() && !self.is_applying() && !self.changes.is_deleted(k));
        if self.editor.as_ref().map(|e| &e.key) == key.as_ref() {
            return;
        }
        self.editor = None;
        let (Some(key), Some(data)) = (key, self.data.as_ref()) else { return };
        let Some(stored) = self.stored_row(&key).cloned() else { return };
        let columns = data.columns.clone();
        let mut shown = stored.clone();
        self.changes.apply_to(&key, &mut shown, &columns);
        let new = self.changes.new_row(&key);
        self.editor = Some(RowEditor::new(key.clone(), new, &stored, &shown, &columns, window, cx));
    }

    /// Open the inspector with the cursor in the row's first field.
    pub(super) fn start_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only().is_some() {
            return;
        }
        self.inspector_open = true;
        self.sync_editor(window, cx);
        if let Some(editor) = &self.editor {
            editor.focus(window, cx);
        }
        cx.notify();
    }

    /// Draft what is typed in the field of `column`. A value that can't be
    /// stored takes the field out of the draft (the inspector says why).
    fn stage_field(&mut self, column: usize, cx: &mut Context<Self>) {
        if self.read_only().is_some() || self.locked(cx) {
            return;
        }
        let (Some(editor), Some(data)) = (self.editor.as_ref(), self.data.as_ref()) else { return };
        let Some(typed) = editor.parsed(column, &data.columns, cx) else { return };
        let key = editor.key.clone();
        let columns = data.columns.clone();
        if is_new_key(&key) {
            let text = editor.field(column).map(|f| f.text(cx)).unwrap_or_default();
            return self.stage_new_field(&key, &columns[column], text, typed, cx);
        }
        self.remember_original(&key);
        let Some(stored) = self.stored_row(&key).cloned() else { return };
        let value = typed.unwrap_or_else(|_| stored.values[column].clone());
        self.changes.stage_row(&key, [(columns[column].name.clone(), value)], &stored, &columns);
        if !self.changes.is_edited(&key) && !self.changes.is_deleted(&key) {
            self.originals.remove(&key);
        }
        self.toast = None;
        cx.notify();
    }

    /// Emptying a field of a new row leaves its column to Postgres, whatever
    /// it stood for before: say so.
    fn sync_placeholder(&self, column: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(editor), Some(data)) = (&self.editor, &self.data) else { return };
        let (Some(row), Some(field)) = (self.changes.new_row(&editor.key), editor.field(column)) else { return };
        let col = &data.columns[column];
        let shown = placeholder(col, &field.stored, Some(row.cells.get(&col.name)));
        match &field.editor {
            FieldEditor::Text(input) => input.update(cx, |s, cx| s.set_placeholder(shown, window, cx)),
            FieldEditor::Long(input) => input.update(cx, |s, cx| s.set_placeholder(shown, window, cx)),
            FieldEditor::Choice { .. } | FieldEditor::Json(_) => {}
        }
    }

    /// Set a column of a new row to what is typed. An emptied field goes
    /// back to Postgres, unless `NULL` or an empty text was asked for. What
    /// can't be a value of the column is kept as typed: the review stops on
    /// it, even once another row is selected.
    fn stage_new_field(&mut self, key: &str, column: &Column, text: String, typed: Result<Value, String>, cx: &mut Context<Self>) {
        let given = self.changes.new_row(key).and_then(|r| r.cells.get(&column.name));
        let asked = given.is_some_and(|v| v.as_deref().unwrap_or_default().is_empty());
        let empty = text.is_empty() || matches!(typed, Ok(None));
        if empty && asked {
            return;
        }
        let value = (!empty).then(|| typed.unwrap_or(Some(text)));
        self.changes.set_new_cell(key, &column.name, value);
        self.toast = None;
        cx.notify();
    }

    /// Set a column of the new row in the inspector to `value`, or leave it
    /// to Postgres (`None`).
    fn set_new_cell(&mut self, column: &str, value: Option<Value>, cx: &mut Context<Self>) {
        let Some(key) = self.shown_key().filter(|_| !self.is_applying()) else { return };
        self.changes.set_new_cell(&key, column, value);
        // Its fields are built again, with what they now stand for.
        self.editor = None;
        self.toast = None;
        cx.notify();
    }

    fn pick_choice(&mut self, column: usize, choice: String, cx: &mut Context<Self>) {
        // In a new row, a second click leaves the column to Postgres again.
        let new = self.editor.as_ref().is_some_and(|e| is_new_key(&e.key));
        let field = self.editor.as_mut().and_then(|e| e.fields.iter_mut().find(|f| f.column == column));
        if let Some(Field { editor: FieldEditor::Choice { value, .. }, .. }) = field {
            *value = if new && *value == choice { String::new() } else { choice };
            self.stage_field(column, cx);
        }
    }

    /// Put the stored value back in the field of `column`.
    fn restore_field(&mut self, column: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.editor.as_mut().and_then(|e| e.fields.iter_mut().find(|f| f.column == column)) else {
            return;
        };
        let text = field.stored_text.clone();
        match &mut field.editor {
            FieldEditor::Text(input) => input.update(cx, |s, cx| s.set_value(text, window, cx)),
            FieldEditor::Long(input) => input.update(cx, |s, cx| s.set_value(text, window, cx)),
            FieldEditor::Json(editor) => editor.update(cx, |s, cx| s.set_value(text, window, cx)),
            FieldEditor::Choice { value, .. } => *value = text,
        }
        self.stage_field(column, cx);
    }

    /// Open `table` in the left pane, narrowed to `column = value`.
    fn open_filtered(&mut self, table: TableRef, column: &str, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.focus = Side::Left;
        if self.tabs.right.contains(&table) {
            self.tabs.move_to(Side::Left, &table);
        }
        self.open_table(table.clone(), window, cx);
        let condition = format!("{} = {}", strata_core::sql::ident(column), strata_core::sql::quote(value));
        self.where_input.update(cx, |input, cx| input.set_value(condition.clone(), window, cx));
        self.column_filters.clear();
        self.custom_where = condition;
        // The first row that comes back gets selected.
        self.selected = None;
        self.references = None;
        self.references_error = None;
        self.editor = None;
        self.inspector_open = true;
        self.reload(cx);
    }

    /// The table and column of the foreign key `source` (`table.column`).
    fn referencing(&self, source: &str) -> Option<(TableRef, String)> {
        let (name, column) = source.rsplit_once('.')?;
        let name = name.rsplit('.').next().unwrap_or(name);
        let path = catalog::locate(&self.catalog, &self.table)?;
        let table = catalog::schema_tables(path.schema).into_iter().find(|e| e.table.name == name)?.table.clone();
        Some((table, column.to_string()))
    }

    /// Open the table holding the foreign key `source`, on the rows pointing
    /// at row `key`: in place, or in the right pane when `beside`.
    fn open_related(&mut self, source: &str, key: &str, beside: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((table, column)) = self.referencing(source) else {
            self.toast = Some(super::Toast::Error(format!("Can't find {source} in the explorer.")));
            cx.notify();
            return;
        };
        if !beside {
            return self.open_filtered(table, &column, key, window, cx);
        }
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
        let panel = pane().id("inspector").test_support().w(px(320.)).flex_none().h_full();
        let (Some(data), Some(key)) = (self.data.as_ref(), self.shown_key()) else {
            return panel.p(px(PAD)).child(text("No row to show.", 12.5, SUBTLE)).into_any_element();
        };
        let columns = &data.columns;
        let stored = self.stored_row(&key).unwrap();
        let mut row = stored.clone();
        let drafted = self.changes.apply_to(&key, &mut row, columns);
        let shown = Shown {
            key: &key,
            columns,
            stored,
            row,
            drafted,
            deleted: self.changes.is_deleted(&key),
            new: is_new_key(&key),
        };
        let groups = Group::ALL.into_iter().filter_map(|group| {
            let fields: Vec<usize> = (0..columns.len()).filter(|&i| Group::of(&columns[i]) == group).collect();
            (!fields.is_empty()).then_some((group, fields))
        });
        let sections: Vec<AnyElement> = groups
            .map(|(group, fields)| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(text(group.label(), 12.5, STRONG).font_weight(FontWeight::SEMIBOLD))
                    .children(fields.into_iter().map(|i| self.render_field(i, &shown, cx)))
                    .into_any_element()
            })
            .collect();
        let related = data.single_key().filter(|_| !shown.new).map(|_| self.render_related(&key, cx).into_any_element());
        panel
            .child(self.render_row_header(&shown, cx))
            .child(
                div().id("insp-body").flex_1().min_h_0().overflow_y_scrollbar().child(
                    div().flex().flex_col().gap(px(20.)).px(px(PAD)).py(px(14.)).children(sections).children(related),
                ),
            )
            .child(self.render_row_footer(&shown, data.read_only_reason(), cx))
            .into_any_element()
    }

    /// The row's table, title and key, with its actions.
    fn render_row_header(&self, shown: &Shown, cx: &mut Context<Self>) -> impl IntoElement {
        let data = self.data.as_ref().unwrap();
        let columns = shown.columns;
        let key = shown.key.clone();
        let title_index = self.title_column_index(columns);
        let title = title_index
            .and_then(|i| shown.row.values[i].clone().filter(|v| !v.is_empty()))
            .map_or_else(|| if shown.new { "New row".into() } else { key.clone().into() }, |v| cell_preview(&v));
        let can_cycle = columns.iter().filter(|c| c.kind == ColumnKind::Text).count() > 1;
        let pos = self.position_of(&key);
        let total = self.row_count();
        let place = match data.single_key() {
            _ if shown.new => format!("{} · new row", self.table.name),
            Some(k) => format!("{}.{} = {key}", self.table.name, columns[k].name),
            None => format!("{} · row {}", self.table.name, pos.unwrap_or(0) + 1),
        };
        let at = pos.map(|p| format!(" ({} of {total})", p + 1)).unwrap_or_default();
        let (copy_key, copy_json, del) = (key.clone(), key.clone(), key.clone());
        let can_delete = data.read_only_reason().is_none() && !shown.deleted;
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(2.))
            .pl(px(PAD))
            .pr(px(10.))
            .pt(px(10.))
            .pb(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .id("insp-title")
                                    .truncate()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(if shown.deleted { GONE } else { STRONG }))
                                    .when(shown.deleted, |d| d.line_through())
                                    .child(title)
                                    .when_some(title_index.filter(|_| can_cycle), |d, i| {
                                        d.cursor_pointer()
                                            .tooltip(tip(format!("From {}. Click to title rows by another column.", columns[i].name)))
                                            .on_click(cx.listener(|this, _, _, cx| this.cycle_title(cx)))
                                    }),
                            ),
                    )
                    .child(
                        icon_btn("insp-prev", IconName::ChevronUp)
                            .test_support()
                            .when(pos.is_none_or(|p| p == 0), |d| d.opacity(0.35))
                            .tooltip(tip(format!("Previous row{at}")))
                            .on_click(cx.listener(|this, _, _, cx| this.step_row(-1, cx))),
                    )
                    .child(
                        icon_btn("insp-next", IconName::ChevronDown)
                            .test_support()
                            .when(pos.is_none_or(|p| p + 1 >= total), |d| d.opacity(0.35))
                            .tooltip(tip(format!("Next row{at}")))
                            .on_click(cx.listener(|this, _, _, cx| this.step_row(1, cx))),
                    )
                    .child(icon_btn("insp-close", IconName::X).tooltip(tip("Close (Esc)")).on_click(cx.listener(|this, _, _, cx| {
                        this.inspector_open = false;
                        cx.notify();
                    }))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(mono_text(place, 11.5, SUBTLE).min_w_0().truncate())
                    .when(data.single_key().is_some() && !shown.new, |d| {
                        d.child(
                            row_icon_btn("insp-copy-key", IconName::Copy, false)
                                .flex_none()
                                .tooltip(tip("Copy the primary key"))
                                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy_key.clone()))),
                        )
                    })
                    .child(div().flex_1())
                    .when(!shown.new, |d| {
                        d.child(
                            row_icon_btn("insp-copy", IconName::Braces, false)
                                .flex_none()
                                .tooltip(tip("Copy the row as JSON"))
                                .on_click(cx.listener(move |this, _, _, cx| this.copy_row_json(&copy_json, cx))),
                        )
                    })
                    .when(can_delete, |d| {
                        d.child(
                            row_icon_btn("insp-duplicate", IconName::CopyPlus, false)
                                .flex_none()
                                .test_support()
                                .tooltip(tip("Duplicate this row  ⌘D"))
                                .on_click(cx.listener(|this, _, window, cx| this.duplicate_row(window, cx))),
                        )
                        .child(
                            row_icon_btn("insp-del", IconName::Trash, true)
                                .flex_none()
                                .test_support()
                                .tooltip(tip(if shown.new { "Remove this new row" } else { "Delete this row" }))
                                .on_click(cx.listener(move |this, _, _, cx| this.toggle_delete(&del, cx))),
                        )
                    }),
            )
    }

    /// One column: its name and type, then its field, or its value when it
    /// can't be edited. A foreign key gets a button to the row it points at.
    fn render_field(&self, i: usize, shown: &Shown, cx: &mut Context<Self>) -> AnyElement {
        let col = &shown.columns[i];
        let value = &shown.row.values[i];
        let editor = self.editor.as_ref().filter(|e| e.key == *shown.key && !shown.deleted);
        let field = editor.and_then(|e| e.field(i));
        let error = editor.and_then(|e| e.parsed(i, shown.columns, cx)).and_then(|r| r.err());
        let changed = shown.drafted.contains(&i);
        let edge = if error.is_some() {
            c(RED)
        } else if changed {
            ca(ACCENT_EDGE)
        } else {
            ca(0)
        };
        let fill = c(if changed { DRAFT_BG } else { WELL });
        let input: AnyElement = match field.map(|f| &f.editor) {
            Some(FieldEditor::Choice { options, value }) => seg_group()
                .flex_1()
                .min_w_0()
                .flex_wrap()
                .border_1()
                .border_color(if changed { ca(ACCENT_EDGE) } else { ca(0) })
                .children(options.iter().map(|opt| {
                    let o = opt.clone();
                    seg_box(SharedString::from(format!("choice-{i}-{opt}")), value == opt)
                        .child(opt.clone())
                        .test_support()
                        .on_click(cx.listener(move |this, _, _, cx| this.pick_choice(i, o.clone(), cx)))
                }))
                .into_any_element(),
            Some(FieldEditor::Text(input)) => input_h(Input::new(input), 30.)
                .id(SharedString::from(format!("field-{}", col.name)))
                .rounded(px(8.))
                .bg(fill)
                .border_color(edge)
                .font_family(mono())
                .text_size(px(12.5))
                .into_any_element(),
            Some(FieldEditor::Long(input)) => Textarea::new(input)
                .rounded(px(8.))
                .bg(fill)
                .border_color(edge)
                .font_family(mono())
                .text_size(px(12.5))
                .into_any_element(),
            Some(FieldEditor::Json(state)) => {
                let lines = state.read(cx).value().lines().count().max(1);
                div()
                    .w_full()
                    .h(px((lines as f32 * 19.5 + 18.).clamp(56., 300.)))
                    .py(px(8.))
                    .rounded(px(8.))
                    .bg(fill)
                    .border_1()
                    .border_color(edge)
                    .overflow_hidden()
                    .child(Editor::new(state).appearance(false).h_full().font_family(mono()).text_size(px(11.5)))
                    .into_any_element()
            }
            // Computed by Postgres, or left to it.
            None if shown.new && !changed => self.render_value(i, col, &Some(col.when_omitted()), false),
            None => self.render_value(i, col, value, shown.deleted),
        };
        let mut about = col.ty.clone();
        if col.primary_key {
            about.push_str(" · primary key");
        } else if col.unique {
            about.push_str(" · unique");
        }
        // Fields with no placeholder to say what Postgres will store.
        if shown.new && !changed && matches!(field.map(|f| &f.editor), Some(FieldEditor::Choice { .. } | FieldEditor::Json(_))) {
            about.push_str(&format!(" · {}", col.when_omitted()));
        }
        let options = if shown.new && field.is_some() { self.render_new_cell_options(col, changed, cx) } else { vec![] };
        let was = (changed && !shown.new).then(|| shown.stored.values[i].as_deref().map_or("NULL".into(), cell_preview));
        let follow = col.foreign_key.clone().zip(value.clone()).map(|(fk, v)| {
            let target = TableRef::new(fk.schema, fk.table).on(&self.table.connection);
            div()
                .id(SharedString::from(format!("follow-{}", col.name)))
                .test_support()
                .flex_none()
                .max_w(px(130.))
                .h(px(28.))
                .px(px(9.))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(8.))
                .border_1()
                .border_color(c(LINE))
                .cursor_pointer()
                .hover(|s| s.bg(c(HOVER)).text_color(c(STRONG)))
                .text_size(px(12.))
                .text_color(c(TEXT))
                .child(div().min_w_0().truncate().child(target.name.clone()))
                .child(icon(IconName::ArrowRight, 12., SUBTLE))
                .tooltip(tip(format!("Go to the row where {}.{} = {}", target.name, fk.column, cell_preview(&v))))
                .on_click(cx.listener(move |this, _, window, cx| this.open_filtered(target.clone(), &fk.column, &v, window, cx)))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(8.))
                    .text_size(px(11.5))
                    .text_color(c(DIM))
                    .child(div().min_w_0().truncate().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(c(TEXT)).child(col.name.clone()))
                    .child(div().flex_none().max_w(px(150.)).truncate().when(was.is_none() && !shown.new, |d| d.ml_auto()).child(about))
                    .when(!options.is_empty(), |d| d.child(div().ml_auto().flex().flex_none().gap(px(8.)).children(options)))
                    .children(was.map(|w| {
                        div()
                            .id(SharedString::from(format!("was-{}", col.name)))
                            .test_support()
                            .ml_auto()
                            .min_w_0()
                            .flex()
                            .gap(px(5.))
                            .cursor_pointer()
                            .hover(|s| s.text_color(c(STRONG)))
                            .child(div().flex_none().child("was"))
                            .child(div().min_w_0().truncate().line_through().child(w))
                            .tooltip(tip("Put this value back"))
                            .on_click(cx.listener(move |this, _, window, cx| this.restore_field(i, window, cx)))
                    })),
            )
            .child(div().flex().items_start().gap(px(6.)).child(div().flex_1().min_w_0().flex().child(input)).children(follow))
            .children(error.map(|e| text(if shown.new { format!("{e}.") } else { format!("{e}. Not in the draft.") }, 11., RED_SOFT)))
            .into_any_element()
    }

    /// What typing can't say about a column of a new row: `NULL` or an empty
    /// text, instead of what Postgres would store; or neither, again.
    fn render_new_cell_options(&self, col: &Column, given: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let option = |id: &str, label: &'static str, hint: String, value: Option<Value>| {
            let name = col.name.clone();
            div()
                .id(SharedString::from(format!("{id}-{name}")))
                .test_support()
                .cursor_pointer()
                .hover(|s| s.text_color(c(STRONG)))
                .child(label)
                .tooltip(tip(hint))
                .on_click(cx.listener(move |this, _, _, cx| this.set_new_cell(&name, value.clone(), cx)))
                .into_any_element()
        };
        if given {
            return vec![option("reset", "Reset", format!("Leave it to Postgres: {}", col.when_omitted()), None)];
        }
        let mut out = vec![];
        if !col.not_null && col.default.is_some() {
            out.push(option("set-null", "NULL", "Store NULL instead of the default".into(), Some(None)));
        }
        if holds_empty_text(col) {
            out.push(option("set-empty", "Empty", "Store an empty text".into(), Some(Some(String::new()))));
        }
        out
    }

    /// A value that can't be edited, whole, with a copy button on hover.
    fn render_value(&self, i: usize, col: &Column, value: &Value, deleted: bool) -> AnyElement {
        let copied = value.clone().unwrap_or_else(|| "NULL".into());
        let content: SharedString = match value {
            Some(v) if col.is_json() => self.pretty_json(v),
            Some(v) => v.clone().into(),
            None => "NULL".into(),
        };
        let group = SharedString::from(format!("frow-{i}"));
        div()
            .group(group.clone())
            .relative()
            .w_full()
            .min_h(px(28.))
            .px(px(10.))
            .py(px(5.))
            .rounded(px(8.))
            .bg(c(SHEET))
            .font_family(mono())
            .text_size(px(12.5))
            .line_height(px(18.))
            .text_color(c(if deleted || value.is_none() { FAINT } else { MUTED }))
            .when(deleted, |d| d.line_through())
            .child(content)
            .child(
                div().absolute().top(px(3.)).right(px(3.)).rounded(px(7.)).bg(c(SHEET)).invisible().group_hover(group, |s| s.visible()).child(
                    row_icon_btn(SharedString::from(format!("copy-{}", col.name)), IconName::Copy, false)
                        .size(px(22.))
                        .tooltip(tip("Copy"))
                        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))),
                ),
            )
            .into_any_element()
    }

    /// The tables whose foreign keys point at the row, and the way to its
    /// relations graph.
    fn render_related(&self, key: &RowKey, cx: &mut Context<Self>) -> impl IntoElement {
        let loaded = self.references.as_ref().filter(|(k, _)| k == key).map(|(_, refs)| refs.clone());
        let error = self.references_error.as_ref().filter(|(k, _)| k == key).map(|(_, e)| e.clone());
        let note = match (&loaded, &error) {
            (_, Some(_)) => None,
            (None, _) => Some("Loading…"),
            (Some(refs), _) if refs.is_empty() => Some("No other table points at this row."),
            _ => None,
        };
        let graph_key = key.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div().flex().items_center().child(text("Referenced by", 12.5, STRONG).font_weight(FontWeight::SEMIBOLD)).child(
                    div()
                        .id("insp-graph")
                        .test_support()
                        .ml_auto()
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .h(px(24.))
                        .px(px(7.))
                        .mr(px(-7.))
                        .rounded(px(7.))
                        .text_size(px(12.))
                        .text_color(c(MUTED))
                        .hover(|s| s.bg(c(HOVER)).text_color(c(STRONG)))
                        .child(Icon::new(IconName::Workflow).size(px(13.)))
                        .child("Graph")
                        .tooltip(tip("This row's parents and children, through foreign keys"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.emit(DataEvent::OpenGraph {
                                table: this.table.clone(),
                                key: graph_key.clone(),
                            })
                        })),
                ),
            )
            .children(error.map(|e| div().id("references-error").test_support().child(text(format!("Couldn't load them: {e}"), 12., RED_SOFT))))
            .children(note.map(|n| text(n, 12., SUBTLE)))
            .children(loaded.unwrap_or_default().into_iter().map(|r| {
                let (table, column) = r.source.rsplit_once('.').map_or((r.source.clone(), String::new()), |(t, c)| (t.into(), format!(".{c}")));
                let (here, beside) = ((r.source.clone(), key.clone()), (r.source.clone(), key.clone()));
                div()
                    .id(SharedString::from(format!("fk-{}", r.source)))
                    .test_support()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .min_h(px(32.))
                    .pl(px(10.))
                    .pr(px(6.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(c(BORDER))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(HOVER)))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_baseline()
                            .child(mono_text(table, 12., STRONG).font_weight(FontWeight::MEDIUM))
                            .child(mono_text(column, 11., SUBTLE).min_w_0().truncate()),
                    )
                    .child(
                        row_icon_btn(SharedString::from(format!("beside-{}", r.source)), IconName::Columns2, false)
                            .flex_none()
                            .tooltip(tip("Open side by side"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_related(&beside.0, &beside.1, true, window, cx)
                            })),
                    )
                    .child(text(format!("{} row{}", super::thousands(r.count), if r.count == 1 { "" } else { "s" }), 12., SUBTLE).flex_none())
                    .child(icon(IconName::ChevronRight, 13., DIM))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_related(&here.0, &here.1, false, window, cx)))
            }))
    }

    /// What is pending on the row and the way to the review, or why the row
    /// can't be edited.
    fn render_row_footer(&self, shown: &Shown, read_only: Option<ReadOnly>, cx: &mut Context<Self>) -> impl IntoElement {
        let key = shown.key.clone();
        let pending = if shown.deleted {
            Some((RED, "Marked for deletion".to_string()))
        } else {
            match shown.drafted.len() {
                _ if shown.new => Some((ACCENT, "New row, not saved yet".to_string())),
                0 => None,
                1 => Some((ACCENT, "1 field changed".to_string())),
                n => Some((ACCENT, format!("{n} fields changed"))),
            }
        };
        let note = match read_only {
            None => "Edits stay drafts until you review them.".to_string(),
            Some(ReadOnly::Connection) => format!("{} is read-only. Fields are locked.", self.table.connection),
            Some(reason) => format!("{}. Fields are locked.", reason.label()),
        };
        action_bar()
            .min_h(px(44.))
            .map(|d| match pending {
                None => d.child(text(note, 12., SUBTLE)),
                Some((color, label)) => d
                    .child(led(color, 7.))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(12.5)).child(label))
                    .when(shown.deleted, |d| {
                        d.child(
                            small_btn("insp-restore", "Restore", false)
                                .test_support()
                                .on_click(cx.listener(move |this, _, _, cx| this.toggle_delete(&key, cx))),
                        )
                    })
                    .child(
                        small_btn("insp-review", "Review…", true)
                            .test_support()
                            .tooltip(tip("Check every pending change of this table, then apply  ⌘S"))
                            .on_click(cx.listener(|this, _, window, cx| this.review(window, cx))),
                    ),
            })
    }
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

#[cfg(test)]
mod tests {
    use super::parse;
    use strata_core::table::{Column, ColumnKind};

    #[test]
    fn an_untouched_or_emptied_field_keeps_null_apart_from_empty_text() {
        let text = Column::new("note", "varchar(20)", ColumnKind::Text);
        let uuid = Column::new("ref", "uuid", ColumnKind::Text);
        let number = Column::new("n", "int4", ColumnKind::Number);
        let stored = Some("x".to_string());

        assert_eq!(parse(&text, "", &None, ""), Ok(None), "still NULL");
        assert_eq!(parse(&text, "", &stored, "x"), Ok(Some(String::new())));
        assert_eq!(parse(&uuid, "", &stored, "x"), Ok(None));
        assert_eq!(parse(&number, "", &Some("4".into()), "4"), Ok(None));
        assert_eq!(parse(&number, " 5 ", &Some("4".into()), "4"), Ok(Some("5".into())));
        assert!(parse(&number, "4x", &Some("4".into()), "4").is_err());
    }

    #[test]
    fn json_put_back_by_hand_is_the_stored_json() {
        let col = Column::new("meta", "json", ColumnKind::Json);
        let stored = Some("{ \"a\":1 }".to_string());
        let pretty = super::editor_text(&col, &stored);
        assert_eq!(parse(&col, &pretty, &stored, &pretty), Ok(stored.clone()), "not reformatted");
        assert!(parse(&col, "{", &stored, &pretty).is_err());
    }
}
