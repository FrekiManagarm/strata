//! Draft changes to one table, waiting for the user to hit Apply.
//!
//! Strata never writes as you type: edits, deletes and new rows accumulate
//! here, are shown in the grid, and are sent to the backend in one
//! transaction when the user confirms.

use std::collections::BTreeMap;

use super::sql;
use super::table::{Column, Row, RowKey, TableRef, Value};

#[derive(Clone, Debug, Default)]
pub struct ChangeSet {
    /// New values per row, keyed by column name. Only cells that differ from
    /// the stored row are kept.
    edits: BTreeMap<RowKey, BTreeMap<String, Value>>,
    /// For each edited cell, the value it had when the user edited it. Apply
    /// only writes a cell that still holds it (optimistic concurrency): a
    /// change made by someone else meanwhile is never overwritten.
    expected: BTreeMap<RowKey, BTreeMap<String, Value>>,
    /// Rows to delete, in the order the user marked them.
    deletes: Vec<RowKey>,
    /// Rows to insert, in the order they were added.
    inserts: Vec<NewRow>,
    /// Rows ever added, so a provisional key is never used twice.
    added: u64,
}

/// A row to insert.
#[derive(Clone, Debug, PartialEq)]
pub struct NewRow {
    /// Its provisional key (see [`is_new_key`]).
    pub key: RowKey,
    /// The values given. A column that isn't here is left out of the
    /// `INSERT`, and Postgres decides; `None` is an explicit `NULL`.
    pub cells: BTreeMap<String, Value>,
}

/// Starts the provisional keys of new rows. Postgres refuses this character
/// in any text, so no stored row can have such a key.
const NEW_KEY: char = '\0';

/// Whether `key` is the provisional key of a new row. Never put it in SQL.
pub fn is_new_key(key: &str) -> bool {
    key.starts_with(NEW_KEY)
}

/// The values a copy of `row` starts with. The key, the unique columns and
/// the ones Postgres computes are left out: they can't be the same.
pub fn duplicate(columns: &[Column], row: &Row) -> BTreeMap<String, Value> {
    columns
        .iter()
        .zip(&row.values)
        .filter(|(c, _)| !c.primary_key && !c.unique && !c.generated)
        // A NULL only needs saying when Postgres would store something else.
        .filter(|(c, v)| v.is_some() || c.default.is_some())
        .map(|(c, v)| (c.name.clone(), v.clone()))
        .collect()
}

/// Rows a console write would touch, turned into a draft instead of run.
/// The UI stages them into the table's [`ChangeSet`] for review.
#[derive(Clone, Debug)]
pub struct DraftProposal {
    pub table: TableRef,
    pub columns: Vec<Column>,
    pub rows: Vec<DraftRow>,
}

impl DraftProposal {
    /// How many rows it would change: a row that already holds the values
    /// set isn't one.
    pub fn changed_rows(&self) -> usize {
        let at = |name: &str| self.columns.iter().position(|c| c.name == name);
        let changes = |row: &&DraftRow| match &row.action {
            DraftAction::Delete | DraftAction::Insert(_) => true,
            DraftAction::Update(cells) => cells.iter().any(|(name, to)| at(name).is_some_and(|i| row.stored.values[i] != *to)),
        };
        self.rows.iter().filter(changes).count()
    }

    /// Add these rows to `changes`: deletes are marked (never un-marked),
    /// updates are staged like inspector edits, new rows are added. Rows are identified by the
    /// primary key; without a single-column one, nothing is staged.
    pub fn stage_into(&self, changes: &mut ChangeSet) {
        let Some(key) = crate::table::paging_key(&self.columns).and_then(|k| self.columns.iter().position(|c| c.name == k.name))
        else {
            return;
        };
        for row in &self.rows {
            let id = row.stored.values[key].clone().unwrap_or_default();
            match &row.action {
                DraftAction::Insert(cells) => {
                    changes.add_row(cells.iter().cloned().collect());
                }
                DraftAction::Delete if !changes.is_deleted(&id) => changes.toggle_delete(&id),
                DraftAction::Delete => {}
                DraftAction::Update(cells) => changes.stage_row(&id, cells.iter().cloned(), &row.stored, &self.columns),
            }
        }
    }
}

