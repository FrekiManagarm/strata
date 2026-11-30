//! Data viewer: filters, grid, row inspector, drafts and the apply flow.


use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::{Disableable, Sizable};
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::{EditState, StrataApp, View};
use crate::data::{self, Col, User};
use crate::theme::*;
use crate::ui::*;

pub struct Row {
    pub u: User,
    pub edited: Vec<Col>,
    pub del: bool,
}

fn quote(c: Col, v: &str) -> String {
    if c == Col::Metadata {
        format!("'{}'::jsonb", v.replace('\'', "''"))
    } else if c.numeric() {
        v.to_string()
    } else {
        format!("'{}'", v.replace('\'', "''"))
    }
}

impl StrataApp {
    /// Row as stored: raw plus applied transactions.
    fn orig_row(&self, id: i64) -> Option<User> {
        let mut u = self.data.raw.iter().find(|u| u.id == id)?.clone();
        if let Some(c) = self.data.committed.get(&id) {
            for (k, v) in c {
                u.set(*k, v);
            }
        }
        Some(u)
    }

    pub fn data_rows(&self) -> Vec<Row> {
        let d = &self.data;
        d.raw
            .iter()
            .filter(|u| !d.removed.contains(&u.id))
            .map(|u| {
                let mut u = self.orig_row(u.id).unwrap();
                let edited: Vec<Col> = d
                    .edits
                    .get(&u.id)
                    .map(|e| {
                        for (k, v) in e {
                            u.set(*k, v);
                        }
                        e.keys().copied().collect()
                    })
                    .unwrap_or_default();
                let del = d.deleted.contains(&u.id);
                Row { u, edited, del }
            })
            .collect()
    }

    fn sql_lines(&self) -> Vec<String> {
        let d = &self.data;
        let mut out = vec![];
        for (id, e) in &d.edits {
            if d.deleted.contains(id) {
                continue;
            }
            let set = e
                .iter()
                .map(|(k, v)| format!("{} = {}", k.name(), quote(*k, v)))
                .collect::<Vec<_>>()
                .join(", ");
            out.push(format!("UPDATE public.users SET {set} WHERE id = {id};"));
        }
        for id in &d.deleted {
            out.push(format!("DELETE FROM public.users WHERE id = {id};"));
        }
        out
    }

    pub fn data_pending_count(&self) -> usize {
        self.sql_lines().len()
    }

    fn pending_sql(&self) -> String {
        format!("BEGIN;\n{}\nCOMMIT;", self.sql_lines().join("\n"))
    }

