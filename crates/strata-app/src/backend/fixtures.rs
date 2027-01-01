//! Fixture data for [`super::MockBackend`]: the rows, sessions and documents
//! drawn in the design, so every screen has something real-looking to show.

use strata_core::agent::{AgentKind, AgentSession, Cell, ChangeKind, ProposedChange, SessionStatus};
use strata_core::catalog::{Badge, CatalogNode, NodeKind};
use strata_core::connection::Environment;
use strata_core::table::{Column, ColumnDefault, ColumnKind, Row, TableRef};
use strata_core::vectors::CloudPoint;

use super::{HistoryEntry, HistoryStatus};

pub fn users_table() -> TableRef {
    TableRef::new("public", "users")
}

pub fn documents_table() -> TableRef {
    TableRef::new("public", "documents")
}

// ------------------------------------------------------------------ users

pub fn users_columns() -> Vec<Column> {
    use ColumnKind::*;
    let expression = |sql: &str| ColumnDefault::Expression(sql.into());
    vec![
        Column::new("id", "int8", Number).primary_key().not_null().default(ColumnDefault::Auto),
        Column::new("email", "text", Text).unique().not_null().editable(),
        Column::new("full_name", "text", Text).editable(),
        Column::new("plan", "plan_t", Enum(vec!["free".into(), "pro".into(), "team".into()])).not_null().default(expression("'free'::plan_t")).editable(),
        Column::new("country", "char(2)", Text).editable(),
        Column::new("mrr_cents", "int4", Number).not_null().default(expression("0")).editable(),
        Column::new("created_at", "timestamptz", Timestamp).not_null().default(expression("now()")),
        Column::new("last_seen_at", "timestamptz", Timestamp),
        Column::new("metadata", "jsonb", Json).editable(),
    ]
}

/// A users row plus the counts of rows referencing it (orders, sessions).
pub struct UserFixture {
    pub row: Row,
    pub orders: u64,
    pub sessions: u64,
}

pub fn users() -> Vec<UserFixture> {
    let people = [
        ("claire", "Claire Martin"),
        ("karim", "Karim Benali"),
        ("lea", "Léa Dubois"),
        ("hugo", "Hugo Petit"),
        ("ines", "Inès Moreau"),
        ("marc", "Marc Leroy"),
        ("sofia", "Sofia Garcia"),
        ("paul", "Paul Bernard"),
        ("emma", "Emma Laurent"),
        ("yanis", "Yanis Haddad"),
        ("chloe", "Chloé Roux"),
        ("lucas", "Lucas Fournier"),
        ("nina", "Nina Girard"),
        ("theo", "Théo Bonnet"),
        ("sarah", "Sarah Mercier"),
        ("adam", "Adam Lambert"),
    ];
    let plans = ["free", "pro", "team", "free", "pro", "free"];
    let countries = ["FR", "BE", "CH", "CA", "ES", "FR", "DE"];
    people
        .iter()
        .enumerate()
        .map(|(i, (slug, name))| {
            let n = i as u64;
            let plan = plans[(i * 5) % plans.len()];
            let mrr = match plan {
                "free" => 0,
                "pro" => 2900 + (n % 3) * 1000,
                _ => 14900 + (n % 4) * 5000,
            };
            let created = format!(
                "2026-{:02}-{:02} {:02}:{:02}:{:02}+01",
                1 + i % 11,
                1 + (i * 7) % 28,
                8 + i % 10,
                (i * 17) % 60,
                (i * 29) % 60
            );
            let seen = (i % 6 != 4).then(|| {
                format!(
                    "2026-11-{:02} {:02}:{:02}:{:02}+01",
                    30 - (i * 5) % 28,
                    9 + i % 12,
                    (i * 13) % 60,
                    (i * 7) % 60
                )
            });
            let metadata = format!(
                "{{\"signup_source\":\"{}\",\"locale\":\"fr-FR\",\"newsletter\":{}}}",
                if i % 2 == 1 { "google" } else { "direct" },
                i % 3 == 0
            );
            UserFixture {
                row: Row {
                    values: vec![
                        Some((100224 + n).to_string()),
                        Some(format!("{slug}@example.com")),
                        Some((*name).into()),
                        Some(plan.into()),
                        Some(countries[i % countries.len()].into()),
                        Some(mrr.to_string()),
                        Some(created),
                        seen,
                        Some(metadata),
                    ],
                },
                orders: (n * 13) % 47,
                sessions: 20 + (n * 37) % 300,
            }
        })
        .collect()
}

