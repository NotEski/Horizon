//! What a start that lost its graphics device leaves for the next one (#19206). The window's
//! device loss writes [`MARKER`] beside `horizon-graphics.txt` (`Game::recover_device`); a
//! recovery that keeps presenting frames for [`HEALTHY_AFTER_RECOVERY`], or a clean exit, removes
//! it again. The next window client's start ([`take`]) turns a loss with HDR output on into a hold
//! kept in that file (`Graphics::safe_start`, key `safeStart`): HDR output stays off on that
//! driver until an HDR mode is chosen or the driver changes. A loss with HDR output off only says
//! so in the log. Offscreen renderers, split-screen guests, dedicated servers and scripted starts
//! never write the marker or take it.
//!
//! A graphics API held after a start that hung ([`take_watchdog`]) or crashed in the driver (the
//! launcher's `startCrashApi`) never replaces the player's `graphicsApi`. It is said in the log
//! at every start and in Video Settings ([`api_held`]), and the first start of another game build
//! drops it once to try the player's API again ([`Graphics::settle_hold_build`]). That try
//! leaves [`RETRY_MARKER`] until its first frame, so a try that shows none brings the hold back
//! whoever started the game ([`start_api_hold`]). Older launchers wrote `graphicsApi:dx12` for
//! good after a start crash: on Windows that is turned into a hold once ([`DX12_MIGRATED`]).
use crate::graphics::{FILE, Graphics, GraphicsApi};
use std::time::{Duration, Instant};

/// Written beside [`FILE`] when the window's graphics device is lost.
pub const MARKER: &str = "horizon-device-lost";
/// Written beside [`FILE`] when [`super::device::arm_search_watchdog`] times out (#19573).
pub const WATCHDOG_MARKER: &str = "horizon-gpu-watchdog-hung";

static WATCHDOG_DIR: std::sync::Mutex<Option<std::path::PathBuf>> = std::sync::Mutex::new(None);

/// Records the settings directory for [`mark_watchdog_hang`] / [`clear_watchdog_hang`].
pub fn arm_watchdog_dir(dir: &std::path::Path) {
    if let Ok(mut guard) = WATCHDOG_DIR.lock() {
        *guard = Some(dir.to_path_buf());
    }
}

/// Writes [`WATCHDOG_MARKER`] with the hung `api` when a watchdog directory was armed,
/// `HORIZON_GRAPHICS_API` is not overriding the backend, and the search has not already completed.
/// Serialized with [`clear_watchdog_hang`] under `WATCHDOG_DIR`.
pub fn mark_watchdog_hang(searched: &std::sync::atomic::AtomicBool, api: GraphicsApi) {
    mark_watchdog_hang_with_env(searched, api, GraphicsApi::from_env().is_some());
}

fn mark_watchdog_hang_with_env(
    searched: &std::sync::atomic::AtomicBool,
    api: GraphicsApi,
    env_override: bool,
) {
    if env_override {
        return;
    }
    let Ok(guard) = WATCHDOG_DIR.lock() else {
        return;
    };
    if searched.load(std::sync::atomic::Ordering::Acquire) {
        return;
    }
    if let Some(dir) = guard.as_ref() {
        let _ = std::fs::write(dir.join(WATCHDOG_MARKER), format!("api:{}\n", api.name()));
    }
}

/// Removes [`WATCHDOG_MARKER`] after a successful GPU device search, serialized with
/// [`mark_watchdog_hang`] under `WATCHDOG_DIR`.
pub fn clear_watchdog_hang() {
    let Ok(guard) = WATCHDOG_DIR.lock() else {
        return;
    };
    if let Some(dir) = guard.as_ref() {
        let _ = std::fs::remove_file(dir.join(WATCHDOG_MARKER));
    }
}

/// Next graphics API to try after `hung` timed out inside the driver on `os`.
pub fn fallback_api_for_hang(hung: GraphicsApi, os: &str) -> Option<GraphicsApi> {
    if os == "windows" {
        match hung {
            GraphicsApi::Auto | GraphicsApi::Vulkan => Some(GraphicsApi::Dx12),
            GraphicsApi::Dx12 => Some(GraphicsApi::OpenGl),
            GraphicsApi::OpenGl => None,
        }
    } else {
        match hung {
            GraphicsApi::Auto | GraphicsApi::Vulkan => Some(GraphicsApi::OpenGl),
            GraphicsApi::OpenGl | GraphicsApi::Dx12 => None,
        }
    }
}

/// Consumes [`WATCHDOG_MARKER`] in `dir` and, if `horizon-graphics.txt` still asks for the hung
/// API (or `auto`) and `HORIZON_GRAPHICS_API` is not set, records a `watchdogApi` hold in
/// `horizon-graphics.txt` without changing `graphicsApi` (#19573).
pub fn take_watchdog(dir: &std::path::Path, os: &str) -> Option<GraphicsApi> {
    take_watchdog_with_env(dir, os, GraphicsApi::from_env().is_some())
}

