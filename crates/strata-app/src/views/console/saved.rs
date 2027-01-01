//! Saved queries: the list under the history, and the one the editor holds.

use gpui_kit::component::input::Input;

use super::*;
use crate::backend::SaveOutcome;

/// Height of a line of the list.
const ROW: f32 = 30.;
/// Lines shown before the list scrolls.
const ROWS: usize = 8;

/// The saved query the editor holds.
pub(super) struct Opened {
    pub name: String,
    /// What its file holds, as far as Strata knows.
    disk: String,
    /// What the editor showed of it: anything else is an edit.
    shown: String,
}

/// What the name being typed is for.
#[derive(Clone, PartialEq)]
pub(super) enum Naming {
    /// The text of the editor.
    Save,
    /// The query with this name.
    Rename(String),
}

/// The saved queries, as the console shows them.
pub(super) struct Saved {
    pub names: Vec<String>,
    pub opened: Option<Opened>,
    /// Edits left unsaved when another text took their place in the editor.
    /// They come back with their query, until Strata quits.
    edited: HashMap<String, (Opened, String)>,
    pub naming: Option<Naming>,
    pub name_input: Entity<InputState>,
    /// The query "Delete" was clicked for: it asks first.
    pub deleting: Option<String>,
    /// The last one clicked, while its file is read.
    opening: Option<String>,
    /// A file is being written: one at a time.
    saving: bool,
    pub error: Option<String>,
}

impl Saved {
    pub fn new(window: &mut Window, cx: &mut Context<ConsoleView>) -> Self {
        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder("Name"));
        cx.subscribe_in(&name_input, window, |this: &mut ConsoleView, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.confirm_name(window, cx);
            }
        })
        .detach();
        Self {
            names: vec![],
            opened: None,
            edited: HashMap::new(),
            naming: None,
            name_input,
            deleting: None,
            opening: None,
            saving: false,
            error: None,
        }
    }
}

impl ConsoleView {
    fn text(&self, cx: &App) -> String {
        self.editor.read(cx).value().to_string()
    }

    /// The saved query in the editor was changed since it was saved.
    fn has_edits(&self, name: &str, cx: &App) -> bool {
        match &self.saved.opened {
            Some(o) if o.name == name => *self.editor.read(cx).value() != *o.shown,
            _ => self.saved.edited.contains_key(name),
        }
    }

    /// Another text is about to replace the one in the editor: it no longer
    /// is the saved query, whose edits are kept aside.
    pub(super) fn leave_saved(&mut self, cx: &App) {
        self.saved.opening = None;
        if self.saved.naming == Some(Naming::Save) {
            self.saved.naming = None;
        }
        if let Some(opened) = self.saved.opened.take() {
            let text = self.text(cx);
            if text != opened.shown {
                self.saved.edited.insert(opened.name.clone(), (opened, text));
            }
        }
    }

    pub(super) fn open_saved(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.saved.error = None;
        self.saved.opening = None;
        if self.saved.opened.as_ref().is_some_and(|o| o.name == name) {
            return cx.notify();
        }
        if let Some((opened, text)) = self.saved.edited.remove(&name) {
            self.leave_saved(cx);
            self.show_saved(opened, &text, window, cx);
            return;
        }
        self.saved.opening = Some(name.clone());
        let read = {
            let name = name.clone();
            move |b: &dyn Backend| b.read_query(&name)
        };
        backend::spawn_in(window, cx, read, move |this: &mut Self, result, window, cx| {
            // Something else was opened meanwhile.
            if this.saved.opening.as_ref() != Some(&name) {
                return;
            }
            match result {
                Ok(disk) => {
                    this.leave_saved(cx);
                    let text = disk.clone();
                    this.show_saved(Opened { name, disk, shown: String::new() }, &text, window, cx);
                    // As the editor gives it back: it may change line ends.
                    let shown = this.text(cx);
                    if let Some(opened) = &mut this.saved.opened {
                        opened.shown = shown;
                    }
                }
                Err(e) => {
                    this.saved.opening = None;
                    this.saved.error = Some(format!("{e:#}"));
                    this.refresh_history(cx);
                }
            }
            cx.notify();
        });
        cx.notify();
    }

    fn show_saved(&mut self, opened: Opened, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_text = None;
        self.active_history = None;
        self.set_text(text, window, cx);
        self.saved.opened = Some(opened);
        cx.notify();
    }

