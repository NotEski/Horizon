//! GitHub's REST API, as the launcher reads it: release lists, releases by tag, commits.
//!
//! Without a token GitHub allows 60 API calls an hour per address, and players behind a shared one
//! (a school, a dorm, a carrier's NAT) spend them together. So:
//! - every answer is kept on disk (`<data>/cache/github/`) and read again without asking for
//!   [`FRESH_SECS`]: a launcher started a few times in a row, or several pages asking for the same
//!   list, spend one call. After that the read is a conditional request with the saved ETag. An
//!   anonymous 304 still counts against the hour (measured 2026-11-01), so that only saves the
//!   download; with `HORIZON_GITHUB_TOKEN` (CI) a 304 is free;
//! - when GitHub answers with its rate limit (or not at all), Horizon's own repository is read
//!   through Kira's public mirror ([`MIRROR`], kira's `src/launcher-github.js`), which caches
//!   GitHub's answers for everyone;
//! - when both fail, the last answer kept on disk is used, else the error says what happened.
//!
//! While GitHub hides Horizon's repository (404 to every read), its release list and its releases
//! by tag come from Horizon's download mirror instead ([`crate::release_mirror`]).
//!
//! Release files are not read here: their `browser_download_url` (github.com, then
//! release-assets.githubusercontent.com) is not part of the API and has no such limit.
use crate::backend;
use sha2::Digest;
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) const API: &str = "https://api.github.com";
/// Kira's read-only mirror of Horizon's release reads. `HORIZON_GITHUB_MIRROR` replaces it (an
/// empty value turns it off).
pub const MIRROR: &str = "https://mcp.playhorizon.dev/github/public";

/// How long a saved answer is used without asking again: the launcher looks for releases every
/// [`backend::CHECK_EVERY`], so a few minutes late at worst.
pub const FRESH_SECS: u64 = 5 * 60;

/// How long one source may take to start answering, its connection included. With only the
/// agent's limits (15 s to connect, 60 s for each read) a source that took the request and said
/// nothing held the release list for two minutes, GitHub's turn and the mirror's one after the
/// other (#18074). The body is then read for as long as it keeps coming, each read under the
/// agent's limit: the release list is about 2 MB, which a slow line takes most of a minute to
/// bring. Tests wait less.
const HEADERS: std::time::Duration =
    std::time::Duration::from_secs(if cfg!(test) { 1 } else { 20 });

/// What one source answered.
#[derive(Debug)]
pub(crate) enum Answer {
    /// 200, with the ETag GitHub gave (none from the mirror).
    Fresh(serde_json::Value, Option<String>),
    /// 304: the copy on disk is still current.
    NotModified,
    NotFound,
    /// 429, or 403 with GitHub's rate-limit headers.
    RateLimited,
    /// Any other status, or no connection: the error to show.
    Failed(String),
}

/// GitHub's JSON for a required resource. Missing resources are reported as errors.
pub fn json(url: &str) -> Result<serde_json::Value, String> {
    json_optional(url)?.ok_or_else(|| format!("{url} answered 404"))
}

/// GitHub's JSON when the resource may not exist, such as a repository's latest release.
/// A 404 is None, distinct from a connection or rate-limit failure.
pub fn json_optional(url: &str) -> Result<Option<serde_json::Value>, String> {
    Ok(now_sourced(url, false)?.map(|(body, _)| body))
}

/// [`json_optional`] for releases (a list, or one by tag): each release in it marked with where it
/// came from ([`marked`]), which decides whether it may be installed.
pub fn release_json(url: &str) -> Result<Option<serde_json::Value>, String> {
    Ok(now_sourced(url, false)?.map(|(body, source)| marked(body, source)))
}

/// [`release_json`] as GitHub or the mirror answer it now, never a copy kept on disk (fresh or
/// not): for a list that must be current, such as after a download that failed its check.
pub fn release_json_from_network(url: &str) -> Result<Option<serde_json::Value>, String> {
    Ok(now_sourced(url, true)?.map(|(body, source)| marked(body, source)))
}

fn now_sourced(
    url: &str,
    network_only: bool,
) -> Result<Option<(serde_json::Value, backend::Source)>, String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    sourced(
        url,
        &cache_dir(),
        now,
        network_only,
        github,
        mirror,
        releases,
        hidden,
    )
}