fn take_watchdog_with_env(
    dir: &std::path::Path,
    os: &str,
    env_override: bool,
) -> Option<GraphicsApi> {
    if env_override {
        return None;
    }
    let marker = dir.join(WATCHDOG_MARKER);
    let text = std::fs::read_to_string(&marker).ok()?;
    let hung = text
        .lines()
        .find_map(|line| line.strip_prefix("api:"))
        .and_then(|v| GraphicsApi::from_name(v.trim()));
    let Some(hung) = hung else {
        let _ = std::fs::remove_file(&marker);
        return None;
    };
    let Some(next) = fallback_api_for_hang(hung, os) else {
        let _ = std::fs::remove_file(&marker);
        return None;
    };
    let file = dir.join(FILE);
    let settings = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => {
            log::warn!(
                "Horizon renderer: the last start hung while picking a GPU ({}), but {FILE} can't be read ({e}); graphicsApi is unchanged",
                hung.name()
            );
            return None;
        }
    };
    let mut g = Graphics::parse(&settings);
    let current = g.effective_api();
    if current != GraphicsApi::Auto && current != hung {
        let _ = std::fs::remove_file(&marker);
        return None;
    }
    log::warn!(
        "Horizon renderer: the last start hung while picking a GPU with {}; holding graphics backend at {} for this driver",
        hung.name(),
        next.name()
    );
    g.watchdog_api = Some(next);
    g.watchdog_driver = None;
    g.watchdog_build = None;
    if std::fs::write(&file, g.serialize()).is_ok() {
        let _ = std::fs::remove_file(&marker);
    }
    Some(next)
}
/// Written beside [`FILE`] by the start that drops a hold to try the player's API again, and
/// removed at its first frame ([`clear_retry`]): the API that was held.
pub const RETRY_MARKER: &str = "horizon-api-retry";
/// Written beside [`FILE`] on Windows by the first start that looked for an older launcher's
/// `graphicsApi:dx12`: no later start looks again, so DirectX 12 chosen after it stays.
pub const DX12_MIGRATED: &str = "horizon-dx12-migrated";

/// Whether this run wrote [`RETRY_MARKER`]: only it removes it.
static RETRYING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A window's start on game build `build` and `os`, before it picks a GPU, with the settings
/// `g` read from `dir`: a try that showed no frame brings its hold back, an older launcher's
/// DirectX 12 becomes a hold, and the hold is said and expires ([`Graphics::settle_hold_build`]).
/// True when `g` changed and is to be saved.
pub fn start_api_hold(
    dir: &std::path::Path,
    g: &mut Graphics,
    build: Option<&str>,
    os: &str,
) -> bool {
    let mut changed = take_retry(dir, g);
    changed |= migrate_old_dx12(dir, g, os);
    let held = g.watchdog_api;
    changed |= g.settle_hold_build(build);
    if let (Some(api), None) = (held, g.watchdog_api)
        && std::fs::write(dir.join(RETRY_MARKER), format!("api:{}\n", api.name())).is_ok()
    {
        RETRYING.store(true, std::sync::atomic::Ordering::Release);
    }
    changed
}

/// Takes [`RETRY_MARKER`]: the start that tried the player's API again showed no frame, so
/// the hold it dropped is back, and stays (`watchdog_retry` names this build).
fn take_retry(dir: &std::path::Path, g: &mut Graphics) -> bool {
    let marker = dir.join(RETRY_MARKER);
    let Ok(text) = std::fs::read_to_string(&marker) else {
        return false;
    };
    let _ = std::fs::remove_file(&marker);
    let api = text
        .lines()
        .find_map(|line| line.strip_prefix("api:"))
        .and_then(|v| GraphicsApi::from_name(v.trim()));
    // A hold the launcher or the watchdog already set again stands; a player's choice since
    // forgot the try.
    let (Some(api), None, true) = (api, g.watchdog_api, g.watchdog_retry.is_some()) else {
        return false;
    };
    log::warn!(
        "Horizon renderer: the last start tried {} again and showed no frame; the graphics API is held at {} again",
        g.api.name(),
        api.name()
    );
    g.watchdog_api = Some(api);
    g.watchdog_driver = None;
    g.watchdog_build = None;
    true
}

