use gpui::{KeybindingKeystroke, Keystroke};
use serde_json::Value;

pub struct Command {
    pub id: &'static str,
    pub title: &'static str,
    pub keys: &'static [&'static str],
}

macro_rules! commands {
    ($(($id:literal, $title:literal, $($key:literal),*)),* $(,)?) => {
        pub const COMMANDS: &[Command] = &[$(Command { id: $id, title: $title, keys: &[$($key),*] }),*];
    };
}

commands!(
    ("next", "Next conversation", "J", "ArrowDown"),
    ("previous", "Previous conversation", "K", "ArrowUp"),
    ("open", "Open conversation", "Enter", "O"),
    ("back", "Back", "Escape"),
    ("search", "Search mail", "/"),
    ("commandMenu", "Search and commands", "Mod+K"),
    ("settings", "Settings", "Mod+,"),
    ("compose", "Compose", "C"),
    ("toggleSidebar", "Toggle sidebar", "["),
    ("refresh", "Refresh mail", "Mod+R", "F5"),
    ("goInbox", "Go to Inbox", "G I"),
    ("goStarred", "Go to Starred", "G S"),
    ("goSent", "Go to Sent", "G T"),
    ("goDrafts", "Go to Drafts", "G D"),
    ("goArchive", "Go to Archive", "G A"),
    ("goSpam", "Go to Spam", "G J"),
    ("goTrash", "Go to Trash", "G B"),
    ("goAll", "Go to All mail", "G M"),
    ("archive", "Archive", "E"),
    ("trash", "Move to trash", "#", "Backspace", "Delete"),
    ("spam", "Mark as spam", "!"),
    ("notSpam", "Not spam", "Shift+N"),
    ("restore", "Restore to inbox", "Shift+E"),
    ("unsubscribe", "Unsubscribe from mailing list", "Mod+U"),
    ("move", "Move to folder", "V"),
    ("star", "Star or unstar", "S"),
    ("unread", "Mark as unread", "U", "Shift+U"),
    ("read", "Mark as read", "Shift+I"),
    ("undo", "Undo last action", "Z", "Mod+Z"),
    ("select", "Select conversation", "X"),
    ("selectRange", "Select a range", "Shift+X"),
    ("selectAll", "Select all loaded", "Mod+A"),
    ("reply", "Reply", "R"),
    ("replyAll", "Reply all", "A"),
    ("forward", "Forward", "F"),
    ("toggleUnread", "Toggle unread-only view", "Shift+L"),
    ("filter", "Filter conversations", "Shift+F"),
    ("shortcuts", "Keyboard shortcuts", "?"),
    ("toggleDensity", "Toggle message density",),
    ("createFolder", "Create folder",),
    ("authAction", "Copy code or open link", "Y", "Shift+C"),
);

pub fn bindings(command: &Command, settings: &Value) -> Vec<String> {
    match settings["shortcuts"][command.id].as_array() {
        Some(sequences) => sequences
            .iter()
            .filter_map(|s| {
                Some(
                    s.as_array()?
                        .iter()
                        .map(Value::as_str)
                        .collect::<Option<Vec<_>>>()?
                        .join(" "),
                )
            })
            .collect(),
        None => command.keys.iter().map(|s| s.to_string()).collect(),
    }
}

fn matches(input: &Keystroke, chord: &str) -> bool {
    let source = chord
        .to_lowercase()
        .split('+')
        .map(|s| match s {
            "mod" => "secondary",
            "arrowdown" => "down",
            "arrowup" => "up",
            "arrowleft" => "left",
            "arrowright" => "right",
            "control" => "ctrl",
            "meta" | "command" => "cmd",
            "escape" => "escape",
            v => v,
        })
        .collect::<Vec<_>>()
        .join("-");
    Keystroke::parse(&source)
        .ok()
        .is_some_and(|k| input.should_match(&KeybindingKeystroke::from_keystroke(k)))
}

pub enum Match {
    Complete(&'static str),
    Prefix,
    None,
}

pub fn resolve(typed: &[Keystroke], settings: &Value) -> Match {
    let mut prefix = false;
    // Explicit overrides take precedence if an existing default uses the same keys.
    for custom in [true, false] {
        for cmd in COMMANDS
            .iter()
            .filter(|cmd| settings["shortcuts"][cmd.id].is_array() == custom)
        {
            for binding in bindings(cmd, settings) {
                let chords: Vec<_> = binding.split_whitespace().collect();
                if typed.len() > chords.len()
                    || !typed.iter().zip(&chords).all(|(k, c)| matches(k, c))
                {
                    continue;
                }
                if typed.len() == chords.len() {
                    return Match::Complete(cmd.id);
                }
                prefix = true;
            }
        }
    }
    if prefix { Match::Prefix } else { Match::None }
}