    /// An empty editor, for a query that isn't one of the saved ones.
    fn new_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_saved(cx);
        self.pending_text = None;
        self.active_history = None;
        self.set_text("", window, cx);
        self.editor.update(cx, |e, cx| e.focus(window, cx));
        cx.notify();
    }

    /// `⌘S`: write the query back to its file, or ask for a name.
    pub(super) fn save_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saved.naming.is_some() {
            return self.confirm_name(window, cx);
        }
        let Some(opened) = &self.saved.opened else { return self.save_query_as(window, cx) };
        let text = self.text(cx);
        if text == opened.shown {
            return;
        }
        let (name, was) = (opened.name.clone(), opened.disk.clone());
        self.write_query(name, text, Some(was), window, cx);
    }

    /// Ask for a name to save the text of the editor under.
    pub(super) fn save_query_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.text(cx).trim().is_empty() {
            self.saved.error = None;
            self.ask_name(Naming::Save, "", window, cx);
        }
    }

    fn ask_name(&mut self, naming: Naming, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.saved.naming = Some(naming);
        self.saved.deleting = None;
        let name = name.to_string();
        self.saved.name_input.update(cx, |i, cx| {
            i.set_value(name, window, cx);
            i.focus(window, cx);
        });
        cx.notify();
    }

    fn confirm_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.saved.name_input.read(cx).value().to_string();
        match self.saved.naming.clone() {
            Some(Naming::Save) => {
                let text = self.text(cx);
                self.write_query(name, text, None, window, cx);
            }
            Some(Naming::Rename(from)) if from == name.trim() => self.stop_naming(window, cx),
            Some(Naming::Rename(from)) => self.rename_query(from, name, window, cx),
            None => {}
        }
    }

    fn stop_naming(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.saved.naming = None;
        self.saved.error = None;
        self.editor.update(cx, |e, cx| e.focus(window, cx));
        cx.notify();
    }

    /// Esc. Returns whether there was something to back out of.
    pub(super) fn dismiss_saved(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.saved.naming.is_some() {
            self.stop_naming(window, cx);
        } else if self.saved.deleting.take().is_none() && self.saved.error.take().is_none() {
            return false;
        }
        cx.notify();
        true
    }

    /// `was`: what the file held, for a query already saved.
    fn write_query(&mut self, name: String, text: String, was: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.saved.saving, true) {
            return;
        }
        self.saved.error = None;
        let new = was.is_none();
        let call = {
            let (name, text) = (name.clone(), text.clone());
            move |b: &dyn Backend| (b.save_query(&name, &text, was.as_deref()), b.saved_queries())
        };
        backend::spawn_in(window, cx, call, move |this: &mut Self, (result, names), window, cx| {
            this.saved.saving = false;
            this.saved.names = names;
            match result {
                Ok(SaveOutcome::Saved(name)) if new => {
                    // Cancelled, or the editor moved on, while it was written.
                    if this.saved.naming == Some(Naming::Save) {
                        this.stop_naming(window, cx);
                        this.saved.opened = Some(Opened { name, disk: text.clone(), shown: text });
                    }
                }
                Ok(SaveOutcome::Saved(name)) => {
                    let aside = this.saved.edited.get_mut(&name).map(|(opened, _)| opened);
                    if let Some(opened) = this.saved.opened.as_mut().filter(|o| o.name == name).or(aside) {
                        (opened.disk, opened.shown) = (text.clone(), text.clone());
                    }
                    if this.saved.edited.get(&name).is_some_and(|(_, left)| *left == text) {
                        this.saved.edited.remove(&name);
                    }
                }
                Ok(SaveOutcome::ChangedOnDisk) => {
                    if this.saved.opened.as_ref().is_some_and(|o| o.name == name) {
                        this.ask_name(Naming::Save, &format!("{name} 2"), window, cx);
                    }
                    this.saved.error = Some(format!("“{name}” was changed outside Strata since you opened it. Save your version under another name."));
                }
                Err(e) => this.saved.error = Some(format!("{e:#}")),
            }
            cx.notify();
        });
    }

    fn rename_query(&mut self, from: String, to: String, window: &mut Window, cx: &mut Context<Self>) {
        // A save under way would bring the old name back.
        if std::mem::replace(&mut self.saved.saving, true) {
            return;
        }
        self.saved.error = None;
        let call = {
            let from = from.clone();
            move |b: &dyn Backend| (b.rename_query(&from, &to), b.saved_queries())
        };
        backend::spawn_in(window, cx, call, move |this: &mut Self, (result, names), window, cx| {
            this.saved.saving = false;
            this.saved.names = names;
            match result {
                Ok(name) => {
                    if let Some(opened) = this.saved.opened.as_mut().filter(|o| o.name == from) {
                        opened.name = name.clone();
                    }
                    if let Some((mut opened, text)) = this.saved.edited.remove(&from) {
                        opened.name = name.clone();
                        this.saved.edited.insert(name, (opened, text));
                    }
                    if this.saved.naming == Some(Naming::Rename(from)) {
                        this.stop_naming(window, cx);
                    }
                }
                Err(e) => this.saved.error = Some(format!("{e:#}")),
            }
            cx.notify();
        });
    }

    fn delete_query(&mut self, name: String, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.saved.saving, true) {
            return;
        }
        self.saved.deleting = None;
        self.saved.error = None;
        let call = {
            let name = name.clone();
            move |b: &dyn Backend| (b.delete_query(&name), b.saved_queries())
        };
        backend::spawn(cx, call, move |this: &mut Self, (result, names), cx| {
            this.saved.saving = false;
            this.saved.names = names;
            match result {
                Ok(()) => {
                    // The editor keeps its text, as an unsaved query.
                    this.saved.opened.take_if(|o| o.name == name);
                    this.saved.edited.remove(&name);
                }
                Err(e) => this.saved.error = Some(format!("{e:#}")),
            }
            cx.notify();
        });
        cx.notify();
    }

    // ------------------------------------------------------------ rendering

    pub(super) fn render_saved(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.saved;
        let height = s.names.len().min(ROWS) as f32 * ROW;
        let rows: Vec<AnyElement> = s.names.iter().map(|name| self.render_saved_row(name, cx)).collect();
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(30.))
                    .pl(px(8.))
                    .pr(px(4.))
                    .child(lab("Saved").flex_1())
                    .child(
                        row_icon_btn("new-query", IconName::Plus, false)
                            .test_support()
                            .tooltip(tip("New query"))
                            .on_click(cx.listener(|this, _, window, cx| this.new_query(window, cx))),
                    ),
            )
            .when(s.naming == Some(Naming::Save), |d| d.child(self.render_name_field()))
            .children(s.error.clone().map(|e| div().px(px(8.)).py(px(2.)).child(text(e, 12., RED_SOFT))))
            .child(if rows.is_empty() {
                div().px(px(8.)).pb(px(4.)).child(text("⌘S keeps the query of the editor here.", 12., SUBTLE)).into_any_element()
            } else {
                div().id("saved-rows").h(px(height)).overflow_y_scrollbar().children(rows).into_any_element()
            })
    }

    fn render_name_field(&self) -> Div {
        div()
            .flex()
            .items_center()
            .h(px(ROW))
            .px(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(c(CONTROL))
            .child(div().flex_1().min_w_0().child(Input::new(&self.saved.name_input).appearance(false).px_0().text_size(px(12.5))))
            .child(text(".sql", 12., DIM))
    }

    fn render_saved_row(&self, name: &str, cx: &mut Context<Self>) -> AnyElement {
        if self.saved.naming == Some(Naming::Rename(name.to_string())) {
            return self.render_name_field().into_any_element();
        }
        let line = div().flex().items_center().gap(px(4.)).h(px(ROW)).px(px(8.)).rounded(px(8.)).text_size(px(12.5));
        let name = name.to_string();
        if self.saved.deleting.as_ref() == Some(&name) {
            return line
                .pr(px(2.))
                .bg(c(ITEM_HOVER))
                .child(div().flex_1().min_w_0().truncate().child(format!("Delete {name}?")))
                .child(small_btn("delete-cancel", "Cancel", false).test_support().on_click(cx.listener(|this, _, _, cx| {
                    this.saved.deleting = None;
                    cx.notify();
                })))
                .child(small_btn("delete-confirm", "Delete", true).test_support().on_click(cx.listener(move |this, _, _, cx| this.delete_query(name.clone(), cx))))
                .into_any_element();
        }
        let on = self.saved.opened.as_ref().is_some_and(|o| o.name == name);
        let group = SharedString::from(format!("saved-row-{name}"));
        let (to_open, to_rename, to_delete) = (name.clone(), name.clone(), name.clone());
        line.id(SharedString::from(format!("saved-{name}")))
            .test_support()
            .group(group.clone())
            .pr(px(2.))
            .cursor_pointer()
            .text_color(c(CELL))
            .bg(if on { c(ITEM_SEL) } else { ca(0) })
            .when(!on, |d| d.hover(|s| s.bg(c(ITEM_HOVER))))
            .child(div().min_w_0().truncate().child(name.clone()))
            .when(self.has_edits(&name, cx), |d| {
                let mark = div().id(SharedString::from(format!("edited-{name}"))).test_support().flex_none().p(px(4.)).child(led(ACCENT, 6.));
                d.child(mark.tooltip(tip("Changes not saved")))
            })
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_none()
                    .opacity(0.)
                    .group_hover(group, |s| s.opacity(1.))
                    .child(
                        row_icon_btn(SharedString::from(format!("rename-{name}")), IconName::Pencil, false)
                            .test_support()
                            .tooltip(tip("Rename"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.saved.error = None;
                                this.ask_name(Naming::Rename(to_rename.clone()), &to_rename, window, cx);
                            })),
                    )
                    .child(
                        row_icon_btn(SharedString::from(format!("delete-{name}")), IconName::Trash, true)
                            .test_support()
                            .tooltip(tip("Delete…"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.saved.naming = None;
                                this.saved.deleting = Some(to_delete.clone());
                                cx.notify();
                            })),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.open_saved(to_open.clone(), window, cx)))
            .into_any_element()
    }
}