/// Once per settings folder, on Windows: `graphicsApi:dx12` with no hold becomes Auto held at
/// DirectX 12. Launchers before `startCrashApi` wrote it for good after one crashed start, and
/// nothing tells theirs from a player's own, so every one is taken: this start still runs
/// DirectX 12, and the next game build tries Auto once.
fn migrate_old_dx12(dir: &std::path::Path, g: &mut Graphics, os: &str) -> bool {
    let marker = dir.join(DX12_MIGRATED);
    // The marker first: a start that can't write it changes nothing, so none migrates twice.
    if os != "windows" || marker.exists() || std::fs::write(&marker, "").is_err() {
        return false;
    }
    if g.api != GraphicsApi::Dx12 || g.watchdog_api.is_some() {
        return false;
    }
    log::warn!(
        "Horizon renderer: graphicsApi was dx12, which older launchers set for good after one crashed start; it is auto again, held at dx12 until the next game version tries auto. To keep DirectX 12, choose it as the Graphics API in Video Settings"
    );
    g.api = GraphicsApi::Auto;
    g.watchdog_api = Some(GraphicsApi::Dx12);
    g.watchdog_driver = None;
    g.watchdog_build = None;
    g.watchdog_retry = None;
    true
}

/// The first frame was shown: removes this run's [`RETRY_MARKER`] beside `options` (the
/// player's `options.txt`).
pub fn clear_retry(options: &std::path::Path) {
    if RETRYING.swap(false, std::sync::atomic::Ordering::AcqRel) {
        let _ = std::fs::remove_file(options.with_file_name(RETRY_MARKER));
    }
}

/// The build this game was made from; `None` for one made outside a release.
pub fn build() -> Option<&'static str> {
    option_env!("HORIZON_COMMIT").filter(|commit| !commit.is_empty())
}

/// What Video Settings says beside Graphics API while a hold is on ([`Graphics::watchdog_api`]).
pub fn api_held(g: &Graphics) -> &'static str {
    match (g.watchdog_api, g.watchdog_retry.is_some()) {
        (Some(GraphicsApi::Dx12), false) => {
            "The game runs on DirectX 12: a start crashed or hung in the graphics driver, or an older launcher or you set it earlier. The next game version tries Auto again. To keep DirectX 12, choose it here."
        }
        (Some(GraphicsApi::Dx12), true) => {
            "Starts keep crashing or hanging in the graphics driver, so the game runs on DirectX 12. Choose an API to try again."
        }
        (Some(GraphicsApi::OpenGl), false) => {
            "A start crashed or hung in the graphics driver, so the game runs on OpenGL until its next version. Choose an API to try again now."
        }
        (Some(GraphicsApi::OpenGl), true) => {
            "Starts keep crashing or hanging in the graphics driver, so the game runs on OpenGL. Choose an API to try again."
        }
        (_, false) => {
            "A start crashed or hung in the graphics driver, so the game runs on another graphics API until its next version. Choose an API to try again now."
        }
        (_, true) => {
            "Starts keep crashing or hanging in the graphics driver, so the game runs on another graphics API. Choose an API to try again."
        }
    }
}

/// How long a recovered device keeps presenting frames before its loss is forgiven: the same
/// minute in which `Game::recover_device` gives up on a second loss.
pub const HEALTHY_AFTER_RECOVERY: Duration = Duration::from_secs(60);

/// The window's graphics device was lost.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loss {
    /// The window's graphics driver (`output::window_driver`).
    pub driver: String,
    /// HDR output was on.
    pub hdr: bool,
}

/// The marker's text for a loss on a window whose driver is `driver`; `None` offscreen, which
/// never writes one.
pub fn loss_text(driver: Option<&str>, hdr: bool) -> Option<String> {
    Some(format!("driver:{}\nhdr:{hdr}\n", driver?))
}

/// What a marker's text says; `None` for one it can't read.
pub fn parse_marker(text: &str) -> Option<Loss> {
    let field = |key: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))
    };
    Some(Loss {
        driver: field("driver")?.trim().to_owned(),
        hdr: field("hdr")?.trim() == "true",
    })
}

/// Takes the [`MARKER`] in `dir` into the settings file there, for a window client's start, and
/// returns the driver HDR output is held back on: a loss with HDR output on holds it there for
/// this start even when the file can't be saved, as `hdrFailedStart` does. The marker goes only
/// once the hold is saved, and stays when the settings file can't be read, so a later start
/// tries again.
pub fn take(dir: &std::path::Path) -> Option<String> {
    let marker = dir.join(MARKER);
    let text = std::fs::read_to_string(&marker).ok()?;
    let Some(loss) = parse_marker(&text) else {
        let _ = std::fs::remove_file(&marker);
        return None;
    };
    if !loss.hdr {
        log::warn!(
            "Horizon renderer: the last start lost the graphics device with HDR output off, so HDR output was not the cause"
        );
        let _ = std::fs::remove_file(&marker);
        return None;
    }
    let file = dir.join(FILE);
    let settings = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => {
            log::warn!(
                "Horizon renderer: the last start lost the graphics device with HDR output on, but {FILE} can't be read ({e}); HDR output is not held back"
            );
            return None;
        }
    };
    log::warn!(
        "Horizon renderer: the last start lost the graphics device with HDR output on: HDR output is held back on that graphics driver ({})",
        loss.driver
    );
    let mut g = Graphics::parse(&settings);
    g.safe_start = Some(loss.driver.clone());
    if std::fs::write(&file, g.serialize()).is_ok() {
        let _ = std::fs::remove_file(&marker);
    }
    Some(loss.driver)
}

