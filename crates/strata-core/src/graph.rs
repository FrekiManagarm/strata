//! One row and its neighbours through foreign keys, for the relations graph:
//! the rows it points at (parents) on one side, the rows pointing at it
//! (children) on the other.

use crate::table::{Column, ColumnKind, TableRef};

/// Child rows fetched per referencing table; the rest is a count.
pub const CHILD_ROWS: usize = 3;

/// Columns shown on the center card.
pub const CENTER_FIELDS: usize = 8;

/// A row as the graph shows it: where it is and what titles it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphRow {
    pub table: TableRef,
    /// The primary key's value, as text.
    pub key: String,
    /// The title column's value, else the key.
    pub title: String,
}

/// A row the center points at, through `column`.
#[derive(Clone, Debug)]
pub struct Parent {
    pub column: String,
    pub row: GraphRow,
}

/// The rows of `table` pointing at the center through `column`: how many,
/// and the first few.
#[derive(Clone, Debug)]
pub struct Children {
    pub table: TableRef,
    pub column: String,
    pub count: u64,
    pub rows: Vec<GraphRow>,
}

#[derive(Clone, Debug)]
pub struct RowGraph {
    pub center: GraphRow,
    /// The primary key column, to find the row again in the data viewer.
    pub key_column: String,
    /// The first columns of the center row, `(name, value)`; `NULL` spelled out.
    pub fields: Vec<(String, String)>,
    pub parents: Vec<Parent>,
    pub children: Vec<Children>,
    /// The statements the graph ran, shown under it.
    pub sql: Vec<String>,
}

/// The text column whose value titles a row: a `name`, `title` or `label`
/// column (or one ending in `_name`…), else the first text column.
pub fn title_column(columns: &[Column]) -> Option<usize> {
    let candidates: Vec<usize> = (0..columns.len()).filter(|&i| columns[i].kind == ColumnKind::Text).collect();
    candidates
        .iter()
        .copied()
        .find(|&i| {
            let n = columns[i].name.to_lowercase();
            ["name", "title", "label"].iter().any(|k| n == *k || n.ends_with(&format!("_{k}")))
        })
        .or_else(|| candidates.first().copied())
}

#[cfg(test)]
mod tests {
    use super::title_column;
    use crate::table::{Column, ColumnKind};

    #[test]
    fn titles_prefer_name_like_text_columns() {
        let cols = [
            Column::new("id", "int8", ColumnKind::Number),
            Column::new("email", "text", ColumnKind::Text),
            Column::new("full_name", "text", ColumnKind::Text),
        ];
        assert_eq!(title_column(&cols), Some(2));
        assert_eq!(title_column(&cols[..2]), Some(1));
        assert_eq!(title_column(&cols[..1]), None);
    }
}
