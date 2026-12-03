//! `/plugins` and `/pl`: the list of the loaded native mods, laid out as Paper's `/plugins`
//! (`PluginsCommand`) but in Horizon's words: "Horizon Mods (N):", then the names in green on one
//! line, sorted without regard to case. A mod's name is its manifest `name` (the plugin's own
//! spelling, `WorldGuard`), its id when the manifest has none. A mod's own command of the same name
//! wins over this list.

use horizon_client::text::Text;
use mod_api::{PackageInfo, PackageKind};

/// The words of the list command and its alias.
pub(super) const PLUGIN_COMMANDS: [&str; 2] = ["plugins", "pl"];

const INFO: u32 = 0x55FFFF;
const GREEN: u32 = 0x55FF55;
const GRAY: u32 = 0xAAAAAA;
const DARK_GRAY: u32 = 0x555555;

/// The display names of the mods with code (`packages` in dispatch order).
pub(super) fn listed<'a>(packages: impl IntoIterator<Item = &'a PackageInfo>) -> Vec<String> {
    packages
        .into_iter()
        .filter(|package| package.kind() == PackageKind::Code)
        .map(|package| {
            if package.name().is_empty() {
                package.id().to_owned()
            } else {
                package.name().to_owned()
            }
        })
        .collect()
}

/// The reply lines for `mods`: the header with the count, then the names (none on a server
/// without mods).
pub(super) fn plugin_list_lines(mods: &[String]) -> Vec<Text> {
    let mut sorted = mods.to_vec();
    sorted.sort_by_key(|name| name.to_lowercase());
    let mut lines = vec![Text::colored(
        format!("\u{2139} Horizon Mods ({}):", sorted.len()),
        INFO,
    )];
    if !sorted.is_empty() {
        let mut line = Text::colored(" - ", DARK_GRAY);
        for (i, name) in sorted.iter().enumerate() {
            if i > 0 {
                line = line.append(Text::colored(", ", GRAY));
            }
            line = line.append(Text::colored(name.clone(), GREEN));
        }
        lines.push(line);
    }
    lines
}

/// The reply lines for the mods loaded now.
pub(super) fn loaded_plugin_lines() -> Vec<Text> {
    let mods = mod_api::__private::loaded_mods();
    plugin_list_lines(&listed(mods.iter()))
}

/// The usages Horizon adds to every player's command tree, so the chat box completes them.
pub(super) fn plugin_commands() -> Vec<mod_api::Command> {
    PLUGIN_COMMANDS
        .into_iter()
        .map(|name| mod_api::Command::op(name, 0))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_names_horizon_mods_sorted_without_case() {
        let mods: Vec<String> = ["Zebra", "Mango", "apple", "Banana"]
            .map(String::from)
            .to_vec();
        let lines: Vec<String> = plugin_list_lines(&mods).iter().map(Text::plain).collect();
        assert_eq!(
            lines,
            [
                "\u{2139} Horizon Mods (4):",
                " - apple, Banana, Mango, Zebra",
            ]
        );
    }

    #[test]
    fn a_server_without_mods_lists_only_the_header() {
        let lines: Vec<String> = plugin_list_lines(&[]).iter().map(Text::plain).collect();
        assert_eq!(lines, ["\u{2139} Horizon Mods (0):"]);
    }
}