impl Graphics {
    /// Whether the device-loss hold keeps HDR output back on a window whose driver is `driver`.
    pub(crate) fn safe_start_holds_hdr(&self, driver: &str) -> bool {
        self.safe_start.as_deref() == Some(driver)
    }

    /// The window's renderer runs on `driver`: a device-loss or watchdog-step-down hold on another
    /// driver (an update, another GPU) is dropped, so HDR output and the configured `graphicsApi`
    /// are tried again. True when it changed.
    pub(crate) fn settle_safe_start(&mut self, driver: &str) -> bool {
        let mut changed = false;
        if self
            .safe_start
            .as_deref()
            .is_some_and(|held| held != driver)
        {
            self.safe_start = None;
            changed = true;
        }
        if self.watchdog_api.is_some() {
            match self.watchdog_driver.as_deref() {
                None => {
                    self.watchdog_driver = Some(driver.to_owned());
                    changed = true;
                }
                Some(held) if held != driver => {
                    self.drop_api_hold();
                    changed = true;
                }
                _ => {}
            }
        }
        changed
    }

    /// Drops the graphics API hold and what it remembers: the player chose an API, or the
    /// graphics driver changed.
    pub(crate) fn drop_api_hold(&mut self) {
        self.watchdog_api = None;
        self.watchdog_driver = None;
        self.watchdog_build = None;
        self.watchdog_retry = None;
    }

    /// A window's start on game build `build`, before it picks a GPU: says a graphics API hold
    /// in the log, and lets it expire. A new hold is stamped with the build; the first start of
    /// another build drops it, so the player's `graphicsApi` is tried again, and remembers that
    /// (`watchdog_retry`). A hold set again on the build that tried stays through later builds,
    /// so a driver that really crashes costs one more failed start, not one per game version.
    /// The markers still catch each failed start. Without a build (`None`) nothing expires.
    /// True when the settings changed.
    pub fn settle_hold_build(&mut self, build: Option<&str>) -> bool {
        let Some(held) = self.watchdog_api else {
            return false;
        };
        let since = self.watchdog_build.clone();
        let mut changed = false;
        match (build, since.as_deref()) {
            (Some(build), None) => {
                // A try on an older build says nothing about this one.
                if self.watchdog_retry.as_deref() != Some(build) {
                    self.watchdog_retry = None;
                }
                self.watchdog_build = Some(build.to_owned());
                changed = true;
            }
            (Some(build), Some(since)) if since != build && self.watchdog_retry.is_none() => {
                log::warn!(
                    "Horizon renderer: new game version, so the graphics API hold at {} is dropped and {} is tried again",
                    held.name(),
                    self.api.name()
                );
                self.drop_api_hold();
                self.watchdog_retry = Some(build.to_owned());
                return true;
            }
            _ => {}
        }
        log::warn!(
            "Horizon renderer: graphics API held at {} after a start that crashed or hung in the graphics driver (graphicsApi stays {}); {}",
            held.name(),
            self.api.name(),
            if self.watchdog_retry.is_some() {
                "trying again failed too, so it stays until the graphics driver changes or a Graphics API is chosen in Video Settings"
            } else {
                "the next game version tries again, and so does choosing a Graphics API in Video Settings"
            }
        );
        changed
    }
}

/// Removes the [`MARKER`] beside `options` (the player's `options.txt`).
pub fn clear(options: &std::path::Path) {
    let _ = std::fs::remove_file(options.with_file_name(MARKER));
}

