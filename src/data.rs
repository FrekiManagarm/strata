//! Mock database content. Same rows, sessions and documents as the design,
//! so every screen shows what was drawn until a real Postgres driver lands.

use crate::theme::*;

// ---------------------------------------------------------------- users

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum Col {
    Id,
    Email,
    FullName,
    Plan,
    Country,
    MrrCents,
    CreatedAt,
    LastSeenAt,
    Metadata,
}

impl Col {
    pub const ALL: [Col; 9] = [
        Col::Id,
        Col::Email,
        Col::FullName,
        Col::Plan,
        Col::Country,
        Col::MrrCents,
        Col::CreatedAt,
        Col::LastSeenAt,
        Col::Metadata,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Col::Id => "id",
            Col::Email => "email",
            Col::FullName => "full_name",
            Col::Plan => "plan",
            Col::Country => "country",
            Col::MrrCents => "mrr_cents",
            Col::CreatedAt => "created_at",
            Col::LastSeenAt => "last_seen_at",
            Col::Metadata => "metadata",
        }
    }

    pub fn ty(self) -> &'static str {
        match self {
            Col::Id => "int8",
            Col::Email | Col::FullName => "text",
            Col::Plan => "plan_t",
            Col::Country => "char(2)",
            Col::MrrCents => "int4",
            Col::CreatedAt | Col::LastSeenAt => "timestamptz",
            Col::Metadata => "jsonb",
        }
    }

    pub fn numeric(self) -> bool {
        matches!(self, Col::Id | Col::MrrCents)
    }

    pub fn editable(self) -> bool {
        matches!(
            self,
            Col::Email | Col::FullName | Col::Plan | Col::Country | Col::MrrCents
        )
    }

    /// Grid column width in px.
    pub fn width(self) -> f32 {
        match self {
            Col::Id => 96.,
            Col::Email => 200.,
            Col::FullName => 150.,
            Col::Plan => 104.,
            Col::Country => 112.,
            Col::MrrCents => 116.,
            Col::CreatedAt | Col::LastSeenAt => 236.,
            Col::Metadata => 220.,
        }
    }
}

#[derive(Clone, Debug)]
pub struct User {
    pub id: i64,
    pub email: String,
    pub full_name: String,
    pub plan: String,
    pub country: String,
    pub mrr_cents: i64,
    pub created_at: String,
    pub last_seen_at: Option<String>,
    /// jsonb, stored compact (key order preserved).
    pub metadata: String,
    pub orders: i64,
    pub sessions: i64,
}

impl User {
    /// Display value, `None` for SQL NULL.
    pub fn get(&self, c: Col) -> Option<String> {
        Some(match c {
            Col::Id => self.id.to_string(),
            Col::Email => self.email.clone(),
            Col::FullName => self.full_name.clone(),
            Col::Plan => self.plan.clone(),
            Col::Country => self.country.clone(),
            Col::MrrCents => self.mrr_cents.to_string(),
            Col::CreatedAt => self.created_at.clone(),
            Col::LastSeenAt => return self.last_seen_at.clone(),
            Col::Metadata => self.metadata.clone(),
        })
    }

    pub fn set(&mut self, c: Col, v: &str) {
        match c {
            Col::Email => self.email = v.into(),
            Col::FullName => self.full_name = v.into(),
            Col::Plan => self.plan = v.into(),
            Col::Country => self.country = v.into(),
            Col::MrrCents => self.mrr_cents = v.parse().unwrap_or(0),
            Col::Metadata => self.metadata = v.into(),
            _ => {}
        }
    }

    pub fn metadata_pretty(&self) -> String {
        json_pretty(&self.metadata)
    }
}

/// Parse jsonb text and return it compact, or the parse error.
pub fn json_compact(text: &str) -> Result<String, String> {
    serde_json::from_str::<serde_json::Value>(text)
        .map(|v| v.to_string())
        .map_err(|e| e.to_string())
}

/// Pretty-print jsonb text (unchanged when it does not parse).
pub fn json_pretty(text: &str) -> String {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
        .unwrap_or_else(|| text.to_string())
}