// ------------------------------------------------------------------ catalog

pub fn catalog() -> Vec<CatalogNode> {
    use NodeKind::*;
    let col = |name: &str, ty: &str, badge: Option<Badge>| {
        CatalogNode::new(format!("col:{name}"), name, Column { badge }).meta(ty)
    };
    let key = |id: &str, name: &str, meta: &str, badge: Badge| {
        CatalogNode::new(id, name, Column { badge: Some(badge) }).meta(meta)
    };
    let users_children = vec![
        CatalogNode::new("f:users_cols", "columns", Folder).meta("9").children(
            users_columns()
                .iter()
                .map(|c| {
                    let badge = if c.primary_key {
                        Some(Badge::PrimaryKey)
                    } else if c.unique {
                        Some(Badge::Unique)
                    } else {
                        None
                    };
                    col(&c.name, &c.ty, badge)
                })
                .collect(),
        ),
        CatalogNode::new("f:users_keys", "keys", Folder).meta("2").children(vec![
            key("k:pk", "users_pkey", "(id)", Badge::PrimaryKey),
            key("k:uq", "users_email_key", "(email)", Badge::Unique),
        ]),
        CatalogNode::new("f:users_idx", "indexes", Folder).meta("3").children(vec![
            key("i:1", "users_pkey", "btree", Badge::Index),
            key("i:2", "users_email_key", "btree", Badge::Index),
            key("i:3", "users_last_seen_idx", "btree", Badge::Index),
        ]),
    ];
    let table = |name: &str, rows: &str, vector: bool| {
        let node = CatalogNode::new(
            format!("t:{name}"),
            name,
            Table {
                table: TableRef::new("public", name),
                vector,
            },
        )
        .meta(rows);
        if name == "users" {
            node.children(users_children.clone())
        } else {
            node.children(vec![CatalogNode::new(format!("f:{name}_cols"), "columns", Folder).meta("…")])
        }
    };
    let view = |id: &str, name: &str| {
        CatalogNode::new(
            id,
            name,
            Table {
                table: TableRef::new("public", name),
                vector: false,
            },
        )
    };
    vec![
        CatalogNode::new("c:local", "localhost", Connection(Environment::Local, None))
            .meta("local")
            .children(vec![
                CatalogNode::new("d:app_dev", "app_dev", Database)
                    .meta("1 of 3 schemas")
                    .children(vec![CatalogNode::new("s:public", "public", Folder).children(vec![
                        CatalogNode::new("f:tables", "tables", Folder).meta("6").children(vec![
                            table("users", "1.2M", false),
                            table("orders", "4.8M", false),
                            table("invoices", "3.1M", false),
                            table("products", "2,340", false),
                            table("sessions", "18M", false),
                            table("documents", "12,480", true),
                        ]),
                        CatalogNode::new("f:views", "views", Folder)
                            .meta("2")
                            .children(vec![view("v:1", "active_users_30d"), view("v:2", "mrr_by_month")]),
                        CatalogNode::new("f:fn", "functions", Folder).meta("4"),
                        CatalogNode::new("f:seq", "sequences", Folder).meta("5"),
                    ])]),
                CatalogNode::new("d:postgres", "postgres", Database).meta("0 of 1"),
            ]),
        CatalogNode::new("c:staging", "staging", Connection(Environment::Staging, None))
            .meta("staging")
            .children(vec![CatalogNode::new("d:st", "app_staging", Database).meta("2 of 4")]),
        CatalogNode::new("c:prod", "prod-eu", Connection(Environment::Prod, None))
            .meta("prod")
            .children(vec![CatalogNode::new("d:pr", "app_prod", Database).meta("5 of 9")]),
    ]
}

