//! Turns SQL into drafts, never into writes.
//!
//! - [`analyze`] reads a statement with the real Postgres parser
//!   (`pg_query`) and decides what Strata may do with it: run it as a read,
//!   turn it into a draft, or refuse it.
//! - [`apply_statements`] turns a reviewed [`ChangeSet`] into the
//!   parameterized statements the Apply transaction runs.
//!
//! Nothing here touches a database: `strata-db` executes what this crate
//! produces.

use pg_query::NodeEnum;
use pg_query::protobuf::{self, Node};
use strata_core::changeset::{ChangeSet, RowChange, is_new_key};
use strata_core::sql::ident;
use strata_core::table::{Column, TableRef};

/// Most rows a console write may turn into a draft.
pub const MAX_DRAFT_ROWS: usize = 5_000;

/// What Strata may do with a statement.
#[derive(Debug, PartialEq)]
pub enum Analysis {
    /// A read. `sql` is the statement alone (no trailing `;`), safe to wrap
    /// in `DECLARE … CURSOR FOR` when `cursor` is true (plain `SELECT`s).
    Read { sql: String, cursor: bool },
    /// An `UPDATE` or `DELETE`: it becomes a draft, see [`WritePlan`].
    Write(WritePlan),
    /// An `INSERT`: its rows become new rows of the draft, see [`InsertPlan`].
    Insert(InsertPlan),
    /// Anything else. Nothing runs; the message says why.
    Refused(String),
}

#[derive(Debug, PartialEq)]
pub enum WriteKind {
    Update,
    Delete,
}

/// How to turn a write into a draft: run [`WritePlan::preview_sql`], a
/// `SELECT` over the same rows, and read what the write would do.
#[derive(Debug, PartialEq)]
pub struct WritePlan {
    pub kind: WriteKind,
    /// The target table as written (`users`, `public.users`), quoted for
    /// SQL; the driver resolves it with `to_regclass`.
    pub relation: String,
    /// Columns an `UPDATE` sets, in `SET` order.
    pub set_columns: Vec<String>,
    /// Returns every column of the target row (`t.*`, in table order), then
    /// one column per entry of `set_columns` holding the new value. Capped
    /// at `MAX_DRAFT_ROWS + 1` rows so the caller can detect overflow.
    pub preview_sql: String,
}

/// How to turn an `INSERT` into new rows of a draft: read the values it
/// would give with [`InsertPlan::preview_sql`]. What it leaves out, or gives
/// as `DEFAULT`, stays up to Postgres.
#[derive(Debug, PartialEq)]
pub struct InsertPlan {
    /// The target table, like [`WritePlan::relation`].
    pub relation: String,
    /// The columns listed after the table, if any.
    columns: Option<Vec<String>>,
    pub source: InsertSource,
}

#[derive(Debug, PartialEq)]
pub enum InsertSource {
    /// `DEFAULT VALUES`: one row, nothing given.
    Defaults,
    /// One expression per column, `None` for `DEFAULT`.
    Values(Vec<Vec<Option<Node>>>),
    /// A query. How many columns it gives, only the server knows.
    Select(String),
}

impl InsertPlan {
    /// The columns the values go to, `width` of them, among the table's
    /// `columns`.
    pub fn targets<'a>(&self, columns: &'a [Column], width: usize) -> Result<Vec<&'a Column>, String> {
        let targets: Vec<&Column> = match &self.columns {
            Some(names) => names
                .iter()
                .map(|n| columns.iter().find(|c| c.name == *n).ok_or_else(|| format!("column \"{n}\" of relation {} does not exist", self.relation)))
                .collect::<Result<_, _>>()?,
            // Like Postgres: the first ones, in table order.
            None => columns.iter().take(width).collect(),
        };
        if width != targets.len() {
            let more = if width > targets.len() { "more expressions than target columns" } else { "more target columns than expressions" };
            return Err(format!("INSERT has {more}"));
        }
        for (i, column) in targets.iter().enumerate() {
            let given = match &self.source {
                InsertSource::Defaults => false,
                InsertSource::Values(rows) => rows.iter().any(|r| r[i].is_some()),
                InsertSource::Select(_) => true,
            };
            if given && column.generated {
                return Err(format!("Postgres computes {}: a new row can't set it", column.name));
            }
        }
        Ok(targets)
    }

    /// The `SELECT` that computes the values for `targets`, converted to the
    /// type of their column, in the order of the rows. At most
    /// `MAX_DRAFT_ROWS + 1` of them, so the caller can detect overflow.
    /// `None` when there is nothing to compute.
    pub fn preview_sql(&self, targets: &[&Column]) -> Result<Option<String>, String> {
        match &self.source {
            InsertSource::Defaults => Ok(None),
            InsertSource::Values(rows) => {
                let types = targets.iter().map(|c| type_name(c.rounded_type())).collect::<Result<Vec<_>, _>>()?;
                let cell = |(value, ty): (&Option<Node>, &protobuf::TypeName)| match value {
                    // Left to Postgres: the caller knows which ones.
                    None => null(),
                    Some(value) => node(NodeEnum::TypeCast(Box::new(protobuf::TypeCast {
                        arg: Some(Box::new(value.clone())),
                        type_name: Some(ty.clone()),
                        ..Default::default()
                    }))),
                };
                let list = |row: &Vec<Option<Node>>| node(NodeEnum::List(protobuf::List { items: row.iter().zip(&types).map(cell).collect() }));
                let select = protobuf::SelectStmt {
                    values_lists: rows.iter().map(list).collect(),
                    limit_option: protobuf::LimitOption::Default as i32,
                    op: protobuf::SetOperation::SetopNone as i32,
                    ..Default::default()
                };
                deparse(NodeEnum::SelectStmt(Box::new(select))).map(Some)
            }
            InsertSource::Select(sql) => {
                let names: Vec<String> = (0..targets.len()).map(|i| format!("c{i}")).collect();
                let casts: Vec<String> = targets.iter().zip(&names).map(|(c, n)| format!("CAST(s.{n} AS {})", c.rounded_type())).collect();
                Ok(Some(format!("SELECT {} FROM ({sql}) AS s ({}) LIMIT {}", casts.join(", "), names.join(", "), MAX_DRAFT_ROWS + 1)))
            }
        }
    }
}