/// One row of a [`DraftProposal`]: its stored values and what to do with it.
#[derive(Clone, Debug)]
pub struct DraftRow {
    pub stored: Row,
    pub action: DraftAction,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DraftAction {
    Delete,
    /// `(column, new value)` pairs, as the statement's `SET` computed them.
    Update(Vec<(String, Value)>),
    /// The values given, in table column order; the others are left to
    /// Postgres. `stored` is then all `NULL`.
    Insert(Vec<(String, Value)>),
}

/// One pending statement, as listed in the Apply dialog.
#[derive(Clone, Debug, PartialEq)]
pub enum RowChange {
    Update {
        key: RowKey,
        /// `(column, new value)` in table column order.
        cells: Vec<(String, Value)>,
        /// `(column, value when edited)`, same order as `cells`.
        expected: Vec<(String, Value)>,
    },
    Delete {
        key: RowKey,
    },
    Insert {
        /// Provisional: for display and error messages only.
        key: RowKey,
        /// `(column, value)` in table column order, only the ones given.
        cells: Vec<(String, Value)>,
    },
}

impl ChangeSet {
    pub fn is_empty(&self) -> bool {
        self.edits.is_empty() && self.deletes.is_empty() && self.inserts.is_empty()
    }

    /// Number of statements Apply would run.
    pub fn pending_count(&self) -> usize {
        self.update_count() + self.deletes.len() + self.inserts.len()
    }

    /// Updates that will run (an edited row that is also deleted only deletes).
    pub fn update_count(&self) -> usize {
        self.edits.keys().filter(|k| !self.is_deleted(k)).count()
    }

    pub fn delete_count(&self) -> usize {
        self.deletes.len()
    }

    pub fn insert_count(&self) -> usize {
        self.inserts.len()
    }

    /// Add a row to insert, with the values it starts with. Returns its
    /// provisional key.
    pub fn add_row(&mut self, cells: BTreeMap<String, Value>) -> RowKey {
        self.added += 1;
        let key = format!("{NEW_KEY}new-{}", self.added);
        self.inserts.push(NewRow { key: key.clone(), cells });
        key
    }

    /// The rows to insert, in the order they were added.
    pub fn new_rows(&self) -> &[NewRow] {
        &self.inserts
    }

    pub fn new_row(&self, key: &str) -> Option<&NewRow> {
        self.inserts.iter().find(|r| r.key == key)
    }

    /// Set a column of the new row `key`, or leave it to Postgres (`None`).
    pub fn set_new_cell(&mut self, key: &str, column: &str, value: Option<Value>) {
        let Some(row) = self.inserts.iter_mut().find(|r| r.key == key) else { return };
        match value {
            Some(v) => row.cells.insert(column.to_string(), v),
            None => row.cells.remove(column),
        };
    }

    /// Drop the values drafted for columns that aren't in `columns` any more:
    /// nothing could show or write them. Returns those columns' names.
    pub fn forget_missing_columns(&mut self, columns: &[Column]) -> Vec<String> {
        let known = |name: &str| columns.iter().any(|c| c.name == name);
        let mut gone = std::collections::BTreeSet::new();
        let cells = self.edits.values_mut().chain(self.inserts.iter_mut().map(|r| &mut r.cells));
        for cells in cells {
            gone.extend(cells.keys().filter(|n| !known(n)).cloned());
            cells.retain(|n, _| known(n));
        }
        self.expected.values_mut().for_each(|cells| cells.retain(|n, _| known(n)));
        self.edits.retain(|_, cells| !cells.is_empty());
        self.expected.retain(|_, cells| !cells.is_empty());
        gone.into_iter().collect()
    }

    pub fn is_deleted(&self, key: &str) -> bool {
        self.deletes.iter().any(|k| k == key)
    }

    pub fn deleted_keys(&self) -> &[RowKey] {
        &self.deletes
    }

    /// Mark a row for deletion, or restore it if it already was. A new row
    /// isn't stored yet: it just leaves the draft.
    pub fn toggle_delete(&mut self, key: &str) {
        if is_new_key(key) {
            self.inserts.retain(|r| r.key != key);
        } else if let Some(i) = self.deletes.iter().position(|k| k == key) {
            self.deletes.remove(i);
        } else {
            self.deletes.push(key.to_string());
        }
    }