/// The key [`marked`] sets on every release object.
const SOURCE: &str = "horizon_source";

/// `body` (a release, or a list of them) with every release marked as from `source`, whatever
/// mark it came with: a mark in an answer is never trusted.
pub(crate) fn marked(mut body: serde_json::Value, source: backend::Source) -> serde_json::Value {
    let name = match source {
        backend::Source::GitHub => "github",
        backend::Source::Kira => "kira",
        backend::Source::Mirror => "mirror",
        backend::Source::Offline => "offline",
    };
    let mark = |release: &mut serde_json::Value| {
        if let Some(release) = release.as_object_mut() {
            release.insert(SOURCE.into(), name.into());
        }
    };
    match &mut body {
        serde_json::Value::Array(list) => list.iter_mut().for_each(mark),
        one => mark(one),
    }
    body
}

/// Where `release` came from, as [`marked`] says; unmarked, GitHub.
pub(crate) fn source_of(release: &serde_json::Value) -> backend::Source {
    match release[SOURCE].as_str() {
        Some("kira") => backend::Source::Kira,
        Some("mirror") => backend::Source::Mirror,
        Some("offline") => backend::Source::Offline,
        _ => backend::Source::GitHub,
    }
}

/// [`json`] with its cache folder, the time (Unix seconds) and its two sources given (tests).
#[cfg(test)]
pub(crate) fn json_with(
    url: &str,
    cache: &Path,
    now: u64,
    github: impl Fn(&str, Option<&str>) -> Answer,
    mirror: impl Fn(&str) -> Answer,
) -> Result<Option<serde_json::Value>, String> {
    json_with_mode(url, cache, now, false, github, mirror)
}

/// [`json_with`]; `network_only`: a copy on disk is never the answer, only its ETag is sent.
#[cfg(test)]
pub(crate) fn json_with_mode(
    url: &str,
    cache: &Path,
    now: u64,
    network_only: bool,
    github: impl Fn(&str, Option<&str>) -> Answer,
    mirror: impl Fn(&str) -> Answer,
) -> Result<Option<serde_json::Value>, String> {
    json_with_sources(
        url,
        cache,
        now,
        network_only,
        github,
        mirror,
        |_| None,
        || Some(false),
    )
}

/// [`sourced`] without where the answer came from.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn json_with_sources(
    url: &str,
    cache: &Path,
    now: u64,
    network_only: bool,
    github: impl Fn(&str, Option<&str>) -> Answer,
    mirror: impl Fn(&str) -> Answer,
    releases: impl Fn(&str) -> Option<Answer>,
    hidden: impl Fn() -> Option<bool>,
) -> Result<Option<serde_json::Value>, String> {
    let answer = sourced(
        url,
        cache,
        now,
        network_only,
        github,
        mirror,
        releases,
        hidden,
    )?;
    Ok(answer.map(|(body, _)| body))
}

