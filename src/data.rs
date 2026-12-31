//! The data tables and UI, embedded into the exe.

pub const TWEAKS: &str = include_str!("../data/tweaks.json");
pub const COMMANDS: &str = include_str!("../data/commands.json");
pub const UI_HTML: &str = include_str!("../ui.html");
pub const SETUP_HTML: &str = include_str!("../setup.html");

/// App logos are only used by the full edition's Install Apps page.
pub fn app_icon(_name: &str) -> Option<&'static [u8]> {
    None
}