// ------------------------------------------------------------------ console

/// What Postgres would answer to `EXPLAIN (FORMAT JSON)`.
pub const ESTIMATED_PLAN: &str = r#"[{"Plan": {"Node Type": "Limit", "Total Cost": 41210.4, "Plan Rows": 6, "Plans": [
  {"Node Type": "Sort", "Sort Key": ["(date_trunc('month'::text, created_at)) DESC"], "Total Cost": 41210.4, "Plan Rows": 48, "Plans": [
    {"Node Type": "Aggregate", "Strategy": "Hashed", "Group Key": ["date_trunc('month'::text, created_at)"], "Total Cost": 41208.9, "Plan Rows": 48, "Plans": [
      {"Node Type": "Seq Scan", "Relation Name": "users", "Alias": "users", "Filter": "(plan <> 'free'::plan_t)", "Total Cost": 36120.2, "Plan Rows": 101400}
    ]}]}]}}]"#;

/// The same once run: `EXPLAIN (ANALYZE, FORMAT JSON)`.
pub const MEASURED_PLAN: &str = r#"[{"Plan": {"Node Type": "Limit", "Total Cost": 41210.4, "Plan Rows": 6, "Actual Total Time": 412.5, "Actual Rows": 6, "Actual Loops": 1, "Plans": [
  {"Node Type": "Sort", "Sort Key": ["(date_trunc('month'::text, created_at)) DESC"], "Total Cost": 41210.4, "Plan Rows": 48, "Actual Total Time": 412.5, "Actual Rows": 6, "Actual Loops": 1, "Plans": [
    {"Node Type": "Aggregate", "Strategy": "Hashed", "Group Key": ["date_trunc('month'::text, created_at)"], "Total Cost": 41208.9, "Plan Rows": 48, "Actual Total Time": 412.4, "Actual Rows": 48, "Actual Loops": 1, "Plans": [
      {"Node Type": "Seq Scan", "Relation Name": "users", "Alias": "users", "Filter": "(plan <> 'free'::plan_t)", "Total Cost": 36120.2, "Plan Rows": 101400, "Actual Total Time": 371.6, "Actual Rows": 98214, "Actual Loops": 1, "Rows Removed by Filter": 1101786}
    ]}]}]}, "Planning Time": 0.31, "Execution Time": 412.8}]"#;

/// The saved queries: the first two statements of the history.
pub fn queries() -> std::collections::BTreeMap<String, String> {
    ["mrr_by_month", "inactive_users"].into_iter().map(String::from).zip(history().into_iter().map(|h| h.sql)).collect()
}

pub fn history() -> Vec<HistoryEntry> {
    let entry = |id: &str, title: &str, sql: &str, detail: &str, status| HistoryEntry {
        id: id.into(),
        title: title.into(),
        sql: sql.into(),
        connection: "localhost".into(),
        detail: detail.into(),
        status,
    };
    vec![
        entry(
            "mrr",
            "MRR by month",
            "SELECT date_trunc('month', created_at) AS month,\n       count(*) FILTER (WHERE plan <> 'free') AS paying,\n       sum(mrr_cents) / 100 AS mrr_eur\nFROM public.users\nGROUP BY 1\nORDER BY 1 DESC\nLIMIT 6;",
            "2 min ago · 6 rows · 14 ms",
            HistoryStatus::Ok,
        ),
        entry(
            "idle",
            "Inactive paying accounts",
            "SELECT id, email, plan, last_seen_at\nFROM public.users\nWHERE plan IN ('pro', 'team')\n  AND (last_seen_at IS NULL OR last_seen_at < now() - interval '30 days')\nORDER BY last_seen_at NULLS FIRST;",
            "1 h ago · 4 rows · 9 ms",
            HistoryStatus::Ok,
        ),
        entry(
            "typo",
            "SELEC email FROM users",
            "SELEC email FROM public.users LIMIT 10;",
            "3 h ago · error",
            HistoryStatus::Failed,
        ),
        entry(
            "upd",
            "Move test accounts to free",
            "UPDATE public.users\nSET plan = 'free', mrr_cents = 0\nWHERE email LIKE 'test%';",
            "yesterday · drafted",
            HistoryStatus::Drafted,
        ),
    ]
}