/// A read with its cache folder, the time (Unix seconds) and its sources given: GitHub, Kira's
/// `mirror`, and Horizon's download mirror. `hidden` says whether the download mirror may answer
/// now: Some(true) when it is on and GitHub hides the repository, None when GitHub couldn't be
/// asked. While hidden, when GitHub answers a read of Horizon's repository with 404 or its rate
/// limit, `releases` answers instead of `mirror` (`release_mirror::api_answer`; None: it has
/// nothing for that read), and a copy it gave earlier may be used, with only the releases the
/// launcher lists (`release_mirror::still_listed`). While GitHub couldn't be asked, such a copy is
/// only the last resort, once GitHub and `mirror` both failed (a player offline keeps the list);
/// while GitHub shows the repository, or the mirror is off, it is never the answer and is removed,
/// and an answer the mirror gives once GitHub shows the repository is dropped. A 404 from
/// GitHub while it shows the repository is the answer. `network_only`: a copy on disk is never the
/// answer, only its ETag is sent.
///
/// With the answer, where it came from: GitHub (a copy of its answer or Kira's taken within
/// [`FRESH_SECS`] included), Kira, the download mirror (a copy it gave included), or a copy kept
/// on disk given as the last resort.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sourced(
    url: &str,
    cache: &Path,
    now: u64,
    network_only: bool,
    github: impl Fn(&str, Option<&str>) -> Answer,
    mirror: impl Fn(&str) -> Answer,
    releases: impl Fn(&str) -> Option<Answer>,
    hidden: impl Fn() -> Option<bool>,
) -> Result<Option<(serde_json::Value, backend::Source)>, String> {
    use backend::Source;
    let copy = |k: &Kept| match k.mirror {
        true => Source::Mirror,
        false => Source::GitHub,
    };
    let file = cache.join(cache_name(url));
    // A copy the download mirror gave counts only while that mirror may answer (or GitHub couldn't
    // be asked), and only with the releases this launcher lists (it may have been saved by a build
    // with another list). Once GitHub shows the repository (or the mirror is off) every such copy
    // is removed, not passed over: GitHub later not answering must not bring one back as the last
    // resort. Found when the gate is asked anyway, or when GitHub answers a read of the repository.
    let kept = read_kept(&file, url)
        .filter(|k| !k.mirror || !forgotten(cache, &file, &hidden))
        .and_then(|mut k| {
            if k.mirror {
                k.body = crate::release_mirror::still_listed(k.body)?;
            }
            Some(k)
        });
    // Only while GitHub hides the repository is a copy the download mirror gave the answer
    // without asking GitHub first.
    let fresh = kept
        .as_ref()
        .filter(|k| !network_only && (!k.mirror || hidden() == Some(true)));
    if let Some(k) = fresh {
        // A copy saved "later" than now (the clock was set back) is not trusted as fresh.
        if now >= k.saved && now - k.saved < FRESH_SECS {
            return Ok(Some((k.body.clone(), copy(k))));
        }
    }
    let etag = kept
        .as_ref()
        .map(|k| k.etag.as_str())
        .filter(|e| !e.is_empty());
    let answer = github(url, etag);
    let not_found = matches!(answer, Answer::NotFound);
    // GitHub was reached and gave no answer (404, or its rate limit): it may hide the repository.
    let reached = not_found || matches!(answer, Answer::RateLimited);
    let why = match answer {
        Answer::Fresh(body, etag) => {
            if is_horizons(url) {
                forget_mirror_copies(cache);
            }
            write_kept(&file, url, etag.as_deref().unwrap_or(""), &body, now, false);
            return Ok(Some((body, Source::GitHub)));
        }
        Answer::NotModified => match kept {
            Some(k) => {
                write_kept(&file, url, &k.etag, &k.body, now, k.mirror);
                let source = copy(&k);
                return Ok(Some((k.body, source)));
            }
            // A 304 to a request that had no ETag: can't happen, but don't trust it.
            None => "GitHub answered 304 without a saved copy".to_owned(),
        },
        Answer::NotFound => HIDDEN.to_owned(),
        Answer::RateLimited => RATE_LIMITED.to_owned(),
        Answer::Failed(e) => e,
    };
    // Asked again once the answer is in: GitHub may have shown the repository meanwhile, and then
    // the answer is neither saved nor given.
    let served = (reached && is_horizons(url) && hidden() == Some(true))
        .then(|| releases(url))
        .flatten()
        .filter(|_| hidden() != Some(false));
    if not_found && served.is_none() {
        return Ok(None);
    }
    let download_mirror = served.is_some();
    let answer = match served {
        Some(answer) => Some(answer),
        None => mirror_url(url).map(|m| mirror(&m)),
    };
    let from_mirror = match answer {
        Some(Answer::Fresh(body, _)) => {
            write_kept(&file, url, "", &body, now, download_mirror);
            let source = match download_mirror {
                true => Source::Mirror,
                false => Source::Kira,
            };
            return Ok(Some((body, source)));
        }
        Some(Answer::NotFound) => return Ok(None),
        Some(Answer::RateLimited) => Some("too many requests from this network".to_owned()),
        Some(Answer::Failed(e)) => Some(e),
        Some(Answer::NotModified) => Some("an unexpected 304".to_owned()),
        None => None,
    };
    // Asked again: GitHub may have been found showing the repository (or the mirror turned off)
    // while the requests above were out, and then a copy the download mirror gave is gone.
    if let Some(k) =
        kept.filter(|k| !network_only && (!k.mirror || !forgotten(cache, &file, &hidden)))
    {
        return Ok(Some((k.body, Source::Offline)));
    }
    Err(match from_mirror {
        Some(m) => format!(
            "{why}, and Horizon's mirror of GitHub couldn't help either ({m}). Try again in a few minutes."
        ),
        None => why,
    })
}

