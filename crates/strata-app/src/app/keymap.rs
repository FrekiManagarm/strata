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
    /// `⌘S`: apply pending changes (data viewer), save the query (console).
    Apply,
    /// `⌘⇧S`: save the query under another name (console). Like `⌘S`
    /// elsewhere.
    SaveAs,
    /// `⌘↵`: the active view's main action (run query, review drafts, search).
    Submit,
    /// `⌘B`: show or hide the navigator.
    ToggleNavigator,
    /// `⌃1`…`⌃9`: switch to the nth connection channel (0-based).
    Channel(usize),
    /// `⌘O`: the switchboard, every connection by environment.
    Switchboard,
    /// `⌘N`: plug in another database (the new connection screen).
    NewConnection,
    /// `⌃Tab` (`⌃⇧Tab` backwards): step through the recent contexts.
    Recent { back: bool },
    /// `⌘P`: jump to a table (the navigator's filter).
    JumpToTable,
    /// `⌘E`: open the SQL console.
    OpenConsole,
    /// `⌘\`: split the data viewer, or close the split.
    ToggleSplit,
    /// `⌘I`: add a row to the table (data viewer).
    InsertRow,
    /// `⌘D`: add a copy of the selected row (data viewer).
    DuplicateRow,
}

/// The command bound to `keystroke`, if any.
pub fn command_for(keystroke: &Keystroke) -> Option<Command> {
    let cmd = keystroke.modifiers.platform;
    let ctrl = keystroke.modifiers.control && !cmd && !keystroke.modifiers.alt;
    match keystroke.key.as_str() {
        "tab" if ctrl => Some(Command::Recent { back: keystroke.modifiers.shift }),
        k if ctrl && k.len() == 1 && ("1"..="9").contains(&k) => Some(Command::Channel(k.parse::<usize>().ok()? - 1)),
        "k" if cmd => Some(Command::TogglePalette),
        "escape" => Some(Command::Dismiss),
        "s" if cmd && keystroke.modifiers.shift => Some(Command::SaveAs),
        "s" if cmd => Some(Command::Apply),
        "enter" if cmd => Some(Command::Submit),
        "b" if cmd => Some(Command::ToggleNavigator),
        "o" if cmd => Some(Command::Switchboard),
        "n" if cmd => Some(Command::NewConnection),
        "p" if cmd => Some(Command::JumpToTable),
        "e" if cmd => Some(Command::OpenConsole),
        "\\" if cmd => Some(Command::ToggleSplit),
        "i" if cmd => Some(Command::InsertRow),
        "d" if cmd => Some(Command::DuplicateRow),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, command_for};
    use gpui_kit::Keystroke;

    #[test]
    fn control_digits_pick_a_channel() {
        let key = |s: &'static str| command_for(&Keystroke::parse(s).unwrap());
        assert_eq!(key("ctrl-1"), Some(Command::Channel(0)));
        assert_eq!(key("ctrl-9"), Some(Command::Channel(8)));
        assert_eq!(key("ctrl-0"), None);
        assert_eq!(key("1"), None);
        assert_eq!(key("cmd-b"), Some(Command::ToggleNavigator));
        assert_eq!((key("cmd-s"), key("cmd-shift-s")), (Some(Command::Apply), Some(Command::SaveAs)));
    }

    #[test]
    fn switching_contexts() {
        let key = |s: &'static str| command_for(&Keystroke::parse(s).unwrap());
        assert_eq!(key("cmd-o"), Some(Command::Switchboard));
        assert_eq!(key("ctrl-tab"), Some(Command::Recent { back: false }));
        assert_eq!(key("ctrl-shift-tab"), Some(Command::Recent { back: true }));
        assert_eq!(key("tab"), None);
        assert_eq!(key("cmd-n"), Some(Command::NewConnection));
        assert_eq!((key("cmd-i"), key("cmd-d")), (Some(Command::InsertRow), Some(Command::DuplicateRow)));
        assert_eq!((key("i"), key("d")), (None, None));
    }
}
