//! `/version [plugin]` (aliases `/ver`, `/about`) and `/tps`: what Paper's own server commands tell a
//! player, in Paper's wording where Horizon has the same fact. `/version` names the engine and the game;
//! with a name it describes one loaded mod (version, authors, description, home page) or says there is
//! none. `/tps` reports the tick rate over the last 1, 5 and 15 minutes as Paper does; `/tps max`
//! adds the tick times, the CPU use (the server, the machine, each core) and the memory
//! (`server_load`); `/mspt` gives the tick times alone, as Paper's. A mod's own command of the same
//! name wins.

use horizon_client::text::Text;
use mod_api::{PackageInfo, PackageKind};

/// Every word this module answers.
pub(super) const INFO_COMMANDS: [&str; 5] = ["version", "ver", "about", "tps", "mspt"];

const GREEN: u32 = 0x55FF55;
const YELLOW: u32 = 0xFFFF55;
const RED: u32 = 0xFF5555;
const GOLD: u32 = 0xFFAA00;
const WHITE: u32 = 0xFFFFFF;
const GRAY: u32 = 0xAAAAAA;

/// The usages added to every player's command tree: the plugin name is free text, as on Paper.
pub(super) fn info_commands() -> Vec<mod_api::Command> {
    [
        "version [plugin:text]",
        "ver [plugin:text]",
        "about [plugin:text]",
        "tps",
        "tps max",
        "mspt",
    ]
    .into_iter()
    .map(|usage| mod_api::Command::op(usage, 0))
    .collect()
}

/// The reply to `/version` (`plugin` empty) or `/version <plugin>` for the mods in `packages`.
pub(super) fn version_lines<'a>(
    plugin: &str,
    packages: impl IntoIterator<Item = &'a PackageInfo>,
) -> Vec<Text> {
    let plugin = plugin.trim();
    if plugin.is_empty() {
        return vec![Text::colored(
            format!(
                "This server is running Horizon version {} (MC: {})",
                env!("CARGO_PKG_VERSION"),
                horizon_protocol::GAME_VERSION
            ),
            WHITE,
        )];
    }
    let wanted = plugin.to_lowercase();
    let code = || {
        packages
            .into_iter()
            .filter(|package| package.kind() == PackageKind::Code)
    };
    let shown = |package: &PackageInfo| -> String {
        if package.name().is_empty() {
            package.id().to_owned()
        } else {
            package.name().to_owned()
        }
    };
    let found: Vec<&PackageInfo> = code().collect();
    // Paper: an exact name first, then the one whose name starts with the words.
    let exact = found
        .iter()
        .find(|p| shown(p).to_lowercase() == wanted || p.id().to_lowercase() == wanted);
    let prefix = || {
        found
            .iter()
            .find(|p| shown(p).to_lowercase().starts_with(&wanted))
    };
    let Some(package) = exact.or_else(prefix) else {
        return vec![
            Text::colored("This server is not running any plugin by that name.", RED),
            Text::colored("Use /plugins to get a list of plugins.", RED),
        ];
    };
    let mut lines = vec![
        Text::colored(shown(package), GREEN)
            .append(Text::colored(" version ", WHITE))
            .append(Text::colored(package.version().to_owned(), GREEN)),
    ];
    if !package.description().is_empty() {
        lines.push(Text::colored(package.description().to_owned(), WHITE));
    }
    match package.authors() {
        [] => {}
        [one] => lines.push(
            Text::colored("Author: ", WHITE).append(Text::colored(one.clone(), GREEN)),
        ),
        many => lines.push(
            Text::colored("Authors: ", WHITE).append(Text::colored(many.join(", "), GREEN)),
        ),
    }
    if let Some(home) = package.homepage() {
        lines.push(Text::colored("Website: ", WHITE).append(Text::colored(home.to_owned(), GREEN)));
    }
    lines
}

fn tps_color(tps: f64) -> u32 {
    if tps > 18.0 {
        GREEN
    } else if tps > 16.0 {
        YELLOW
    } else {
        RED
    }
}

fn ms_color(ms: f64) -> u32 {
    if ms < 40.0 {
        GREEN
    } else if ms < 50.0 {
        YELLOW
    } else {
        RED
    }
}

fn load_color(percent: f64) -> u32 {
    if percent < 50.0 {
        GREEN
    } else if percent < 80.0 {
        YELLOW
    } else {
        RED
    }
}

/// Paper's `/tps` line: the rate over 1, 5 and 15 minutes, capped at 20 (a `*` marks a faster one).
pub(super) fn tps_line(rates: [f64; 3]) -> Text {
    let mut line = Text::colored("TPS from last 1m, 5m, 15m: ", GOLD);
    for (i, tps) in rates.into_iter().enumerate() {
        if i > 0 {
            line = line.append(Text::colored(", ", GOLD));
        }
        let star = if tps > 21.0 { "*" } else { "" };
        line = line.append(Text::colored(format!("{star}{:.1}", tps.min(20.0)), tps_color(tps)));
    }
    line
}