/// The syntax tree of the type written `sql`.
fn type_name(sql: &str) -> Result<protobuf::TypeName, String> {
    let parsed = pg_query::parse(&format!("SELECT NULL::{sql}"), 0).map_err(|e| e.to_string())?;
    let select = parsed.protobuf.stmts.first().and_then(|s| s.stmt.as_ref()?.node.as_ref());
    let Some(NodeEnum::SelectStmt(select)) = select else { return Err(format!("unknown type {sql}")) };
    let Some(NodeEnum::ResTarget(target)) = select.target_list.first().and_then(|t| t.node.as_ref()) else {
        return Err(format!("unknown type {sql}"));
    };
    match target.val.as_ref().and_then(|v| v.node.as_ref()) {
        Some(NodeEnum::TypeCast(cast)) => cast.type_name.clone().ok_or_else(|| format!("unknown type {sql}")),
        _ => Err(format!("unknown type {sql}")),
    }
}

fn null() -> Node {
    node(NodeEnum::AConst(protobuf::AConst { isnull: true, ..Default::default() }))
}

/// Functions whose effects escape a rolled-back `READ ONLY` transaction
/// (signals to other sessions, session-level locks, server files, other
/// connections, replication slots…) or that only hold a session (sleeps).
/// Matched without a `pg_catalog.` prefix.
const FORBIDDEN_FUNCTIONS: &[&str] = &[
    "pg_cancel_backend",
    "pg_terminate_backend",
    "pg_reload_conf",
    "pg_rotate_logfile",
    "pg_promote",
    "pg_switch_wal",
    "pg_create_restore_point",
    "pg_log_backend_memory_contexts",
    "pg_sleep",
    "pg_sleep_for",
    "pg_sleep_until",
    "pg_advisory_lock",
    "pg_advisory_lock_shared",
    "pg_try_advisory_lock",
    "pg_try_advisory_lock_shared",
    "pg_advisory_unlock",
    "pg_advisory_unlock_shared",
    "pg_advisory_unlock_all",
    "pg_read_file",
    "pg_read_binary_file",
    "pg_stat_file",
    "pg_ls_dir",
    "pg_drop_replication_slot",
    "pg_copy_physical_replication_slot",
    "pg_copy_logical_replication_slot",
    "pg_replication_slot_advance",
    "pg_logical_slot_get_changes",
    "pg_logical_slot_get_binary_changes",
    "pg_logical_emit_message",
    "pg_import_system_collations",
    "lo_import",
    "lo_export",
    "lo_unlink",
];

/// Same, for whole families.
const FORBIDDEN_PREFIXES: &[&str] = &[
    "dblink",
    "pg_ls_",
    "pg_file_",
    "pg_stat_reset",
    "pg_stat_statements_reset",
    "pg_create_",
    "pg_replication_origin_",
    "pg_backup_",
    "pg_background_",
    "pg_wal_replay_",
];

/// Functions that run SQL given as text, or built from the names given: what
/// it calls escapes the lists above.
const SQL_TEXT_FUNCTIONS: &[&str] =
    &["query_to_xml", "query_to_xmlschema", "query_to_xml_and_xmlschema", "ts_stat", "connectby", "xpath_table"];

/// Every name `sql` may call as a function: the ones the parser reports,
/// and any name before a `(`. The parser alone misses the calls inside
/// `VALUES`, `ARRAY[…]`, `LIMIT` and a few other places.
fn called_functions(sql: &str, parsed: &pg_query::ParseResult) -> Vec<String> {
    let mut called = parsed.functions();
    called.extend(tokens(sql).windows(2).filter(|pair| pair[1] == "(").filter_map(|pair| name(pair[0])));
    called.sort();
    called
}

/// The name a token spells, if it is one. Not an operator:
/// `flags & (1 | 4)` calls nothing.
fn name(token: &str) -> Option<String> {
    match token.strip_prefix('"').and_then(|n| n.strip_suffix('"')) {
        Some(quoted) => Some(quoted.replace("\"\"", "\"")),
        None => token.starts_with(|c: char| c.is_alphabetic() || c == '_').then(|| token.to_ascii_lowercase()),
    }
}

/// Why `sql` calls a function that runs SQL Strata can't check, if it does.
/// `crosstab('SELECT …')`, the usual way to pivot, is fine when its queries
/// are written out: they are checked like any other.
fn unchecked_sql(sql: &str, parsed: &pg_query::ParseResult) -> Option<String> {
    let runs_text = |f: &String| SQL_TEXT_FUNCTIONS.contains(&f.rsplit('.').next().unwrap_or(f));
    if let Some(function) = called_functions(sql, parsed).into_iter().find(runs_text) {
        return Some(format!("{function}() runs SQL given as text, which Strata can't check"));
    }
    let tokens = tokens(sql);
    tokens.windows(2).enumerate().filter(|(_, pair)| pair[1] == "(").find_map(|(i, pair)| {
        let function = name(pair[0])?;
        let arguments = arguments(&tokens[i + 2..]);
        // `ts_rewrite(query, target, substitute)` runs nothing.
        if function == "ts_rewrite" && arguments.len() != 3 {
            return Some("ts_rewrite() with a query runs SQL given as text, which Strata can't check".into());
        }
        if !function.starts_with("crosstab") {
            return None;
        }
        arguments.iter().find_map(|argument| match argument {
            [number] if number.bytes().all(|b| b.is_ascii_digit()) => None,
            [text] if let Some(query) = literal(text) => match analyze(&query) {
                Ok(Analysis::Read { .. }) => None,
                Ok(Analysis::Refused(why)) => Some(format!("the query given to {function}() is refused: {}", why.trim_end_matches(" Nothing was run.").trim_end_matches('.'))),
                Ok(_) => Some(format!("the query given to {function}() is a write")),
                Err(why) => Some(format!("the query given to {function}() isn't valid SQL: {why}")),
            },
            _ => Some(format!("{function}() needs its queries written as plain text, 'SELECT …' or $$SELECT …$$, for Strata to check them")),
        })
    })
}