/// Whether this run wrote the [`MARKER`], and when it may go as frames are presented:
/// [`HEALTHY_AFTER_RECOVERY`] after the recovery. A run never removes another one's.
#[derive(Clone, Copy, Debug, Default)]
pub struct Proof {
    wrote: bool,
    healthy_at: Option<Instant>,
}
impl Proof {
    /// This run wrote the marker of a device loss.
    pub fn lost(&mut self) {
        *self = Self {
            wrote: true,
            healthy_at: None,
        };
    }
    pub fn recovered(&mut self, now: Instant) {
        self.healthy_at = Some(now + HEALTHY_AFTER_RECOVERY);
    }
    /// A frame was presented at `now`: true, once, when this run's marker can go.
    pub fn presented(&mut self, now: Instant) -> bool {
        let due = self.wrote && self.healthy_at.is_some_and(|at| now >= at);
        if due {
            *self = Self::default();
        }
        due
    }
    /// The run ends cleanly: true when it has a marker of its own to remove.
    pub fn exit(&mut self) -> bool {
        std::mem::take(self).wrote
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NV: &str = "Dx12 10de:25a9 NVIDIA GeForce RTX 2050; ; 32.0.16.2124; os";
    const NV_NEW: &str = "Dx12 10de:25a9 NVIDIA GeForce RTX 2050; ; 32.0.16.2200; os";

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("horizon-safe-start-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Offscreen writes no marker; a window's reads back.
    #[test]
    fn offscreen_writes_no_marker_and_a_window_s_reads_back() {
        assert_eq!(loss_text(None, true), None);
        let text = loss_text(Some(NV), true).unwrap();
        let loss = Loss {
            driver: NV.into(),
            hdr: true,
        };
        assert_eq!(parse_marker(&text), Some(loss));
        assert_eq!(parse_marker("driver:x\n"), None);
    }

    /// A loss with HDR output on is saved as a hold on its driver, keeping the file's other
    /// lines, and the marker goes; with HDR output off nothing is held.
    #[test]
    fn a_loss_with_hdr_on_is_held_once_saved() {
        let dir = scratch("take");
        let marker = dir.join(MARKER);
        std::fs::write(&marker, loss_text(Some(NV), false).unwrap()).unwrap();
        assert_eq!(take(&dir), None);
        assert!(!marker.exists());
        assert!(!dir.join(FILE).exists());

        std::fs::write(dir.join(FILE), "hdrFailedStart:other\n").unwrap();
        std::fs::write(&marker, loss_text(Some(NV), true).unwrap()).unwrap();
        assert_eq!(take(&dir).as_deref(), Some(NV));
        assert!(!marker.exists());
        let saved = Graphics::parse(&std::fs::read_to_string(dir.join(FILE)).unwrap());
        assert_eq!(saved.safe_start.as_deref(), Some(NV));
        assert_eq!(saved.hdr_failed_start.as_deref(), Some("other"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A settings file that can't be read (a folder in its place, on every system) is left
    /// alone, nothing is held, and the marker stays for a later start.
    #[test]
    fn an_unreadable_settings_file_keeps_the_marker() {
        let dir = scratch("unreadable");
        std::fs::create_dir(dir.join(FILE)).unwrap();
        std::fs::write(dir.join(MARKER), loss_text(Some(NV), true).unwrap()).unwrap();
        assert_eq!(take(&dir), None);
        assert!(dir.join(MARKER).exists());
        assert!(dir.join(FILE).is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The hold applies on its driver only, never offscreen (no driver), and goes when the
    /// window starts on another driver.
    #[test]
    fn the_hold_goes_with_the_driver() {
        let mut g = Graphics {
            safe_start: Some(NV.into()),
            ..Graphics::default()
        };
        assert!(super::super::output::held(&g, Some(NV)));
        assert!(!super::super::output::held(&g, None));
        assert!(!g.safe_start_holds_hdr(NV_NEW));
        assert!(!g.settle_safe_start(NV));
        assert!(g.settle_safe_start(NV_NEW));
        assert_eq!(g.safe_start, None);
    }

    /// Only the run that wrote the marker removes it: after a minute of frames following its
    /// recovery, or at a clean exit.
    #[test]
    fn a_run_removes_only_its_own_marker() {
        let t = Instant::now();
        let mut other = Proof::default();
        assert!(!other.presented(t + HEALTHY_AFTER_RECOVERY));
        assert!(!other.exit());

        let mut own = Proof::default();
        own.lost();
        own.recovered(t);
        assert!(!own.presented(t + Duration::from_secs(59)));
        assert!(own.presented(t + HEALTHY_AFTER_RECOVERY));
        assert!(!own.presented(t + Duration::from_secs(120)));
        assert!(!own.exit());

        own.lost();
        assert!(own.exit());
    }

    #[test]
    fn watchdog_hang_steps_down_graphics_api_and_respects_manual_override() {
        let dir = scratch("watchdog_step_down");
        std::fs::write(dir.join(WATCHDOG_MARKER), "api:auto\n").unwrap();
        assert_eq!(
            take_watchdog_with_env(&dir, "windows", false),
            Some(GraphicsApi::Dx12)
        );
        assert!(!dir.join(WATCHDOG_MARKER).exists());
        let mut saved = Graphics::parse(&std::fs::read_to_string(dir.join(FILE)).unwrap());
        assert_eq!(saved.api, GraphicsApi::Auto);
        assert_eq!(saved.watchdog_api, Some(GraphicsApi::Dx12));
        assert_eq!(saved.effective_api(), GraphicsApi::Dx12);

        // Settling on the active driver keeps the hold; changing drivers drops it.
        assert!(saved.settle_safe_start(NV));
        assert_eq!(saved.watchdog_driver.as_deref(), Some(NV));
        assert!(!saved.settle_safe_start(NV));
        assert_eq!(saved.watchdog_api, Some(GraphicsApi::Dx12));
        assert!(saved.settle_safe_start(NV_NEW));
        assert_eq!(saved.watchdog_api, None);
        assert_eq!(saved.watchdog_driver, None);
        assert_eq!(saved.effective_api(), GraphicsApi::Auto);

        // Second hang on dx12 steps down to opengl on Windows without mutating graphicsApi.
        std::fs::write(dir.join(WATCHDOG_MARKER), "api:dx12\n").unwrap();
        assert_eq!(
            take_watchdog_with_env(&dir, "windows", false),
            Some(GraphicsApi::OpenGl)
        );
        let saved2 = Graphics::parse(&std::fs::read_to_string(dir.join(FILE)).unwrap());
        assert_eq!(saved2.api, GraphicsApi::Auto);
        assert_eq!(saved2.watchdog_api, Some(GraphicsApi::OpenGl));

        // Third hang on opengl has no further fallback.
        std::fs::write(dir.join(WATCHDOG_MARKER), "api:opengl\n").unwrap();
        assert_eq!(take_watchdog_with_env(&dir, "windows", false), None);

        // Manual override in horizon-graphics.txt is preserved.
        let manual = Graphics {
            api: GraphicsApi::OpenGl,
            ..Graphics::default()
        };
        manual.save(&dir);
        std::fs::write(dir.join(WATCHDOG_MARKER), "api:vulkan\n").unwrap();
        assert_eq!(take_watchdog_with_env(&dir, "windows", false), None);
        let after_manual = Graphics::parse(&std::fs::read_to_string(dir.join(FILE)).unwrap());
        assert_eq!(after_manual.api, GraphicsApi::OpenGl);
        assert_eq!(after_manual.watchdog_api, None);

        // Linux steps down from auto/vulkan to opengl without mutating graphicsApi.
        let linux_g = Graphics::default();
        linux_g.save(&dir);
        std::fs::write(dir.join(WATCHDOG_MARKER), "api:auto\n").unwrap();
        assert_eq!(
            take_watchdog_with_env(&dir, "linux", false),
            Some(GraphicsApi::OpenGl)
        );
        let after_linux = Graphics::parse(&std::fs::read_to_string(dir.join(FILE)).unwrap());
        assert_eq!(after_linux.api, GraphicsApi::Auto);
        assert_eq!(after_linux.watchdog_api, Some(GraphicsApi::OpenGl));

        // HORIZON_GRAPHICS_API override skips both marking and stepping down the file setting.
        arm_watchdog_dir(&dir);
        let not_done = std::sync::atomic::AtomicBool::new(false);
        mark_watchdog_hang_with_env(&not_done, GraphicsApi::Vulkan, true);
        assert!(!dir.join(WATCHDOG_MARKER).exists());
        std::fs::write(dir.join(WATCHDOG_MARKER), "api:vulkan\n").unwrap();
        assert_eq!(take_watchdog_with_env(&dir, "windows", true), None);
        assert!(dir.join(WATCHDOG_MARKER).exists());
        let _ = std::fs::remove_file(dir.join(WATCHDOG_MARKER));

        // A new hold forgets the build of the one before it.
        let stamped = Graphics {
            watchdog_api: Some(GraphicsApi::Dx12),
            watchdog_build: Some("a".into()),
            ..Graphics::default()
        };
        stamped.save(&dir);
        std::fs::write(dir.join(WATCHDOG_MARKER), "api:dx12\n").unwrap();
        assert_eq!(
            take_watchdog_with_env(&dir, "windows", false),
            Some(GraphicsApi::OpenGl)
        );
        let restamped = Graphics::parse(&std::fs::read_to_string(dir.join(FILE)).unwrap());
        assert_eq!(restamped.watchdog_build, None);

        // Delayed timeout callback after search completed must not leave a stale marker.
        let done = std::sync::atomic::AtomicBool::new(true);
        mark_watchdog_hang_with_env(&done, GraphicsApi::Vulkan, false);
        assert!(!dir.join(WATCHDOG_MARKER).exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn held(api: GraphicsApi) -> Graphics {
        Graphics {
            watchdog_api: Some(api),
            ..Graphics::default()
        }
    }

    /// The hold keeps `graphicsApi`, is said in Video Settings, and the first start of another
    /// game build drops it once.
    #[test]
    fn a_hold_is_shown_and_expires_with_the_game_build() {
        let mut g = held(GraphicsApi::Dx12);
        assert!(api_held(&g).contains("The next game version tries Auto again"));
        // Its first start stamps it; later starts of that build keep it.
        assert!(g.settle_hold_build(Some("a")));
        assert_eq!(g.watchdog_build.as_deref(), Some("a"));
        assert!(!g.settle_hold_build(Some("a")));
        assert_eq!(g.effective_api(), GraphicsApi::Dx12);
        assert_eq!(g.api, GraphicsApi::Auto);
        // A game made outside a release expires nothing.
        assert!(!g.settle_hold_build(None));
        assert_eq!(g.watchdog_api, Some(GraphicsApi::Dx12));
        // Another build: the hold goes, the try is remembered, and it round-trips.
        assert!(g.settle_hold_build(Some("b")));
        assert_eq!(g.effective_api(), GraphicsApi::Auto);
        assert_eq!(
            (g.watchdog_build.as_deref(), g.watchdog_retry.as_deref()),
            (None, Some("b"))
        );
        assert_eq!(Graphics::parse(&g.serialize()), g);
        // No hold: nothing to do.
        assert!(!g.settle_hold_build(Some("b")));
        assert!(!Graphics::default().settle_hold_build(Some("a")));
    }

    /// A hold set again on the build that tried stays through later builds: one more failed
    /// start, not one per game version. A try that worked is forgotten by a later build's hold.
    #[test]
    fn a_hold_after_a_failed_try_stays() {
        let mut g = held(GraphicsApi::Dx12);
        g.watchdog_retry = Some("b".into());
        assert!(g.settle_hold_build(Some("b")));
        assert_eq!(g.watchdog_retry.as_deref(), Some("b"));
        assert!(api_held(&g).starts_with("Starts keep crashing"));
        for later in ["c", "d"] {
            assert!(!g.settle_hold_build(Some(later)));
            assert_eq!(g.effective_api(), GraphicsApi::Dx12);
        }
        // Another driver, or the player's own choice, starts over.
        assert!(g.settle_safe_start(NV));
        assert!(g.settle_safe_start(NV_NEW));
        assert_eq!(g, Graphics::default());

        let mut worked = held(GraphicsApi::Dx12);
        worked.watchdog_retry = Some("b".into());
        assert!(worked.settle_hold_build(Some("j")));
        assert_eq!(worked.watchdog_retry, None);
        assert!(worked.settle_hold_build(Some("k")));
        assert_eq!(worked.effective_api(), GraphicsApi::Auto);
    }

    /// The launcher's switch after a start crash (`graphicsApi` and `startCrashApi` naming the
    /// same API) is read as a hold over Auto; the player's own DirectX 12 is left alone.
    #[test]
    fn the_launcher_s_switch_is_read_as_a_hold() {
        let mut g = Graphics::parse("graphicsApi:dx12\nstartCrashApi:dx12\nwatchdogBuild:a\n");
        assert_eq!(
            (g.api, g.watchdog_api),
            (GraphicsApi::Auto, Some(GraphicsApi::Dx12))
        );
        assert_eq!(g.watchdog_build, None);
        assert!(g.settle_hold_build(Some("b")));
        let saved = g.serialize();
        assert!(saved.contains("graphicsApi:auto\n") && saved.contains("watchdogApi:dx12\n"));
        assert!(!saved.contains("startCrashApi"));
        assert_eq!(Graphics::parse(&saved), g);

        let own = Graphics::parse("graphicsApi:dx12\n");
        assert_eq!((own.api, own.watchdog_api), (GraphicsApi::Dx12, None));
        // The player moved on from the launcher's switch in a build that knows no hold.
        let moved = Graphics::parse("graphicsApi:vulkan\nstartCrashApi:dx12\n");
        assert_eq!((moved.api, moved.watchdog_api), (GraphicsApi::Vulkan, None));
    }

    /// An older launcher's `graphicsApi:dx12` becomes Auto held at DirectX 12, once, on
    /// Windows only; the other settings stay, and DirectX 12 chosen afterwards is kept.
    #[test]
    fn an_older_launcher_s_dx12_is_migrated_once_on_windows() {
        let old = "graphicsApi:dx12\nsky:false\ntargetFps:75\n";
        for os in ["linux", "macos"] {
            let dir = scratch(&format!("migrate-{os}"));
            let mut g = Graphics::parse(old);
            assert!(!start_api_hold(&dir, &mut g, Some("a"), os));
            assert_eq!(g, Graphics::parse(old));
            assert!(!dir.join(DX12_MIGRATED).exists());
            let _ = std::fs::remove_dir_all(&dir);
        }

        let dir = scratch("migrate-windows");
        let mut g = Graphics::parse(old);
        assert!(start_api_hold(&dir, &mut g, Some("a"), "windows"));
        assert!(dir.join(DX12_MIGRATED).exists());
        assert_eq!(g.api, GraphicsApi::Auto);
        assert_eq!(g.effective_api(), GraphicsApi::Dx12);
        assert_eq!(g.watchdog_build.as_deref(), Some("a"));
        assert_eq!((g.sky, g.target_fps), (false, 75));
        assert_eq!(Graphics::parse(&g.serialize()), g);
        // The player keeps DirectX 12: no later start takes it again.
        g.drop_api_hold();
        g.api = GraphicsApi::Dx12;
        let chosen = g.clone();
        for build in ["a", "b"] {
            assert!(!start_api_hold(&dir, &mut g, Some(build), "windows"));
            assert_eq!(g, chosen);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Any other API is left alone, as is a hold already there; the folder is marked all the
    /// same, so DirectX 12 chosen later is the player's.
    #[test]
    fn other_apis_and_holds_are_not_migrated() {
        for (at, file) in [
            "",
            "graphicsApi:auto\n",
            "graphicsApi:vulkan\n",
            "graphicsApi:opengl\n",
        ]
        .into_iter()
        .enumerate()
        {
            let dir = scratch(&format!("migrate-other-{at}"));
            let mut g = Graphics::parse(file);
            assert!(!start_api_hold(&dir, &mut g, Some("a"), "windows"));
            assert_eq!(g, Graphics::parse(file));
            assert!(dir.join(DX12_MIGRATED).exists());
            g.api = GraphicsApi::Dx12;
            assert!(!start_api_hold(&dir, &mut g, Some("a"), "windows"));
            assert_eq!((g.api, g.watchdog_api), (GraphicsApi::Dx12, None));
            let _ = std::fs::remove_dir_all(&dir);
        }
        // The player's DirectX 12 with a watchdog hold under it keeps both.
        let dir = scratch("migrate-held");
        let mut g = Graphics::parse("graphicsApi:dx12\nwatchdogApi:opengl\n");
        assert!(start_api_hold(&dir, &mut g, Some("a"), "windows"));
        assert_eq!(
            (g.api, g.watchdog_api),
            (GraphicsApi::Dx12, Some(GraphicsApi::OpenGl))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The start that tries the player's API again leaves a marker; found by the next start,
    /// the try showed no frame, and the hold is back for good.
    #[test]
    fn a_try_that_shows_no_frame_brings_the_hold_back() {
        let dir = scratch("retry");
        std::fs::write(dir.join(DX12_MIGRATED), "").unwrap();
        let mut g = held(GraphicsApi::Dx12);
        assert!(start_api_hold(&dir, &mut g, Some("a"), "windows"));
        assert!(!dir.join(RETRY_MARKER).exists());
        assert!(start_api_hold(&dir, &mut g, Some("b"), "windows"));
        assert_eq!(g.effective_api(), GraphicsApi::Auto);
        assert_eq!(
            std::fs::read_to_string(dir.join(RETRY_MARKER)).unwrap(),
            "api:dx12\n"
        );
        // No frame: the hold is back, and later builds keep it.
        assert!(start_api_hold(&dir, &mut g, Some("b"), "windows"));
        assert!(!dir.join(RETRY_MARKER).exists());
        assert_eq!(g.effective_api(), GraphicsApi::Dx12);
        assert_eq!(g.api, GraphicsApi::Auto);
        assert!(!start_api_hold(&dir, &mut g, Some("c"), "windows"));
        assert_eq!(g.effective_api(), GraphicsApi::Dx12);
        assert!(!dir.join(RETRY_MARKER).exists());

        // The player chose an API after the failed try: a marker left over holds nothing.
        let mut chosen = Graphics {
            api: GraphicsApi::Vulkan,
            ..Graphics::default()
        };
        std::fs::write(dir.join(RETRY_MARKER), "api:dx12\n").unwrap();
        assert!(!start_api_hold(&dir, &mut chosen, Some("b"), "windows"));
        assert_eq!(chosen.effective_api(), GraphicsApi::Vulkan);
        assert!(!dir.join(RETRY_MARKER).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A try that shows its first frame removes its marker, and the player's API stays.
    #[test]
    fn a_try_that_shows_a_frame_keeps_the_player_s_api() {
        let dir = scratch("retry-ok");
        std::fs::write(dir.join(DX12_MIGRATED), "").unwrap();
        let mut g = held(GraphicsApi::Dx12);
        g.watchdog_build = Some("a".into());
        assert!(start_api_hold(&dir, &mut g, Some("b"), "windows"));
        assert!(dir.join(RETRY_MARKER).exists());
        clear_retry(&dir.join("options.txt"));
        assert!(!dir.join(RETRY_MARKER).exists());
        assert!(!start_api_hold(&dir, &mut g, Some("b"), "windows"));
        assert_eq!(g.effective_api(), GraphicsApi::Auto);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
