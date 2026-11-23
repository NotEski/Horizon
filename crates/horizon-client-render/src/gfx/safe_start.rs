//! What a start that lost its graphics device leaves for the next one (#19206). The window's
//! device loss writes [`MARKER`] beside `horizon-graphics.txt` (`Game::recover_device`); a
//! recovery that keeps presenting frames for [`HEALTHY_AFTER_RECOVERY`], or a clean exit, removes
//! it again. The next window client's start ([`take`]) turns a loss with HDR output on into a hold
//! kept in that file (`Graphics::safe_start`, key `safeStart`): HDR output stays off on that
//! driver until an HDR mode is chosen or the driver changes. A loss with HDR output off only says
//! so in the log. Offscreen renderers, split-screen guests, dedicated servers and scripted starts
//! never write the marker or take it.
//!
//! A graphics API held after a start that hung picking a GPU or crashed in the driver is kept
//! in a file of its own (`api_hold`), shared with the launcher, and never replaces the player's
//! `graphicsApi`. A window's start settles it ([`start_api_hold`]); every settings load runs it
//! (`Graphics::apply_hold`); the log and Video Settings say it ([`api_held`]).
use super::api_hold::{self, Api};
use crate::graphics::{FILE, Graphics, GraphicsApi};
use std::sync::atomic::{AtomicBool, Ordering};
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

fn to_hold(api: GraphicsApi) -> Api {
    match api {
        GraphicsApi::Auto => Api::Auto,
        GraphicsApi::Vulkan => Api::Vulkan,
        GraphicsApi::Dx12 => Api::Dx12,
        GraphicsApi::OpenGl => Api::OpenGl,
    }
}

fn from_hold(api: Api) -> GraphicsApi {
    match api {
        Api::Auto => GraphicsApi::Auto,
        Api::Vulkan => GraphicsApi::Vulkan,
        Api::Dx12 => GraphicsApi::Dx12,
        Api::OpenGl => GraphicsApi::OpenGl,
    }
}

/// The APIs that failed during this recovery, which this run's device search must not fall
/// through to (`api_hold::Start::skip`).
static SKIP: std::sync::Mutex<Vec<GraphicsApi>> = std::sync::Mutex::new(Vec::new());
/// This run tries the player's API again: its first frame removes the hold.
static RETRYING: AtomicBool = AtomicBool::new(false);
/// This run holds an API and has yet to name the hardware's graphics drivers.
static NAMES_DRIVERS: AtomicBool = AtomicBool::new(false);

/// The settings directory of the window's start ([`arm_watchdog_dir`]).
fn hold_dir() -> Option<std::path::PathBuf> {
    WATCHDOG_DIR.lock().ok()?.clone()
}

/// What names this game build, for the hold's one retry on another build: the Nightly or the
/// release it was packaged as, else (a build from source) when its program was made.
pub fn build() -> Option<String> {
    use horizon_core::release::{NIGHTLY, RELEASE};
    NIGHTLY.or(RELEASE).map(str::to_owned).or_else(|| {
        let made = std::env::current_exe()
            .ok()?
            .metadata()
            .ok()?
            .modified()
            .ok()?;
        let seconds = made.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
        Some(format!("local {seconds}"))
    })
}

/// A window's start in `dir` on `os`, before the settings are loaded and a GPU is picked:
/// takes [`WATCHDOG_MARKER`] and settles the graphics API hold (`api_hold::game_start`).
/// `HORIZON_GRAPHICS_API` overrides the setting and the hold, so such a run settles nothing.
pub fn start_api_hold(dir: &std::path::Path, os: &str) {
    if GraphicsApi::from_env().is_some() {
        return;
    }
    let marker = dir.join(WATCHDOG_MARKER);
    let hung = std::fs::read_to_string(&marker).ok().and_then(|text| {
        let _ = std::fs::remove_file(&marker);
        text.lines()
            .find_map(|line| line.strip_prefix("api:"))
            .and_then(Api::from_name)
    });
    let start = api_hold::game_start(dir, build().as_deref(), os, hung);
    for note in &start.notes {
        log::warn!("Horizon renderer: {note}");
    }
    if let Some(held) = start.held {
        log::warn!(
            "Horizon renderer: graphics API held at {} after a start that crashed or hung in the graphics driver (graphicsApi is unchanged); {}",
            held.name(),
            if start.stays {
                "trying the setting again failed too, so it stays until the graphics driver changes or a Graphics API is chosen in Video Settings"
            } else {
                "the next game version tries the setting again, and so does choosing a Graphics API in Video Settings"
            }
        );
    }
    if let Ok(mut skip) = SKIP.lock() {
        *skip = start.skip.iter().copied().map(from_hold).collect();
    }
    RETRYING.store(start.pending, Ordering::Release);
    NAMES_DRIVERS.store(start.held.is_some(), Ordering::Release);
}

/// Whether this run's device search leaves `backends` out: an API that already failed during
/// the recovery the hold stands for.
pub(crate) fn skipped(backends: wgpu::Backends) -> bool {
    let api = if backends == wgpu::Backends::VULKAN {
        GraphicsApi::Vulkan
    } else if backends == wgpu::Backends::DX12 {
        GraphicsApi::Dx12
    } else if backends == wgpu::Backends::GL {
        GraphicsApi::OpenGl
    } else {
        return false;
    };
    SKIP.lock().is_ok_and(|skip| skip.contains(&api))
}