pub fn users() -> Vec<User> {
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
    let cc = ["FR", "BE", "CH", "CA", "ES", "FR", "DE"];
    people
        .iter()
        .enumerate()
        .map(|(i, (slug, name))| {
            let i64_ = i as i64;
            let plan = plans[(i * 5) % plans.len()];
            let mrr = match plan {
                "free" => 0,
                "pro" => 2900 + (i64_ % 3) * 1000,
                _ => 14900 + (i64_ % 4) * 5000,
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
            User {
                id: 100224 + i64_,
                email: format!("{slug}@example.com"),
                full_name: (*name).into(),
                plan: plan.into(),
                country: cc[i % cc.len()].into(),
                mrr_cents: mrr,
                created_at: created,
                last_seen_at: seen,
                metadata: format!(
                    "{{\"signup_source\":\"{}\",\"locale\":\"fr-FR\",\"newsletter\":{}}}",
                    if i % 2 == 1 { "google" } else { "direct" },
                    i % 3 == 0
                ),
                orders: (i64_ * 13) % 47,
                sessions: 20 + (i64_ * 37) % 300,
            }
        })
        .collect()
}

pub const FILTERS: [(&str, &str); 4] = [
    ("plan_paid", "plan IN ('pro', 'team')"),
    ("seen_null", "last_seen_at IS NULL"),
    ("country_fr", "country = 'FR'"),
    ("mrr_100", "mrr_cents >= 10000"),
];

pub fn filter_match(id: &str, u: &User) -> bool {
    match id {
        "plan_paid" => u.plan != "free",
        "seen_null" => u.last_seen_at.is_none(),
        "country_fr" => u.country == "FR",
        "mrr_100" => u.mrr_cents >= 10000,
        _ => true,
    }
}

// ---------------------------------------------------------------- explorer tree

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    Db,
    Folder,
    Table,
    Col,
}

#[derive(Clone)]
pub struct TreeNode {
    pub id: String,
    pub label: String,
    pub kind: NodeKind,
    pub meta: String,
    pub meta_color: Option<u32>,
    pub env: Option<u32>,
    pub badge: &'static str,
    pub pk: bool,
    pub vec: bool,
    pub kids: Vec<TreeNode>,
}

fn node(id: impl Into<String>, label: impl Into<String>, kind: NodeKind) -> TreeNode {
    TreeNode {
        id: id.into(),
        label: label.into(),
        kind,
        meta: String::new(),
        meta_color: None,
        env: None,
        badge: "",
        pk: false,
        vec: false,
        kids: vec![],
    }
}

impl TreeNode {
    fn meta(mut self, m: impl Into<String>) -> Self {
        self.meta = m.into();
        self
    }
    fn kids(mut self, k: Vec<TreeNode>) -> Self {
        self.kids = k;
        self
    }
    fn env(mut self, color: u32) -> Self {
        self.env = Some(color);
        self.meta_color = Some(color);
        self
    }
    fn badge(mut self, b: &'static str) -> Self {
        self.badge = b;
        self
    }
    fn pk(mut self) -> Self {
        self.pk = true;
        self
    }

    pub fn expandable(&self) -> bool {
        !self.kids.is_empty() || self.kind != NodeKind::Col
    }

    pub fn matches(&self, q: &str) -> bool {
        q.is_empty() || self.label.to_lowercase().contains(q) || self.kids.iter().any(|k| k.matches(q))
    }

    pub fn icon_color(&self) -> u32 {
        if let Some(e) = self.env {
            e
        } else if self.vec {
            PURPLE
        } else if self.pk {
            YELLOW
        } else if self.kind == NodeKind::Col {
            ACCENT2
        } else {
            MUTED
        }
    }
}

