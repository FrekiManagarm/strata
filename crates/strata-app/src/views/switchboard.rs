//! ⌘O switchboard: every saved connection, grouped by environment (local,
//! staging, prod), with its databases. Typing filters on the connection,
//! database and schema names; ↑ ↓ and ↵ pick a database, Esc closes.
//! Picking emits a [`Place`] for the workspace to switch to.

use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::navigator::Place;
use crate::ui::*;
use strata_core::catalog::{self, CatalogNode, ConnectionEntry};
use strata_core::connection::Environment;

pub enum SwitchboardEvent {
    Pick(Place),
    Dismiss,
}

/// A database row: where it leads and what it shows.
struct Hit {
    place: Place,
    label: String,
    meta: String,
    here: bool,
}

/// A connection card: the connection and its matching databases.
type Card<'a> = (ConnectionEntry<'a>, Vec<Hit>);

pub struct Switchboard {
    query: Entity<InputState>,
    catalog: Arc<[CatalogNode]>,
    /// Where the navigator is: its database is marked HERE.
    here: Option<Place>,
    /// Highlighted row among the matching databases.
    index: usize,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SwitchboardEvent> for Switchboard {}

impl Switchboard {
    pub fn new(catalog: Arc<[CatalogNode]>, here: Option<Place>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Type a connection, database or schema…"));
        let subscriptions = vec![cx.subscribe(&query, |this, _, event: &InputEvent, cx| {
            match event {
                InputEvent::Change => this.index = 0,
                InputEvent::PressEnter { .. } => this.pick_highlighted(cx),
                _ => {}
            }
            cx.notify();
        })];
        query.update(cx, |s, cx| s.focus(window, cx));
        Self {
            query,
            catalog,
            here,
            index: 0,
            _subscriptions: subscriptions,
        }
    }

    /// The catalog was reloaded while the switchboard is open.
    pub fn set_catalog(&mut self, catalog: Arc<[CatalogNode]>, here: Option<Place>, cx: &mut Context<Self>) {
        self.catalog = catalog;
        self.here = here;
        cx.notify();
    }

    /// The matching databases of `conn`. A connection without databases (it
    /// failed to connect) is one row that opens the connection itself.
    fn hits(&self, conn: &ConnectionEntry, q: &str) -> Vec<Hit> {
        let name = conn.name();
        let databases = conn.databases();
        if databases.is_empty() {
            let (label, meta) = match conn.error() {
                Some(e) => (e.label.clone(), e.meta.clone()),
                None => ("No database".to_string(), String::new()),
            };
            if !q.is_empty() && !name.to_lowercase().contains(q) {
                return vec![];
            }
            let place = Place {
                connection: name.to_string(),
                database: None,
                schema: None,
            };
            return vec![Hit {
                here: self.here.as_ref().is_some_and(|h| h.connection == name),
                place,
                label,
                meta,
            }];
        }
        databases
            .into_iter()
            .filter_map(|db| {
                let schemas: Vec<&str> = catalog::schemas(db).into_iter().map(|s| s.label.as_str()).collect();
                let meta = schemas.join(" · ");
                let haystack = format!("{name} {} {meta}", db.label).to_lowercase();
                if !q.is_empty() && !haystack.contains(q) {
                    return None;
                }
                // A schema typed in full narrows the pick to it.
                let schema = catalog::schemas(db).into_iter().find(|s| !q.is_empty() && s.label.to_lowercase() == q).map(|s| s.id.clone());
                Some(Hit {
                    here: self
                        .here
                        .as_ref()
                        .is_some_and(|h| h.connection == name && h.database.as_deref() == Some(db.id.as_str())),
                    place: Place {
                        connection: name.to_string(),
                        database: Some(db.id.clone()),
                        schema,
                    },
                    label: db.label.clone(),
                    meta,
                })
            })
            .collect()
    }

    /// Environment columns, each with its connections and their matching
    /// databases, in display order.
    fn groups(&self, cx: &App) -> Vec<(Environment, Vec<Card<'_>>)> {
        let q = self.query.read(cx).value().trim().to_lowercase();
        let connections = catalog::connections(&self.catalog);
        Environment::ALL
            .into_iter()
            .map(|env| {
                let conns = connections
                    .iter()
                    .filter(|c| c.environment == env)
                    .map(|c| {
                        let hits = self.hits(c, &q);
                        (
                            ConnectionEntry {
                                node: c.node,
                                environment: c.environment,
                                color: c.color,
                            },
                            hits,
                        )
                    })
                    .filter(|(_, hits)| !hits.is_empty())
                    .collect();
                (env, conns)
            })
            .collect()
    }

    fn pick_highlighted(&mut self, cx: &mut Context<Self>) {
        let place = {
            let groups = self.groups(cx);
            let hits: Vec<&Hit> = groups.iter().flat_map(|(_, conns)| conns.iter().flat_map(|(_, h)| h.iter())).collect();
            hits.get(self.index.min(hits.len().saturating_sub(1))).map(|h| h.place.clone())
        };
        if let Some(place) = place {
            cx.emit(SwitchboardEvent::Pick(place));
        }
    }