/// True once in a run that holds an API: its first device names the hardware's drivers
/// ([`settle_drivers`]).
pub(crate) fn names_drivers() -> bool {
    NAMES_DRIVERS.swap(false, Ordering::AcqRel)
}

/// The graphics `drivers` of the hardware the held API sees. Other ones than the hold was made
/// on drop it, so the player's API is tried again from the next start.
pub(crate) fn settle_drivers(drivers: &str) {
    if let Some(dir) = hold_dir()
        && api_hold::settle_drivers(&dir, drivers)
    {
        log::warn!(
            "Horizon renderer: the graphics drivers changed, so the held graphics API is dropped; the next start runs the Graphics API setting again"
        );
    }
}

/// The first frame was shown: a run that tried the player's API again drops the hold.
pub fn first_frame() {
    if RETRYING.swap(false, Ordering::AcqRel)
        && let Some(dir) = hold_dir()
    {
        api_hold::first_frame(&dir);
        log::info!(
            "Horizon renderer: the Graphics API setting works again, so the held graphics API is dropped"
        );
    }
}

/// The player closed the game before its first frame: a run that tried the player's API again
/// has learnt nothing, and the next start tries again.
pub fn closed_early() {
    if RETRYING.swap(false, Ordering::AcqRel)
        && let Some(dir) = hold_dir()
    {
        api_hold::closed_early(&dir);
    }
}

/// What Video Settings says beside Graphics API while one is held ([`Graphics::watchdog_api`]).
pub fn api_held(g: &Graphics) -> &'static str {
    match (g.watchdog_api, g.watchdog_stays) {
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

    /// The window's renderer runs on `driver`: a device-loss hold on another driver (an update,
    /// another GPU) is dropped, so HDR output is tried again. True when it changed.
    pub(crate) fn settle_safe_start(&mut self, driver: &str) -> bool {
        let other = self
            .safe_start
            .as_deref()
            .is_some_and(|held| held != driver);
        if other {
            self.safe_start = None;
        }
        other
    }

    /// Takes the graphics API hold beside the settings in `dir` (`api_hold`), read only: the
    /// held API runs ([`Graphics::effective_api`]) and `graphicsApi` stays the player's, also
    /// where the launcher wrote the held API into it for game builds without the hold.
    pub(crate) fn apply_hold(&mut self, dir: &std::path::Path) {
        if cfg!(target_os = "macos") {
            return;
        }
        if let Some(hold) = api_hold::game_load(dir, to_hold(self.api)) {
            self.api = from_hold(hold.over);
            self.watchdog_api = Some(from_hold(hold.held));
            self.watchdog_stays = hold.stays;
        }
    }

    /// The player chose a Graphics API: the hold is gone, here and in its file.
    pub(crate) fn drop_api_hold(&mut self) {
        if self.watchdog_api.take().is_some()
            && let Some(dir) = hold_dir()
        {
            api_hold::forget(&dir);
        }
        self.watchdog_stays = false;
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

    /// The watchdog's marker is written while the search still runs, never under
    /// `HORIZON_GRAPHICS_API` nor by a timeout that fires after the search ended.
    #[test]
    fn the_watchdog_marker_is_written_for_a_search_still_running() {
        let dir = scratch("watchdog_marker");
        arm_watchdog_dir(&dir);
        let running = AtomicBool::new(false);
        mark_watchdog_hang_with_env(&running, GraphicsApi::Vulkan, true);
        assert!(!dir.join(WATCHDOG_MARKER).exists());
        let done = AtomicBool::new(true);
        mark_watchdog_hang_with_env(&done, GraphicsApi::Vulkan, false);
        assert!(!dir.join(WATCHDOG_MARKER).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A settings load runs the held API and keeps the player's `graphicsApi`, also where the
    /// launcher wrote the held API into it; what it saves never holds the hold.
    #[test]
    fn a_settings_load_runs_the_held_api() {
        let dir = scratch("hold_load");
        std::fs::write(dir.join(FILE), "graphicsApi:dx12\nsky:false\n").unwrap();
        std::fs::write(
            dir.join(api_hold::FILE),
            "held:dx12\nsource:crash\nover:auto\nwrote:dx12\nfailed:vulkan\nretry:failed\n",
        )
        .unwrap();
        let g = Graphics::load(&dir);
        if cfg!(target_os = "macos") {
            assert_eq!((g.api, g.watchdog_api), (GraphicsApi::Dx12, None));
        } else {
            assert_eq!(
                (g.api, g.effective_api()),
                (GraphicsApi::Auto, GraphicsApi::Dx12)
            );
            assert!(g.watchdog_stays && !g.sky);
            assert!(api_held(&g).starts_with("Starts keep crashing"));
            let saved = g.serialize();
            assert!(saved.contains("graphicsApi:auto\n") && !saved.contains("watchdog"));
            // The player's own DirectX 12, with no hold, stays what it is.
            std::fs::remove_file(dir.join(api_hold::FILE)).unwrap();
            let own = Graphics::load(&dir);
            assert_eq!((own.api, own.watchdog_api), (GraphicsApi::Dx12, None));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The hold's names for the APIs are the settings' own.
    #[test]
    fn the_hold_names_apis_as_the_settings_do() {
        for api in GraphicsApi::ALL {
            assert_eq!(from_hold(to_hold(api)), api);
            assert_eq!(to_hold(api).name(), api.name());
        }
    }
}