pub fn tree() -> Vec<TreeNode> {
    use NodeKind::{Db, Folder, Table};
    let cols = node("f:users_cols", "columns", Folder).meta("9").kids(
        Col::ALL
            .iter()
            .map(|c| {
                let n = node(format!("col:{}", c.name()), c.name(), NodeKind::Col).meta(c.ty());
                match c {
                    Col::Id => n.badge("PK").pk(),
                    Col::Email => n.badge("UQ"),
                    _ => n,
                }
            })
            .collect(),
    );
    let keys = node("f:users_keys", "keys", Folder).meta("2").kids(vec![
        node("k:pk", "users_pkey", NodeKind::Col).meta("(id)").badge("PK").pk(),
        node("k:uq", "users_email_key", NodeKind::Col).meta("(email)").badge("UQ"),
    ]);
    let idx = node("f:users_idx", "indexes", Folder).meta("3").kids(vec![
        node("i:1", "users_pkey", NodeKind::Col).meta("btree").badge("IX"),
        node("i:2", "users_email_key", NodeKind::Col).meta("btree").badge("IX"),
        node("i:3", "users_last_seen_idx", NodeKind::Col).meta("btree").badge("IX"),
    ]);
    let tbl = |n: &str, count: &str| {
        let t = node(format!("t:{n}"), n, Table).meta(count);
        if n == "users" {
            t.kids(vec![cols.clone(), keys.clone(), idx.clone()])
        } else {
            t.kids(vec![node(format!("f:{n}_cols"), "columns", Folder).meta("…")])
        }
    };
    let mut documents = tbl("documents", "12,480");
    documents.vec = true;
    vec![
        node("c:local", "localhost", Db).env(GREEN).meta("local").kids(vec![
            node("d:app_dev", "app_dev", Db).meta("1 of 3 schemas").kids(vec![
                node("s:public", "public", Folder).kids(vec![
                    node("f:tables", "tables", Folder).meta("6").kids(vec![
                        tbl("users", "1.2M"),
                        tbl("orders", "4.8M"),
                        tbl("invoices", "3.1M"),
                        tbl("products", "2,340"),
                        tbl("sessions", "18M"),
                        documents,
                    ]),
                    node("f:views", "views", Folder).meta("2").kids(vec![
                        node("v:1", "active_users_30d", Table),
                        node("v:2", "mrr_by_month", Table),
                    ]),
                    node("f:fn", "functions", Folder).meta("4"),
                    node("f:seq", "sequences", Folder).meta("5"),
                ]),
            ]),
            node("d:postgres", "postgres", Db).meta("0 of 1"),
        ]),
        node("c:staging", "staging", Db).env(ORANGE).meta("staging").kids(vec![
            node("d:st", "app_staging", Db).meta("2 of 4"),
        ]),
        node("c:prod", "prod-eu", Db).env(RED).meta("prod").kids(vec![
            node("d:pr", "app_prod", Db).meta("5 of 9"),
        ]),
    ]
}

// ---------------------------------------------------------------- SQL console

pub struct Preset {
    pub id: &'static str,
    pub title: &'static str,
    pub sql: &'static str,
    pub sub: &'static str,
    pub sub_color: u32,
}

pub const PRESETS: [Preset; 4] = [
    Preset {
        id: "mrr",
        title: "MRR by month",
        sql: "SELECT date_trunc('month', created_at) AS month,\n       count(*) FILTER (WHERE plan <> 'free') AS paying,\n       sum(mrr_cents) / 100 AS mrr_eur\nFROM public.users\nGROUP BY 1\nORDER BY 1 DESC\nLIMIT 6;",
        sub: "2 min ago · 6 rows · 14 ms",
        sub_color: SUBTLE,
    },
    Preset {
        id: "idle",
        title: "Inactive paying accounts",
        sql: "SELECT id, email, plan, last_seen_at\nFROM public.users\nWHERE plan IN ('pro', 'team')\n  AND (last_seen_at IS NULL OR last_seen_at < now() - interval '30 days')\nORDER BY last_seen_at NULLS FIRST;",
        sub: "1 h ago · 4 rows · 9 ms",
        sub_color: SUBTLE,
    },
    Preset {
        id: "typo",
        title: "SELEC email FROM users",
        sql: "SELEC email FROM public.users LIMIT 10;",
        sub: "3 h ago · error",
        sub_color: RED,
    },
    Preset {
        id: "upd",
        title: "Move test accounts to free",
        sql: "UPDATE public.users\nSET plan = 'free', mrr_cents = 0\nWHERE email LIKE 'test%';",
        sub: "yesterday · drafted",
        sub_color: ACCENT2,
    },
];

// ---------------------------------------------------------------- agent review

