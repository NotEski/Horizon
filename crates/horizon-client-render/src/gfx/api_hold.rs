//! The graphics API a failed start falls back to, kept as a hold beside the player's setting and
//! never in its place. The launcher builds this same file (`launcher/src/backend.rs`), so both
//! read and write one format; it uses nothing but `std`.
//!
//! The hold lives in [`FILE`] beside `horizon-graphics.txt`, written by replacing the file
//! ([`atomic_write`]), never by a settings save: a game build that knows nothing of it neither
//! reads nor erases it. It says the API held, why, every API that failed during this recovery,
//! the graphics drivers it was made on, the game build that first ran it, and how the one retry
//! went.
//!
//! - A start that crashed in the driver ([`launcher_crash`]) or hung picking a GPU
//!   ([`game_start`]'s `hung`) adds its API to the failed ones and holds the next API that has
//!   not failed. With none left the hold stays where it is: nothing alternates.
//! - For game builds without the hold the launcher also writes the held API into `graphicsApi`,
//!   and records that it did ([`Hold::wrote`]). A game with the hold puts the player's API back.
//! - The first start of another game build marks a retry as pending and runs the player's API.
//!   Its first frame removes the hold ([`first_frame`]). A later start that still finds the retry
//!   pending holds again, for good, whoever noticed the failure and whichever build it is.
//! - The hold goes when the graphics drivers change ([`settle_drivers`]) or the player chooses
//!   an API (the setting no longer reads as the hold expects, or [`forget`]).
//! - Windows, once: `graphicsApi:dx12` without a hold becomes Auto held at DirectX 12, because
//!   launchers before this file wrote it for good after one crashed start.
//!
//! macOS has one API and never reads or writes the file.
use std::path::Path;

/// The hold's file, beside [`SETTINGS`].
pub const FILE: &str = "horizon-graphics-hold.txt";
/// The game's graphics settings (the game's `graphics.rs`).
pub const SETTINGS: &str = "horizon-graphics.txt";
/// Settings lines of the first builds with a hold, which kept it there.
const LEGACY: [&str; 5] = [
    "watchdogApi",
    "watchdogDriver",
    "watchdogBuild",
    "watchdogRetry",
    "startCrashApi",
];

/// A graphics API as `graphicsApi` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Api {
    Auto,
    Vulkan,
    Dx12,
    OpenGl,
}

impl Api {
    pub fn name(self) -> &'static str {
        match self {
            Api::Auto => "auto",
            Api::Vulkan => "vulkan",
            Api::Dx12 => "dx12",
            Api::OpenGl => "opengl",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [Api::Auto, Api::Vulkan, Api::Dx12, Api::OpenGl]
            .into_iter()
            .find(|api| api.name().eq_ignore_ascii_case(name.trim()))
    }
}

/// Why an API is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// A start crashed in the graphics driver (the launcher saw it).
    Crash,
    /// A start hung while picking a GPU (the game's watchdog ended it).
    Watchdog,
    /// `graphicsApi:dx12` found without a hold, on Windows, once.
    Migrated,
}

impl Source {
    fn name(self) -> &'static str {
        match self {
            Source::Crash => "crash",
            Source::Watchdog => "watchdog",
            Source::Migrated => "migrated",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        [Source::Crash, Source::Watchdog, Source::Migrated]
            .into_iter()
            .find(|source| source.name() == name.trim())
    }
}

/// How the one retry of the player's API went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Retry {
    /// Not tried yet.
    None,
    /// A start on this build is trying, and has shown no frame yet.
    Pending(String),
    /// A try showed no frame: the hold stays until the drivers change or the player chooses.
    Failed,
}

/// An API held over the player's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hold {
    pub held: Api,
    pub source: Source,
    /// The player's `graphicsApi` the hold stands over.
    pub over: Api,
    /// The API the launcher wrote into `graphicsApi`, for game builds without the hold.
    pub wrote: Option<Api>,
    /// Every API that crashed or hung during this recovery.
    pub failed: Vec<Api>,
    /// The graphics drivers of the hardware the held API sees; `None` until a start names them.
    pub drivers: Option<String>,
    /// The game build that first ran the hold; `None` until one does.
    pub build: Option<String>,
    pub retry: Retry,
}

impl Hold {
    fn new(held: Api, source: Source, over: Api) -> Self {
        Self {
            held,
            source,
            over,
            wrote: None,
            failed: Vec::new(),
            drivers: None,
            build: None,
            retry: Retry::None,
        }
    }
}

/// What [`FILE`] says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// A start on Windows already looked for `graphicsApi:dx12` without a hold.
    pub migrated: bool,
    pub hold: Option<Hold>,
}

impl State {
    pub fn parse(text: &str) -> Self {
        let field = |key: &str| line_value(text, key).map(str::trim);
        let hold = field("held")
            .and_then(Api::from_name)
            .filter(|held| *held != Api::Auto)
            .map(|held| Hold {
                held,
                source: field("source")
                    .and_then(Source::from_name)
                    .unwrap_or(Source::Crash),
                over: field("over").and_then(Api::from_name).unwrap_or(Api::Auto),
                wrote: field("wrote").and_then(Api::from_name),
                failed: field("failed")
                    .unwrap_or_default()
                    .split(',')
                    .filter_map(Api::from_name)
                    .collect(),
                drivers: line_value(text, "drivers").map(str::to_owned),
                build: field("build").map(str::to_owned),
                retry: match field("retry") {
                    Some("failed") => Retry::Failed,
                    Some("pending") => Retry::Pending(field("retryBuild").unwrap_or("").to_owned()),
                    _ => Retry::None,
                },
            });
        Self {
            migrated: field("migrated") == Some("true"),
            hold,
        }
    }