    /// Record the user's draft for one row.
    ///
    /// `draft` holds the values from the inspector; cells equal to `stored`
    /// (the row as in the database) are dropped, so reverting a field by hand
    /// removes it from the changeset.
    pub fn stage_row(
        &mut self,
        key: &str,
        draft: impl IntoIterator<Item = (String, Value)>,
        stored: &Row,
        columns: &[Column],
    ) {
        let mut cells = self.edits.remove(key).unwrap_or_default();
        let mut expected = self.expected.remove(key).unwrap_or_default();
        for (name, value) in draft {
            let Some(i) = columns.iter().position(|c| c.name == name) else {
                continue;
            };
            if stored.values[i] == value {
                cells.remove(&name);
                expected.remove(&name);
            } else {
                expected.insert(name.clone(), stored.values[i].clone());
                cells.insert(name, value);
            }
        }
        if !cells.is_empty() {
            self.edits.insert(key.to_string(), cells);
            self.expected.insert(key.to_string(), expected);
        }
    }

    /// Record `(column, value read, new value)` for one row, when the
    /// values read are known without the whole row (an agent's reviewed
    /// proposal). Like [`ChangeSet::stage_row`], a cell whose new value is
    /// the one read is dropped, and Apply only writes cells that still hold
    /// the value read.
    pub fn stage_diff(&mut self, key: &str, cells: impl IntoIterator<Item = (String, Value, Value)>) {
        let mut edits = self.edits.remove(key).unwrap_or_default();
        let mut expected = self.expected.remove(key).unwrap_or_default();
        for (name, from, to) in cells {
            if from == to {
                continue;
            }
            expected.insert(name.clone(), from);
            edits.insert(name, to);
        }
        if !edits.is_empty() {
            self.edits.insert(key.to_string(), edits);
            self.expected.insert(key.to_string(), expected);
        }
    }

    /// Whether row `key` has values to overlay on the stored row: edited
    /// cells (not counting a delete), or a new row's.
    pub fn is_edited(&self, key: &str) -> bool {
        self.edits.contains_key(key) || self.new_row(key).is_some()
    }

    /// Overlay the draft on `row` and return the indices of edited columns.
    pub fn apply_to(&self, key: &str, row: &mut Row, columns: &[Column]) -> Vec<usize> {
        let Some(cells) = self.edits.get(key).or_else(|| Some(&self.new_row(key)?.cells)) else {
            return vec![];
        };
        let mut edited = vec![];
        for (i, col) in columns.iter().enumerate() {
            if let Some(v) = cells.get(&col.name) {
                row.values[i] = v.clone();
                edited.push(i);
            }
        }
        edited
    }

    /// Pending statements: updates, then deletes, then inserts, which can
    /// then take a unique value the others freed.
    pub fn changes(&self, columns: &[Column]) -> Vec<RowChange> {
        let mut out = vec![];
        for (key, cells) in &self.edits {
            if self.is_deleted(key) {
                continue;
            }
            let cells: Vec<(String, Value)> = columns
                .iter()
                .filter_map(|c| cells.get(&c.name).map(|v| (c.name.clone(), v.clone())))
                .collect();
            let before = self.expected.get(key);
            let expected = cells
                .iter()
                .map(|(name, _)| (name.clone(), before.and_then(|b| b.get(name)).cloned().flatten()))
                .collect();
            out.push(RowChange::Update {
                key: key.clone(),
                cells,
                expected,
            });
        }
        for key in &self.deletes {
            out.push(RowChange::Delete { key: key.clone() });
        }
        for row in &self.inserts {
            out.push(RowChange::Insert {
                key: row.key.clone(),
                cells: columns.iter().filter_map(|c| Some((c.name.clone(), row.cells.get(&c.name)?.clone()))).collect(),
            });
        }
        out
    }

