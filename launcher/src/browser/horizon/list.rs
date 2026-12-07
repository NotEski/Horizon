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

/// The launcher's dist records.
fn records() -> PathBuf {
    crate::backend::data_dir().join("dist")
}

/// The registry list as verified last: the snapshot an operation reads once, without the network.
fn snapshot(records: &Path, anchor: &Anchor) -> Result<List, String> {
    dist_store::snapshot(records, anchor)?
        .list(Kind::Registry)
        .cloned()
}

/// The origins of the bases the last verified list named, `https://<host>/`.
static HOSTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Whether `url` is on a host the verified registry list names: its files and images may come from there.
pub fn listed_host(url: &str) -> bool {
    HOSTS.lock().unwrap().iter().any(|h| url.starts_with(h))
}

fn origin(base: &str) -> Option<String> {
    let host = base.strip_prefix("https://")?.split('/').next()?;
    (!host.is_empty() && !host.contains(['{', '}', '@'])).then(|| format!("https://{host}/"))
}

/// The list's index pin and bases; its hosts become [`listed_host`]'s.
fn pin(list: &List) -> Result<(Pin, &[String]), String> {
    let Body::Registry(registry) = &list.body else {
        return Err("Horizon's registry list isn't a registry list.".into());
    };
    *HOSTS.lock().unwrap() = registry.bases.iter().filter_map(|b| origin(b)).collect();
    let pin = Pin {
        sha256: registry.index.sha256.clone(),
        size: registry.index.size,
    };
    Ok((pin, &registry.bases))
}

/// The index the snapshot's list pins, as kept in `home`: never the network.
pub fn kept(home: &Path) -> Result<String, String> {
    kept_in(&records(), &Anchor::built_in(), home)
}

pub(super) fn kept_in(records: &Path, anchor: &Anchor, home: &Path) -> Result<String, String> {
    record::read(home, Some(&pin(&snapshot(records, anchor)?)?.0))
}

/// The index the list pins after a refresh: kept in `home`, else fetched from the list's bases.
pub fn index(home: &Path) -> Result<String, String> {
    let built_in: Vec<String> = horizon_addresses::DIST_BASES
        .iter()
        .map(|b| b.to_string())
        .collect();
    index_in(&records(), &Anchor::built_in(), &built_in, home, &get)
}

/// [`index`] from these records, trust anchor, built-in bases and fetch. Offline or refused, the
/// list already verified stays.
pub(super) fn index_in(
    records: &Path,
    anchor: &Anchor,
    built_in: &[String],
    home: &Path,
    get: &Get<'_>,
) -> Result<String, String> {
    let _ = dist_store::refresh(records, anchor, built_in, |url, cap| get(url, cap as u64));
    index_from(home, &snapshot(records, anchor)?, get)
}

/// A fetch of a URL's body, at most so many bytes.
pub(super) type Get<'a> = dyn Fn(&str, u64) -> Result<Vec<u8>, String> + 'a;

pub(super) fn index_from(home: &Path, list: &List, get: &Get<'_>) -> Result<String, String> {
    let (pin, bases) = pin(list)?;
    if pin.size > record::MAX_INDEX {
        return Err(format!(
            "The registry index is larger than {} bytes.",
            record::MAX_INDEX
        ));
    }
    let text = match record::read(home, Some(&pin)) {
        Ok(text) => text,
        Err(_) => {
            let mut why = String::from("the registry list names no base");
            let bytes = bases.iter().find_map(|base| {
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
            let bytes =
                bytes.ok_or_else(|| format!("The registry index can't be fetched: {why}"))?;
            String::from_utf8(bytes).map_err(|_| "The registry index isn't text.".to_string())?
        }
    };
    let record = Record {
        epoch: list.epoch,
        seq: list.seq,
        index: pin,
    };
    record::store(home, &record, text.as_bytes())?;
    // For games from before v2, which read only this path.
    let _ = fs::write(home.join(super::CACHE), &text);
    Ok(text)
}

/// `url`'s body, at most `max` bytes, over https only (redirects included).
fn get(url: &str, max: u64) -> Result<Vec<u8>, String> {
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