/// The arguments of a call, from the tokens after its `(`.
fn arguments<'a, 'b>(tokens: &'b [&'a str]) -> Vec<&'b [&'a str]> {
    let (mut depth, mut start, mut found) = (0, 0, vec![]);
    for (i, token) in tokens.iter().enumerate() {
        match *token {
            "(" | "[" => depth += 1,
            ")" if depth == 0 => {
                found.push(&tokens[start..i]);
                break;
            }
            ")" | "]" => depth -= 1,
            "," if depth == 0 => {
                found.push(&tokens[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    found
}

/// The text of a plain string constant: `'…'` or `$tag$…$tag$`. Not `E'…'`,
/// nor one with a backslash, which older settings read as an escape.
fn literal(token: &str) -> Option<String> {
    if let Some(quoted) = token.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')) {
        return (!quoted.contains('\\')).then(|| quoted.replace("''", "'"));
    }
    let tag = &token[..token.strip_prefix('$')?.find('$')? + 2];
    token.strip_prefix(tag)?.strip_suffix(tag).map(String::from)
}

/// The tokens of `sql` as written, without its comments.
fn tokens(sql: &str) -> Vec<&str> {
    let comments = [protobuf::Token::SqlComment as i32, protobuf::Token::CComment as i32];
    let Ok(scan) = pg_query::scan(sql) else { return vec![] };
    scan.tokens.iter().filter(|t| !comments.contains(&t.token)).filter_map(|t| sql.get(t.start as usize..t.end as usize)).collect()
}

/// A function called by a name spelled with Unicode escapes,
/// `U&"\0070g_sleep"(1)` or `U&"!0070g_sleep" UESCAPE '!' (1)`, if any.
fn escaped_call(sql: &str) -> Option<String> {
    let tokens = tokens(sql);
    tokens.iter().enumerate().find_map(|(i, name)| {
        let escaped = name.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("U&\""));
        let next = match tokens.get(i + 1) {
            Some(t) if t.eq_ignore_ascii_case("uescape") => tokens.get(i + 3),
            next => next,
        };
        (escaped && next == Some(&"(")).then(|| name.to_string())
    })
}

/// The first function `sql` calls that may have effects outside the
/// transaction, if any. A name spelled with Unicode escapes counts as one:
/// it could be any of them.
fn outside_function(sql: &str, parsed: &pg_query::ParseResult) -> Option<String> {
    let called = called_functions(sql, parsed).into_iter().find(|name| {
        let bare = name.strip_prefix("pg_catalog.").unwrap_or(name);
        // `public.dblink_exec`: extensions live in any schema.
        let bare = bare.rsplit('.').next().unwrap_or(bare);
        FORBIDDEN_FUNCTIONS.contains(&bare) || FORBIDDEN_PREFIXES.iter().any(|p| bare.starts_with(p))
    });
    called.or_else(|| escaped_call(sql))
}

/// Why the functions `sql` calls keep it from running, if they do.
fn forbidden_call(sql: &str, parsed: &pg_query::ParseResult) -> Option<String> {
    outside_function(sql, parsed)
        .map(|f| format!("{f}() acts outside the read-only transaction Strata runs queries in"))
        .or_else(|| unchecked_sql(sql, parsed))
}

/// Check that `condition` is a plain boolean expression, fit for the grid's
/// `WHERE (…)`. Parsed alone as `SELECT 1 WHERE (condition)`: closing the
/// parenthesis to add a clause (`UNION`, `FROM`, `ORDER BY`, `LIMIT`, a
/// second statement…) shows up as more than a WHERE and is refused, as is a
/// data-modifying CTE hidden in a subquery. A `--` comment is refused too:
/// it would swallow the rest of the line Strata appends (keyset condition,
/// `ORDER BY`, `LIMIT`).
pub fn check_condition(condition: &str) -> Result<(), String> {
    let refused = |why: &str| Err(format!("This filter isn't a plain condition ({why}). Nothing was run."));
    if let Ok(scan) = pg_query::scan(condition)
        && scan.tokens.iter().any(|t| t.token == protobuf::Token::SqlComment as i32)
    {
        return refused("`--` comments would hide the rest of the query");
    }
    let parsed = match pg_query::parse(&format!("SELECT 1 WHERE ({condition})"), 0) {
        Ok(p) => p,
        Err(e) => return Err(format!("This filter isn't valid SQL: {e}. Nothing was run.")),
    };
    let [raw] = parsed.protobuf.stmts.as_slice() else {
        return refused("more than one statement");
    };
    let Some(NodeEnum::SelectStmt(select)) = raw.stmt.as_ref().and_then(|n| n.node.as_ref()) else {
        return refused("not an expression");
    };
    let only_where = select.op == protobuf::SetOperation::SetopNone as i32
        && select.target_list.len() == 1
        && select.from_clause.is_empty()
        && select.where_clause.is_some()
        && select.distinct_clause.is_empty()
        && select.into_clause.is_none()
        && select.group_clause.is_empty()
        && select.having_clause.is_none()
        && select.window_clause.is_empty()
        && select.values_lists.is_empty()
        && select.sort_clause.is_empty()
        && select.limit_count.is_none()
        && select.limit_offset.is_none()
        && select.locking_clause.is_empty()
        && select.with_clause.is_none();
    if !only_where {
        return refused("it adds clauses beyond WHERE");
    }
    if !parsed.dml_tables().is_empty() {
        return refused("it modifies data");
    }
    if let Some(why) = forbidden_call(condition, &parsed) {
        return refused(&why);
    }
    Ok(())
}

/// Classify `sql`. `Err` carries the parser's message when the text isn't
/// valid SQL; the caller can ask the server for the error position.
pub fn analyze(sql: &str) -> Result<Analysis, String> {
    let parsed = pg_query::parse(sql, 0).map_err(|e| e.to_string())?;
    let stmts = &parsed.protobuf.stmts;
    let raw = match stmts.as_slice() {
        [] => return Ok(Analysis::Refused("Nothing to run.".into())),
        [one] => one,
        _ => return Ok(refuse("Run one statement at a time")),
    };
    let Some(node) = raw.stmt.as_ref().and_then(|n| n.node.as_ref()) else {
        return Ok(Analysis::Refused("Nothing to run.".into()));
    };
    let text = statement_text(sql, raw);
    if let Some(why) = forbidden_call(sql, &parsed) {
        return Ok(refuse(&why));
    }
    Ok(match node {
        NodeEnum::SelectStmt(select) => {
            if select.into_clause.is_some() {
                refuse("SELECT … INTO creates a table")
            } else if !parsed.dml_tables().is_empty() {
                refuse("Data-modifying CTEs (WITH … UPDATE/DELETE/INSERT) can't become drafts yet")
            } else {
                Analysis::Read { sql: text, cursor: true }
            }
        }
        NodeEnum::ExplainStmt(explain) => {
            let analyzes = explain.options.iter().any(|o| {
                matches!(&o.node, Some(NodeEnum::DefElem(d)) if d.defname == "analyze")
            });
            let inner_is_select = matches!(
                explain.query.as_ref().and_then(|q| q.node.as_ref()),
                Some(NodeEnum::SelectStmt(_))
            );
            if analyzes && (!inner_is_select || !parsed.dml_tables().is_empty()) {
                refuse("EXPLAIN ANALYZE runs the statement")
            } else {
                Analysis::Read { sql: text, cursor: false }
            }
        }
        NodeEnum::VariableShowStmt(_) => Analysis::Read { sql: text, cursor: false },
        NodeEnum::UpdateStmt(update) => plan_update(update),
        NodeEnum::DeleteStmt(delete) => plan_delete(delete),
        NodeEnum::InsertStmt(insert) => plan_insert(insert, &called_functions(sql, &parsed)),
        _ => refuse(&format!("{} statements never run from Strata", statement_label(node))),
    })
}

fn refuse(why: &str) -> Analysis {
    Analysis::Refused(format!("{why}. Nothing was run."))
}

/// The statement's own text, without surrounding whitespace or `;`.
fn statement_text(sql: &str, raw: &protobuf::RawStmt) -> String {
    let start = raw.stmt_location.max(0) as usize;
    let end = if raw.stmt_len == 0 { sql.len() } else { start + raw.stmt_len as usize };
    sql.get(start..end).unwrap_or(sql).trim().trim_end_matches(';').trim().to_string()
}

/// `UpdateStmt` → `UPDATE`, for messages.
fn statement_label(node: &NodeEnum) -> String {
    let name = format!("{node:?}");
    let name = name.split('(').next().unwrap_or("This");
    let words: Vec<String> = name
        .trim_end_matches("Stmt")
        .chars()
        .fold(String::new(), |mut acc, c| {
            if c.is_uppercase() && !acc.is_empty() {
                acc.push(' ');
            }
            acc.push(c);
            acc
        })
        .split(' ')
        .map(|w| w.to_uppercase())
        .collect();
    words.join(" ")
}

fn plan_update(update: &protobuf::UpdateStmt) -> Analysis {
    if update.with_clause.is_some() {
        return refuse("UPDATE with a WITH clause can't become a draft yet");
    }
    if update.returning_clause.as_ref().is_some_and(|r| !r.exprs.is_empty()) {
        return refuse("UPDATE … RETURNING can't become a draft");
    }
    if update.where_clause.is_none() {
        return refuse("UPDATE without a WHERE would touch every row; add a WHERE");
    }
    let Some(relation) = &update.relation else {
        return refuse("UPDATE without a table");
    };
    let mut set_columns = vec![];
    let mut targets = vec![row_star(relation)];
    for (i, target) in update.target_list.iter().enumerate() {
        let Some(NodeEnum::ResTarget(t)) = &target.node else {
            return refuse("Unsupported SET clause");
        };
        if !t.indirection.is_empty() {
            return refuse("SET on an array element or field can't become a draft yet");
        }
        match t.val.as_ref().and_then(|v| v.node.as_ref()) {
            Some(NodeEnum::MultiAssignRef(_)) => {
                return refuse("SET (a, b) = (…) can't become a draft yet; set each column on its own");
            }
            Some(NodeEnum::SetToDefault(_)) => return refuse("SET … = DEFAULT can't become a draft yet"),
            None => return refuse("Unsupported SET clause"),
            Some(_) => {}
        }
        set_columns.push(t.name.clone());
        targets.push(node(NodeEnum::ResTarget(Box::new(protobuf::ResTarget {
            name: format!("__strata_new_{i}"),
            val: t.val.clone(),
            ..Default::default()
        }))));
    }
    let mut from = vec![node(NodeEnum::RangeVar(relation.clone()))];
    from.extend(update.from_clause.iter().cloned());
    match preview(targets, from, update.where_clause.clone()) {
        Ok(preview_sql) => Analysis::Write(WritePlan {
            kind: WriteKind::Update,
            relation: relation_sql(relation),
            set_columns,
            preview_sql,
        }),
        Err(e) => Analysis::Refused(format!("Couldn't prepare the draft: {e}")),
    }
}

fn plan_insert(insert: &protobuf::InsertStmt, called: &[String]) -> Analysis {
    if insert.with_clause.is_some() {
        return refuse("INSERT with a WITH clause can't become a draft yet; put the WITH after INSERT INTO …, before its SELECT");
    }
    if insert.on_conflict_clause.is_some() {
        return refuse("INSERT … ON CONFLICT can't become a draft: what it does depends on the rows there when it runs");
    }
    if insert.returning_clause.as_ref().is_some_and(|r| !r.exprs.is_empty()) {
        return refuse("INSERT … RETURNING can't become a draft");
    }
    if ![protobuf::OverridingKind::OverridingNotSet as i32, protobuf::OverridingKind::Undefined as i32].contains(&insert.r#override) {
        return refuse("INSERT … OVERRIDING can't become a draft yet");
    }
    if called.iter().any(|f| f.rsplit('.').next() == Some("nextval")) {
        return refuse("nextval() would advance the sequence before you review the rows; leave the column out, or give DEFAULT");
    }
    let Some(relation) = &insert.relation else {
        return refuse("INSERT without a table");
    };
    let mut columns = vec![];
    for target in &insert.cols {
        let Some(NodeEnum::ResTarget(t)) = &target.node else {
            return refuse("Unsupported column list");
        };
        if !t.indirection.is_empty() {
            return refuse("INSERT into an array element or field can't become a draft yet");
        }
        if columns.contains(&t.name) {
            return refuse(&format!("Column {} is given twice", t.name));
        }
        columns.push(t.name.clone());
    }
    let source = match insert.select_stmt.as_ref().and_then(|s| s.node.as_ref()) {
        None => InsertSource::Defaults,
        Some(NodeEnum::SelectStmt(select)) if is_plain_values(select) => match values(select) {
            Ok(rows) => InsertSource::Values(rows),
            Err(why) => return refuse(&why),
        },
        Some(select) => {
            let sql = match deparse(select.clone()) {
                Ok(sql) => sql,
                Err(e) => return Analysis::Refused(format!("Couldn't prepare the draft: {e}")),
            };
            // A read of its own: no data-modifying CTE inside.
            match analyze(&sql) {
                Ok(Analysis::Read { sql, cursor: true }) => InsertSource::Select(sql),
                Ok(Analysis::Refused(why)) => return Analysis::Refused(why),
                _ => return refuse("Only INSERT … VALUES and INSERT … SELECT can become drafts"),
            }
        }
    };
    Analysis::Insert(InsertPlan { relation: relation_sql(relation), columns: (!columns.is_empty()).then_some(columns), source })
}

/// `VALUES (…), (…)` and nothing else (it can take an `ORDER BY`, a
/// `LIMIT`…).
fn is_plain_values(select: &protobuf::SelectStmt) -> bool {
    !select.values_lists.is_empty()
        && select.sort_clause.is_empty()
        && select.limit_count.is_none()
        && select.limit_offset.is_none()
        && select.with_clause.is_none()
        && select.locking_clause.is_empty()
}

/// The rows of a `VALUES`, all of the same length.
fn values(select: &protobuf::SelectStmt) -> Result<Vec<Vec<Option<Node>>>, String> {
    if select.values_lists.len() > MAX_DRAFT_ROWS {
        return Err(format!("This would add more than {MAX_DRAFT_ROWS} rows, too many to review as a draft"));
    }
    let mut rows: Vec<Vec<Option<Node>>> = vec![];
    for list in &select.values_lists {
        let Some(NodeEnum::List(list)) = &list.node else { return Err("Unsupported VALUES".into()) };
        let cell = |n: &Node| (!matches!(n.node, Some(NodeEnum::SetToDefault(_)))).then(|| n.clone());
        rows.push(list.items.iter().map(cell).collect());
    }
    if rows.iter().any(|r| r.len() != rows[0].len()) {
        return Err("VALUES lists must all be the same length".into());
    }
    Ok(rows)
}

fn plan_delete(delete: &protobuf::DeleteStmt) -> Analysis {
    if delete.with_clause.is_some() {
        return refuse("DELETE with a WITH clause can't become a draft yet");
    }
    if delete.returning_clause.as_ref().is_some_and(|r| !r.exprs.is_empty()) {
        return refuse("DELETE … RETURNING can't become a draft");
    }
    if delete.where_clause.is_none() {
        return refuse("DELETE without a WHERE would touch every row; add a WHERE");
    }
    let Some(relation) = &delete.relation else {
        return refuse("DELETE without a table");
    };
    let mut from = vec![node(NodeEnum::RangeVar(relation.clone()))];
    from.extend(delete.using_clause.iter().cloned());
    match preview(vec![row_star(relation)], from, delete.where_clause.clone()) {
        Ok(preview_sql) => Analysis::Write(WritePlan {
            kind: WriteKind::Delete,
            relation: relation_sql(relation),
            set_columns: vec![],
            preview_sql,
        }),
        Err(e) => Analysis::Refused(format!("Couldn't prepare the draft: {e}")),
    }
}

fn node(n: NodeEnum) -> Node {
    Node { node: Some(n) }
}

fn string(s: &str) -> Node {
    node(NodeEnum::String(protobuf::String { sval: s.to_string() }))
}

/// `alias.*`, `schema.table.*` or `table.*`: every column of the target row.
fn row_star(relation: &protobuf::RangeVar) -> Node {
    let mut fields = vec![];
    if let Some(alias) = &relation.alias {
        fields.push(string(&alias.aliasname));
    } else {
        if !relation.schemaname.is_empty() {
            fields.push(string(&relation.schemaname));
        }
        fields.push(string(&relation.relname));
    }
    fields.push(node(NodeEnum::AStar(protobuf::AStar {})));
    node(NodeEnum::ResTarget(Box::new(protobuf::ResTarget {
        val: Some(Box::new(node(NodeEnum::ColumnRef(protobuf::ColumnRef { fields, location: 0 })))),
        ..Default::default()
    })))
}

fn relation_sql(relation: &protobuf::RangeVar) -> String {
    if relation.schemaname.is_empty() {
        ident(&relation.relname)
    } else {
        format!("{}.{}", ident(&relation.schemaname), ident(&relation.relname))
    }
}

/// Deparse `SELECT targets FROM from WHERE where_clause LIMIT n`. Built as a
/// syntax tree, so the expressions come out exactly as the user wrote them.
fn preview(targets: Vec<Node>, from: Vec<Node>, where_clause: Option<Box<Node>>) -> Result<String, String> {
    let select = protobuf::SelectStmt {
        target_list: targets,
        from_clause: from,
        where_clause,
        limit_option: protobuf::LimitOption::Default as i32,
        op: protobuf::SetOperation::SetopNone as i32,
        ..Default::default()
    };
    let sql = deparse(NodeEnum::SelectStmt(Box::new(select)))?;
    Ok(format!("{sql} LIMIT {}", MAX_DRAFT_ROWS + 1))
}

/// The SQL of one statement's syntax tree.
fn deparse(statement: NodeEnum) -> Result<String, String> {
    let tree = protobuf::ParseResult {
        version: pg_query::parse("SELECT 1", 0).map_err(|e| e.to_string())?.protobuf.version,
        stmts: vec![protobuf::RawStmt {
            stmt: Some(Box::new(node(statement))),
            stmt_location: 0,
            stmt_len: 0,
        }],
    };
    pg_query::deparse(&tree, Default::default()).map_err(|e| e.to_string())
}

/// One statement of the Apply transaction. Values are bound as text
/// parameters and cast by Postgres (`$1::text::bigint`), never interpolated.
#[derive(Debug, PartialEq)]
pub struct Statement {
    pub sql: String,
    pub params: Vec<Option<String>>,
    /// The primary key it targets, for error messages.
    pub key: String,
    pub kind: ChangeKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Update,
    Delete,
    /// Returns the row as stored, one text per column, in column order.
    Insert,
}

/// The value of a column in the exact text the grid reads it as: the type's
/// output function, which `format('%s', …)` calls and a `::text` cast
/// doesn't. NULL is kept apart because format() prints it as ''.
fn as_read(column: &str) -> String {
    let c = ident(column);
    format!("(CASE WHEN {c} IS NULL THEN NULL ELSE format('%s', {c}) END)")
}

/// The statements Apply runs for `changes`: updates, deletes, then inserts.
/// Each must affect exactly one row, or the transaction is rolled back.
pub fn apply_statements(table: &TableRef, columns: &[Column], changes: &ChangeSet) -> Result<Vec<Statement>, String> {
    let keys: Vec<&Column> = columns.iter().filter(|c| c.primary_key).collect();
    let key_column = match keys.as_slice() {
        [key] => *key,
        [] => return Err(format!("{table} has no primary key, so Strata can't target single rows")),
        _ => return Err(format!("{table} has a composite primary key: editing its rows isn't supported yet")),
    };
    let cast = |n: usize, column: &Column| format!("${n}::text::{}", column.sql_type);
    let mut out = vec![];
    // `changes` only lists known columns: a value for one that is gone must
    // not be dropped without a word.
    for name in changes.new_rows().iter().flat_map(|r| r.cells.keys()) {
        match columns.iter().find(|c| c.name == *name) {
            None => return Err(format!("{table} has no column {name} any more. Reload the table")),
            Some(c) if c.generated => return Err(format!("Postgres computes {name}: a new row can't set it")),
            Some(_) => {}
        }
    }
    for change in changes.changes(columns) {
        if let RowChange::Update { key, .. } | RowChange::Delete { key } = &change
            && is_new_key(key)
        {
            return Err("A row that isn't stored yet can't be updated or deleted".into());
        }
        match change {
            RowChange::Update { key, cells, expected } => {
                let mut params = vec![];
                let mut set = vec![];
                let column = |name: &str| columns.iter().find(|c| c.name == name).ok_or_else(|| format!("unknown column {name}"));
                for (name, value) in cells {
                    let c = column(&name)?;
                    params.push(value);
                    set.push(format!("{} = {}", ident(&name), cast(params.len(), c)));
                }
                params.push(Some(key.clone()));
                let mut conds = vec![format!("{} = {}", ident(&key_column.name), cast(params.len(), key_column))];
                // Optimistic concurrency: each edited cell must still hold
                // the value the user saw, compared in the exact text Strata
                // read it as (`t` for a bool, `ab ` for a char(3)). It also
                // works for types without `=` (json, xml, point).
                for (name, old) in expected {
                    column(&name)?;
                    params.push(old);
                    conds.push(format!("{} IS NOT DISTINCT FROM ${}::text", as_read(&name), params.len()));
                }
                out.push(Statement {
                    sql: format!("UPDATE {} SET {} WHERE {}", table.sql(), set.join(", "), conds.join(" AND ")),
                    params,
                    key,
                    kind: ChangeKind::Update,
                });
            }
            RowChange::Delete { key } => out.push(Statement {
                sql: format!("DELETE FROM {} WHERE {} = {}", table.sql(), ident(&key_column.name), cast(1, key_column)),
                params: vec![Some(key.clone())],
                key,
                kind: ChangeKind::Delete,
            }),
            RowChange::Insert { key, cells } => {
                let (mut names, mut values, mut params) = (vec![], vec![], vec![]);
                for column in columns {
                    if let Some((_, value)) = cells.iter().find(|(name, _)| *name == column.name) {
                        params.push(value.clone());
                        names.push(ident(&column.name));
                        values.push(cast(params.len(), column));
                    }
                }
                let given = if names.is_empty() {
                    "DEFAULT VALUES".to_string()
                } else {
                    format!("({}) VALUES ({})", names.join(", "), values.join(", "))
                };
                let stored: Vec<String> = columns.iter().map(|c| as_read(&c.name)).collect();
                out.push(Statement {
                    sql: format!("INSERT INTO {} {given} RETURNING {}", table.sql(), stored.join(", ")),
                    params,
                    key,
                    kind: ChangeKind::Insert,
                });
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use strata_core::table::{ColumnKind, Row};

    fn write(sql: &str) -> WritePlan {
        match analyze(sql).unwrap() {
            Analysis::Write(plan) => plan,
            other => panic!("expected a write, got {other:?}"),
        }
    }

    fn refused(sql: &str) -> String {
        match analyze(sql).unwrap() {
            Analysis::Refused(why) => why,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn reads_run_and_keep_their_text() {
        assert_eq!(
            analyze("  SELECT id FROM users WHERE plan = 'pro';  ").unwrap(),
            Analysis::Read { sql: "SELECT id FROM users WHERE plan = 'pro'".into(), cursor: true }
        );
        assert!(matches!(analyze("WITH x AS (SELECT 1) SELECT * FROM x").unwrap(), Analysis::Read { cursor: true, .. }));
        assert!(matches!(analyze("EXPLAIN SELECT 1").unwrap(), Analysis::Read { cursor: false, .. }));
        assert!(matches!(analyze("show search_path").unwrap(), Analysis::Read { cursor: false, .. }));
    }

    #[test]
    fn forbidden_functions_are_found_wherever_they_are_called() {
        for sql in [
            "SELECT pg_sleep(1)",
            "VALUES (pg_terminate_backend(1))",
            "SELECT * FROM (VALUES (pg_terminate_backend(1))) v",
            "SELECT ARRAY[pg_catalog.pg_sleep(1)]",
            "SELECT 1 LIMIT (SELECT PG_SLEEP(1))",
            "SELECT 1 OFFSET \"pg_sleep\" /* hidden */ (1)",
            "SELECT count(*) FILTER (WHERE pg_sleep(1) IS NULL)",
            "SELECT sum(1) OVER (ORDER BY pg_sleep -- hidden\n(1))",
            "SELECT (ARRAY[1])[pg_sleep(1)]",
            "SELECT DISTINCT ON (pg_sleep(1)) 1",
            "SELECT ARRAY[U&\"\\0070g_sleep\"(1)]",
            "SELECT ARRAY[U&\"!0070g_sleep\" UESCAPE '!' (1)]",
            "UPDATE users SET tags = ARRAY[pg_sleep(1)] WHERE id = 1",
            "SELECT * FROM pg_logical_slot_get_changes('s', NULL, NULL)",
            "SELECT pg_logical_emit_message(false, 'a', 'b')",
            "SELECT pg_stat_statements_reset()",
        ] {
            assert!(refused(sql).contains("outside the read-only transaction"), "{sql}");
        }
        assert!(check_condition("id = ANY (ARRAY[pg_sleep(1)])").is_err());
        // The names alone are only text.
        assert!(matches!(analyze("SELECT 'pg_sleep' , (1), pg_sleep FROM pg_sleeps").unwrap(), Analysis::Read { .. }));
        assert!(matches!(analyze("SELECT 'U&\"' || x FROM t").unwrap(), Analysis::Read { .. }));
        // Nor is an operator before a parenthesis a call, or an escaped name
        // that calls nothing.
        for sql in [
            "SELECT * FROM src WHERE flags & (1 | 4) > 0",
            "SELECT ARRAY[1,2] && (ARRAY[1])",
            "SELECT U&\"id\", U&\"!0069d\" UESCAPE '!' FROM src",
            "SELECT * FROM \"R&D\" WHERE \"a&b\" IN (1)",
        ] {
            assert!(matches!(analyze(sql).unwrap(), Analysis::Read { .. }), "{sql}");
        }
        assert_eq!(check_condition("plan & (1) > 0"), Ok(()));
        assert_eq!(check_condition("tags && (ARRAY['a'])"), Ok(()));
    }

    #[test]
    fn sql_given_as_text_is_refused_or_checked() {
        for (sql, why) in [
            ("SELECT query_to_xml('select pg_terminate_backend(1)', true, false, '')", "query_to_xml() runs SQL"),
            ("SELECT pg_catalog.Query_To_XmlSchema('select 1', true, false, '')", "runs SQL"),
            ("VALUES (\"query_to_xml_and_xmlschema\" /* x */ ('select 1', true, false, ''))", "runs SQL"),
            ("SELECT * FROM ts_stat('SELECT v FROM docs')", "runs SQL"),
            ("SELECT ts_rewrite('a'::tsquery, 'SELECT t, s FROM aliases')", "runs SQL"),
            ("SELECT * FROM public.connectby('t', 'id', 'up', '1', 0) AS t(id int, up int, level int)", "runs SQL"),
            ("INSERT INTO users (note) VALUES (query_to_xml('select 1', true, false, '')::text)", "runs SQL"),
            ("SELECT * FROM crosstab('SELECT pg_sle' || 'ep(1)') AS t(a int)", "plain text"),
            ("SELECT * FROM crosstab(E'SELECT 1') AS t(a int)", "plain text"),
            ("SELECT * FROM crosstab((SELECT q FROM queries)) AS t(a int)", "plain text"),
            ("SELECT * FROM crosstab('SELECT pg_sleep(1)') AS t(a int)", "outside the read-only transaction"),
            ("SELECT * FROM crosstab($$SELECT 1$$, $q$SELECT query_to_xml('x', true, false, '')$q$) AS t(a int)", "runs SQL"),
            ("SELECT * FROM crosstab2('DELETE FROM users WHERE id = 1')", "is a write"),
            ("SELECT * FROM crosstab('SELECT 1; SELECT 2') AS t(a int)", "one statement"),
        ] {
            assert!(refused(sql).contains(why), "{sql}: {}", refused(sql));
        }
        assert!(check_condition("query_to_xml('select 1', true, false, '') IS NOT NULL").is_err());

        for sql in [
            "SELECT * FROM crosstab('SELECT u, ''k'', n FROM t ORDER BY 1, 2', $$VALUES ('k')$$) AS ct(u text, k int)",
            "SELECT * FROM public.crosstab3($q$SELECT u, k, n FROM t$q$)",
            "SELECT * FROM crosstab('SELECT u, k, n FROM t', 3) AS ct(u text, k int)",
            "SELECT ts_rewrite('a & b'::tsquery, to_tsquery('english', 'a'), 'c'::tsquery)",
            "SELECT 'query_to_xml(1)', query_to_xml FROM table_to_xml('users', true, false, '')",
        ] {
            assert!(matches!(analyze(sql).unwrap(), Analysis::Read { .. }), "{sql}");
        }
    }

    #[test]
    fn hidden_writes_are_refused() {
        // A first-keyword check would have run these.
        assert!(refused("WITH gone AS (DELETE FROM users RETURNING *) SELECT * FROM gone").contains("CTE"));
        assert!(refused("EXPLAIN ANALYZE DELETE FROM users").contains("EXPLAIN ANALYZE"));
        assert!(refused("SELECT * INTO copy FROM users").contains("INTO"));
        assert!(refused("SELECT 1; DROP TABLE users").contains("one statement"));
        assert!(refused("DROP TABLE users").contains("DROP"));
        assert!(refused("TRUNCATE users").contains("TRUNCATE"));
        assert!(refused("COMMIT").contains("never run"));
    }

    #[test]
    fn functions_acting_outside_the_transaction_are_refused() {
        for sql in [
            "SELECT pg_terminate_backend(123)",
            "SELECT pg_catalog.pg_sleep(1e6)",
            "SELECT * FROM users WHERE pg_advisory_lock(1) IS NOT NULL",
            "SELECT dblink_exec('dbname=app', 'DROP TABLE users')",
            "SELECT * FROM public.dblink('dbname=app', 'SELECT 1') AS t(x int)",
            "SELECT pg_read_file('/etc/passwd')",
            "SELECT pg_ls_waldir()",
            "WITH x AS (SELECT pg_stat_reset()) SELECT * FROM x",
            "EXPLAIN SELECT lo_export(1, '/tmp/x')",
            "UPDATE users SET plan = pg_cancel_backend(1)::text WHERE id = 1",
            "DELETE FROM users WHERE id = 1 AND pg_create_logical_replication_slot('s', 'p') IS NOT NULL",
        ] {
            assert!(refused(sql).contains("outside the read-only transaction"), "{sql}");
        }
        // Ordinary functions, including look-alikes, still run.
        for sql in ["SELECT now(), lower(email), pg_size_pretty(1024), pg_sleepy_count FROM users", "SELECT pg_advisory_xact_lock(1)"] {
            assert!(matches!(analyze(sql).unwrap(), Analysis::Read { .. }), "{sql}");
        }
        assert!(check_condition("pg_sleep(100) IS NOT NULL").unwrap_err().contains("pg_sleep"));
    }

    #[test]
    fn invalid_sql_is_an_error() {
        assert!(analyze("SELEC email FROM users").is_err());
    }

    #[test]
    fn update_becomes_a_preview_select() {
        let plan = write("UPDATE public.users SET plan = 'free', mrr_cents = mrr_cents * 0 WHERE email LIKE 'test%';");
        assert_eq!(plan.kind, WriteKind::Update);
        assert_eq!(plan.relation, "public.users");
        assert_eq!(plan.set_columns, vec!["plan", "mrr_cents"]);
        assert_eq!(
            plan.preview_sql,
            "SELECT public.users.*, 'free' AS __strata_new_0, mrr_cents * 0 AS __strata_new_1 \
             FROM public.users WHERE email LIKE 'test%' LIMIT 5001"
        );
    }

    #[test]
    fn update_with_alias_and_from() {
        let plan = write("UPDATE users u SET plan = o.plan FROM orders o WHERE o.user_id = u.id");
        assert_eq!(
            plan.preview_sql,
            "SELECT u.*, o.plan AS __strata_new_0 FROM users u, orders o WHERE o.user_id = u.id LIMIT 5001"
        );
    }

    #[test]
    fn delete_becomes_a_preview_select() {
        let plan = write(r#"DELETE FROM "Sales"."Order" WHERE id IN (1, 2)"#);
        assert_eq!(plan.kind, WriteKind::Delete);
        assert_eq!(plan.relation, r#""Sales"."Order""#);
        assert_eq!(plan.preview_sql, r#"SELECT "Sales"."Order".* FROM "Sales"."Order" WHERE id IN (1, 2) LIMIT 5001"#);
    }

    #[test]
    fn unsupported_updates_are_refused() {
        assert!(refused("UPDATE users SET (a, b) = (1, 2) WHERE id = 1").contains("SET (a, b)"));
        assert!(refused("UPDATE users SET tags[1] = 'x' WHERE id = 1").contains("array"));
        assert!(refused("UPDATE users SET plan = DEFAULT WHERE id = 1").contains("DEFAULT"));
        assert!(refused("UPDATE users SET plan = 'x' WHERE id = 1 RETURNING id").contains("RETURNING"));
        assert!(refused("UPDATE users SET plan = 'x'").contains("WHERE"));
        assert!(refused("DELETE FROM users").contains("WHERE"));
    }

    #[test]
    fn apply_binds_values_as_text_parameters() {
        let mut key = Column::new("id", "int8", ColumnKind::Number).primary_key();
        key.sql_type = "bigint".into();
        let mut plan = Column::new("plan", "plan_t", ColumnKind::Text).editable();
        plan.sql_type = "public.plan_t".into();
        let columns = vec![key, plan];
        let stored = Row { values: vec![Some("7".into()), Some("pro".into())] };
        let mut changes = ChangeSet::default();
        changes.stage_row("7", [("plan".into(), None)], &stored, &columns);
        changes.toggle_delete("9");
        let statements = apply_statements(&TableRef::new("public", "user"), &columns, &changes).unwrap();
        assert_eq!(
            statements,
            vec![
                Statement {
                    sql: r#"UPDATE public."user" SET plan = $1::text::public.plan_t WHERE id = $2::text::bigint AND (CASE WHEN plan IS NULL THEN NULL ELSE format('%s', plan) END) IS NOT DISTINCT FROM $3::text"#.into(),
                    params: vec![None, Some("7".into()), Some("pro".into())],
                    key: "7".into(),
                    kind: ChangeKind::Update,
                },
                Statement {
                    sql: r#"DELETE FROM public."user" WHERE id = $1::text::bigint"#.into(),
                    params: vec![Some("9".into())],
                    key: "9".into(),
                    kind: ChangeKind::Delete,
                },
            ]
        );
    }

    #[test]
    fn apply_refuses_tables_without_a_single_column_key() {
        let mut changes = ChangeSet::default();
        changes.toggle_delete("1");
        let table = TableRef::new("public", "t");
        let a = Column::new("a", "int4", ColumnKind::Number);
        let b = Column::new("b", "int4", ColumnKind::Number);
        // Composite key: targeting `a` alone could hit several rows.
        let composite = vec![a.clone().primary_key(), b.clone().primary_key()];
        assert!(apply_statements(&table, &composite, &changes).unwrap_err().contains("composite"));
        assert!(apply_statements(&table, &[a, b], &changes).unwrap_err().contains("no primary key"));
    }

    #[test]
    fn conditions_must_stay_conditions() {
        for ok in [
            "plan = 'pro'",
            "plan IN ('pro', 'team') AND (mrr_cents > 0 OR email LIKE '%@acme.com')",
            "created_at > now() - interval '7 days'",
            "id IN (SELECT user_id FROM orders WHERE total > 100)",
            "metadata->>'source' = 'ads'",
        ] {
            assert_eq!(check_condition(ok), Ok(()), "{ok}");
        }
        for bad in [
            "true) ; DELETE FROM users ; SELECT (1",
            "true) UNION SELECT * FROM secrets WHERE (true",
            "true) ORDER BY 1 LIMIT 1 --",
            "SELECT ) --",
            "plan = 'pro' -- keep only pro",
            "true) FOR UPDATE --",
            "true) GROUP BY 1 HAVING (true",
            "id IN (WITH d AS (DELETE FROM notes RETURNING user_id) SELECT user_id FROM d)",
            "plan = ",
        ] {
            assert!(check_condition(bad).is_err(), "{bad}");
        }
    }
}