    /// The statements Apply will run, for display.
    pub fn to_sql(&self, table: &TableRef, columns: &[Column], key_column: &Column) -> Vec<String> {
        let key_lit = |k: &str| sql::literal(key_column, &Some(k.to_string()));
        self.changes(columns)
            .into_iter()
            .map(|change| match change {
                RowChange::Update { key, cells, expected } => {
                    let col = |name: &str| columns.iter().find(|c| c.name == name).unwrap();
                    let set: Vec<String> = cells
                        .iter()
                        .map(|(name, v)| format!("{} = {}", sql::ident(name), sql::literal(col(name), v)))
                        .collect();
                    // The optimistic check Apply runs: each cell still holds
                    // the value the user saw.
                    let mut conds = vec![format!("{} = {}", sql::ident(&key_column.name), key_lit(&key))];
                    conds.extend(expected.iter().map(|(name, old)| match old {
                        None => format!("{} IS NULL", sql::ident(name)),
                        v => format!("{} = {}", sql::ident(name), sql::literal(col(name), v)),
                    }));
                    format!("UPDATE {} SET {} WHERE {};", table.sql(), set.join(", "), conds.join(" AND "))
                }
                RowChange::Delete { key } => {
                    format!("DELETE FROM {} WHERE {} = {};", table.sql(), sql::ident(&key_column.name), key_lit(&key))
                }
                RowChange::Insert { cells, .. } if cells.is_empty() => format!("INSERT INTO {} DEFAULT VALUES;", table.sql()),
                RowChange::Insert { cells, .. } => {
                    let names: Vec<String> = cells.iter().map(|(name, _)| sql::ident(name)).collect();
                    let values: Vec<String> = cells
                        .iter()
                        .map(|(name, v)| sql::literal(columns.iter().find(|c| c.name == *name).unwrap(), v))
                        .collect();
                    format!("INSERT INTO {} ({}) VALUES ({});", table.sql(), names.join(", "), values.join(", "))
                }
            })
            .collect()
    }

