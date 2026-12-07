//! How the launcher reaches Horizon's signed lists and the files they pin (docs/security.md,
//! "Signed lists"): its record folder, the bases lists are asked from, bounded https fetches, and
//! downloads that try each base until the pinned bytes arrive.
use crate::backend;
use horizon_release_sign::{dist, dist_store};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Replaces the built-in bases: URL templates with `{tag}` and `{file}`, separated by spaces.
pub const DIST_VAR: &str = "HORIZON_DIST";
/// The most a `SHA256SUMS` may be.
pub const MAX_SUMS: u64 = 1 << 20;
/// The most a file fetched by name (no list gives its size) may be.
pub const MAX_BY_NAME: u64 = 4 << 30;
/// A list older than this shows a notice; nothing is refused for its age.
const STALE_DAYS: u64 = 14;

/// The bases lists are first fetched from: [`DIST_VAR`], else `DIST_BASES`. An invalid value is
/// refused, never replaced by the default.
pub fn built_in_bases() -> Result<Vec<String>, String> {
    bases_from(std::env::var(DIST_VAR).ok().as_deref())
}

fn bases_from(value: Option<&str>) -> Result<Vec<String>, String> {
    let Some(value) = value else {
        return Ok(horizon_addresses::DIST_BASES
            .iter()
            .map(|b| (*b).to_owned())
            .collect());
    };
    let bases: Vec<String> = value.split_whitespace().map(str::to_owned).collect();
    match bases
        .iter()
        .find(|b| !b.starts_with("https://") || !b.contains("{tag}") || !b.contains("{file}"))
    {
        _ if bases.is_empty() => Err(format!("{DIST_VAR} names no base.")),
        Some(bad) => Err(format!(
            "{DIST_VAR} has {bad:?}, which is not an https:// address with {{tag}} and {{file}}: \
             nothing is downloaded until it is fixed or removed."
        )),
        None => Ok(bases),
    }
}

/// `inner`, refused as soon as it goes past `limit` bytes.
pub(crate) struct AtMost<R> {
    inner: R,
    left: u64,
    limit: u64,
    url: String,
}

impl<R: Read> AtMost<R> {
    pub(crate) fn new(inner: R, limit: u64, url: &str) -> Self {
        Self {
            inner,
            left: limit,
            limit,
            url: url.to_owned(),
        }
    }
}

impl<R: Read> Read for AtMost<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        // At the limit one more byte is asked for: any byte there means the file is too long.
        let room = usize::try_from(self.left)
            .unwrap_or(usize::MAX)
            .clamp(1, buf.len());
        let n = self.inner.read(&mut buf[..room])?;
        if n as u64 > self.left {
            return Err(std::io::Error::other(format!(
                "{} is longer than {} bytes",
                self.url, self.limit
            )));
        }
        self.left -= n as u64;
        Ok(n)
    }
}

/// `url`'s body, through the player's proxy, following redirects to https only; None on a 404.
pub(crate) fn open(url: &str) -> Result<Option<ureq::Response>, String> {
    // Tests serve plain http on the loopback.
    open_with(&agent(url, !cfg!(test)), url)
}

/// The agent for `url`: `https_only` holds for every redirect too.
fn agent(url: &str, https_only: bool) -> ureq::Agent {
    crate::proxy::agent(
        ureq::AgentBuilder::new()
            .user_agent(&format!("horizon-launcher/{}", backend::VERSION))
            .https_only(https_only)
            .timeout_connect(std::time::Duration::from_secs(15))
            .timeout_read(std::time::Duration::from_secs(20)),
        url,
    )
    .build()
}

fn open_with(agent: &ureq::Agent, url: &str) -> Result<Option<ureq::Response>, String> {
    match crate::download_retry::get(&agent.get(url)).map_err(|e| *e) {
        Ok(response) => Ok(Some(response)),
        Err(ureq::Error::Status(404, _)) => Ok(None),
        Err(ureq::Error::Status(code, _)) => Err(format!("{url} answered {code}")),
        Err(ureq::Error::Transport(t)) => Err(format!("No connection: {t}")),
    }
}

use horizon_release_sign::dist_store::Anchor;
pub use horizon_release_sign::dist_store::Snapshot;

/// The roles an operation starts from: the stored checkpoint or the built-in roles, whichever is
/// newer ([`dist_store::starting_roles`]). A checkpoint that no longer verifies is an error.
pub fn starting_roles() -> Result<dist::Roles, String> {
    dist_store::starting_roles(&record_dir(), &Anchor::built_in())
}

/// Asks the bases for newer roles and lists ([`dist_store::refresh`]); what was verified before
/// stays.
pub fn refresh() -> Result<(), String> {
    let built_in = built_in_bases()?;
    dist_store::refresh(&record_dir(), &Anchor::built_in(), &built_in, |url, cap| {
        let response = open(url)?.ok_or_else(|| format!("{url} answered 404"))?;
        let mut body = Vec::new();
        AtMost::new(response.into_reader(), cap as u64, url)
            .read_to_end(&mut body)
            .map_err(|e| format!("Download interrupted: {e}"))?;
        Ok(body)
    })
    .map(drop)
}

