//! Apply: the only place Strata writes.

use strata_core::changeset::ChangeSet;
use strata_core::table::TableRef;
use strata_drafts::apply_statements;
use tokio_postgres::Client;
use tokio_postgres::types::ToSql;

use crate::introspect::table_columns;
use crate::{Error, Result};

/// Run `changes` in one `READ WRITE` transaction: all of it, or nothing.
/// Each statement must touch exactly one row; otherwise the row changed
/// since it was loaded and everything is rolled back.
pub async fn apply(client: &mut Client, table: &TableRef, changes: &ChangeSet) -> Result<(usize, usize)> {
    let columns = table_columns(client, table).await?;
    let statements = apply_statements(table, &columns, changes).map_err(Error::Refused)?;
    let tx = client.build_transaction().read_only(false).start().await?;
    let result = async {
        let (mut updated, mut deleted) = (0, 0);
        for statement in &statements {
            let params: Vec<&(dyn ToSql + Sync)> = statement.params.iter().map(|p| p as &(dyn ToSql + Sync)).collect();
            let affected = tx.execute(&statement.sql, &params).await?;
            if affected != 1 {
                return Err(Error::Refused(format!(
                    "Row {} wasn't found: it was changed or deleted since it was loaded. Nothing was applied.",
                    statement.key
                )));
            }
            if statement.sql.starts_with("DELETE") {
                deleted += 1;
            } else {
                updated += 1;
            }
        }
        Ok((updated, deleted))
    }
    .await;
    match result {
        Ok(counts) => {
            tx.commit().await?;
            tracing::info!(%table, updated = counts.0, deleted = counts.1, "draft applied");
            Ok(counts)
        }
        Err(e) => {
            let _ = tx.rollback().await;
            Err(e)
        }
    }
}
