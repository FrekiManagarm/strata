//! Open tables and the split view, as plain state.
//!
//! The data screen has a left pane (the editable grid) and, when split, a
//! right pane (a read-only grid). Each pane has its own tabs. This module only
//! decides which tables are open where; the view renders it and loads data.

use strata_core::table::TableRef;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub fn other(self) -> Side {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Tabs {
    /// Tables open in the left pane, in tab order. Never empty.
    pub left: Vec<TableRef>,
    pub left_active: TableRef,
    /// Tables open in the right pane. Empty when the view is not split.
    pub right: Vec<TableRef>,
    pub right_active: Option<TableRef>,
    /// The pane keyboard and table opening go to.
    pub focus: Side,
}

impl Tabs {
    pub fn new(table: TableRef) -> Self {
        Self {
            left: vec![table.clone()],
            left_active: table,
            right: vec![],
            right_active: None,
            focus: Side::Left,
        }
    }

    pub fn split(&self) -> bool {
        !self.right.is_empty()
    }

    pub fn tabs(&self, side: Side) -> &[TableRef] {
        match side {
            Side::Left => &self.left,
            Side::Right => &self.right,
        }
    }

    pub fn active(&self, side: Side) -> Option<&TableRef> {
        match side {
            Side::Left => Some(&self.left_active),
            Side::Right => self.right_active.as_ref(),
        }
    }

    /// Open `table` in the focused pane, or switch to it where it is open.
    pub fn open(&mut self, table: TableRef) {
        if self.left.contains(&table) {
            self.left_active = table;
            self.focus = Side::Left;
        } else if self.right.contains(&table) {
            self.right_active = Some(table);
            self.focus = Side::Right;
        } else if self.focus == Side::Right && self.split() {
            self.right.push(table.clone());
            self.right_active = Some(table);
        } else {
            self.left.push(table.clone());
            self.left_active = table;
            self.focus = Side::Left;
        }
    }

    /// Show `table` in the right pane, splitting the view if needed. The
    /// left pane keeps its table; focus stays there.
    pub fn show_right(&mut self, table: TableRef) {
        if table == self.left_active {
            return;
        }
        self.left.retain(|t| *t != table);
        if !self.right.contains(&table) {
            self.right.push(table.clone());
        }
        self.right_active = Some(table);
    }

    /// Show `table` in the right pane in place of its active tab (the right
    /// pane's table and channel pickers). The left pane's table stays put.
    pub fn replace_right(&mut self, table: TableRef) {
        if table == self.left_active || self.right_active.as_ref() == Some(&table) {
            return;
        }
        if !self.right.contains(&table) {
            self.left.retain(|t| *t != table);
            match self.right_active.as_ref().and_then(|a| self.right.iter().position(|t| t == a)) {
                Some(i) => self.right[i] = table.clone(),
                None => self.right.push(table.clone()),
            }
        }
        self.right_active = Some(table);
    }

    /// Make `table` the active tab of `side`.
    pub fn pick(&mut self, side: Side, table: &TableRef) {
        match side {
            Side::Left if self.left.contains(table) => self.left_active = table.clone(),
            Side::Right if self.right.contains(table) => self.right_active = Some(table.clone()),
            _ => return,
        }
        self.focus = side;
    }

    /// Close `table` in `side`. Closing the last left tab brings the right
    /// pane's tabs back left; the last tab of all can't be closed.
    pub fn close(&mut self, side: Side, table: &TableRef) {
        match side {
            Side::Right => {
                self.right.retain(|t| t != table);
                if self.right.is_empty() {
                    self.close_split();
                } else if self.right_active.as_ref() == Some(table) {
                    self.right_active = self.right.first().cloned();
                }
            }
            Side::Left => {
                if self.left.len() == 1 {
                    if !self.split() || self.left[0] != *table {
                        return;
                    }
                    self.left = std::mem::take(&mut self.right);
                    self.left_active = self.right_active.take().unwrap_or_else(|| self.left[0].clone());
                    self.focus = Side::Left;
                    return;
                }
                let at = self.left.iter().position(|t| t == table);
                self.left.retain(|t| t != table);
                if self.left_active == *table {
                    let i = at.unwrap_or(0).min(self.left.len() - 1);
                    self.left_active = self.left[i].clone();
                }
            }
        }
    }

    /// Move `table` to the other pane, splitting the view if needed. The
    /// left pane always keeps one tab.
    pub fn move_to(&mut self, to: Side, table: &TableRef) {
        match to {
            Side::Right => {
                if self.left.len() < 2 || !self.left.contains(table) {
                    return;
                }
                self.left.retain(|t| t != table);
                if self.left_active == *table {
                    self.left_active = self.left[0].clone();
                }
                self.right.push(table.clone());
                self.right_active = Some(table.clone());
                self.focus = Side::Right;
            }
            Side::Left => {
                if !self.right.contains(table) {
                    return;
                }
                self.right.retain(|t| t != table);
                self.left.push(table.clone());
                self.left_active = table.clone();
                if self.right.is_empty() {
                    self.right_active = None;
                } else if self.right_active.as_ref() == Some(table) {
                    self.right_active = self.right.first().cloned();
                }
                self.focus = Side::Left;
            }
        }
    }

    /// Split right: move another open tab to the right pane, or open
    /// `fallback` there when only one tab is open.
    pub fn open_split(&mut self, fallback: Option<TableRef>) {
        if self.split() {
            return;
        }
        if let Some(other) = self.left.iter().find(|t| **t != self.left_active).cloned() {
            self.move_to(Side::Right, &other);
        } else if let Some(t) = fallback.filter(|t| *t != self.left_active) {
            self.right = vec![t.clone()];
            self.right_active = Some(t);
            self.focus = Side::Right;
        }
    }

    /// Close the right pane; its tabs go back left.
    pub fn close_split(&mut self) {
        for t in std::mem::take(&mut self.right) {
            if !self.left.contains(&t) {
                self.left.push(t);
            }
        }
        self.right_active = None;
        self.focus = Side::Left;
    }

    /// Point every tab on the connection `old` at `new` (a renamed
    /// connection), keeping the tabs where they are.
    pub fn rename_connection(&mut self, old: &str, new: &str) {
        let fix = |t: &mut TableRef| {
            if t.connection == old {
                t.connection = new.to_string();
            }
        };
        self.left.iter_mut().for_each(fix);
        self.right.iter_mut().for_each(fix);
        fix(&mut self.left_active);
        self.right_active.as_mut().map(fix);
    }

    /// The tabs without those on the connection `name` (a deleted
    /// connection), or `None` when none would be left.
    pub fn without_connection(&self, name: &str) -> Option<Tabs> {
        let keep = |tabs: &[TableRef]| tabs.iter().filter(|t| t.connection != name).cloned().collect::<Vec<_>>();
        let (left, right) = (keep(&self.left), keep(&self.right));
        let kept = |active: &TableRef, tabs: &[TableRef]| {
            if tabs.contains(active) { Some(active.clone()) } else { tabs.first().cloned() }
        };
        let mut tabs = match (left.is_empty(), right.is_empty()) {
            (true, true) => return None,
            // Only right tabs remain: they come back left.
            (true, false) => Tabs {
                left_active: self.right_active.as_ref().and_then(|a| kept(a, &right)).unwrap_or_else(|| right[0].clone()),
                left: right,
                right: vec![],
                right_active: None,
                focus: Side::Left,
            },
            (false, _) => Tabs {
                left_active: kept(&self.left_active, &left).unwrap_or_else(|| left[0].clone()),
                right_active: self.right_active.as_ref().and_then(|a| kept(a, &right)),
                left,
                right,
                focus: self.focus,
            },
        };
        if !tabs.split() {
            tabs.focus = Side::Left;
        }
        Some(tabs)
    }

    /// Exchange the two panes' tabs.
    pub fn swap(&mut self) {
        let Some(right_active) = self.right_active.take() else { return };
        std::mem::swap(&mut self.left, &mut self.right);
        self.right_active = Some(std::mem::replace(&mut self.left_active, right_active));
    }
}

#[cfg(test)]
mod tests {
    use super::{Side, Tabs};
    use strata_core::table::TableRef;

    fn t(name: &str) -> TableRef {
        TableRef::new("public", name)
    }

    fn on(connection: &str, name: &str) -> TableRef {
        t(name).on(connection)
    }

    #[test]
    fn renaming_a_connection_keeps_its_tabs_in_place() {
        let mut tabs = Tabs::new(on("a", "users"));
        tabs.open(on("b", "orders"));
        tabs.show_right(on("a", "plans"));
        tabs.rename_connection("a", "z");
        assert_eq!(tabs.left, [on("z", "users"), on("b", "orders")]);
        assert_eq!(tabs.left_active, on("b", "orders"));
        assert_eq!(tabs.right, [on("z", "plans")]);
        assert_eq!(tabs.right_active, Some(on("z", "plans")));
    }

    #[test]
    fn deleting_a_connection_closes_its_tabs() {
        let mut tabs = Tabs::new(on("a", "users"));
        tabs.open(on("b", "orders"));
        tabs.open(on("a", "plans"));
        tabs.show_right(on("b", "events"));
        tabs.focus = Side::Right;

        let rest = tabs.without_connection("a").unwrap();
        assert_eq!(rest.left, [on("b", "orders")]);
        assert_eq!(rest.left_active, on("b", "orders"), "the active tab was closed: a neighbour");
        assert_eq!(rest.right_active, Some(on("b", "events")));
        assert_eq!(rest.focus, Side::Right);

        // Only the right pane survives: it comes back left, unsplit.
        let rest = tabs.without_connection("b").unwrap();
        assert_eq!(rest.left, [on("a", "users"), on("a", "plans")]);
        assert_eq!(rest.left_active, on("a", "plans"));
        assert!(!rest.split());
        assert_eq!(rest.focus, Side::Left);

        let mut right_only = Tabs::new(on("a", "users"));
        right_only.show_right(on("b", "events"));
        let rest = right_only.without_connection("a").unwrap();
        assert_eq!((&rest.left[..], &rest.left_active), (&[on("b", "events")][..], &on("b", "events")));
        assert!(!rest.split());

        assert!(Tabs::new(on("a", "users")).without_connection("a").is_none(), "nothing left");
    }

    #[test]
    fn open_adds_once_and_switches() {
        let mut tabs = Tabs::new(t("users"));
        tabs.open(t("orders"));
        tabs.open(t("users"));
        assert_eq!(tabs.left, [t("users"), t("orders")]);
        assert_eq!(tabs.left_active, t("users"));
    }

    #[test]
    fn open_goes_to_the_focused_pane() {
        let mut tabs = Tabs::new(t("users"));
        tabs.open_split(Some(t("orders")));
        assert_eq!(tabs.focus, Side::Right);
        tabs.open(t("invoices"));
        assert_eq!(tabs.right, [t("orders"), t("invoices")]);
        assert_eq!(tabs.right_active, Some(t("invoices")));
    }

    #[test]
    fn split_moves_another_tab_right() {
        let mut tabs = Tabs::new(t("users"));
        tabs.open(t("orders"));
        tabs.pick(Side::Left, &t("users"));
        tabs.open_split(None);
        assert_eq!(tabs.left, [t("users")]);
        assert_eq!(tabs.right, [t("orders")]);
        assert!(tabs.split());
    }

    #[test]
    fn split_with_one_tab_needs_a_fallback() {
        let mut tabs = Tabs::new(t("users"));
        tabs.open_split(None);
        assert!(!tabs.split());
        tabs.open_split(Some(t("users")));
        assert!(!tabs.split());
    }

    #[test]
    fn closing_the_split_brings_tabs_back() {
        let mut tabs = Tabs::new(t("users"));
        tabs.open_split(Some(t("orders")));
        tabs.close_split();
        assert_eq!(tabs.left, [t("users"), t("orders")]);
        assert!(!tabs.split());
        assert_eq!(tabs.focus, Side::Left);
    }

    #[test]
    fn closing_the_last_right_tab_unsplits() {
        let mut tabs = Tabs::new(t("users"));
        tabs.open_split(Some(t("orders")));
        tabs.close(Side::Right, &t("orders"));
        assert!(!tabs.split());
        assert_eq!(tabs.left, [t("users")]);
    }

    #[test]
    fn closing_the_last_left_tab_promotes_the_right_pane() {
        let mut tabs = Tabs::new(t("users"));
        tabs.open_split(Some(t("orders")));
        tabs.close(Side::Left, &t("users"));
        assert_eq!(tabs.left, [t("orders")]);
        assert_eq!(tabs.left_active, t("orders"));
        assert!(!tabs.split());
    }

    #[test]
    fn the_last_tab_stays() {
        let mut tabs = Tabs::new(t("users"));
        tabs.close(Side::Left, &t("users"));
        assert_eq!(tabs.left, [t("users")]);
    }

    #[test]
    fn closing_the_active_tab_picks_a_neighbour() {
        let mut tabs = Tabs::new(t("a"));
        tabs.open(t("b"));
        tabs.open(t("c"));
        tabs.pick(Side::Left, &t("b"));
        tabs.close(Side::Left, &t("b"));
        assert_eq!(tabs.left_active, t("c"));
    }

    #[test]
    fn replacing_the_right_table_keeps_one_right_tab() {
        let mut tabs = Tabs::new(t("users"));
        tabs.open_split(Some(t("orders")));
        tabs.replace_right(t("invoices"));
        assert_eq!(tabs.right, [t("invoices")]);
        assert_eq!(tabs.right_active, Some(t("invoices")));
        // The left table never moves right.
        tabs.replace_right(t("users"));
        assert_eq!(tabs.right_active, Some(t("invoices")));
        assert_eq!(tabs.left_active, t("users"));
    }

    #[test]
    fn swap_exchanges_panes() {
        let mut tabs = Tabs::new(t("users"));
        tabs.open_split(Some(t("orders")));
        tabs.swap();
        assert_eq!(tabs.left_active, t("orders"));
        assert_eq!(tabs.right_active, Some(t("users")));
    }

    #[test]
    fn moving_back_left_keeps_the_rest_split() {
        let mut tabs = Tabs::new(t("users"));
        tabs.open_split(Some(t("orders")));
        tabs.open(t("invoices"));
        tabs.move_to(Side::Left, &t("orders"));
        assert_eq!(tabs.left, [t("users"), t("orders")]);
        assert_eq!(tabs.right, [t("invoices")]);
        assert_eq!(tabs.right_active, Some(t("invoices")));
    }
}