    pub fn serialize(&self) -> String {
        let mut lines = Vec::new();
        if self.migrated {
            lines.push("migrated:true".to_owned());
        }
        if let Some(hold) = &self.hold {
            lines.push(format!("held:{}", hold.held.name()));
            lines.push(format!("source:{}", hold.source.name()));
            lines.push(format!("over:{}", hold.over.name()));
            if let Some(wrote) = hold.wrote {
                lines.push(format!("wrote:{}", wrote.name()));
            }
            let failed: Vec<_> = hold.failed.iter().map(|api| api.name()).collect();
            lines.push(format!("failed:{}", failed.join(",")));
            if let Some(drivers) = &hold.drivers {
                lines.push(format!("drivers:{}", one_line(drivers)));
            }
            if let Some(build) = &hold.build {
                lines.push(format!("build:{}", one_line(build)));
            }
            match &hold.retry {
                Retry::None => {}
                Retry::Pending(build) => {
                    lines.push("retry:pending".to_owned());
                    lines.push(format!("retryBuild:{}", one_line(build)));
                }
                Retry::Failed => lines.push("retry:failed".to_owned()),
            }
        }
        lines.join("\n") + "\n"
    }

    /// The hold, where settings whose `graphicsApi` is `api` are the ones it stands over: the
    /// player's API it was made over, or the API the launcher wrote for older builds. Any other
    /// `api` is the player's later choice.
    fn holds(&self, api: Api) -> Option<&Hold> {
        self.hold
            .as_ref()
            .filter(|hold| api == hold.over || Some(api) == hold.wrote)
    }

    /// The API a game with the hold runs for settings whose `graphicsApi` is `api`.
    fn runs(&self, api: Api) -> Api {
        match self.holds(api) {
            Some(hold) if matches!(hold.retry, Retry::Pending(_)) => hold.over,
            Some(hold) => hold.held,
            None => api,
        }
    }

    /// A start on `failed` crashed or hung on `os`, with the player's API `over`: `failed` joins
    /// the failed APIs. A retry under way has failed with it. Otherwise, when it was the held
    /// API (or nothing is held yet), the next API that has not failed is held; with none left
    /// the hold stays as it is.
    fn failure(&mut self, failed: Api, source: Source, over: Api, os: &str) {
        // Auto asks Vulkan first.
        let failed = if failed == Api::Auto {
            Api::Vulkan
        } else {
            failed
        };
        let next = |already: &[Api]| {
            fallbacks(os)
                .iter()
                .copied()
                .find(|api| *api != failed && !already.contains(api))
        };
        match self.hold.as_mut() {
            Some(hold) => {
                if !hold.failed.contains(&failed) {
                    hold.failed.push(failed);
                }
                let pending = matches!(hold.retry, Retry::Pending(_));
                let step = if pending || failed != hold.held {
                    None
                } else {
                    next(&hold.failed)
                };
                if pending {
                    hold.retry = Retry::Failed;
                }
                if let Some(next) = step {
                    hold.held = next;
                    hold.source = source;
                    hold.drivers = None;
                    hold.build = None;
                }
            }
            None => {
                if let Some(next) = next(&[]) {
                    let mut hold = Hold::new(next, source, over);
                    hold.failed.push(failed);
                    self.hold = Some(hold);
                }
            }
        }
    }
}

/// The APIs a failed start falls back to on `os`, in turn. Windows: DirectX 12, which also runs
/// without a GPU driver (WARP), then OpenGL. Linux: OpenGL. Vulkan is what Auto asks first, so
/// nothing falls back to it.
fn fallbacks(os: &str) -> &'static [Api] {
    match os {
        "windows" => &[Api::Dx12, Api::OpenGl],
        "macos" => &[],
        _ => &[Api::OpenGl],
    }
}

fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// The value of the first `key:value` line in `text`.
fn line_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|line| {
        let (found, value) = line.split_once(':')?;
        (found.trim() == key).then_some(value)
    })
}

/// The `graphicsApi` of settings `text`; Auto when it names none.
pub fn settings_api(text: &str) -> Api {
    line_value(text, "graphicsApi")
        .and_then(Api::from_name)
        .unwrap_or(Api::Auto)
}

/// Settings `text` with `graphicsApi:<api>`, every other line kept but the [`LEGACY`] ones.
fn with_api(text: &str, api: Api) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut found = false;
    for line in text.lines() {
        let key = line.split_once(':').map(|(key, _)| key.trim());
        if key == Some("graphicsApi") {
            if !found {
                lines.push(format!("graphicsApi:{}", api.name()));
            }
            found = true;
        } else if !key.is_some_and(|key| LEGACY.contains(&key)) {
            lines.push(line.to_owned());
        }
    }
    if !found {
        lines.push(format!("graphicsApi:{}", api.name()));
    }
    lines.join("\n") + "\n"
}

