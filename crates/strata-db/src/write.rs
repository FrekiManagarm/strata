//! Apply: the only place Strata writes.

use strata_core::changeset::ChangeSet;
use strata_core::table::{StoredRow, TableRef};
use strata_drafts::{ChangeKind, Statement, apply_statements};
use tokio_postgres::Client;
use tokio_postgres::types::ToSql;

use crate::introspect::table_columns;
use crate::{Error, Result};

/// What Apply wrote.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Applied {
    /// The new rows as Postgres stored them, in the order they were added,
    /// their values as a page of the table would have them.
    pub inserted: Vec<StoredRow>,
    pub updated: usize,
    pub deleted: usize,
}

impl Applied {
    /// Rows inserted, updated and deleted.
    pub fn counts(&self) -> (usize, usize, usize) {
        (self.inserted.len(), self.updated, self.deleted)
    }
}

/// Run `changes` in one `READ WRITE` transaction: all of it, or nothing.
/// Each statement must touch exactly one row; otherwise the row changed
/// since it was loaded and everything is rolled back.
pub async fn apply(client: &mut Client, table: &TableRef, changes: &ChangeSet) -> Result<Applied> {
    apply_all(client, &[(table.clone(), changes.clone())]).await
}

/// [`apply`] for changes to several tables, still in one transaction.
/// A row changed since it was read fails with [`Error::Conflict`].
pub async fn apply_all(client: &mut Client, changes: &[(TableRef, ChangeSet)]) -> Result<Applied> {
    let mut batches: Vec<(&TableRef, Vec<String>, Vec<Statement>)> = vec![];
    for (table, set) in changes {
        let columns = table_columns(client, table).await?;
        let statements = apply_statements(table, &columns, set).map_err(Error::Refused)?;
        batches.push((table, columns.into_iter().map(|c| c.name).collect(), statements));
    }
    let tx = client.build_transaction().read_only(false).start().await?;
    let result = async {
        let mut applied = Applied::default();
        for (table, columns, statements) in &batches {
            for statement in statements {
                let params: Vec<&(dyn ToSql + Sync)> = statement.params.iter().map(|p| p as &(dyn ToSql + Sync)).collect();
                if statement.kind == ChangeKind::Insert {
                    let rows = tx.query(&statement.sql, &params).await?;
                    let [row] = rows.as_slice() else {
                        return Err(Error::Refused(format!(
                            "{table} didn't keep the new row: a trigger or a rule discarded it. Nothing was applied."
                        )));
                    };
                    applied.inserted.push(StoredRow { columns: columns.clone(), values: (0..row.len()).map(|i| row.get(i)).collect() });
                    continue;
                }
                let affected = tx.execute(&statement.sql, &params).await?;
                if affected != 1 {
                    return Err(Error::Conflict(format!(
                        "Row {} of {table} wasn't found: it was changed or deleted since it was loaded. Nothing was applied.",
                        statement.key
                    )));
                }
                match statement.kind {
                    ChangeKind::Delete => applied.deleted += 1,
                    _ => applied.updated += 1,
                }
            }
        }
        Ok(applied)
    }
    .await;
    match result {
        Ok(applied) => {
            // An answer from Postgres means it rolled back; no answer says nothing.
            tx.commit().await.map_err(|e| if e.as_db_error().is_some() { e.into() } else { Error::Unknown(Error::from(e).to_string()) })?;
            let tables: Vec<String> = batches.iter().map(|(t, ..)| t.to_string()).collect();
            tracing::info!(tables = %tables.join(", "), inserted = applied.inserted.len(), updated = applied.updated, deleted = applied.deleted, "draft applied");
            Ok(applied)
        }
        Err(e) => {
            let _ = tx.rollback().await;
            Err(e)
        }
    }
}