    /// Arrow keys move the highlight (caught before the input sees them).
    fn on_key(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let count: usize = self.groups(cx).iter().flat_map(|(_, conns)| conns.iter().map(|(_, h)| h.len())).sum();
        match event.keystroke.key.as_str() {
            "down" => self.index = (self.index + 1).min(count.saturating_sub(1)),
            "up" => self.index = self.index.saturating_sub(1),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}

fn env_label(env: Environment) -> &'static str {
    match env {
        Environment::Local => "Local",
        Environment::Staging => "Staging",
        Environment::Prod => "Production",
    }
}

impl Render for Switchboard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let groups = self.groups(cx);
        let count: usize = groups.iter().flat_map(|(_, conns)| conns.iter().map(|(_, h)| h.len())).sum();
        let highlighted = self.index.min(count.saturating_sub(1));

        let mut n = 0;
        let mut columns: Vec<AnyElement> = vec![];
        for (env, conns) in &groups {
            let mut cards: Vec<AnyElement> = vec![];
            for (conn, hits) in conns {
                let databases = conn.databases().len();
                let mut meta = match databases {
                    0 => "no database".to_string(),
                    1 => "1 database".to_string(),
                    n => format!("{n} databases"),
                };
                if conn.read_only() {
                    meta.push_str(" · read-only");
                }
                let mut rows: Vec<AnyElement> = vec![];
                for hit in hits {
                    let on = n == highlighted;
                    let place = hit.place.clone();
                    rows.push(
                        div()
                            .id(SharedString::from(format!("sb-{n}")))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .w_full()
                            .min_h(px(36.))
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(9.))
                            .cursor_pointer()
                            .when(on, |d| d.bg(c(HAIR)))
                            .hover(|s| s.bg(c(HAIR)))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .gap(px(1.))
                                    .font_family(mono())
                                    .child(div().truncate().text_size(px(12.5)).text_color(c(STRONG)).child(hit.label.clone()))
                                    .when(!hit.meta.is_empty(), |d| {
                                        d.child(div().truncate().text_size(px(10.5)).text_color(c(DIM)).child(hit.meta.clone()))
                                    }),
                            )
                            .when(hit.here, |d| d.child(lab("Here").ml_auto().text_color(c(ACCENT2))))
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(SwitchboardEvent::Pick(place.clone()))))
                            .into_any_element(),
                    );
                    n += 1;
                }
                cards.push(
                    module()
                        .flex_none()
                        .p(px(12.))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .px(px(4.))
                                .child(div().truncate().font_weight(FontWeight::SEMIBOLD).text_color(c(STRONG)).child(conn.name().to_string()))
                                .when(conn.read_only(), |d| d.child(icon(IconName::Lock, 11., SUBTLE)))
                                .when_some(conn.color, |d, color| d.child(div().ml_auto().size(px(8.)).rounded(px(2.)).bg(c(connection_color(color))))),
                        )
                        .child(div().px(px(4.)).pb(px(4.)).child(mono_text(meta, 10.5, SUBTLE)))
                        .children(rows)
                        .into_any_element(),
                );
            }
            columns.push(
                div()
                    .flex_1()
                    .flex_basis(px(0.))
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .when(!cards.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .px(px(6.))
                                .py(px(4.))
                                .child(led(env_color(*env), 7.))
                                .child(lab(env_label(*env)).text_color(c(STRONG))),
                        )
                    })
                    .children(cards)
                    .into_any_element(),
            );
        }

        backdrop("switchboard-backdrop", 0x47)
            .flex()
            .justify_center()
            .items_center()
            .p(px(40.))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SwitchboardEvent::Dismiss)))
            .child(
                div()
                    .id("switchboard")
                    .w_full()
                    .max_w(px(1080.))
                    .max_h_full()
                    .flex()
                    .flex_col()
                    .rounded(px(22.))
                    .border_1()
                    .border_color(c(KEY_EDGE))
                    .bg(c(BG))
                    .shadow_2xl()
                    .overflow_hidden()
                    .capture_key_down(cx.listener(Self::on_key))
                    // Clicks inside the card must not reach the backdrop.
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(14.))
                            .px(px(20.))
                            .py(px(18.))
                            .child(
                                div()
                                    .font_family(mono())
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(STRONG))
                                    .child("SWITCHBOARD"),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(40.))
                                    .px(px(14.))
                                    .flex()
                                    .items_center()
                                    .rounded(px(12.))
                                    .bg(c(PANEL))
                                    .border_1()
                                    .border_color(c(BORDER))
                                    .child(Input::new(&self.query).appearance(false).text_size(px(14.))),
                            )
                            .child(lab("↑↓ ↵ · esc"))
                            .child(
                                row_icon_btn("switchboard-close", IconName::Close, false)
                                    .tooltip(tip("Close  Esc"))
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SwitchboardEvent::Dismiss))),
                            ),
                    )
                    .child(
                        div()
                            .id("switchboard-groups")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .px(px(20.))
                            .pb(px(20.))
                            .when(count > 0, |d| d.child(div().flex().items_start().gap(px(10.)).children(columns)))
                            .when(count == 0, |d| {
                                d.child(div().p(px(40.)).flex().justify_center().text_color(c(SUBTLE)).child("Nothing matches."))
                            }),
                    ),
            )
    }
}