/// A cell of a proposed change: unchanged, or `from → to`.
#[derive(Clone)]
pub enum Cell {
    Plain(&'static str),
    Diff(&'static str, &'static str),
}

pub struct Change {
    pub id: &'static str,
    pub kind: &'static str,
    pub table: &'static str,
    pub summary: &'static str,
    pub cols: &'static [&'static str],
    pub rows: Vec<Vec<Cell>>,
}

pub struct Session {
    pub id: &'static str,
    pub agent: &'static str,
    pub logo: &'static str,
    pub logo_bg: u32,
    pub task: &'static str,
    pub conn: &'static str,
    pub when: &'static str,
    pub message: &'static str,
    pub changes: Vec<Change>,
}

pub fn sessions() -> Vec<Session> {
    use Cell::*;
    vec![
        Session {
            id: "cc",
            agent: "Claude Code",
            logo: "CC",
            logo_bg: 0x5A3B2E,
            task: "Clean up test accounts",
            conn: "localhost",
            when: "4 min ago",
            message: "I found 3 accounts whose email starts with test+. I suggest deleting the two that have no orders, and moving the third one back to free since it has a linked order I don't want to break.",
            changes: vec![
                Change {
                    id: "c1",
                    kind: "DELETE",
                    table: "public.users",
                    summary: "no linked orders",
                    cols: &["id", "email", "plan", "created_at"],
                    rows: vec![
                        vec![Plain("100245"), Plain("test+42@example.com"), Plain("free"), Plain("2026-11-03")],
                        vec![Plain("100247"), Plain("test+44@example.com"), Plain("free"), Plain("2026-11-06")],
                    ],
                },
                Change {
                    id: "c2",
                    kind: "UPDATE",
                    table: "public.users",
                    summary: "1 linked order, row kept",
                    cols: &["id", "email", "plan", "mrr_cents"],
                    rows: vec![vec![
                        Plain("100250"),
                        Plain("test-qa@example.com"),
                        Diff("team", "free"),
                        Diff("14900", "0"),
                    ]],
                },
            ],
        },
        Session {
            id: "cx",
            agent: "Codex",
            logo: "CX",
            logo_bg: 0x2F4A45,
            task: "Fix MRR on team plans",
            conn: "staging",
            when: "22 min ago",
            message: "Two team accounts have mrr_cents set to 0 even though this month's invoice is paid. I suggest copying the amount from their latest invoice.",
            changes: vec![Change {
                id: "x1",
                kind: "UPDATE",
                table: "public.users",
                summary: "amount copied from invoices",
                cols: &["id", "email", "plan", "mrr_cents"],
                rows: vec![
                    vec![Plain("100231"), Plain("paul@example.com"), Plain("team"), Diff("0", "19900")],
                    vec![Plain("100239"), Plain("adam@example.com"), Plain("team"), Diff("0", "14900")],
                ],
            }],
        },
        Session {
            id: "cu",
            agent: "Cursor",
            logo: "CU",
            logo_bg: 0x3A3F6B,
            task: "Backfill last_seen_at",
            conn: "prod-eu",
            when: "1 h ago",
            message: "I wanted to fill last_seen_at from the sessions table for 18,412 accounts.",
            changes: vec![],
        },
        Session {
            id: "old",
            agent: "Claude Code",
            logo: "CC",
            logo_bg: 0x5A3B2E,
            task: "Add an index on last_seen_at",
            conn: "localhost",
            when: "yesterday",
            message: "Index created after your approval: CREATE INDEX users_last_seen_idx ON public.users (last_seen_at).",
            changes: vec![],
        },
    ]
}

// ---------------------------------------------------------------- vectors

pub struct Doc {
    pub id: &'static str,
    pub title: &'static str,
    pub source: &'static str,
    pub base: f32,
    pub tokens: u32,
    pub x: f32,
    pub y: f32,
    pub stale: bool,
    pub text: &'static str,
}