/// Paper's `/mspt` lines: (average, min, max) tick time over 5 s, 10 s and 1 min.
pub(super) fn mspt_lines(times: [(f64, f64, f64); 3]) -> Vec<Text> {
    let mut line = Text::colored("\u{25F4} ", GOLD);
    for (i, (avg, min, max)) in times.into_iter().enumerate() {
        if i > 0 {
            line = line.append(Text::colored(", ", GOLD));
        }
        for (j, ms) in [avg, min, max].into_iter().enumerate() {
            if j > 0 {
                line = line.append(Text::colored("/", GRAY));
            }
            line = line.append(Text::colored(format!("{ms:.1}"), ms_color(ms)));
        }
    }
    vec![
        Text::colored("Server tick times (avg/min/max) from last 5s, 10s, 1m:", GOLD),
        line,
    ]
}

/// The CPU lines: the server process (percent of one core) and the machine, then each core.
pub(super) fn cpu_lines(cpu: &super::server_load::Cpu) -> Vec<Text> {
    let mut lines = vec![
        Text::colored("CPU: ", GOLD)
            .append(Text::colored("Horizon ", WHITE))
            .append(Text::colored(
                format!("{:.0}%", cpu.process),
                load_color(cpu.process / cpu.cores.len().max(1) as f64),
            ))
            .append(Text::colored(", machine ", WHITE))
            .append(Text::colored(format!("{:.0}%", cpu.system), load_color(cpu.system)))
            .append(Text::colored(format!(" ({} cores)", cpu.cores.len()), GRAY)),
    ];
    if !cpu.cores.is_empty() {
        let mut line = Text::colored("Cores: ", GOLD);
        for (i, core) in cpu.cores.iter().enumerate() {
            if i > 0 {
                line = line.append(Text::colored(" ", GRAY));
            }
            line = line.append(Text::colored(format!("{core:.0}%"), load_color(*core)));
        }
        lines.push(line);
    }
    lines
}

/// The memory line: the server's resident memory of the machine's total.
pub(super) fn memory_line(rss: u64, total: u64) -> Text {
    let gb = |b: u64| b as f64 / (1024.0 * 1024.0 * 1024.0);
    Text::colored("Memory: ", GOLD)
        .append(Text::colored(
            format!("{:.1} GB", gb(rss)),
            load_color(rss as f64 / total.max(1) as f64 * 100.0),
        ))
        .append(Text::colored(format!(" of {:.1} GB", gb(total)), GRAY))
}

/// The reply to `/tps` (Paper's line), or to `/tps max`: the rates, the tick times, then CPU and
/// memory where the system tells them.
pub(super) fn tps_lines(max: bool) -> Vec<Text> {
    use super::server_load as load;
    let mut lines = vec![tps_line(load::rates())];
    if !max {
        return lines;
    }
    lines.extend(mspt_lines(load::tick_times()));
    if let Some(cpu) = load::cpu() {
        lines.extend(cpu_lines(&cpu));
    }
    if let Some((rss, total)) = load::memory() {
        lines.push(memory_line(rss, total));
    }
    lines
}

/// The lines for a command word of [`INFO_COMMANDS`] with its arguments.
pub(super) fn answer(command: &str, args: &[&str], _average_nanos: u64) -> Vec<Text> {
    match command {
        "tps" => return tps_lines(args.first().is_some_and(|a| a.eq_ignore_ascii_case("max"))),
        "mspt" => return mspt_lines(super::server_load::tick_times()),
        _ => {}
    }
    let mods = mod_api::__private::loaded_mods();
    version_lines(&args.join(" "), mods.iter())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(lines: Vec<Text>) -> Vec<String> {
        lines.iter().map(Text::plain).collect()
    }

    #[test]
    fn version_names_the_engine_and_the_game() {
        let lines = plain(version_lines("", []));
        assert_eq!(lines.len(), 1);
        assert!(lines[0].starts_with("This server is running Horizon version "));
        assert!(lines[0].ends_with(&format!("(MC: {})", horizon_protocol::GAME_VERSION)));
    }

    #[test]
    fn an_unknown_plugin_gets_papers_two_lines() {
        assert_eq!(
            plain(version_lines("nope", [])),
            [
                "This server is not running any plugin by that name.",
                "Use /plugins to get a list of plugins."
            ]
        );
    }

    #[test]
    fn tps_reads_as_papers_three_windows_capped_at_twenty() {
        assert_eq!(
            tps_line([20.0, 19.46, 25.0]).plain(),
            "TPS from last 1m, 5m, 15m: 20.0, 19.5, *20.0"
        );
    }

    #[test]
    fn mspt_reads_as_papers_two_lines() {
        let lines = plain(mspt_lines([(4.94, 2.0, 9.8), (5.0, 2.0, 12.1), (5.2, 1.9, 40.3)]));
        assert_eq!(
            lines,
            [
                "Server tick times (avg/min/max) from last 5s, 10s, 1m:",
                "\u{25F4} 4.9/2.0/9.8, 5.0/2.0/12.1, 5.2/1.9/40.3"
            ]
        );
    }

    #[test]
    fn cpu_shows_the_server_the_machine_and_each_core() {
        let cpu = super::super::server_load::Cpu {
            process: 150.0,
            system: 25.0,
            cores: vec![40.0, 10.0],
        };
        assert_eq!(
            plain(cpu_lines(&cpu)),
            ["CPU: Horizon 150%, machine 25% (2 cores)", "Cores: 40% 10%"]
        );
        assert_eq!(
            memory_line(1 << 30, 30 << 30).plain(),
            "Memory: 1.0 GB of 30.0 GB"
        );
    }
}
