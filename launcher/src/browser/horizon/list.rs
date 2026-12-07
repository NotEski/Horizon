//! The registry index through Horizon's signed registry list (mirror v2, #21270): the list verified for this
//! operation pins the index's SHA-256 and size; the index is fetched as `(objects, <sha256>)` from the list's bases
//! and kept in the game folder by that digest (`index::record`), where the game reads it too.
use horizon_platform::mod_package::index::record::{self, Pin, Record};
use horizon_release_sign::dist::{self, Body, Kind, List};
use horizon_release_sign::dist_store::{self, Anchor};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The launcher's dist records.
fn records() -> PathBuf {
    crate::backend::data_dir().join("dist")
}

/// A registry list as verified at the start of one operation: what the index must be, and where the files it lists
/// may come from. An operation keeps it to the end, whatever a refresh meanwhile verifies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verified {
    epoch: u64,
    seq: u64,
    pub(super) pin: Pin,
    bases: Vec<String>,
}

impl Verified {
    pub(super) fn of(list: &List) -> Result<Self, String> {
        let Body::Registry(registry) = &list.body else {
            return Err("Horizon's registry list isn't a registry list.".into());
        };
        Ok(Verified {
            epoch: list.epoch,
            seq: list.seq,
            pin: Pin {
                sha256: registry.index.sha256.clone(),
                size: registry.index.size,
            },
            bases: registry.bases.clone(),
        })
    }

    fn record(&self) -> Record {
        Record {
            epoch: self.epoch,
            seq: self.seq,
            index: self.pin.clone(),
        }
    }

    /// Whether `url` is under one of the list's bases: its origin and path up to the first `{`, so a base on a
    /// shared host allows only its own folder. A path that could climb out of it (`..`, `.`, `\`, `%2e`) never is.
    pub fn allows(&self, url: &str) -> bool {
        let path = url.split(['?', '#']).next().unwrap_or(url);
        let climbs = path.contains('\\')
            || path.to_ascii_lowercase().contains("%2e")
            || path.split('/').any(|s| s == "." || s == "..");
        !climbs
            && self
                .bases
                .iter()
                .filter_map(|b| prefix(b))
                .any(|p| url.starts_with(p))
    }
}

/// `https://<host>/<path up to the last / before the first {>`; None for anything else.
fn prefix(base: &str) -> Option<&str> {
    let head = &base[..base.find('{').unwrap_or(base.len())];
    let after = head.strip_prefix("https://")?;
    let host = &after[..after.find('/')?];
    if host.is_empty() || host.contains('@') {
        return None;
    }
    head.rfind('/').map(|end| &head[..=end])
}

/// The registry list in the snapshot, verified without the network. When there is none (never fetched, superseded,
/// damaged), `home`'s copy is cleared too, so the game stops reading the last one.
pub(super) fn verified(records: &Path, anchor: &Anchor, home: &Path) -> Result<Verified, String> {
    let list = dist_store::snapshot(records, anchor)
        .and_then(|s| s.list(Kind::Registry).cloned())
        .and_then(|list| Verified::of(&list));
    if list.is_err() {
        withdraw(home);
    }
    list
}

/// Removes `home`'s copy, so the game reads none. Looked for without the install lock first: until the registry
/// list is published there is none, and an operation shouldn't wait on an install for nothing.
fn withdraw(home: &Path) {
    if matches!(record::stored(home), Ok(None)) {
        return;
    }
    if let Err(e) = record::clear(home) {
        eprintln!("Horizon: the game folder's registry record wasn't cleared: {e}");
    }
}

/// When the dist records were last refreshed from the network.
static REFRESHED: Mutex<Option<Instant>> = Mutex::new(None);

/// The registry list for an operation on `home`: the records are refreshed from the network when the last refresh
/// is ten minutes old, and the local snapshot is read every time.
pub fn current(home: &Path) -> Result<Verified, String> {
    let built_in: Vec<String> = horizon_addresses::DIST_BASES
        .iter()
        .map(|b| b.to_string())
        .collect();
    current_in(
        &records(),
        &Anchor::built_in(),
        &built_in,
        home,
        &get,
        super::FRESH,
    )
}

/// [`current`] from these records, trust anchor, built-in bases and fetch, refreshing when the last refresh is
/// `fresh` old. Offline or refused, the list already verified stays.
pub(super) fn current_in(
    records: &Path,
    anchor: &Anchor,
    built_in: &[String],
    home: &Path,
    get: &Get<'_>,
    fresh: Duration,
) -> Result<Verified, String> {
    let due = {
        let mut at = REFRESHED.lock().unwrap();
        let due = at.is_none_or(|at| at.elapsed() >= fresh);
        if due {
            *at = Some(Instant::now());
        }
        due
    };
    let refreshed = !due
        || dist_store::refresh(records, anchor, built_in, |url, cap| get(url, cap as u64)).is_ok();
    let list = verified(records, anchor, home);
    // Offline with nothing verified yet: the next operation tries the network again.
    if !refreshed && list.is_err() {
        *REFRESHED.lock().unwrap() = None;
    }
    list
}