// ------------------------------------------------------------------ agents

pub fn sessions() -> Vec<AgentSession> {
    let change = |id: &str, kind, summary: &str, columns: [&str; 4], rows: Vec<Vec<Cell>>| ProposedChange {
        id: id.into(),
        kind,
        table: "public.users".into(),
        summary: summary.into(),
        columns: columns.iter().map(|c| c.to_string()).collect(),
        rows,
        created_keys: vec![],
    };
    let p = Cell::plain;
    vec![
        AgentSession {
            id: "cc".into(),
            agent: AgentKind::ClaudeCode,
            task: "Clean up test accounts".into(),
            connection: "localhost".into(),
            age: "4 min ago".into(),
            message: "I found 3 accounts whose email starts with test+. I suggest deleting the two that have no orders, and moving the third one back to free since it has a linked order I don't want to break.".into(),
            changes: vec![
                change(
                    "c1",
                    ChangeKind::Delete,
                    "no linked orders",
                    ["id", "email", "plan", "created_at"],
                    vec![
                        vec![p("100245"), p("test+42@example.com"), p("free"), p("2026-11-03")],
                        vec![p("100247"), p("test+44@example.com"), p("free"), p("2026-11-06")],
                    ],
                ),
                change(
                    "c2",
                    ChangeKind::Update,
                    "1 linked order, row kept",
                    ["id", "email", "plan", "mrr_cents"],
                    vec![vec![p("100250"), p("test-qa@example.com"), Cell::diff("team", "free"), Cell::diff("14900", "0")]],
                ),
            ],
            status: SessionStatus::Pending,
        },
        AgentSession {
            id: "cx".into(),
            agent: AgentKind::Codex,
            task: "Fix MRR on team plans".into(),
            connection: "staging".into(),
            age: "22 min ago".into(),
            message: "Two team accounts have mrr_cents set to 0 even though this month's invoice is paid. I suggest copying the amount from their latest invoice.".into(),
            changes: vec![change(
                "x1",
                ChangeKind::Update,
                "amount copied from invoices",
                ["id", "email", "plan", "mrr_cents"],
                vec![
                    vec![p("100231"), p("paul@example.com"), p("team"), Cell::diff("0", "19900")],
                    vec![p("100239"), p("adam@example.com"), p("team"), Cell::diff("0", "14900")],
                ],
            )],
            status: SessionStatus::Pending,
        },
        AgentSession {
            id: "cu".into(),
            agent: AgentKind::Cursor,
            task: "Backfill last_seen_at".into(),
            connection: "prod-eu".into(),
            age: "1 h ago".into(),
            message: "I wanted to fill last_seen_at from the sessions table for 18,412 accounts.".into(),
            changes: vec![],
            status: SessionStatus::Blocked,
        },
        AgentSession {
            id: "old".into(),
            agent: AgentKind::ClaudeCode,
            task: "Add an index on last_seen_at".into(),
            connection: "localhost".into(),
            age: "yesterday".into(),
            message: "Index created after your approval: CREATE INDEX users_last_seen_idx ON public.users (last_seen_at).".into(),
            changes: vec![],
            status: SessionStatus::Applied,
        },
    ]
}

// ------------------------------------------------------------------ vectors

/// A document chunk with its base cosine similarity to the sample query.
pub struct DocFixture {
    pub id: &'static str,
    pub title: &'static str,
    pub source: &'static str,
    pub similarity: f32,
    pub tokens: u32,
    pub x: f32,
    pub y: f32,
    pub text: &'static str,
}

/// Sources superseded by newer content, with the year they date from.
pub const OUTDATED_SOURCES: [(&str, &str); 1] = [("faq_v1", "2024")];