/// Whether the copy the download mirror gave, saved at `file`, is gone for good: the mirror may not
/// answer (GitHub shows the repository, or the mirror is off), so it is removed, and every other
/// one in `cache` with it.
fn forgotten(cache: &Path, file: &Path, hidden: &impl Fn() -> Option<bool>) -> bool {
    let gone = hidden() == Some(false);
    if gone {
        let _ = std::fs::remove_file(file);
        forget_mirror_copies(cache);
    }
    gone
}

/// Beside the kept answers: there since every copy the download mirror gave was last removed
/// ([`forget_mirror_copies`]); saving one removes it.
const SWEPT: &str = "mirror-copies-removed";

/// Removes every copy the download mirror gave from the kept answers in `cache`, unless none was
/// saved since they last were ([`SWEPT`]).
fn forget_mirror_copies(cache: &Path) {
    #[derive(serde::Deserialize)]
    struct Saved {
        #[serde(default)]
        mirror: bool,
    }
    let swept = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(cache.join(SWEPT));
    // There already, or nothing is kept at all.
    if swept.is_err() {
        return;
    }
    for entry in fs::read_dir(cache).into_iter().flatten().flatten() {
        use std::io::Read;
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let mut bytes = Vec::new();
        let read = fs::File::open(&path).and_then(|f| f.take(MAX_KEPT + 1).read_to_end(&mut bytes));
        let mirror =
            read.is_ok() && serde_json::from_slice::<Saved>(&bytes).is_ok_and(|saved| saved.mirror);
        if mirror {
            let _ = fs::remove_file(&path);
        }
    }
}

const RATE_LIMITED: &str = "GitHub's rate limit was reached for your network";
const HIDDEN: &str = "GitHub doesn't show Horizon's repository";

/// Whether `url` reads Horizon's own repository (`backend::REPO`).
fn is_horizons(url: &str) -> bool {
    url.strip_prefix(API)
        .is_some_and(|path| path.starts_with(&format!("/repos/{}/", backend::REPO)))
}

/// Horizon's download mirror's answer for `url`, when it serves that read: the built-in releases
/// from its `releases.json`, and the game builds the signed mirror catalog lists
/// ([`crate::mirror_catalog`]).
fn releases(url: &str) -> Option<Answer> {
    let answer = crate::release_mirror::api_answer(
        url,
        &crate::release_mirror::base()?,
        crate::release_mirror::RELEASES,
        mirror_index,
    )?;
    Some(crate::mirror_catalog::with_builds(
        url,
        answer,
        crate::mirror_catalog::binding().bound().as_deref(),
    ))
}

/// Horizon's download mirror's `releases.json`, read with its own agent: a redirect is refused.
/// Asked only while GitHub hides Horizon, as every request to the mirror is
/// (`release_mirror::get`): the gate is asked before the request's worker starts, and by the
/// worker again right before it sends.
pub(crate) fn mirror_index(url: &str) -> Answer {
    let hidden = || crate::mirror_catalog::gate() == crate::release_mirror::Gate::Hidden;
    match call_while(crate::release_mirror::agent(url).get(url), url, hidden) {
        Ok(r) if (300..400).contains(&r.status()) => {
            Answer::Failed(crate::release_mirror::redirected(url))
        }
        Ok(r) => index_body(r.into_reader(), url),
        Err(answer) => answer,
    }
}

/// The mirror's `releases.json` from `body`, refused past
/// [`crate::release_mirror::MAX_INDEX`] before any of it is parsed.
pub(crate) fn index_body(body: impl std::io::Read, url: &str) -> Answer {
    use std::io::Read;
    let limit = crate::release_mirror::MAX_INDEX;
    let mut bytes = Vec::new();
    if let Err(e) = body.take(limit + 1).read_to_end(&mut bytes) {
        return Answer::Failed(e.to_string());
    }
    if bytes.len() as u64 > limit {
        return Answer::Failed(format!(
            "{url} on Horizon's download mirror is longer than {limit} bytes, so its release list \
             wasn't read."
        ));
    }
    match serde_json::from_slice(&bytes) {
        Ok(body) => Answer::Fresh(body, None),
        Err(e) => Answer::Failed(format!("{url}: {e}")),
    }
}