pub const DOCS: [Doc; 12] = [
    Doc { id: "doc_8812", title: "Refunds: late delivery", source: "faq_v2", base: 0.912, tokens: 214, x: 57.5, y: 41.5, stale: false, text: "If a delivery is more than 5 business days late, the customer can request a full refund. Refunds are issued within 14 days." },
    Doc { id: "doc_1204", title: "Refund timelines (old FAQ)", source: "faq_v1", base: 0.897, tokens: 188, x: 52., y: 47.5, stale: true, text: "Refunds are processed within 30 days of receiving the request, whatever the reason." },
    Doc { id: "doc_8815", title: "Tracking a late parcel", source: "faq_v2", base: 0.874, tokens: 162, x: 59., y: 48., stale: false, text: "If your parcel has not arrived on the expected date, check the carrier tracking page, then contact support with your order number." },
    Doc { id: "doc_1207", title: "Carrier disputes (old FAQ)", source: "faq_v1", base: 0.861, tokens: 240, x: 50., y: 40., stale: true, text: "Any dispute with the carrier is subject to a 30-day processing period before a refund." },
    Doc { id: "doc_9020", title: "Terms of sale, section 7", source: "cgv_2026", base: 0.848, tokens: 412, x: 61.5, y: 39., stale: false, text: "Section 7: the seller refunds all amounts paid within 14 days of the contract being terminated." },
    Doc { id: "doc_8830", title: "Cancelling a shipped order", source: "faq_v2", base: 0.833, tokens: 175, x: 56., y: 52., stale: false, text: "An order that has already shipped cannot be cancelled, but you can refuse it at delivery or request a return." },
    Doc { id: "doc_1211", title: "Return shipping costs (old FAQ)", source: "faq_v1", base: 0.829, tokens: 133, x: 48.5, y: 45., stale: true, text: "Return shipping is paid by the customer unless the item is defective. Refund within 30 days." },
    Doc { id: "doc_8841", title: "Express delivery guarantees", source: "faq_v2", base: 0.817, tokens: 158, x: 63., y: 46., stale: false, text: "Express delivery is guaranteed within 2 business days. If it runs late, express shipping fees are refunded." },
    Doc { id: "doc_8850", title: "Partial refunds", source: "faq_v2", base: 0.806, tokens: 149, x: 60.5, y: 54., stale: false, text: "If only part of an order is affected, we refund the affected items and the matching share of shipping costs." },
    Doc { id: "doc_1219", title: "Store credit (old FAQ)", source: "faq_v1", base: 0.801, tokens: 121, x: 46.5, y: 49., stale: true, text: "Instead of a refund, you can choose store credit valid for 12 months." },
    Doc { id: "doc_9031", title: "Terms of sale, section 9", source: "cgv_2026", base: 0.794, tokens: 388, x: 64., y: 50.5, stale: false, text: "Section 9: refunds are made using the payment method used for the original purchase." },
    Doc { id: "doc_8862", title: "Contacting support", source: "faq_v2", base: 0.788, tokens: 97, x: 58.5, y: 36.5, stale: false, text: "Support answers within one business day by email or chat." },
];

pub fn source_color(src: &str) -> u32 {
    match src {
        "faq_v1" => YELLOW,
        "faq_v2" => ACCENT2,
        "cgv_2026" => GREEN,
        _ => SUBTLE,
    }
}

/// Background chunks of the projection: five clusters, seeded like the design.
pub fn cloud(umap: bool) -> Vec<(f32, f32, &'static str)> {
    let mut s: u64 = if umap { 11 } else { 29 };
    let mut rnd = || {
        s = (s * 16807) % 2147483647;
        s as f32 / 2147483647.
    };
    let centers: [(f32, f32, &str); 5] = if umap {
        [(22., 30., "faq_v2"), (30., 72., "cgv_2026"), (52., 46., "faq_v1"), (78., 26., "blog"), (80., 70., "faq_v2")]
    } else {
        [(35., 38., "faq_v2"), (42., 62., "cgv_2026"), (55., 47., "faq_v1"), (66., 36., "blog"), (62., 66., "faq_v2")]
    };
    let spread = if umap { 14. } else { 18. };
    let mut out = vec![];
    for (cx, cy, src) in centers {
        for _ in 0..30 {
            let a = rnd() * std::f32::consts::TAU;
            let r = rnd().sqrt() * spread;
            out.push((cx + a.cos() * r, cy + a.sin() * r, src));
        }
    }
    out
}