/// Writes `text` to `path` by replacing the file: a temporary file of this process beside it,
/// then a rename, so an interrupted write leaves the old file whole.
pub fn atomic_write(path: &Path, text: &str) -> std::io::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    let temporary = path.with_file_name(name);
    let written = std::fs::write(&temporary, text).and_then(|()| std::fs::rename(&temporary, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

/// What [`FILE`] in `dir` says; nothing for none or one that can't be read.
pub fn read(dir: &Path) -> State {
    std::fs::read_to_string(dir.join(FILE))
        .map(|text| State::parse(&text))
        .unwrap_or_default()
}

/// Puts `state` into `dir`'s [`FILE`]; a state that says nothing removes it.
fn write(dir: &Path, state: &State) -> std::io::Result<()> {
    let path = dir.join(FILE);
    if *state == State::default() {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    std::fs::create_dir_all(dir)?;
    atomic_write(&path, &state.serialize())
}

/// `dir`'s settings text: empty for none, `None` for one that can't be read.
fn settings_text(dir: &Path) -> Option<String> {
    match std::fs::read_to_string(dir.join(SETTINGS)) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(String::new()),
        Err(_) => None,
    }
}

/// The launcher's part: the game in `home` crashed natively on `crashed` while its renderer
/// started on `os`. Only this home changes. `options_choose`: options.txt names an API, the
/// player's own choice, as is a `graphicsApi` the hold doesn't stand over; those stay. Returns
/// the API the next start runs when that differs from the one that crashed, after writing it
/// into `graphicsApi` too for game builds without the hold. `Ok(None)`: nothing changes for the
/// player (no other API is left, or the choice is the player's), so the crash is shown.
pub fn launcher_crash(
    home: &Path,
    crashed: Api,
    os: &str,
    options_choose: bool,
) -> Result<Option<Api>, String> {
    if os == "macos" || options_choose {
        return Ok(None);
    }
    let path = home.join(SETTINGS);
    let text = settings_text(home).ok_or_else(|| format!("{}: unreadable", path.display()))?;
    let api = settings_api(&text);
    let mut state = read(home);
    let before = state.clone();
    match &state.hold {
        Some(_) if state.holds(api).is_none() => return Ok(None),
        None if api != Api::Auto => return Ok(None),
        _ => {}
    }
    state.failure(crashed, Source::Crash, Api::Auto, os);
    let Some(hold) = state.hold.as_mut() else {
        return Ok(None);
    };
    let held = hold.held;
    // The held API itself crashed and nothing is left: only the failed APIs are recorded.
    let rewrite = api != held && held != crashed;
    if rewrite {
        hold.wrote = Some(held);
    }
    let switched = held != crashed && (api != held || before.runs(api) != held);
    if state != before {
        write(home, &state).map_err(|e| format!("{}: {e}", home.join(FILE).display()))?;
    }
    if rewrite {
        atomic_write(&path, &with_api(&text, held))
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(switched.then_some(held))
}

/// What a window's start found ([`game_start`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Start {
    /// The API held over the player's for this start.
    pub held: Option<Api>,
    /// The retry failed: the hold stays through later game builds.
    pub stays: bool,
    /// This start tries the player's API again; its first frame removes the hold.
    pub pending: bool,
    /// Failed APIs this start must not fall through to.
    pub skip: Vec<Api>,
    /// What changed, for the log.
    pub notes: Vec<String>,
}

/// The game's part at a window's start in `dir`, before it picks a GPU. `build` names this
/// game build, `hung` the API the last start hung on (its watchdog's marker). Settles the hold
/// with the settings (an older launcher's DirectX 12, the first builds' settings lines, the
/// launcher's `graphicsApi`, a choice of the player's), counts a hang, and moves the retry on.
pub fn game_start(dir: &Path, build: Option<&str>, os: &str, hung: Option<Api>) -> Start {
    let mut start = Start::default();
    if os == "macos" {
        return start;
    }
    let Some(text) = settings_text(dir) else {
        return start;
    };
    let mut api = settings_api(&text);
    let legacy = LEGACY.iter().any(|key| line_value(&text, key).is_some());
    let mut state = read(dir);
    let before = state.clone();
    let earlier = line_value(&text, "watchdogApi")
        .and_then(Api::from_name)
        .filter(|held| *held != Api::Auto);
    if let (Some(held), None) = (earlier, &state.hold) {
        // Those builds stepped down from Vulkan to DirectX 12 (OpenGL off Windows), then to
        // OpenGL: what hung before the held API has failed.
        let mut hold = Hold::new(held, Source::Watchdog, api);
        hold.failed = match (held, os) {
            (Api::OpenGl, "windows") if api == Api::Dx12 => vec![Api::Dx12],
            (Api::OpenGl, "windows") => vec![Api::Vulkan, Api::Dx12],
            _ => vec![Api::Vulkan],
        };
        state.hold = Some(hold);
    }
    if os == "windows" && !state.migrated {
        state.migrated = true;
        if api == Api::Dx12 && state.hold.is_none() {
            state.hold = Some(Hold::new(Api::Dx12, Source::Migrated, Api::Auto));
            api = Api::Auto;
            start.notes.push(
                "graphicsApi was dx12, which older launchers set for good after one crashed start; it is auto again, held at dx12 until the next game version tries auto. To keep DirectX 12, choose it as the Graphics API in Video Settings".to_owned(),
            );
        }
    }
    let chosen = match state.hold.as_mut() {
        Some(hold) if hold.wrote == Some(api) || api == hold.over => {
            api = hold.over;
            hold.wrote = None;
            false
        }
        Some(_) => true,
        None => false,
    };
    if chosen {
        state.hold = None;
        start
            .notes
            .push("a Graphics API was chosen, so the held one is dropped".to_owned());
    }
    // A hang on an API the player chose over another is left to that choice.
    let counts = state.hold.is_some() || api == Api::Auto;
    if let Some(hung) = hung.filter(|hung| counts || api == *hung) {
        state.failure(hung, Source::Watchdog, api, os);
        start.notes.push(format!(
            "the last start hung while picking a GPU with {}",
            hung.name()
        ));
    }
    if let Some(hold) = state.hold.as_mut() {
        match (hold.retry.clone(), build) {
            (Retry::Pending(_), _) => {
                hold.retry = Retry::Failed;
                start.notes.push(format!(
                    "the last start tried {} again and showed no frame",
                    hold.over.name()
                ));
            }
            (Retry::None, Some(build)) => match hold.build.clone() {
                None => hold.build = Some(build.to_owned()),
                Some(since) if since != build => {
                    hold.retry = Retry::Pending(build.to_owned());
                    start.notes.push(format!(
                        "new game version: {} is tried again instead of the held {}",
                        hold.over.name(),
                        hold.held.name()
                    ));
                }
                Some(_) => {}
            },
            _ => {}
        }
    }
    // The settings get the player's API back first. Where they can't be written, the hold
    // goes on saying which API in them is its own, not the player's.
    let written = settings_api(&text);
    let rewritten = !(legacy || api != written)
        || atomic_write(&dir.join(SETTINGS), &with_api(&text, api)).is_ok();
    let stale = |hold: &&mut Hold| !rewritten && hold.over != written;
    if let Some(hold) = state.hold.as_mut().filter(stale) {
        hold.wrote = Some(written);
    }
    if state != before && write(dir, &state).is_err() {
        // Nothing was settled: this start runs as the settings and the old record say.
        return Start::default();
    }
    if let Some(hold) = &state.hold {
        start.pending = matches!(hold.retry, Retry::Pending(_));
        if !start.pending {
            start.held = Some(hold.held);
            start.stays = hold.retry == Retry::Failed;
            start.skip = hold
                .failed
                .iter()
                .copied()
                .filter(|api| *api != hold.held)
                .collect();
        }
    }
    start
}

/// What a settings load takes from the hold ([`game_load`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Loaded {
    /// The player's API, where the settings name the one the launcher wrote.
    pub over: Api,
    pub held: Api,
    pub stays: bool,
}

/// The hold in `dir` for settings whose `graphicsApi` is `api`, read only: any reader of the
/// settings runs the held API, while only a window's start changes the file. None during a
/// retry.
pub fn game_load(dir: &Path, api: Api) -> Option<Loaded> {
    let state = read(dir);
    let hold = state.holds(api)?;
    (!matches!(hold.retry, Retry::Pending(_))).then_some(Loaded {
        over: hold.over,
        held: hold.held,
        stays: hold.retry == Retry::Failed,
    })
}

/// A start with a hold sees the hardware graphics `drivers`: the first names them, and a start
/// that sees others drops the hold (true), so the player's API is tried again from the next
/// start.
pub fn settle_drivers(dir: &Path, drivers: &str) -> bool {
    let mut state = read(dir);
    let Some(hold) = state.hold.as_mut() else {
        return false;
    };
    let known = hold.drivers.clone();
    let released = match known.as_deref() {
        None => {
            hold.drivers = Some(one_line(drivers));
            false
        }
        Some(known) if known != one_line(drivers) => true,
        Some(_) => return false,
    };
    if released {
        state.hold = None;
    }
    write(dir, &state).is_ok() && released
}

/// The start that tried the player's API again showed its first frame: the hold is gone.
pub fn first_frame(dir: &Path) {
    let mut state = read(dir);
    if state
        .hold
        .as_ref()
        .is_some_and(|hold| matches!(hold.retry, Retry::Pending(_)))
    {
        state.hold = None;
        let _ = write(dir, &state);
    }
}

/// The start that tried the player's API again was closed before its first frame, by the
/// player: that says nothing, so the next start tries again.
pub fn closed_early(dir: &Path) {
    let mut state = read(dir);
    let pending = |hold: &&mut Hold| matches!(hold.retry, Retry::Pending(_));
    if let Some(hold) = state.hold.as_mut().filter(pending) {
        hold.retry = Retry::None;
        let _ = write(dir, &state);
    }
}

/// The player chose a Graphics API: the hold is gone.
pub fn forget(dir: &Path) {
    let mut state = read(dir);
    if state.hold.take().is_some() {
        let _ = write(dir, &state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// What an API does on a machine when a game asks it for a device.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Gpu {
        Works,
        /// No adapter or device: the game goes on to its next API.
        NoDevice,
        /// A native crash after the adapter line, which the launcher reads.
        Crash,
        /// A native crash before any adapter line: the launcher has nothing to read.
        EarlyCrash,
        /// The driver stops answering; the game's watchdog ends the start.
        Hang,
    }

    struct Machine {
        os: &'static str,
        vulkan: Gpu,
        dx12: Gpu,
        opengl: Gpu,
    }

    impl Machine {
        fn windows(vulkan: Gpu, dx12: Gpu, opengl: Gpu) -> Self {
            Self {
                os: "windows",
                vulkan,
                dx12,
                opengl,
            }
        }

        fn gpu(&self, api: Api) -> Gpu {
            match api {
                Api::Vulkan | Api::Auto => self.vulkan,
                Api::Dx12 if self.os == "windows" => self.dx12,
                // Linux runs Vulkan for `dx12`.
                Api::Dx12 => self.vulkan,
                Api::OpenGl => self.opengl,
            }
        }
    }

    /// What a start came to: the API that showed a frame, or the one it ended on.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Ran {
        Frame(Api),
        Failed(Api),
    }
    use Ran::{Failed, Frame};

    /// The APIs a game asks in turn for `api` (the game's `device_search`), without `skip`.
    fn asks(api: Api, os: &str, skip: &[Api]) -> Vec<Api> {
        let auto: &[Api] = match os {
            "windows" => &[Api::Vulkan, Api::Dx12, Api::OpenGl],
            _ => &[Api::Vulkan, Api::OpenGl],
        };
        let mut order = match api {
            Api::Auto => auto.to_vec(),
            Api::Dx12 if os == "windows" => vec![Api::Dx12],
            Api::Dx12 => auto.to_vec(),
            chosen => {
                let mut order = vec![chosen];
                order.extend(auto.iter().copied().filter(|other| *other != chosen));
                order
            }
        };
        order.retain(|api| !skip.contains(api));
        order
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("horizon-api-hold-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn settings(dir: &Path) -> String {
        std::fs::read_to_string(dir.join(SETTINGS)).unwrap_or_default()
    }

    fn set_settings(dir: &Path, text: &str) {
        std::fs::write(dir.join(SETTINGS), text).unwrap();
    }

    /// One start of the game in `dir`, by the launcher or not, and what follows from how it
    /// ended. `build`: a game with the hold, of that build; `None`: a game without it, which
    /// reads `graphicsApi` alone and saves its settings at start without the lines it doesn't
    /// know.
    fn play(dir: &Path, machine: &Machine, build: Option<&str>, launcher: bool) -> Ran {
        let os = machine.os;
        let hang = dir.join("hung");
        let order = match build {
            Some(build) => {
                let hung = std::fs::read_to_string(&hang)
                    .ok()
                    .and_then(|name| Api::from_name(&name));
                let _ = std::fs::remove_file(&hang);
                let start = game_start(dir, Some(build), os, hung);
                let api = settings_api(&settings(dir));
                let loaded = game_load(dir, api);
                assert_eq!(loaded.map(|loaded| loaded.held), start.held);
                asks(loaded.map_or(api, |loaded| loaded.held), os, &start.skip)
            }
            None => {
                let api = settings_api(&settings(dir));
                set_settings(dir, &format!("graphicsApi:{}\n", api.name()));
                asks(api, os, &[])
            }
        };
        let mut last = order[0];
        for api in order {
            last = api;
            match machine.gpu(api) {
                Gpu::NoDevice => continue,
                Gpu::Works => {
                    if build.is_some() {
                        first_frame(dir);
                    }
                    return Frame(api);
                }
                Gpu::Crash => {
                    if launcher {
                        launcher_crash(dir, api, os, false).unwrap();
                    }
                }
                Gpu::EarlyCrash => {}
                Gpu::Hang => {
                    if build.is_some() {
                        std::fs::write(&hang, api.name()).unwrap();
                    }
                }
            }
            break;
        }
        Failed(last)
    }

    /// Plays `builds` in turn by the launcher and returns what each start came to.
    fn plays(dir: &Path, machine: &Machine, builds: &[&str]) -> Vec<Ran> {
        builds
            .iter()
            .map(|build| play(dir, machine, Some(build), true))
            .collect()
    }

    /// The record round-trips, and a file that says nothing is removed.
    #[test]
    fn the_record_round_trips() {
        let state = State {
            migrated: true,
            hold: Some(Hold {
                held: Api::OpenGl,
                source: Source::Watchdog,
                over: Api::Vulkan,
                wrote: Some(Api::OpenGl),
                failed: vec![Api::Vulkan, Api::Dx12],
                drivers: Some("Dx12 10de:25a9 NVIDIA; ; 32.0.16.2124; ".to_owned()),
                build: Some("2026-11-22 2b77287".to_owned()),
                retry: Retry::Pending("2026-11-23 38f36c1".to_owned()),
            }),
        };
        assert_eq!(State::parse(&state.serialize()), state);
        assert_eq!(State::parse(""), State::default());
        let dir = scratch("round-trip");
        write(&dir, &state).unwrap();
        assert_eq!(read(&dir), state);
        write(&dir, &State::default()).unwrap();
        assert!(!dir.join(FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The report: one crashed start on Vulkan holds DirectX 12, the setting stays Auto, and
    /// the next game build runs Vulkan again for good.
    #[test]
    fn a_hold_keeps_the_setting_and_the_next_build_tries_again() {
        let dir = scratch("retry-works");
        let mut machine = Machine::windows(Gpu::Crash, Gpu::Works, Gpu::Works);
        assert_eq!(
            plays(&dir, &machine, &["a", "a", "a"]),
            [Failed(Api::Vulkan), Frame(Api::Dx12), Frame(Api::Dx12)]
        );
        assert_eq!(settings_api(&settings(&dir)), Api::Auto);
        // Whatever crashed that once is gone.
        machine.vulkan = Gpu::Works;
        assert_eq!(
            plays(&dir, &machine, &["b", "b", "c"]),
            [Frame(Api::Vulkan); 3]
        );
        assert_eq!(read(&dir).hold, None);
        assert_eq!(settings_api(&settings(&dir)), Api::Auto);
        // A crash later on that build is a new hold, which the build after it tries again.
        machine.vulkan = Gpu::Crash;
        assert_eq!(
            plays(&dir, &machine, &["c", "c", "d"]),
            [Failed(Api::Vulkan), Frame(Api::Dx12), Failed(Api::Vulkan)]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A retry that fails holds again and never retries, whichever build starts next and
    /// whether or not the launcher could read the crash.
    #[test]
    fn a_failed_retry_holds_for_good() {
        for (name, retry_crash, launcher) in [
            ("seen", Gpu::Crash, true),
            ("unseen", Gpu::EarlyCrash, true),
            ("no-launcher", Gpu::Crash, false),
            ("hang", Gpu::Hang, true),
        ] {
            let dir = scratch(&format!("retry-fails-{name}"));
            let mut machine = Machine::windows(Gpu::Crash, Gpu::Works, Gpu::Works);
            assert_eq!(
                plays(&dir, &machine, &["a", "a"]),
                [Failed(Api::Vulkan), Frame(Api::Dx12)]
            );
            machine.vulkan = retry_crash;
            assert_eq!(
                play(&dir, &machine, Some("b"), launcher),
                Failed(Api::Vulkan)
            );
            // The next start is on another build again: it holds all the same.
            for build in ["c", "c", "d", "e"] {
                assert_eq!(
                    play(&dir, &machine, Some(build), launcher),
                    Frame(Api::Dx12),
                    "{name} {build}"
                );
            }
            assert_eq!(read(&dir).hold.unwrap().retry, Retry::Failed);
            assert_eq!(settings_api(&settings(&dir)), Api::Auto);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// A game without the hold runs the launcher's `graphicsApi`, saves its settings without
    /// lines it doesn't know, and loses nothing: the game with the hold reads it as Auto held.
    #[test]
    fn a_game_without_the_hold_keeps_it() {
        let dir = scratch("old-game");
        let machine = Machine::windows(Gpu::Crash, Gpu::Works, Gpu::Works);
        assert_eq!(play(&dir, &machine, None, true), Failed(Api::Vulkan));
        assert_eq!(settings(&dir), "graphicsApi:dx12\n");
        assert_eq!(play(&dir, &machine, None, true), Frame(Api::Dx12));
        assert_eq!(play(&dir, &machine, Some("a"), true), Frame(Api::Dx12));
        assert_eq!(settings(&dir), "graphicsApi:auto\n");
        assert_eq!(read(&dir).hold.unwrap().over, Api::Auto);
        // Back on the older game: Auto crashes once more, and the launcher writes the held API
        // again without changing the hold.
        let held = read(&dir);
        assert_eq!(play(&dir, &machine, None, true), Failed(Api::Vulkan));
        assert_eq!(settings(&dir), "graphicsApi:dx12\n");
        assert_eq!(play(&dir, &machine, None, true), Frame(Api::Dx12));
        assert_eq!(
            read(&dir).hold.as_ref().map(|hold| hold.held),
            Some(Api::Dx12)
        );
        assert_eq!(read(&dir).hold.unwrap().build, held.hold.unwrap().build);
        // The game with the hold again, then its next build: one retry, then held for good.
        assert_eq!(
            plays(&dir, &machine, &["a", "b", "b", "c"]),
            [
                Frame(Api::Dx12),
                Failed(Api::Vulkan),
                Frame(Api::Dx12),
                Frame(Api::Dx12)
            ]
        );
        // An API chosen in the older game's settings is the player's: the hold goes.
        set_settings(&dir, "graphicsApi:vulkan\n");
        assert_eq!(play(&dir, &machine, Some("c"), true), Failed(Api::Vulkan));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Crash and hang recovery share the failed APIs, so they never alternate: with every API
    /// failing, the starts end on one API and the record stops changing.
    #[test]
    fn recovery_never_alternates() {
        let dir = scratch("alternate");
        let machine = Machine::windows(Gpu::Crash, Gpu::Hang, Gpu::NoDevice);
        assert_eq!(
            plays(&dir, &machine, &["a", "a", "a"]),
            [Failed(Api::Vulkan), Failed(Api::Dx12), Failed(Api::OpenGl)]
        );
        let settled = read(&dir);
        assert_eq!(settled.hold.as_ref().unwrap().held, Api::OpenGl);
        assert_eq!(
            plays(&dir, &machine, &["a", "a", "a"]),
            [Failed(Api::OpenGl); 3]
        );
        assert_eq!(read(&dir), settled);
        // A game without the hold falls through from OpenGL to Vulkan and crashes: the
        // launcher changes nothing, so it shows the crash instead of switching again.
        assert_eq!(play(&dir, &machine, None, true), Failed(Api::Vulkan));
        assert_eq!(settings(&dir), "graphicsApi:opengl\n");
        assert_eq!(play(&dir, &machine, None, true), Failed(Api::Vulkan));
        assert_eq!(
            launcher_crash(&dir, Api::Vulkan, "windows", false),
            Ok(None)
        );
        let _ = std::fs::remove_dir_all(&dir);

        // The last API left crashes too: the launcher records it and shows the crash, with the
        // settings left alone, instead of saying it switched.
        let dir = scratch("alternate-crash");
        let machine = Machine::windows(Gpu::Crash, Gpu::Hang, Gpu::Crash);
        assert_eq!(
            plays(&dir, &machine, &["a", "a", "a", "a"]),
            [
                Failed(Api::Vulkan),
                Failed(Api::Dx12),
                Failed(Api::OpenGl),
                Failed(Api::OpenGl)
            ]
        );
        let settled = read(&dir);
        assert_eq!(
            launcher_crash(&dir, Api::OpenGl, "windows", false),
            Ok(None)
        );
        assert_eq!(
            (read(&dir), settings(&dir).as_str()),
            (settled, "graphicsApi:auto\n")
        );
        let _ = std::fs::remove_dir_all(&dir);

        // Linux: OpenGL has no GPU after Vulkan crashed.
        let dir = scratch("alternate-linux");
        let machine = Machine {
            os: "linux",
            vulkan: Gpu::Crash,
            dx12: Gpu::NoDevice,
            opengl: Gpu::NoDevice,
        };
        assert_eq!(
            plays(&dir, &machine, &["a", "a", "a"]),
            [
                Failed(Api::Vulkan),
                Failed(Api::OpenGl),
                Failed(Api::OpenGl)
            ]
        );
        // OpenGL crashing first has nothing to fall back to there.
        let dir_gl = scratch("linux-gl");
        assert_eq!(
            launcher_crash(&dir_gl, Api::OpenGl, "linux", false),
            Ok(None)
        );
        assert!(!dir_gl.join(FILE).exists());
        assert_eq!(
            launcher_crash(&dir_gl, Api::Vulkan, "macos", false),
            Ok(None)
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir_gl);
    }

    /// A hang on Auto holds DirectX 12, a hang there OpenGL; the first builds' settings lines
    /// become the record and leave the settings.
    #[test]
    fn a_hang_steps_down_and_the_first_builds_lines_move() {
        let dir = scratch("hang");
        let machine = Machine::windows(Gpu::Hang, Gpu::Hang, Gpu::Works);
        assert_eq!(
            plays(&dir, &machine, &["a", "a", "a", "a"]),
            [
                Failed(Api::Vulkan),
                Failed(Api::Dx12),
                Frame(Api::OpenGl),
                Frame(Api::OpenGl)
            ]
        );
        assert_eq!(read(&dir).hold.unwrap().source, Source::Watchdog);
        // An API the player chose that is not the one that hung is left alone.
        let dir_own = scratch("hang-own");
        set_settings(&dir_own, "graphicsApi:opengl\n");
        game_start(&dir_own, Some("a"), "windows", Some(Api::Vulkan));
        assert_eq!(read(&dir_own).hold, None);

        let dir_old = scratch("hang-lines");
        set_settings(
            &dir_old,
            "sky:false\ngraphicsApi:auto\nwatchdogApi:dx12\nwatchdogDriver:x\nnewKey:1\n",
        );
        let start = game_start(&dir_old, Some("a"), "windows", None);
        assert_eq!(start.held, Some(Api::Dx12));
        assert_eq!(
            settings(&dir_old),
            "sky:false\ngraphicsApi:auto\nnewKey:1\n"
        );
        for dir in [dir, dir_own, dir_old] {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Other hardware drivers drop the hold; the same ones keep it.
    #[test]
    fn other_drivers_drop_the_hold() {
        let dir = scratch("drivers");
        let machine = Machine::windows(Gpu::Crash, Gpu::Works, Gpu::Works);
        plays(&dir, &machine, &["a", "a"]);
        assert!(!settle_drivers(&dir, "nvidia 1"));
        assert!(!settle_drivers(&dir, "nvidia 1"));
        assert_eq!(play(&dir, &machine, Some("a"), true), Frame(Api::Dx12));
        assert!(settle_drivers(&dir, "nvidia 2"));
        assert_eq!(read(&dir).hold, None);
        assert_eq!(play(&dir, &machine, Some("a"), true), Failed(Api::Vulkan));
        assert!(!settle_drivers(&scratch("drivers-none"), "nvidia 1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A crash in one instance changes that instance's home alone.
    #[test]
    fn a_crash_changes_its_own_home_only() {
        let (run, other) = (scratch("home-run"), scratch("home-other"));
        let machine = Machine::windows(Gpu::Hang, Gpu::Hang, Gpu::Works);
        plays(&other, &machine, &["a", "a", "a"]);
        let (held, text) = (read(&other), settings(&other));
        assert_eq!(
            launcher_crash(&run, Api::Vulkan, "windows", false),
            Ok(Some(Api::Dx12))
        );
        assert_eq!((read(&other), settings(&other)), (held, text));
        // An API chosen in options.txt, or in the settings, is the player's.
        let own = scratch("home-own");
        assert_eq!(launcher_crash(&own, Api::Vulkan, "windows", true), Ok(None));
        set_settings(&own, "graphicsApi:vulkan\n");
        assert_eq!(
            launcher_crash(&own, Api::Vulkan, "windows", false),
            Ok(None)
        );
        assert!(!own.join(FILE).exists());
        for dir in [run, other, own] {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Windows, once: an older launcher's `graphicsApi:dx12` becomes Auto held at DirectX 12,
    /// with every other line kept. DirectX 12 chosen afterwards stays.
    #[test]
    fn an_older_launcher_s_dx12_is_migrated_once() {
        let dir = scratch("migrate");
        let machine = Machine::windows(Gpu::Works, Gpu::Works, Gpu::Works);
        set_settings(&dir, "sky:false\ngraphicsApi:dx12\nnewKey:1\n");
        assert_eq!(play(&dir, &machine, Some("a"), true), Frame(Api::Dx12));
        assert_eq!(settings(&dir), "sky:false\ngraphicsApi:auto\nnewKey:1\n");
        assert_eq!(read(&dir).hold.unwrap().source, Source::Migrated);
        assert_eq!(
            plays(&dir, &machine, &["a", "b", "b"]),
            [Frame(Api::Dx12), Frame(Api::Vulkan), Frame(Api::Vulkan)]
        );
        assert_eq!(
            read(&dir),
            State {
                migrated: true,
                hold: None
            }
        );
        // The player chooses DirectX 12: no start takes it again.
        set_settings(&dir, "sky:false\ngraphicsApi:dx12\n");
        assert_eq!(
            plays(&dir, &machine, &["b", "c", "d"]),
            [Frame(Api::Dx12); 3]
        );
        assert_eq!(settings(&dir), "sky:false\ngraphicsApi:dx12\n");
        let _ = std::fs::remove_dir_all(&dir);

        // A player who needs DirectX 12 (Vulkan crashes where the launcher can't read it)
        // loses one start, then keeps it. Choosing it during the hold keeps it at once.
        let dir = scratch("migrate-needed");
        let machine = Machine::windows(Gpu::EarlyCrash, Gpu::Works, Gpu::Works);
        set_settings(&dir, "graphicsApi:dx12\n");
        assert_eq!(
            plays(&dir, &machine, &["a", "b", "b", "c"]),
            [
                Frame(Api::Dx12),
                Failed(Api::Vulkan),
                Frame(Api::Dx12),
                Frame(Api::Dx12)
            ]
        );
        let dir_kept = scratch("migrate-kept");
        set_settings(&dir_kept, "graphicsApi:dx12\n");
        plays(&dir_kept, &machine, &["a"]);
        set_settings(&dir_kept, "graphicsApi:dx12\n");
        assert_eq!(
            plays(&dir_kept, &machine, &["a", "b", "c"]),
            [Frame(Api::Dx12); 3]
        );
        assert_eq!(read(&dir_kept).hold, None);
        for dir in [dir, dir_kept] {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Nothing is migrated on Linux or macOS, and no other API on Windows.
    #[test]
    fn nothing_else_is_migrated() {
        for os in ["linux", "macos"] {
            let dir = scratch(&format!("migrate-{os}"));
            set_settings(&dir, "graphicsApi:dx12\n");
            assert_eq!(game_start(&dir, Some("a"), os, None), Start::default());
            assert_eq!(settings(&dir), "graphicsApi:dx12\n");
            assert!(!dir.join(FILE).exists());
            let _ = std::fs::remove_dir_all(&dir);
        }
        for (at, text) in [
            "",
            "graphicsApi:auto\n",
            "graphicsApi:vulkan\n",
            "graphicsApi:opengl\n",
        ]
        .into_iter()
        .enumerate()
        {
            let dir = scratch(&format!("migrate-other-{at}"));
            if !text.is_empty() {
                set_settings(&dir, text);
            }
            assert_eq!(
                game_start(&dir, Some("a"), "windows", None),
                Start::default()
            );
            assert_eq!(settings(&dir), text);
            assert_eq!(
                read(&dir),
                State {
                    migrated: true,
                    hold: None
                }
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// A retry start the player closed before its first frame says nothing: the next start
    /// tries again. A Graphics API chosen in the settings screen drops the hold.
    #[test]
    fn a_closed_retry_tries_again_and_a_choice_drops_the_hold() {
        let dir = scratch("closed");
        let machine = Machine::windows(Gpu::Crash, Gpu::Works, Gpu::Works);
        plays(&dir, &machine, &["a", "a"]);
        let start = game_start(&dir, Some("b"), "windows", None);
        assert!(start.pending && start.held.is_none() && start.skip.is_empty());
        assert_eq!(game_load(&dir, Api::Auto), None);
        closed_early(&dir);
        assert_eq!(
            game_load(&dir, Api::Auto).map(|loaded| loaded.held),
            Some(Api::Dx12)
        );
        assert!(game_start(&dir, Some("b"), "windows", None).pending);
        // Not closed by the player this time: held for good, and said so.
        let start = game_start(&dir, Some("b"), "windows", None);
        assert_eq!((start.held, start.stays), (Some(Api::Dx12), true));
        assert_eq!(start.skip, [Api::Vulkan]);
        forget(&dir);
        assert_eq!(read(&dir).hold, None);
        assert_eq!(game_start(&dir, Some("b"), "windows", None).held, None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