/// Whether the download mirror may answer: None while GitHub couldn't be asked
/// ([`crate::release_mirror::Gate::Unknown`]: what was kept stays, nothing new is fetched).
fn hidden() -> Option<bool> {
    if crate::release_mirror::base().is_none() {
        return Some(false);
    }
    crate::release_mirror::gate().known()
}

/// The mirror's URL for an API URL it serves (Horizon's own repository), or None.
pub(crate) fn mirror_url(url: &str) -> Option<String> {
    mirror_url_with(url, &mirror_base())
}

fn mirror_url_with(url: &str, base: &str) -> Option<String> {
    let path = url.strip_prefix(API)?;
    (!base.is_empty() && is_horizons(url)).then(|| format!("{}{path}", base.trim_end_matches('/')))
}

fn mirror_base() -> String {
    match mirror_base_of(std::env::var_os("HORIZON_GITHUB_MIRROR")) {
        Ok(base) => base,
        Err(refused) => {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| eprintln!("{refused}"));
            String::new()
        }
    }
}

/// [`mirror_base`] for `HORIZON_GITHUB_MIRROR`'s value: [`MIRROR`] when unset, empty (off) when
/// empty, refused as [`crate::release_mirror::address_of`] refuses an address.
fn mirror_base_of(value: Option<std::ffi::OsString>) -> Result<String, String> {
    crate::release_mirror::address_of(
        "HORIZON_GITHUB_MIRROR",
        MIRROR,
        "Kira's mirror of GitHub",
        value,
    )
    .map(Option::unwrap_or_default)
}

/// GitHub itself, with the saved ETag when there is one.
fn github(url: &str, etag: Option<&str>) -> Answer {
    let mut request = backend::agent(url).get(url);
    // CI runners share addresses and hit GitHub's anonymous rate limit; they pass their own token.
    if let Some(token) = std::env::var("HORIZON_GITHUB_TOKEN")
        .ok()
        .filter(|t| !t.is_empty())
    {
        request = request.set("Authorization", &format!("Bearer {token}"));
    }
    if let Some(etag) = etag {
        request = request.set("If-None-Match", etag);
    }
    match call(request, url) {
        Ok(r) if r.status() == 304 => Answer::NotModified,
        Ok(r) => {
            let etag = r.header("ETag").map(str::to_owned);
            match r.into_json() {
                Ok(body) => Answer::Fresh(body, etag),
                Err(e) => Answer::Failed(e.to_string()),
            }
        }
        Err(answer) => answer,
    }
}

fn mirror(url: &str) -> Answer {
    match call(backend::agent(url).get(url), url) {
        Ok(r) => match r.into_json() {
            Ok(body) => Answer::Fresh(body, None),
            Err(e) => Answer::Failed(e.to_string()),
        },
        Err(answer) => answer,
    }
}

/// `request`'s response once its headers are in, or the source's failure; one that takes
/// longer than [`HEADERS`] fails.
fn call(request: ureq::Request, url: &str) -> Result<ureq::Response, Answer> {
    call_while(request, url, || true)
}

/// [`call`], sent only while `may` says so: asked here, and again on the worker thread right
/// before the request goes out. When it says no, nothing is sent.
fn call_while(
    request: ureq::Request,
    url: &str,
    may: impl Fn() -> bool + Send + Sync + 'static,
) -> Result<ureq::Response, Answer> {
    let not_asked = || {
        Answer::Failed(format!(
            "{url} was not asked: GitHub no longer hides Horizon, so its mirror isn't used"
        ))
    };
    if !may() {
        return Err(not_asked());
    }
    let (sent, response) = std::sync::mpsc::channel();
    // A late request is left to end on its own, within the agent's limits (15 s to connect, 60 s
    // for a read); what it brings back is dropped.
    std::thread::spawn(move || {
        let _ = sent.send(if may() { Some(request.call()) } else { None });
    });
    match response.recv_timeout(HEADERS) {
        Ok(Some(Ok(r))) => Ok(r),
        Ok(Some(Err(e))) => Err(failure(url, e)),
        Ok(None) => Err(not_asked()),
        Err(_) => Err(Answer::Failed(format!(
            "No connection: {url} didn't answer within {} s",
            HEADERS.as_secs()
        ))),
    }
}