    pub fn clear(&mut self) {
        self.edits.clear();
        self.expected.clear();
        self.deletes.clear();
        self.inserts.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::ColumnKind;

    fn columns() -> Vec<Column> {
        vec![
            Column::new("id", "int8", ColumnKind::Number).primary_key(),
            Column::new("plan", "plan_t", ColumnKind::Text).editable(),
            Column::new("mrr", "int4", ColumnKind::Number).editable(),
        ]
    }

    fn row(id: &str, plan: &str, mrr: &str) -> Row {
        Row {
            values: vec![Some(id.into()), Some(plan.into()), Some(mrr.into())],
        }
    }

    #[test]
    fn diffs_stage_like_rows_and_keep_what_was_read() {
        let mut c = ChangeSet::default();
        c.stage_diff("1", [("plan".into(), Some("free".into()), Some("pro".into())), ("mrr".into(), Some("0".into()), Some("0".into()))]);
        c.stage_diff("2", [("mrr".into(), None, None)]);
        assert_eq!(
            c.changes(&columns()),
            vec![RowChange::Update {
                key: "1".into(),
                cells: vec![("plan".into(), Some("pro".into()))],
                expected: vec![("plan".into(), Some("free".into()))],
            }],
            "unchanged cells and rows are dropped"
        );
    }

    #[test]
    fn staging_drops_unchanged_cells() {
        let cols = columns();
        let stored = row("1", "pro", "2900");
        let mut cs = ChangeSet::default();
        cs.stage_row(
            "1",
            [("plan".into(), Some("team".into())), ("mrr".into(), Some("2900".into()))],
            &stored,
            &cols,
        );
        assert_eq!(cs.pending_count(), 1);
        let mut shown = stored.clone();
        assert_eq!(cs.apply_to("1", &mut shown, &cols), vec![1]);
        assert_eq!(shown.values[1].as_deref(), Some("team"));

        // Reverting the value by hand empties the changeset.
        cs.stage_row("1", [("plan".into(), Some("pro".into()))], &stored, &cols);
        assert!(cs.is_empty());
    }

    #[test]
    fn delete_wins_over_update() {
        let cols = columns();
        let mut cs = ChangeSet::default();
        cs.stage_row("1", [("plan".into(), Some("team".into()))], &row("1", "pro", "0"), &cols);
        cs.toggle_delete("1");
        assert_eq!(cs.update_count(), 0);
        assert_eq!(cs.pending_count(), 1);
        cs.toggle_delete("1");
        assert_eq!(cs.update_count(), 1);
    }

    #[test]
    fn generates_sql_in_column_order() {
        let cols = columns();
        let mut cs = ChangeSet::default();
        cs.stage_row(
            "7",
            [("mrr".into(), Some("100".into())), ("plan".into(), Some("team".into()))],
            &row("7", "pro", "0"),
            &cols,
        );
        cs.toggle_delete("9");
        let sql = cs.to_sql(&TableRef::new("public", "users"), &cols, &cols[0]);
        assert_eq!(
            sql,
            vec![
                "UPDATE public.users SET plan = 'team', mrr = 100 WHERE id = 7 AND plan = 'pro' AND mrr = 0;",
                "DELETE FROM public.users WHERE id = 9;",
            ]
        );
    }

    #[test]
    fn proposal_stages_updates_and_deletes() {
        let row = |id: &str, plan: &str| Row { values: vec![Some(id.into()), Some(plan.into()), Some("0".into())] };
        let proposal = DraftProposal {
            table: TableRef::new("public", "accounts"),
            columns: columns(),
            rows: vec![
                DraftRow { stored: row("1", "pro"), action: DraftAction::Update(vec![("plan".into(), Some("free".into()))]) },
                DraftRow { stored: row("2", "pro"), action: DraftAction::Delete },
            ],
        };
        assert_eq!(proposal.changed_rows(), 2);
        let mut changes = ChangeSet::default();
        changes.toggle_delete("2");
        proposal.stage_into(&mut changes);
        assert_eq!(changes.update_count(), 1);
        assert!(changes.is_deleted("2"), "an already deleted row stays deleted");
    }

    #[test]
    fn a_new_row_is_an_insert_of_the_values_given() {
        let table = TableRef::new("public", "users");
        let mut cs = ChangeSet::default();
        let key = cs.add_row(BTreeMap::new());
        assert!(is_new_key(&key) && !is_new_key("new-1") && !is_new_key("#1"));
        assert_eq!((cs.pending_count(), cs.insert_count(), cs.is_empty()), (1, 1, false));
        assert_eq!(cs.to_sql(&table, &columns(), &columns()[0]), ["INSERT INTO public.users DEFAULT VALUES;"]);

        cs.set_new_cell(&key, "mrr", Some(None));
        cs.set_new_cell(&key, "plan", Some(Some("it's".into())));
        assert_eq!(cs.to_sql(&table, &columns(), &columns()[0]), ["INSERT INTO public.users (plan, mrr) VALUES ('it''s', NULL);"]);
        let mut shown = Row { values: vec![None; 3] };
        assert_eq!(cs.apply_to(&key, &mut shown, &columns()), [1, 2], "an explicit NULL counts as given");

        cs.set_new_cell(&key, "mrr", None);
        assert_eq!(cs.new_rows()[0].cells.len(), 1, "back to Postgres's choice");
    }

    #[test]
    fn deleting_a_new_row_only_drops_it() {
        let mut cs = ChangeSet::default();
        let first = cs.add_row(BTreeMap::new());
        let second = cs.add_row(BTreeMap::new());
        cs.toggle_delete(&first);
        assert_eq!((cs.pending_count(), cs.delete_count()), (1, 0));
        assert_eq!(cs.new_rows()[0].key, second);
        cs.clear();
        assert!(cs.is_empty());
        let third = cs.add_row(BTreeMap::new());
        assert!(third != first && third != second, "keys are never reused");
    }

    #[test]
    fn inserts_come_after_updates_and_deletes() {
        let mut cs = ChangeSet::default();
        cs.add_row(BTreeMap::new());
        cs.toggle_delete("2");
        cs.stage_diff("1", [("plan".into(), Some("free".into()), Some("pro".into()))]);
        let kinds: Vec<&str> = cs
            .changes(&columns())
            .iter()
            .map(|c| match c {
                RowChange::Update { .. } => "update",
                RowChange::Delete { .. } => "delete",
                RowChange::Insert { .. } => "insert",
            })
            .collect();
        assert_eq!(kinds, ["update", "delete", "insert"]);
    }

    #[test]
    fn a_copy_leaves_out_what_cannot_be_the_same() {
        use crate::table::ColumnDefault;
        let text = |n: &str| Column::new(n, "text", ColumnKind::Text);
        let mut computed = text("slug");
        computed.generated = true;
        let columns = [
            text("id").primary_key(),
            text("email").unique(),
            computed,
            text("plan").default(ColumnDefault::Expression("'free'".into())),
            text("note"),
            text("name"),
        ];
        let some = |v: &str| Some(v.to_string());
        let row = Row { values: vec![some("1"), some("a@b.c"), some("a"), None, None, some("Ana")] };
        let cells: Vec<(String, Value)> = duplicate(&columns, &row).into_iter().collect();
        assert_eq!(cells, [("name".into(), some("Ana")), ("plan".into(), None)], "plan's NULL isn't its default");
    }
}