/// A fetch of a URL's body, at most so many bytes.
pub(super) type Get<'a> = dyn Fn(&str, u64) -> Result<Vec<u8>, String> + 'a;

/// The index `list` pins: kept in `home`, else fetched from its bases; `home`'s copy is made `list`'s, or removed
/// when the index can't be had.
pub(super) fn text(home: &Path, list: &Verified, get: &Get<'_>) -> Result<String, String> {
    let pin = &list.pin;
    if pin.size > record::MAX_INDEX {
        return Err(format!(
            "The registry index is larger than {} bytes.",
            record::MAX_INDEX
        ));
    }
    let own = record::read(home, Some(pin));
    let kept = own.is_ok();
    let text = match own.or_else(|_| fetch(list, get)) {
        Ok(text) => text,
        Err(e) => {
            withdraw(home);
            return Err(e);
        }
    };
    follow(home, list, &text, kept);
    Ok(text)
}

fn fetch(list: &Verified, get: &Get<'_>) -> Result<String, String> {
    let pin = &list.pin;
    let mut why = String::from("the registry list names no base");
    let bytes = list.bases.iter().find_map(|base| {
        match get(&dist::fill(base, "objects", &pin.sha256), pin.size) {
            Ok(b)
                if b.len() as u64 == pin.size
                    && horizon_release_sign::sha256_hex(&b) == pin.sha256 =>
            {
                Some(b)
            }
            Ok(_) => {
                why = format!("{base} serves another file");
                None
            }
            Err(e) => {
                why = e;
                None
            }
        }
    });
    let bytes = bytes.ok_or_else(|| format!("The registry index can't be fetched: {why}"))?;
    String::from_utf8(bytes).map_err(|_| "The registry index isn't text.".to_string())
}

/// Makes `home`'s copy `list`'s, unless `kept` (`text` is `home`'s own file) and its record names this list
/// already. A failure is logged, not returned: the verified bytes are in hand, and the game reads no copy rather
/// than a wrong one.
fn follow(home: &Path, list: &Verified, text: &str, kept: bool) {
    let record = list.record();
    if kept && record::stored(home).ok().flatten() == Some(record.clone()) {
        return;
    }
    match record::store(home, &record, text.as_bytes()) {
        // For games from before v2, which read only this path.
        Ok(()) => {
            let _ = fs::write(home.join(super::CACHE), text);
        }
        Err(e) => eprintln!("Horizon: the game folder's registry index wasn't written: {e}"),
    }
}

/// The index the verified list pins, never the network, with `home`'s copy made the list's: read from `home`, else
/// from the launcher's game folder. A pin whose file went (another launcher moved on and pruned it) is tried once
/// more on a fresh snapshot. When the pinned index isn't on this computer, `home`'s copy is cleared.
pub fn sync(home: &Path) -> Result<(Verified, String), String> {
    let (records, anchor) = (records(), Anchor::built_in());
    sync_in(
        &|| verified(&records, &anchor, home),
        &crate::backend::game_home(),
        home,
    )
}

/// [`sync`] by the lists `verify` reads, the launcher's game folder being `main`.
pub(super) fn sync_in(
    verify: &dyn Fn() -> Result<Verified, String>,
    main: &Path,
    home: &Path,
) -> Result<(Verified, String), String> {
    let mut retried = false;
    loop {
        let list = verify()?;
        let own = record::read(home, Some(&list.pin));
        let kept = own.is_ok();
        match own.or_else(|_| record::read(main, Some(&list.pin))) {
            Ok(text) => {
                follow(home, &list, &text, kept);
                return Ok((list, text));
            }
            Err(e) if retried => {
                withdraw(home);
                return Err(e);
            }
            Err(_) => retried = true,
        }
    }
}

/// `url`'s body, at most `max` bytes, over https only (redirects included).
pub(super) fn get(url: &str, max: u64) -> Result<Vec<u8>, String> {
    let spec = crate::proxy::spec_for(url);
    let agent = horizon_port_pack::net::keep("dist", spec.as_deref(), |proxy| {
        let builder = ureq::AgentBuilder::new()
            .https_only(true)
            .timeout_connect(std::time::Duration::from_secs(15))
            .timeout_read(std::time::Duration::from_secs(60));
        match proxy {
            Some(proxy) => builder.proxy(proxy).build(),
            None => builder.build(),
        }
    });
    let response = agent.get(url).call().map_err(|e| match e {
        ureq::Error::Status(code, _) => format!("{url} answered {code}"),
        ureq::Error::Transport(t) => format!("{url} can't be reached: {t}"),
    })?;
    let mut body = Vec::new();
    response
        .into_reader()
        .take(max + 1)
        .read_to_end(&mut body)
        .map_err(|e| e.to_string())?;
    if body.len() as u64 > max {
        return Err(format!("{url} is larger than the registry list says"));
    }
    Ok(body)
}