fn failure(url: &str, e: ureq::Error) -> Answer {
    match e {
        ureq::Error::Status(404, _) => Answer::NotFound,
        ureq::Error::Status(code, r) if rate_limited(code, |h| r.header(h).map(str::to_owned)) => {
            Answer::RateLimited
        }
        ureq::Error::Status(code, _) => Answer::Failed(format!("{url} answered {code}")),
        ureq::Error::Transport(t) => Answer::Failed(format!("No connection: {t}")),
    }
}

/// Whether a status with these headers is GitHub's rate limit: always a 429; a 403 only with
/// `x-ratelimit-remaining: 0` (the hourly limit) or `retry-after` (the secondary one), since a 403
/// can also be a refusal.
pub(crate) fn rate_limited(code: u16, header: impl Fn(&str) -> Option<String>) -> bool {
    code == 429
        || (code == 403
            && (header("x-ratelimit-remaining").as_deref() == Some("0")
                || header("retry-after").is_some()))
}

fn cache_dir() -> PathBuf {
    backend::data_dir().join("cache").join("github")
}

fn cache_name(url: &str) -> String {
    let hash = sha2::Sha256::digest(url.as_bytes());
    let hex: String = hash[..12].iter().map(|b| format!("{b:02x}")).collect();
    format!("{hex}.json")
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Kept {
    url: String,
    /// GitHub's ETag, or empty (the mirror's answers, or GitHub gave none).
    etag: String,
    /// When it was saved or last confirmed (Unix seconds).
    saved: u64,
    body: serde_json::Value,
    /// Horizon's download mirror gave it (`sourced`): used only while that mirror may
    /// answer, or, while GitHub couldn't be asked, as the last resort. Copies saved before this
    /// field are GitHub's or Kira's.
    #[serde(default)]
    mirror: bool,
}

/// GitHub's (or Kira's) answer to `url` kept on disk, however old, without asking anyone; never one
/// the download mirror gave. Its releases are marked offline ([`marked`]).
pub(crate) fn kept(url: &str) -> Option<serde_json::Value> {
    read_kept(&cache_dir().join(cache_name(url)), url)
        .filter(|k| !k.mirror)
        .map(|k| marked(k.body, backend::Source::Offline))
}

/// The most a kept answer may be on disk: an answer past it is dropped, not read whole or parsed.
const MAX_KEPT: u64 = 2 * crate::release_mirror::MAX_INDEX;

fn read_kept(file: &Path, url: &str) -> Option<Kept> {
    use std::io::Read;
    let mut bytes = Vec::new();
    fs::File::open(file)
        .ok()?
        .take(MAX_KEPT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_KEPT {
        return None;
    }
    let kept: Kept = serde_json::from_slice(&bytes).ok()?;
    // A copy the download mirror gave came within `MAX_INDEX` (an older build kept any size): one
    // past it, beside its few bytes of url and ETag, is dropped.
    let mirror_too_long =
        kept.mirror && bytes.len() as u64 > crate::release_mirror::MAX_INDEX + 4096;
    (kept.url == url && !mirror_too_long).then_some(kept)
}

/// Saves an answer for the next reads; a failure only costs that saving.
fn write_kept(
    file: &Path,
    url: &str,
    etag: &str,
    body: &serde_json::Value,
    saved: u64,
    mirror: bool,
) {
    let kept = Kept {
        url: url.to_owned(),
        etag: etag.to_owned(),
        saved,
        body: body.clone(),
        mirror,
    };
    let Some(dir) = file.parent() else { return };
    let Ok(text) = serde_json::to_vec(&kept) else {
        return;
    };
    let partial = file.with_extension("partial");
    if fs::create_dir_all(dir).is_ok() && fs::write(&partial, text).is_ok() {
        let _ = fs::rename(&partial, file);
    }
    if mirror {
        let _ = fs::remove_file(dir.join(SWEPT));
    }
}

#[cfg(test)]
#[path = "github/tests.rs"]
mod tests;
