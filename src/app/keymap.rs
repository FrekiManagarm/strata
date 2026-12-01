//! Global keyboard shortcuts.
//!
//! Shortcuts are matched in the root view's *capture* phase rather than bound
//! as GPUI actions: text inputs and the code editor bind keys like `escape`
//! and `cmd-enter` themselves, and in the bubble phase they would consume them
//! before the app sees them. Matching here first keeps the shortcuts working
//! wherever focus is.

use gpui_kit::Keystroke;

/// An app-level command triggered from the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// `⌘K`: open or close the command palette.
    TogglePalette,
    /// `Esc`: close the top overlay, else let the active view back out
    /// (cancel an edit, close a panel).
    Dismiss,
    /// `⌘S`: apply pending changes (data viewer).
    Apply,
    /// `⌘↵`: the active view's main action (run query, save draft, search).
    Submit,
}

/// The command bound to `keystroke`, if any.
pub fn command_for(keystroke: &Keystroke) -> Option<Command> {
    let cmd = keystroke.modifiers.platform;
    match keystroke.key.as_str() {
        "k" if cmd => Some(Command::TogglePalette),
        "escape" => Some(Command::Dismiss),
        "s" if cmd => Some(Command::Apply),
        "enter" if cmd => Some(Command::Submit),
        _ => None,
    }
}
