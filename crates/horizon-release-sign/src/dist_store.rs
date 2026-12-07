//! A client's stored dist state (docs/security.md, "Signed lists"): one folder holding the roles
//! checkpoint and the releases and registry records, raised by [`refresh`] and read once per
//! operation by [`snapshot`]. The transport is the caller's: every fetch goes through its closure,
//! which must stop reading past the cap it is given.
//!
//! Records are the verified envelopes as served. They only rise, each written to a temporary file
//! and renamed into place while the folder's lock is held, so readers never see half a file and
//! two refreshes never lower one another's record.

use crate::dist::{self, Kind, List, Record, Registry, Releases, Roles, Root, WalkEnd};
use std::fs;
use std::path::{Path, PathBuf};

/// The root built into every client: its keys and how many must sign a roles file.
const ROOT_KEYS: &str = include_str!("../root-keys.txt");

/// The most bases one list is tried from, the built-in ones first.
pub const MAX_BASES: usize = 4;
/// How many of those tries stay with the built-in bases, so a list can't crowd recovery out.
const BUILT_IN_TRIES: usize = 2;

const ROLES_FILE: &str = "roles.json";
const LOCK_FILE: &str = ".lock";

/// The built-in root.
pub fn root() -> Root {
    Root::parse(ROOT_KEYS).expect("root-keys.txt parses (a test checks it)")
}

/// The root `embedded` roles must be signed by: [`root`], or in tests the one this thread set.
#[cfg(not(test))]
fn trusted_root() -> Root {
    root()
}