/// The records as they are now, for one operation.
pub fn snapshot() -> Result<Snapshot, String> {
    dist_store::snapshot(&record_dir(), &Anchor::built_in())
}

/// `horizon-launcher dist-reset`: removes the list records and a roles checkpoint that no longer
/// verifies; a readable checkpoint stays, so the next refresh walks on from it. Nothing is
/// downloaded again before that refresh brings a list.
pub fn reset() -> Result<(), String> {
    reset_in(&record_dir(), &Anchor::built_in())
}

fn reset_in(dir: &Path, anchor: &Anchor) -> Result<(), String> {
    let state = dist_store::state_dir(dir, anchor);
    std::fs::create_dir_all(&state).map_err(|e| format!("{}: {e}", state.display()))?;
    let lock = std::fs::File::create(state.join(".lock")).map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| e.to_string())?;
    let mut gone = vec!["releases.json", "registry.json"];
    if dist_store::starting_roles(dir, anchor).is_err() {
        gone.push("roles.json");
    }
    for name in gone {
        match std::fs::remove_file(state.join(name)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("{}: {e}", state.join(name).display()))
            }
            _ => {}
        }
    }
    Ok(())
}

/// Where the launcher keeps its verified roles and lists.
pub fn record_dir() -> PathBuf {
    backend::data_dir().join("dist")
}

/// The notice a list signed at `issued_at` shows when it is more than [`STALE_DAYS`] old at `now`
/// (Unix seconds). Its age only shows: nothing is refused for it.
pub fn stale_notice(issued_at: Option<&str>, now: u64) -> Option<String> {
    let days = now.checked_sub(unix_seconds(issued_at?)?)? / 86_400;
    (days > STALE_DAYS).then(|| {
        crate::i18n::trf(
            "Horizon's update list is {days} days old.",
            &[("days", &days.to_string())],
        )
    })
}

/// `2026-12-07T10:00:00Z` (RFC 3339 in UTC) as Unix seconds; anything else is None.
fn unix_seconds(text: &str) -> Option<u64> {
    let num = |range: std::ops::Range<usize>| -> Option<u64> {
        let part = text.get(range)?;
        part.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let b = text.as_bytes();
    if text.len() != 20 || [b[4], b[7], b[10], b[13], b[16], b[19]] != *b"--T::Z" {
        return None;
    }
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, min, s) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || h > 23 || min > 59 || s > 60 {
        return None;
    }
    // Days from 1970-01-01 to the date (Howard Hinnant's days_from_civil).
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y / 400;
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some((days.checked_sub(719_468)?) * 86_400 + h * 3600 + min * 60 + s)
}

/// `(tag, name)` open from the first of `bases` that has it; None when none has it.
pub fn open_from(
    bases: &[String],
    tag: &str,
    name: &str,
) -> Result<Option<(String, ureq::Response)>, String> {
    let mut failed = None;
    for base in bases {
        let url = dist::fill(base, tag, name);
        match open(&url) {
            Ok(Some(response)) => return Ok(Some((url, response))),
            Ok(None) => {}
            Err(e) => failed = Some(e),
        }
    }
    failed.map_or(Ok(None), Err)
}

/// `(tag, name)` whole from the first of `bases` that has it, at most `limit` bytes.
pub fn small_from(
    bases: &[String],
    tag: &str,
    name: &str,
    limit: u64,
) -> Result<Option<Vec<u8>>, String> {
    let Some((url, response)) = open_from(bases, tag, name)? else {
        return Ok(None);
    };
    let mut body = Vec::new();
    AtMost::new(response.into_reader(), limit, &url)
        .read_to_end(&mut body)
        .map_err(|e| format!("Download interrupted: {e}"))?;
    Ok(Some(body))
}

/// Saves `(tag, name)` as `to` from the first of `bases` whose bytes have `sha256` and are `size`
/// long (None: any length up to [`MAX_BY_NAME`]); a base that fails gives way to the next.
/// `stop` is asked before each chunk ([`backend::save_checked_until`]).
pub fn download(
    bases: &[String],
    tag: &str,
    pin: (&str, &str, Option<u64>),
    to: &Path,
    progress: &impl Fn(f32),
    stop: &dyn Fn() -> Result<(), String>,
) -> Result<(), String> {
    let (name, sha256, size) = pin;
    let mut failed = format!("{tag}/{name} is on none of Horizon's download hosts.");
    for base in bases {
        let url = dist::fill(base, tag, name);
        let saved = open(&url).and_then(|r| {
            let r = r.ok_or_else(|| format!("{url} answered 404"))?;
            let shown = size.or_else(|| r.header("Content-Length")?.parse().ok());
            let reader = AtMost::new(r.into_reader(), size.unwrap_or(MAX_BY_NAME), &url);
            backend::save_checked_until(
                reader,
                shown.unwrap_or(0),
                name,
                sha256,
                to,
                progress,
                stop,
            )
        });
        match saved {
            Ok(()) => return Ok(()),
            Err(e) => {
                stop()?;
                failed = e;
            }
        }
    }
    Err(failed)
}

#[cfg(test)]
#[path = "dist/tests.rs"]
pub(crate) mod tests;