    pub(crate) fn start_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.data_rows().into_iter().find(|r| r.u.id == self.data.sel) else {
            return;
        };
        let mut inputs = vec![];
        let mut subs = vec![];
        for col in [Col::Email, Col::FullName, Col::Country, Col::MrrCents] {
            let v = row.u.get(col).unwrap_or_default();
            let st = cx.new(|cx| InputState::new(window, cx).default_value(v));
            subs.push(cx.subscribe(&st, |_, _, _: &InputEvent, cx| cx.notify()));
            inputs.push((col, st));
        }
        let pretty = row.u.metadata_pretty();
        let json = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("json")
                .default_value(pretty)
        });
        subs.push(cx.subscribe(&json, |_, _, _: &InputEvent, cx| cx.notify()));
        self.data.editing = Some(EditState {
            inputs,
            plan: row.u.plan.clone(),
            json,
            _subs: subs,
        });
        self.data.insp = true;
        cx.notify();
    }

    pub fn save_draft(&mut self, cx: &mut Context<Self>) {
        // Invalid JSON keeps the editor open; the inspector shows the error.
        let Some(metadata) = self
            .data
            .editing
            .as_ref()
            .and_then(|ed| data::json_compact(&ed.json.read(cx).value()).ok())
        else {
            return;
        };
        let Some(ed) = self.data.editing.take() else {
            return;
        };
        let id = self.data.sel;
        let Some(base) = self.orig_row(id) else { return };
        let mut ch = self.data.edits.get(&id).cloned().unwrap_or_default();
        let mut draft: Vec<(Col, String)> = ed
            .inputs
            .iter()
            .map(|(c, st)| (*c, st.read(cx).value().to_string()))
            .collect();
        draft.push((Col::Plan, ed.plan.clone()));
        draft.push((Col::Metadata, metadata));
        for (k, mut v) in draft {
            if k == Col::MrrCents {
                v = v.trim().parse::<i64>().unwrap_or(0).to_string();
            }
            if Some(&v) != base.get(k).as_ref() {
                ch.insert(k, v);
            } else {
                ch.remove(&k);
            }
        }
        if ch.is_empty() {
            self.data.edits.remove(&id);
        } else {
            self.data.edits.insert(id, ch);
        }
        self.data.toast.clear();
        cx.notify();
    }

    fn toggle_delete(&mut self, id: i64, cx: &mut Context<Self>) {
        let d = &mut self.data;
        if let Some(i) = d.deleted.iter().position(|x| *x == id) {
            d.deleted.remove(i);
        } else {
            d.deleted.push(id);
        }
        d.editing = None;
        d.toast.clear();
        cx.notify();
    }

    fn apply_changes(&mut self, cx: &mut Context<Self>) {
        let d = &mut self.data;
        let mut n_upd = 0;
        for (id, e) in std::mem::take(&mut d.edits) {
            if d.deleted.contains(&id) {
                continue;
            }
            n_upd += 1;
            d.committed.entry(id).or_default().extend(e);
        }
        let n_del = d.deleted.len();
        d.removed.append(&mut d.deleted);
        d.editing = None;
        d.confirm_open = false;
        d.toast = format!("Transaction applied: {n_upd} update(s), {n_del} delete(s).");
        cx.notify();
    }

    // ------------------------------------------------------------ render

    pub fn render_data(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let d = &self.data;
        let base = self.data_rows();
        let mut list: Vec<&Row> = base
            .iter()
            .filter(|r| d.active.iter().all(|f| data::filter_match(f, &r.u)))
            .collect();
        let (sort, dir) = (d.sort, d.dir);
        list.sort_by(|a, b| {
            let (x, y) = (a.u.get(sort), b.u.get(sort));
            use std::cmp::Ordering::*;
            match (x, y) {
                (None, None) => Equal,
                (None, _) => Greater,
                (_, None) => Less,
                (Some(x), Some(y)) => {
                    let o = if sort.numeric() {
                        x.parse::<i64>().unwrap_or(0).cmp(&y.parse::<i64>().unwrap_or(0))
                    } else {
                        x.cmp(&y)
                    };
                    if dir > 0 { o } else { o.reverse() }
                }
            }
        });

        let pending = self.data_pending_count();
        let where_sql = {
            let on: Vec<&str> = data::FILTERS
                .iter()
                .filter(|(id, _)| d.active.contains(id))
                .map(|(_, l)| *l)
                .collect();
            if on.is_empty() {
                String::new()
            } else {
                format!(" WHERE {}", on.join(" AND "))
            }
        };
        let query_sql = format!(
            "SELECT * FROM public.users{where_sql} ORDER BY {} {} LIMIT 100;",
            sort.name(),
            if dir > 0 { "ASC" } else { "DESC" }
        );

        // Header
        let header = pane_header()
            .child(
                div()
                    .flex()
                    .font_family(mono())
                    .child(div().text_color(c(MUTED)).child("public."))
                    .child(div().text_color(c(STRONG)).child("users")),
            )
            .child(text("1,248,903 rows · 412 MB", 13., SUBTLE))
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .gap(px(6.))
                    .child(
                        btn("open-sql", "Open in SQL")
                            .on_click(cx.listener(|this, _, _, cx| this.go(View::Console, cx))),
                    )
                    .child(btn("export", "Export"))
                    .child(btn_primary("refresh", "Refresh")),
            );

        // Filter chips
        let filters = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .px(px(20.))
            .pt(px(12.))
            .pb(px(6.))
            .children(data::FILTERS.iter().map(|(id, label)| {
                let on = d.active.contains(id);
                let id = *id;
                div()
                    .id(SharedString::from(format!("filter-{id}")))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(28.))
                    .px(px(10.))
                    .rounded(px(6.))
                    .border_1()
                    .cursor_pointer()
                    .border_color(if on { ca(0x5E6AD280) } else { c(LINE) })
                    .bg(if on { ca(0x5E6AD229) } else { ca(0) })
                    .text_color(c(if on { ACCENT_SOFT } else { MUTED }))
                    .when(!on, |d| d.hover(|s| s.bg(c(CHIP_HOVER)).text_color(c(STRONG))))
                    .font_family(mono())
                    .text_size(px(12.))
                    .child(*label)
                    .child(
                        div()
                            .font_family(sans())
                            .text_color(c(SUBTLE))
                            .child(if on { "×" } else { "+" }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let a = &mut this.data.active;
                        if let Some(i) = a.iter().position(|x| *x == id) {
                            a.remove(i);
                        } else {
                            a.push(id);
                        }
                        cx.notify();
                    }))
            }))
            .child(div().ml(px(6.)).child(text("Click a filter to toggle it", 12., SUBTLE)));

        let query_line = div().flex_none().px(px(20.)).pb(px(10.)).child(
            div()
                .px(px(12.))
                .py(px(8.))
                .rounded(px(6.))
                .bg(c(SIDEBAR))
                .border_1()
                .border_color(c(DIVIDER))
                .font_family(mono())
                .text_size(px(12.))
                .text_color(c(MUTED))
                .child(sql_text(query_sql)),
        );

        // Grid
        let gutter_w = 52.;
        let actions_w = 64.;
        let total_w: f32 = gutter_w + Col::ALL.iter().map(|c| c.width()).sum::<f32>() + actions_w;
        let head = div()
            .flex()
            .h(px(38.))
            .font_family(mono())
            .text_size(px(12.))
            .bg(c(PANEL))
            .border_b_1()
            .border_color(c(BORDER))
            .child(
                div()
                    .w(px(gutter_w))
                    .flex_none()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_end()
                    .px(px(10.))
                    .border_r_1()
                    .border_color(c(DIVIDER))
                    .text_color(c(FAINT))
                    .child("#"),
            )
            .children(Col::ALL.iter().map(|col| {
                let col = *col;
                let active = sort == col;
                div()
                    .id(SharedString::from(format!("th-{}", col.name())))
                    .w(px(col.width()))
                    .flex_none()
                    .h_full()
                    .flex()
                    .items_center()
                    .when(col.numeric(), |d| d.justify_end())
                    .gap(px(6.))
                    .px(px(14.))
                    .border_r_1()
                    .border_color(c(DIVIDER))
                    .cursor_pointer()
                    .text_color(c(if active { STRONG } else { CELL }))
                    .hover(|s| s.text_color(c(STRONG)))
                    .font_weight(FontWeight::MEDIUM)
                    .child(col.name())
                    .child(
                        div()
                            .font_weight(FontWeight::NORMAL)
                            .text_size(px(10.5))
                            .text_color(c(FAINT))
                            .child(col.ty()),
                    )
                    .when(active, |d| d.child(if dir > 0 { "↑" } else { "↓" }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if col == Col::Metadata {
                            return;
                        }
                        if this.data.sort == col {
                            this.data.dir = -this.data.dir;
                        } else {
                            this.data.sort = col;
                            this.data.dir = 1;
                        }
                        cx.notify();
                    }))
            }))
            .child(div().w(px(actions_w)).flex_none());

        let sel = d.sel;
        let rows = list.iter().enumerate().map(|(i, r)| {
            let id = r.u.id;
            let is_sel = id == sel;
            let row_bg = if is_sel { c(SEL) } else { ca(0) };
            let group: SharedString = format!("row-{id}").into();
            let mark = if r.del {
                Some(RED)
            } else if !r.edited.is_empty() {
                Some(ACCENT2)
            } else {
                None
            };
            div()
                .id(SharedString::from(format!("r-{id}")))
                .group(group.clone())
                .flex()
                .h(px(32.))
                .bg(row_bg)
                .cursor_pointer()
                .when(!is_sel, |d| d.hover(|s| s.bg(c(0x111216))))
                .font_family(mono())
                .text_size(px(12.))
                .child(
                    div()
                        .relative()
                        .w(px(gutter_w))
                        .flex_none()
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_end()
                        .px(px(10.))
                        .bg(if is_sel { c(SEL) } else { c(BG) })
                        .border_b_1()
                        .border_r_1()
                        .border_color(c(DIVIDER))
                        .text_size(px(11.))
                        .text_color(c(if is_sel { 0xB4BAF2 } else { FAINT }))
                        .children(mark.map(|m| {
                            div().absolute().left_0().top_0().bottom_0().w(px(2.)).bg(c(m))
                        }))
                        .child((i + 1).to_string()),
                )
                .children(Col::ALL.iter().map(|col| {
                    let v = r.u.get(*col);
                    let edited = r.edited.contains(col);
                    let (txt, color, italic) = match &v {
                        None => ("NULL".to_string(), FAINT, true),
                        Some(s) => (
                            s.clone(),
                            if *col == Col::Metadata {
                                MUTED
                            } else if matches!(col, Col::Id | Col::Email) {
                                BRIGHT
                            } else {
                                CELL
                            },
                            false,
                        ),
                    };
                    let color = if r.del {
                        GONE
                    } else if edited {
                        ACCENT_SOFT
                    } else {
                        color
                    };
                    div()
                        .w(px(col.width()))
                        .flex_none()
                        .h_full()
                        .flex()
                        .items_center()
                        .when(col.numeric(), |d| d.justify_end())
                        .px(px(14.))
                        .overflow_hidden()
                        .border_b_1()
                        .border_r_1()
                        .border_color(c(ROWLINE))
                        .when(edited && !r.del, |d| d.bg(ca(0x5E6AD214)))
                        .text_color(c(color))
                        .child(
                            div()
                                .truncate()
                                .when(italic, |d| d.italic())
                                .when(r.del, |d| d.line_through())
                                .when(edited && !r.del, |d| d.underline())
                                .child(txt),
                        )
                }))
                .child(
                    div()
                        .w(px(actions_w))
                        .flex_none()
                        .h_full()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .px(px(8.))
                        .border_b_1()
                        .border_color(c(ROWLINE))
                        .opacity(0.)
                        .group_hover(group.clone(), |s| s.opacity(1.))
                        .when(!r.del, |d| {
                            d.child(
                                row_icon_btn(SharedString::from(format!("edit-{id}")), IconName::Pencil, false)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.data.sel = id;
                                        this.start_edit(window, cx);
                                    })),
                            )
                            .child(
                                row_icon_btn(SharedString::from(format!("del-{id}")), IconName::Trash, true)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_delete(id, cx);
                                    })),
                            )
                        })
                        .when(r.del, |d| {
                            d.child(
                                row_icon_btn(SharedString::from(format!("restore-{id}")), IconName::Undo2, false)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_delete(id, cx);
                                    })),
                            )
                        }),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.data.sel = id;
                    this.data.insp = true;
                    this.data.editing = None;
                    cx.notify();
                }))
        });

        let empty = list.is_empty();
        let shown = list.len();
        let grid = div()
            .id("grid")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_scrollbar()
            .child(
                div()
                    .w(px(total_w))
                    .flex()
                    .flex_col()
                    .child(head)
                    .children(rows)
                    .when(empty, |d| {
                        d.child(
                            div()
                                .px(px(20.))
                                .py(px(40.))
                                .text_color(c(MUTED))
                                .child("No rows for this WHERE. Remove a filter to widen it."),
                        )
                    }),
            );

        let inspector = d.insp.then(|| self.render_inspector(&base, cx));

        let body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .border_t_1()
            .border_color(c(DIVIDER))
            .child(grid)
            .children(inspector);

        // Footer
        let d = &self.data;
        let footer = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(16.))
            .px(px(20.))
            .py(px(8.))
            .border_t_1()
            .border_color(c(DIVIDER))
            .text_size(px(12.))
            .text_color(c(SUBTLE))
            .when(pending > 0, |f| {
                f.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_color(c(ACCENT_SOFT))
                        .child(div().size(px(6.)).rounded_full().bg(c(ACCENT2)))
                        .child(format!("{pending} pending")),
                )
                .child(
                    btn_ghost("toggle-sql", if d.show_sql { "Hide SQL" } else { "Show SQL" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.data.show_sql = !this.data.show_sql;
                            cx.notify();
                        })),
                )
                .child(btn_ghost("discard", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                    let d = &mut this.data;
                    d.edits.clear();
                    d.deleted.clear();
                    d.editing = None;
                    d.confirm_open = false;
                    cx.notify();
                })))
                .child(
                    gpui_kit::component::button::Button::new("apply")
                        .primary()
                        .xsmall()
                        .label("Apply ⌘S")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.data.confirm_open = true;
                            cx.notify();
                        })),
                )
                .child(div().w(px(1.)).h(px(14.)).bg(c(LINE)))
            })
            .child(
                div()
                    .flex()
                    .gap(px(4.))
                    .child(div().text_color(c(TEXT)).child(shown.to_string()))
                    .child("rows"),
            )
            .child(div().font_family(mono()).child("18 ms"))
            .when(!d.toast.is_empty(), |f| f.child(div().text_color(c(GREEN)).child(d.toast.clone())))
            .child(div().ml_auto().child("LIMIT 100"));

        let show_sql = d.show_sql && pending > 0;
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(filters)
            .child(query_line)
            .child(body)
            .when(show_sql, |el| {
                el.child(
                    div()
                        .flex_none()
                        .px(px(20.))
                        .pb(px(8.))
                        .child(code_block().bg(c(PANEL)).child(sql_text(self.pending_sql()))),
                )
            })
            .child(footer)
    }

    fn render_inspector(&self, base: &[Row], cx: &mut Context<Self>) -> impl IntoElement {
        let d = &self.data;
        let cur = base.iter().find(|r| r.u.id == d.sel).or(base.first());
        let Some(cur) = cur else {
            return div().into_any_element();
        };
        let orig = self.orig_row(cur.u.id).unwrap_or(cur.u.clone());
        let editing = d.editing.as_ref();
        let id = cur.u.id;

        let fields = Col::ALL
            .iter()
            .filter(|c| **c != Col::Metadata)
            .map(|col| {
                let col = *col;
                let v = cur.u.get(col);
                let ed = editing.is_some() && col.editable();
                let orig_v = orig.get(col).unwrap_or_default();
                let input = editing.and_then(|e| e.inputs.iter().find(|(c, _)| *c == col).map(|(_, s)| s.clone()));
                let draft_v: String = if col == Col::Plan && ed {
                    editing.unwrap().plan.clone()
                } else if let Some(st) = &input {
                    st.read(cx).value().to_string()
                } else {
                    v.clone().unwrap_or_default()
                };
                let changed = if ed {
                    draft_v != orig_v
                } else {
                    cur.edited.contains(&col)
                };
                let value_color = if cur.del {
                    GONE
                } else if editing.is_some() && !ed {
                    GONE
                } else if cur.edited.contains(&col) {
                    ACCENT_SOFT
                } else if v.is_none() {
                    FAINT
                } else {
                    BRIGHT
                };

                let value: AnyElement = if ed && col == Col::Plan {
                    seg_group()
                        .border_color(if changed { ca(0x8B93E88C) } else { c(CONTROL) })
                        .children(["free", "pro", "team"].into_iter().map(|p| {
                            seg(SharedString::from(format!("plan-{p}")), p, draft_v == p)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(e) = this.data.editing.as_mut() {
                                        e.plan = p.into();
                                    }
                                    cx.notify();
                                }))
                        }))
                        .into_any_element()
                } else if let (true, Some(st)) = (ed, &input) {
                    Input::new(st)
                        .h(px(28.))
                        .font_family(mono())
                        .text_size(px(11.5))
                        .into_any_element()
                } else {
                    div()
                        .pt(px(6.))
                        .text_color(c(value_color))
                        .when(v.is_none(), |d| d.italic())
                        .when(cur.del, |d| d.line_through())
                        .child(v.unwrap_or_else(|| "NULL".into()))
                        .into_any_element()
                };

                div()
                    .flex()
                    .gap(px(10.))
                    .py(px(7.))
                    .border_b_1()
                    .border_color(c(HAIR))
                    .font_family(mono())
                    .text_size(px(11.5))
                    .child(
                        div()
                            .w(px(104.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .pt(px(6.))
                            .h(px(22.))
                            .text_color(c(if changed { ACCENT_SOFT } else { SUBTLE }))
                            .child(
                                div()
                                    .size(px(5.))
                                    .rounded_full()
                                    .bg(if changed { c(ACCENT2) } else { ca(0) }),
                            )
                            .child(col.name()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(px(4.))
                            .child(value)
                            .when(ed && changed, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .gap(px(4.))
                                        .text_size(px(11.))
                                        .text_color(c(GONE))
                                        .child("was:")
                                        .child(div().line_through().child(orig_v.clone())),
                                )
                            }),
                    )
            });

        // metadata (jsonb): read-only block, or a JSON editor while editing.
        let orig_json = orig.get(Col::Metadata).unwrap_or_default();
        let json_state = editing.map(|e| {
            let text = e.json.read(cx).value().to_string();
            let parsed = data::json_compact(&text);
            let lines = text.lines().count().max(1);
            (e.json.clone(), parsed, lines)
        });
        let json_invalid = matches!(&json_state, Some((_, Err(_), _)));
        let json_changed = match &json_state {
            Some((_, Ok(v), _)) => *v != orig_json,
            Some((_, Err(_), _)) => true,
            None => cur.edited.contains(&Col::Metadata),
        };
        let metadata_block = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .font_family(mono())
                    .text_size(px(11.5))
                    .text_color(c(if json_changed { ACCENT_SOFT } else { SUBTLE }))
                    .child(
                        div()
                            .size(px(5.))
                            .rounded_full()
                            .bg(if json_changed { c(ACCENT2) } else { ca(0) }),
                    )
                    .child("metadata")
                    .child(div().text_color(c(FAINT)).child("jsonb")),
            )
            .child(match &json_state {
                Some((st, parsed, lines)) => div()
                    .h(px((*lines as f32 * 19.5 + 20.).clamp(96., 300.)))
                    .py(px(10.))
                    .rounded(px(6.))
                    .bg(c(BG))
                    .border_1()
                    .border_color(match parsed {
                        Err(_) => ca(0xEB575799),
                        Ok(_) if json_changed => ca(0x8B93E88C),
                        Ok(_) => c(CONTROL),
                    })
                    .child(
                        Editor::new(st)
                            .appearance(false)
                            .h_full()
                            .font_family(mono())
                            .text_size(px(11.5)),
                    )
                    .into_any_element(),
                None => code_block()
                    .when(cur.edited.contains(&Col::Metadata) && !cur.del, |d| d.text_color(c(ACCENT_SOFT)))
                    .when(cur.del, |d| d.text_color(c(GONE)))
                    .child(cur.u.metadata_pretty())
                    .into_any_element(),
            })
            .children(match &json_state {
                Some((_, Err(e), _)) => Some(text(format!("Invalid JSON: {e}"), 11.5, RED_SOFT)),
                Some((_, Ok(_), _)) if json_changed => Some(text("Saved compact, key order kept.", 11.5, SUBTLE)),
                _ => None,
            });

        div()
            .id("inspector")
            .w(px(340.))
            .flex_none()
            .h_full()
            .px(px(18.))
            .py(px(16.))
            .border_l_1()
            .border_color(c(DIVIDER))
            .bg(c(PANEL))
            .flex()
            .flex_col()
            .gap(px(16.))
            .overflow_y_scrollbar()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().text_color(c(STRONG)).font_weight(FontWeight::MEDIUM).child("Row"))
                    .child(mono_text(format!("id = {id}"), 13., CELL))
                    .child(
                        div()
                            .ml_auto()
                            .flex()
                            .gap(px(2.))
                            .when(!cur.del, |d| {
                                d.child(row_icon_btn("insp-edit", IconName::Pencil, false).on_click(
                                    cx.listener(|this, _, window, cx| this.start_edit(window, cx)),
                                ))
                                .child(row_icon_btn("insp-del", IconName::Trash, true).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        if !this.data.deleted.contains(&id) {
                                            this.toggle_delete(id, cx)
                                        }
                                    }),
                                ))
                            })
                            .when(cur.del, |d| {
                                d.child(row_icon_btn("insp-restore", IconName::Undo2, false).on_click(
                                    cx.listener(move |this, _, _, cx| this.toggle_delete(id, cx)),
                                ))
                            }),
                    )
                    .child(icon_btn("insp-close", IconName::X).on_click(cx.listener(|this, _, _, cx| {
                        this.data.insp = false;
                        cx.notify();
                    }))),
            )
            .when(editing.is_some(), |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .h(px(22.))
                                .px(px(8.))
                                .flex()
                                .items_center()
                                .rounded(px(5.))
                                .bg(ca(0x5E6AD21F))
                                .text_size(px(12.))
                                .text_color(c(ACCENT_SOFT))
                                .child("Editing"),
                        )
                        .child(text("Changes stay in draft until you hit Apply.", 12., SUBTLE)),
                )
            })
            .child(div().flex().flex_col().children(fields))
            .child(metadata_block)
            .when(editing.is_some(), |el| {
                el.child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(
                            btn_primary("save-draft", "Save as draft  ⌘↵")
                                .disabled(json_invalid)
                                .on_click(cx.listener(|this, _, _, cx| this.save_draft(cx))),
                        )
                        .child(btn("cancel-edit", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                            this.data.editing = None;
                            cx.notify();
                        }))),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(text("Foreign keys pointing here", 12., SUBTLE))
                    .child(fk_link("fk-orders", "orders.user_id", cur.u.orders))
                    .child(fk_link("fk-sessions", "sessions.user_id", cur.u.sessions)),
            )
            .into_any_element()
    }

    pub fn render_confirm(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let d = &self.data;
        let pending = self.data_pending_count();
        let mut changes: Vec<AnyElement> = vec![];
        let mut n_upd = 0;
        for (id, e) in &d.edits {
            if d.deleted.contains(id) {
                continue;
            }
            n_upd += 1;
            let o = self.orig_row(*id);
            let who = o.as_ref().map(|o| o.email.clone()).unwrap_or_default();
            changes.push(
                change_card("UPDATE", ACCENT2, *id, who)
                    .children(e.iter().map(|(k, v)| {
                        let from = o.as_ref().and_then(|o| o.get(*k)).unwrap_or("NULL".into());
                        div()
                            .flex()
                            .gap(px(8.))
                            .font_family(mono())
                            .text_size(px(11.5))
                            .child(div().w(px(92.)).text_color(c(SUBTLE)).child(k.name()))
                            .child(div().min_w_0().truncate().text_color(c(GONE)).line_through().child(from))
                            .child(div().text_color(c(GONE)).child("→"))
                            .child(div().min_w_0().truncate().text_color(c(ACCENT_SOFT)).child(v.clone()))
                    }))
                    .into_any_element(),
            );
        }
        for id in &d.deleted {
            let o = d.raw.iter().find(|u| u.id == *id);
            let who = o.map(|o| o.email.clone()).unwrap_or_default();
            let orders = o.map(|o| o.orders).unwrap_or(0);
            changes.push(
                change_card("DELETE", RED, *id, who)
                    .when(orders > 0, |d| {
                        d.child(text(
                            format!("{orders} linked row(s) in orders will also be deleted (ON DELETE CASCADE)"),
                            12.,
                            YELLOW,
                        ))
                    })
                    .into_any_element(),
            );
        }
        let n_del = d.deleted.len();

        backdrop("confirm-backdrop", 0xA8)
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.))
            .child(
                dialog(540.)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .px(px(20.))
                            .pt(px(20.))
                            .pb(px(4.))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(STRONG))
                                    .child(format!("Apply {pending} change(s)?")),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(4.))
                                    .text_color(c(MUTED))
                                    .child(format!("{n_upd} update(s) and {n_del} delete(s) on"))
                                    .child(mono_text("localhost · public.users", 13., CELL))
                                    .child("in a single transaction."),
                            ),
                    )
                    .child(
                        div()
                            .id("confirm-list")
                            .max_h(px(420.))
                            .overflow_y_scrollbar()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .px(px(20.))
                            .py(px(12.))
                            .children(changes)
                            .child(
                                div()
                                    .id("confirm-sql")
                                    .text_size(px(12.))
                                    .text_color(c(MUTED))
                                    .cursor_pointer()
                                    .hover(|s| s.text_color(c(STRONG)))
                                    .child(if d.confirm_sql { "▾ Hide the SQL" } else { "▸ Show the SQL" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.data.confirm_sql = !this.data.confirm_sql;
                                        cx.notify();
                                    })),
                            )
                            .when(d.confirm_sql, |el| el.child(code_block().child(sql_text(self.pending_sql())))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(20.))
                            .py(px(14.))
                            .border_t_1()
                            .border_color(c(DIVIDER))
                            .child(div().flex_1().child(text("Nothing is sent until you confirm.", 12., SUBTLE)))
                            .child(btn("confirm-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                                this.data.confirm_open = false;
                                cx.notify();
                            })))
                            .child(
                                btn_primary("confirm-apply", "Apply")
                                    .on_click(cx.listener(|this, _, _, cx| this.apply_changes(cx))),
                            ),
                    ),
            )
    }
}

fn change_card(kind: &'static str, color: u32, id: i64, who: String) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(8.))
        .border_1()
        .border_color(c(BORDER))
        .bg(c(PANEL))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .font_family(mono())
                .text_size(px(12.))
                .child(div().text_color(c(color)).child(kind))
                .child(div().text_color(c(CELL)).child(format!("id = {id}")))
                .child(div().ml_auto().truncate().text_color(c(SUBTLE)).child(who)),
        )
}

fn fk_link(id: &'static str, label: &'static str, n: i64) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .justify_between()
        .py(px(7.))
        .font_family(mono())
        .text_size(px(11.5))
        .cursor_pointer()
        .text_color(c(ACCENT2))
        .hover(|s| s.text_color(c(0xB4BAF2)))
        .child(div().text_color(c(CELL)).child(label))
        .child(format!("{n} →"))
}