#[cfg(test)]
thread_local! {
    static TEST_ROOT: std::cell::RefCell<Option<Root>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn trusted_root() -> Root {
    TEST_ROOT.with(|r| r.borrow().clone()).unwrap_or_else(root)
}

fn record_file(kind: Kind) -> String {
    format!("{}.json", kind.name())
}

/// The roles an operation starts from: the stored checkpoint when there is one, else the built-in
/// roles (`embedded`, the signed `roles-1.json` a client builds in, which the built-in root must
/// have signed; else the built-in root at epoch 0). A checkpoint that is there but no longer
/// verifies fails closed, and so do embedded roles the built-in root didn't sign.
pub fn starting_roles(dir: &Path, embedded: Option<&[u8]>) -> Result<Roles, String> {
    let root = Roles::from_root(trusted_root());
    let built_in = match embedded {
        Some(bytes) => root
            .next(bytes)
            .map_err(|e| format!("the built-in roles: {e}"))?,
        None => root,
    };
    let path = dir.join(ROLES_FILE);
    let stored = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(built_in),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let stored = Roles::checkpoint(&stored).map_err(|e| {
        format!(
            "{} is damaged ({e}): no new downloads until it is repaired",
            path.display()
        )
    })?;
    // The embedded roles are epoch 1, and a stored checkpoint is always 1 or later.
    Ok(stored)
}

/// The stored state one operation uses from start to end.
#[derive(Debug)]
pub struct Snapshot {
    pub dir: PathBuf,
    pub roles: Roles,
    /// `None` when no list of that kind was ever stored.
    pub releases: Option<Record>,
    pub registry: Option<Record>,
}

impl Snapshot {
    /// The verified releases list, or why there is none to download by.
    pub fn releases(&self) -> Result<&Releases, String> {
        match self.list(Kind::Releases)?.body {
            dist::Body::Releases(ref releases) => Ok(releases),
            dist::Body::Registry(_) => unreachable!("a releases record holds a releases list"),
        }
    }

    /// The verified registry list, or why there is none to download by.
    pub fn registry(&self) -> Result<&Registry, String> {
        match self.list(Kind::Registry)?.body {
            dist::Body::Registry(ref registry) => Ok(registry),
            dist::Body::Releases(_) => unreachable!("a registry record holds a registry list"),
        }
    }

    /// The verified list of `kind`, its record: `(epoch, seq, digest)`, `issued_at` and bytes.
    pub fn list(&self, kind: Kind) -> Result<&List, String> {
        let record = match kind {
            Kind::Releases => self.releases.as_ref(),
            Kind::Registry => self.registry.as_ref(),
            Kind::Roles => return Err("roles are not a list".into()),
        };
        let path = self.dir.join(record_file(kind));
        match record {
            Some(Record::Current(list)) => Ok(list),
            None => Err(format!(
                "no verified {} list yet: Horizon's download hosts haven't answered",
                kind.name()
            )),
            Some(Record::Superseded { epoch }) => Err(format!(
                "the {} list is from epoch {epoch}, before the current roles (epoch {}): no \
                 newer one has arrived yet",
                kind.name(),
                self.roles.epoch
            )),
            Some(Record::Damaged(why)) => Err(format!(
                "{} is damaged ({why}): no new downloads until it is repaired",
                path.display()
            )),
        }
    }
}

fn read_record(dir: &Path, kind: Kind, roles: &Roles) -> Result<Option<Record>, String> {
    let path = dir.join(record_file(kind));
    match fs::read(&path) {
        Ok(bytes) => Ok(Some(dist::read_record(kind, &bytes, roles))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// The stored state as it is now, read once at the start of an operation.
pub fn snapshot(dir: &Path, embedded: Option<&[u8]>) -> Result<Snapshot, String> {
    let roles = starting_roles(dir, embedded)?;
    Ok(Snapshot {
        dir: dir.to_owned(),
        releases: read_record(dir, Kind::Releases, &roles)?,
        registry: read_record(dir, Kind::Registry, &roles)?,
        roles,
    })
}

/// What a refresh did: the state after it, how the roles walk ended, and each copy refused.
#[derive(Debug)]
pub struct Refreshed {
    pub snapshot: Snapshot,
    pub roles: WalkEnd,
    pub refused: Vec<String>,
}

/// The bases a refresh tries, in order: the first two built-in ones, then the others the stored
/// lists name, at most [`MAX_BASES`].
fn tried_bases(built_in: &[String], named: &[&String]) -> Vec<String> {
    let mut bases: Vec<String> = built_in.iter().take(BUILT_IN_TRIES).cloned().collect();
    for base in built_in
        .iter()
        .skip(BUILT_IN_TRIES)
        .chain(named.iter().copied())
    {
        if bases.len() == MAX_BASES {
            break;
        }
        if !bases.contains(base) {
            bases.push(base.clone());
        }
    }
    bases
}

/// `bytes` written as `path`: a temporary file renamed over it.
fn store(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let temporary = path.with_extension("json.new");
    let written = (|| {
        let mut file = fs::File::create(&temporary)?;
        std::io::Write::write_all(&mut file, bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    })();
    written.map_err(|e| {
        let _ = fs::remove_file(&temporary);
        format!("{}: {e}", path.display())
    })
}

/// Raises the records in `dir` from the bases: walks the roles chain from the starting roles, then
/// takes each list's highest copy accepted under them. `fetch(url, cap)` returns the body, or an
/// error for a base without it; it must refuse a body past `cap` bytes. A refused copy keeps the
/// record and is named in [`Refreshed::refused`]; a damaged record is left for its owner to
/// repair. The folder is created if it is missing.
pub fn refresh(
    dir: &Path,
    embedded: Option<&[u8]>,
    built_in: &[String],
    mut fetch: impl FnMut(&str, usize) -> Result<Vec<u8>, String>,
) -> Result<Refreshed, String> {
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let lock_path = dir.join(LOCK_FILE);
    let lock = fs::File::create(&lock_path).map_err(|e| format!("{}: {e}", lock_path.display()))?;
    lock.lock()
        .map_err(|e| format!("{}: {e}", lock_path.display()))?;

    let before = snapshot(dir, embedded)?;
    let named: Vec<&String> = [&before.releases, &before.registry]
        .into_iter()
        .filter_map(|record| match record {
            Some(Record::Current(list)) => Some(list),
            _ => None,
        })
        .flat_map(|list| match &list.body {
            dist::Body::Releases(r) => r.bases.iter(),
            dist::Body::Registry(r) => r.bases.iter(),
        })
        .collect();
    let bases = tried_bases(built_in, &named);
    let mut copies = |name: &str| -> Vec<Vec<u8>> {
        bases
            .iter()
            .filter_map(|base| fetch(&dist::fill(base, "dist", name), dist::MAX_ENVELOPE).ok())
            .collect()
    };

    let start = before.roles.epoch;
    let walk = dist::walk(before.roles.clone(), |epoch| {
        copies(&format!("roles-{epoch}.json"))
    });
    if walk.roles.epoch > start {
        store(&dir.join(ROLES_FILE), &walk.roles.bytes)?;
    }
    let roles = walk.roles;

    let mut refused = Vec::new();
    for kind in [Kind::Releases, Kind::Registry] {
        let record = match read_record(dir, kind, &roles)? {
            Some(Record::Damaged(_)) => continue,
            Some(Record::Current(list)) => Some(list),
            Some(Record::Superseded { .. }) | None => None,
        };
        let mut best: Option<List> = None;
        for bytes in copies(&record_file(kind)) {
            match dist::accept(kind, &bytes, &roles, record.as_ref()) {
                Ok(list)
                    if best
                        .as_ref()
                        .is_none_or(|b| (list.epoch, list.seq) > (b.epoch, b.seq)) =>
                {
                    best = Some(list);
                }
                Ok(_) => {}
                Err(e) => refused.push(format!("{}: {e}", record_file(kind))),
            }
        }
        if let Some(list) = best
            && record.as_ref().is_none_or(|r| r.bytes != list.bytes)
        {
            store(&dir.join(record_file(kind)), &list.bytes)?;
        }
    }

    let snapshot = snapshot(dir, embedded)?;
    drop(lock);
    Ok(Refreshed {
        snapshot,
        roles: walk.end,
        refused,
    })
}

#[cfg(test)]
#[path = "tests/dist_store.rs"]
mod tests;
