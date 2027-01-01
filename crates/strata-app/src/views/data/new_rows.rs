//! Rows added from the grid: drafts like the others, listed above the
//! loaded rows until Apply writes them.
//!
//! A new row has a provisional key ([`is_new_key`]) in place of a primary
//! key, and an all-`NULL` row as its stored version: the values given are
//! overlaid on it the way edits are on a stored row.

use std::collections::BTreeMap;

use gpui_kit::*;

use super::inspector::parse_text;
use super::{DataEvent, DataView, Toast};
use strata_core::changeset::{duplicate, is_new_key};
use strata_core::table::{ColumnDefault, Row, RowKey, StoredRow, TableRef, Value};

impl DataView {
    /// Whether rows can be added to the table on screen.
    pub(super) fn can_insert(&self) -> bool {
        self.data.as_ref().is_some_and(|d| d.read_only_reason().is_none())
    }

    /// Add an empty row, with the cursor in its first field.
    pub(super) fn insert_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add_row(BTreeMap::new(), window, cx);
    }

    /// Add a copy of the row in the inspector, drafts included.
    pub(super) fn duplicate_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(key), Some(data)) = (self.shown_key(), self.data.as_ref()) else { return };
        if self.changes.is_deleted(&key) {
            return;
        }
        let columns = &data.columns;
        let cells = match self.changes.new_row(&key) {
            // What it leaves to Postgres, its copy leaves too.
            Some(row) => {
                let copied = |name: &String| columns.iter().any(|c| c.name == *name && !c.primary_key && !c.unique);
                row.cells.iter().filter(|(name, _)| copied(name)).map(|(n, v)| (n.clone(), v.clone())).collect()
            }
            None => {
                let Some(mut row) = self.stored_row(&key).cloned() else { return };
                self.changes.apply_to(&key, &mut row, columns);
                duplicate(columns, &row)
            }
        };
        self.add_row(cells, window, cx);
    }

    fn add_row(&mut self, cells: BTreeMap<String, Value>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_insert() || self.locked(cx) {
            return;
        }
        let Some(columns) = self.data.as_ref().map(|d| d.columns.clone()) else { return };
        let given = |name: &str| cells.contains_key(name);
        let first = columns
            .iter()
            .position(|c| c.required() && !given(&c.name))
            .or_else(|| columns.iter().position(|c| !c.generated && c.default != Some(ColumnDefault::Auto)));
        let key = self.changes.add_row(cells);
        self.originals.insert(key.clone(), Row { values: vec![None; columns.len()] });
        self.popup = None;
        self.toast = None;
        self.show_new_row(key, first, window, cx);
    }

    /// Select the new row `key`, with the cursor in the field of `column`.
    fn show_new_row(&mut self, key: RowKey, column: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(at) = self.position_of(&key) {
            self.grid_scroll.scroll_to_item(at, ScrollStrategy::Center);
        }
        self.select(key, cx);
        self.inspector_open = true;
        self.sync_editor(window, cx);
        if let (Some(editor), Some(column)) = (&self.editor, column) {
            editor.focus_column(column, window, cx);
        }
        cx.notify();
    }

    /// The first value a new row lacks, or can't hold, and why.
    fn new_row_problem(&self) -> Option<(RowKey, usize, String)> {
        let columns = &self.data.as_ref()?.columns;
        self.changes.new_rows().iter().find_map(|row| {
            columns.iter().enumerate().find_map(|(i, col)| {
                let why = match row.cells.get(&col.name) {
                    None if col.required() => format!("{} is required", col.name),
                    Some(Some(text)) => parse_text(col, text).err()?,
                    _ => return None,
                };
                Some((row.key.clone(), i, why))
            })
        })
    }

    /// Show the pending changes for confirmation, unless one of them can't
    /// be applied as typed: it would be left out without a word.
    pub(super) fn review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Confirming the same drafts twice would insert the new rows twice.
        if self.applying.is_some() {
            return self.say_applying(cx);
        }
        if let Some((key, column, why)) = self.new_row_problem() {
            self.show_new_row(key, Some(column), window, cx);
            self.toast = Some(Toast::Error(why));
            return;
        }
        let error = match (&self.editor, &self.data) {
            (Some(editor), Some(data)) => editor.error(&data.columns, cx),
            _ => None,
        };
        match error {
            Some(e) => {
                self.toast = Some(Toast::Error(e));
                cx.notify();
            }
            None => cx.emit(DataEvent::ConfirmApply),
        }
    }

    /// Whether the drafts on screen are being applied, saying so if they are.
    /// They all leave the draft when it is done: a change made meanwhile
    /// would go with them, never sent.
    pub(super) fn locked(&mut self, cx: &mut Context<Self>) -> bool {
        let locked = self.is_applying();
        if locked {
            self.say_applying(cx);
        }
        locked
    }

    /// [`Self::locked`], without a word.
    pub(super) fn is_applying(&self) -> bool {
        self.applying.as_ref() == Some(&self.table)
    }

    fn say_applying(&mut self, cx: &mut Context<Self>) {
        self.toast = Some(Toast::Error("The last changes are still being applied.".into()));
        cx.notify();
    }

    /// Columns were loaded: if they aren't the ones the drafts were made on
    /// (someone altered the table), lay the rows kept with them out again.
    pub(super) fn follow_columns(&mut self) {
        let Some(data) = &self.data else { return };
        let names: Vec<String> = data.columns.iter().map(|c| c.name.clone()).collect();
        if self.layout == names {
            return;
        }
        for (key, row) in &mut self.originals {
            let fresh = data.row_by_key(key).filter(|_| !is_new_key(key));
            let value = |(i, name): (usize, &String)| match self.layout.iter().position(|n| n == name) {
                Some(before) => row.values[before].clone(),
                None => fresh.and_then(|r| r.values[i].clone()),
            };
            row.values = names.iter().enumerate().map(value).collect();
        }
        self.layout = names;
        self.written = None;
        let gone = self.changes.forget_missing_columns(&data.columns);
        self.originals.retain(|key, _| is_new_key(key) || self.changes.is_edited(key) || self.changes.is_deleted(key));
        if !gone.is_empty() {
            let (gone, table) = (gone.join(", "), &self.table.name);
            self.toast = Some(Toast::Error(format!("No longer in {table}, so dropped from your changes: {gone}.")));
        }
    }

    /// Apply wrote the drafts of `table`: drop them, wherever its tab is.
    /// `last` is the last row it inserted, as stored. The inspector shows it
    /// even when the filters or the page leave it out.
    pub(super) fn applied(&mut self, table: &TableRef, last: Option<StoredRow>, cx: &mut Context<Self>) {
        if *table != self.table {
            if let Some(parked) = self.parked.get_mut(table) {
                parked.changes.clear();
                parked.originals.clear();
                parked.selected = parked.selected.take().filter(|k| !is_new_key(k));
            }
            return;
        }
        let inserted = last.is_some();
        let columns = self.data.as_ref().map(|d| (d.single_key(), d.columns.clone()));
        let written = match (last, self.written.take()) {
            (Some(row), _) => columns.and_then(|(key, columns)| {
                let row = row.arranged(&columns)?;
                Some((row.values[key?].clone()?, row))
            }),
            // The row an earlier Apply left here may have changed since.
            (None, Some((key, mut row))) if !self.changes.is_deleted(&key) => columns.map(|(_, columns)| {
                self.changes.apply_to(&key, &mut row, &columns);
                (key, row)
            }),
            _ => None,
        };
        self.changes.clear();
        self.originals.clear();
        self.references = None;
        self.editor = None;
        self.reload(cx);
        if let (true, Some((key, _))) = (inserted, &written) {
            self.selected = Some(key.clone());
            self.inspector_open = self.inspector_open || !self.tabs.split();
        }
        self.written = written;
        self.forget_missing_selection(cx);
    }

    /// Leave a new row that is no longer in the draft.
    pub(super) fn forget_missing_selection(&mut self, cx: &mut Context<Self>) {
        if self.selected.as_ref().is_some_and(|k| is_new_key(k) && self.changes.new_row(k).is_none()) {
            self.selected = self.data.as_ref().filter(|d| !d.rows.is_empty()).map(|d| d.key_at(0));
            self.load_references(cx);
        }
    }

    // ------------------------------------------- rows as the grid lists them

    /// New rows, then the loaded ones.
    pub(super) fn row_count(&self) -> usize {
        self.changes.insert_count() + self.data.as_ref().map_or(0, |d| d.rows.len())
    }

    /// The key of the `i`th row of the grid.
    pub(super) fn key_at(&self, i: usize) -> Option<RowKey> {
        let new = self.changes.new_rows();
        match new.get(i) {
            Some(row) => Some(row.key.clone()),
            None => self.data.as_ref().filter(|d| i - new.len() < d.rows.len()).map(|d| d.key_at(i - new.len())),
        }
    }

    /// Where row `key` is in the grid.
    pub(super) fn position_of(&self, key: &str) -> Option<usize> {
        let new = self.changes.new_rows();
        if is_new_key(key) {
            return new.iter().position(|r| r.key == key);
        }
        Some(new.len() + self.data.as_ref()?.position_of(key)?)
    }
}