pub const DOCS: [DocFixture; 12] = [
    DocFixture { id: "doc_8812", title: "Refunds: late delivery", source: "faq_v2", similarity: 0.912, tokens: 214, x: 57.5, y: 41.5, text: "If a delivery is more than 5 business days late, the customer can request a full refund. Refunds are issued within 14 days." },
    DocFixture { id: "doc_1204", title: "Refund timelines (old FAQ)", source: "faq_v1", similarity: 0.897, tokens: 188, x: 52., y: 47.5, text: "Refunds are processed within 30 days of receiving the request, whatever the reason." },
    DocFixture { id: "doc_8815", title: "Tracking a late parcel", source: "faq_v2", similarity: 0.874, tokens: 162, x: 59., y: 48., text: "If your parcel has not arrived on the expected date, check the carrier tracking page, then contact support with your order number." },
    DocFixture { id: "doc_1207", title: "Carrier disputes (old FAQ)", source: "faq_v1", similarity: 0.861, tokens: 240, x: 50., y: 40., text: "Any dispute with the carrier is subject to a 30-day processing period before a refund." },
    DocFixture { id: "doc_9020", title: "Terms of sale, section 7", source: "cgv_2026", similarity: 0.848, tokens: 412, x: 61.5, y: 39., text: "Section 7: the seller refunds all amounts paid within 14 days of the contract being terminated." },
    DocFixture { id: "doc_8830", title: "Cancelling a shipped order", source: "faq_v2", similarity: 0.833, tokens: 175, x: 56., y: 52., text: "An order that has already shipped cannot be cancelled, but you can refuse it at delivery or request a return." },
    DocFixture { id: "doc_1211", title: "Return shipping costs (old FAQ)", source: "faq_v1", similarity: 0.829, tokens: 133, x: 48.5, y: 45., text: "Return shipping is paid by the customer unless the item is defective. Refund within 30 days." },
    DocFixture { id: "doc_8841", title: "Express delivery guarantees", source: "faq_v2", similarity: 0.817, tokens: 158, x: 63., y: 46., text: "Express delivery is guaranteed within 2 business days. If it runs late, express shipping fees are refunded." },
    DocFixture { id: "doc_8850", title: "Partial refunds", source: "faq_v2", similarity: 0.806, tokens: 149, x: 60.5, y: 54., text: "If only part of an order is affected, we refund the affected items and the matching share of shipping costs." },
    DocFixture { id: "doc_1219", title: "Store credit (old FAQ)", source: "faq_v1", similarity: 0.801, tokens: 121, x: 46.5, y: 49., text: "Instead of a refund, you can choose store credit valid for 12 months." },
    DocFixture { id: "doc_9031", title: "Terms of sale, section 9", source: "cgv_2026", similarity: 0.794, tokens: 388, x: 64., y: 50.5, text: "Section 9: refunds are made using the payment method used for the original purchase." },
    DocFixture { id: "doc_8862", title: "Contacting support", source: "faq_v2", similarity: 0.788, tokens: 97, x: 58.5, y: 36.5, text: "Support answers within one business day by email or chat." },
];

/// Background chunks of the projection: five seeded clusters.
pub fn cloud(umap: bool) -> Vec<CloudPoint> {
    let mut seed: u64 = if umap { 11 } else { 29 };
    let mut rnd = || {
        seed = (seed * 16807) % 2147483647;
        seed as f32 / 2147483647.
    };
    let centers: [(f32, f32, &str); 5] = if umap {
        [(22., 30., "faq_v2"), (30., 72., "cgv_2026"), (52., 46., "faq_v1"), (78., 26., "blog"), (80., 70., "faq_v2")]
    } else {
        [(35., 38., "faq_v2"), (42., 62., "cgv_2026"), (55., 47., "faq_v1"), (66., 36., "blog"), (62., 66., "faq_v2")]
    };
    let spread = if umap { 14. } else { 18. };
    let mut out = vec![];
    for (cx, cy, source) in centers {
        for _ in 0..30 {
            let angle = rnd() * std::f32::consts::TAU;
            let radius = rnd().sqrt() * spread;
            out.push(CloudPoint {
                x: cx + angle.cos() * radius,
                y: cy + angle.sin() * radius,
                source: source.into(),
            });
        }
    }
    out
}
