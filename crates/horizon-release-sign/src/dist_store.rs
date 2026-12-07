//! A client's stored dist state (docs/security.md, "Signed lists"): the roles checkpoint and the
//! releases and registry records, raised by [`refresh`] and read once per operation by
//! [`snapshot`]. The transport is the caller's: every fetch goes through its closure, which must
//! stop reading past the cap it is given.
//!
//! The state lives in a folder named for the trust anchor's root, so a client built with another
//! root starts clean rather than following state its own root never vouched for. Records are the
//! verified envelopes as served. They only rise, each written to a temporary file and renamed into
//! place while the folder's lock is held, so readers never see half a file and two refreshes never
//! lower one another's record.
//!
//! The folder must be writable only by the account that runs its consumer: the player's launcher
//! data folder, the server's own data folder, the user's SDK cache. Within that boundary the stored
//! roles checkpoint and a superseded list's bases are trusted local state, not re-walked from the
//! anchor on every read.

use crate::dist::{self, Kind, List, Record, Registry, Releases, Roles, Root, WalkEnd};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// The root built into every client: its keys and how many must sign a roles file.
const ROOT_KEYS: &str = include_str!("../root-keys.txt");

/// The signed roles files built into every client, `roles-1.json` first. Empty until the first
/// roles are signed; each later file is one more `include_bytes!` line.
const BUILT_IN_CHAIN: &[&[u8]] = &[];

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

/// What a client trusts before it has fetched anything: a root, and the roles files it builds in,
/// `roles-1.json` first, each verified from the root with [`Roles::next`].
#[derive(Clone, Debug)]
pub struct Anchor<'a> {
    pub root: Root,
    pub chain: &'a [&'a [u8]],
}

impl Anchor<'static> {
    /// The anchor every Horizon client ships: [`root`] and the built-in roles files.
    pub fn built_in() -> Self {
        Self {
            root: root(),
            chain: BUILT_IN_CHAIN,
        }
    }
}

impl Anchor<'_> {
    /// The roles at the end of the built-in chain.
    fn roles(&self) -> Result<Roles, String> {
        self.chain
            .iter()
            .try_fold(Roles::from_root(self.root.clone()), |roles, bytes| {
                roles
                    .next(bytes)
                    .map_err(|e| format!("the built-in roles: {e}"))
            })
    }

    /// The anchor's state folder under `dir`: named for its root alone, so a longer built-in chain
    /// keeps the records it has.
    fn folder(&self, dir: &Path) -> PathBuf {
        dir.join(&self.root.digest()[..16])
    }
}

/// A stored file's bytes, at most [`dist::MAX_ENVELOPE`] + 1 of them, so a file too large for
/// an envelope is refused by its parser without being read whole.
pub fn read_envelope(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(dist::MAX_ENVELOPE as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The file at `path`, or None when there is none.
fn read_stored(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match read_envelope(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn record_file(kind: Kind) -> String {
    format!("{}.json", kind.name())
}

/// The roles an operation starts from: the stored checkpoint or the end of the anchor's chain,
/// whichever has the higher epoch. A checkpoint that is there but no longer verifies fails closed,
/// and so does a built-in chain its root didn't sign.
pub fn starting_roles(dir: &Path, anchor: &Anchor) -> Result<Roles, String> {
    Ok(starting_roles_in(&anchor.folder(dir), anchor)?.0)
}

/// The starting roles, and the epoch of the stored checkpoint (0 when there is none).
fn starting_roles_in(state: &Path, anchor: &Anchor) -> Result<(Roles, u64), String> {
    let built_in = anchor.roles()?;
    let path = state.join(ROLES_FILE);
    let Some(stored) = read_stored(&path)? else {
        return Ok((built_in, 0));
    };
    let stored = Roles::checkpoint(&stored).map_err(|e| {
        format!(
            "{} is damaged ({e}): no new downloads until it is repaired",
            path.display()
        )
    })?;
    let epoch = stored.epoch;
    let start = if epoch > built_in.epoch {
        stored
    } else {
        built_in
    };
    Ok((start, epoch))
}

/// The stored state one operation uses from start to end.
#[derive(Debug)]
pub struct Snapshot {
    /// The anchor's state folder.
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

fn read_record(state: &Path, kind: Kind, roles: &Roles) -> Result<Option<Record>, String> {
    Ok(read_stored(&state.join(record_file(kind)))?
        .map(|bytes| dist::read_record(kind, &bytes, roles)))
}

/// The anchor's state folder, created, with its lock file open. The file is never truncated, so
/// opening it doesn't disturb a lock another process holds.
fn lock_file(state: &Path) -> Result<fs::File, String> {
    let created = !state.is_dir();
    fs::create_dir_all(state).map_err(|e| format!("{}: {e}", state.display()))?;
    // A new folder is durable once its parent is synced (see `store`).
    #[cfg(unix)]
    if created {
        let parent = state.parent().expect("a state folder has a parent");
        fs::File::open(parent)
            .and_then(|folder| folder.sync_all())
            .map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    #[cfg(not(unix))]
    let _ = created;
    let path = state.join(LOCK_FILE);
    fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// The stored state, read by a caller that holds the folder's lock.
fn load(state: &Path, anchor: &Anchor) -> Result<Snapshot, String> {
    let (roles, _) = starting_roles_in(state, anchor)?;
    Ok(Snapshot {
        dir: state.to_owned(),
        releases: read_record(state, Kind::Releases, &roles)?,
        registry: read_record(state, Kind::Registry, &roles)?,
        roles,
    })
}

/// The stored state as it is now, read once at the start of an operation, under the folder's lock
/// so it never mixes files from before and after a refresh.
pub fn snapshot(dir: &Path, anchor: &Anchor) -> Result<Snapshot, String> {
    let state = anchor.folder(dir);
    let lock = lock_file(&state)?;
    lock.lock_shared()
        .map_err(|e| format!("{}: {e}", state.join(LOCK_FILE).display()))?;
    load(&state, anchor)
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

/// `bytes` written as `path`: a temporary file renamed over it, durable before this returns.
fn store(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let temporary = path.with_extension("json.new");
    let written = (|| {
        let mut file = fs::File::create(&temporary)?;
        std::io::Write::write_all(&mut file, bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)?;
        // The rename is durable once the folder is synced. NTFS journals the rename itself, and
        // Windows can't open a folder as a file to sync it.
        #[cfg(unix)]
        fs::File::open(path.parent().expect("a record has a folder"))?.sync_all()?;
        Ok::<(), std::io::Error>(())
    })();
    written.map_err(|e| {
        let _ = fs::remove_file(&temporary);
        format!("{}: {e}", path.display())
    })
}

/// Raises the anchor's records under `dir` from the bases: walks the roles chain from the starting
/// roles, then takes each list's highest copy accepted under them. `fetch(url, cap)` returns the
/// body, or an error for a base without it; it must refuse a body past `cap` bytes. A refused copy
/// keeps the record and is named in [`Refreshed::refused`]; a damaged record is left for its owner
/// to repair. The folder is created if it is missing.
pub fn refresh(
    dir: &Path,
    anchor: &Anchor,
    built_in: &[String],
    mut fetch: impl FnMut(&str, usize) -> Result<Vec<u8>, String>,
) -> Result<Refreshed, String> {
    let state = anchor.folder(dir);
    let lock = lock_file(&state)?;
    lock.lock()
        .map_err(|e| format!("{}: {e}", state.join(LOCK_FILE).display()))?;

    let before = load(&state, anchor)?;
    // The checkpoint's own epoch: a built-in chain that ends above it is stored too, before any list,
    // so clients with a shorter chain and old lists in this folder catch up.
    let (_, stored) = starting_roles_in(&state, anchor)?;
    // Bases are transport only: what they serve is verified under the current roles. So a list
    // the roles have superseded still points at hosts worth trying.
    let mut named: Vec<String> = Vec::new();
    for (kind, record) in [
        (Kind::Releases, &before.releases),
        (Kind::Registry, &before.registry),
    ] {
        match record {
            Some(Record::Current(list)) => named.extend(dist::bases(&list.body).iter().cloned()),
            Some(Record::Superseded { .. }) => {
                let bytes = read_stored(&state.join(record_file(kind)))?.unwrap_or_default();
                named.extend(dist::hinted_bases(kind, &bytes));
            }
            _ => {}
        }
    }
    let bases = tried_bases(built_in, &named.iter().collect::<Vec<_>>());
    let mut copies = |name: &str| -> Vec<Vec<u8>> {
        bases
            .iter()
            .filter_map(|base| fetch(&dist::fill(base, "dist", name), dist::MAX_ENVELOPE).ok())
            .collect()
    };

    let walk = dist::walk(before.roles.clone(), |epoch| {
        copies(&format!("roles-{epoch}.json"))
    });
    if walk.roles.epoch > stored {
        store(&state.join(ROLES_FILE), &walk.roles.bytes)?;
    }
    let roles = walk.roles;

    let mut refused = Vec::new();
    for kind in [Kind::Releases, Kind::Registry] {
        let record = match read_record(&state, kind, &roles)? {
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
            store(&state.join(record_file(kind)), &list.bytes)?;
        }
    }

    let snapshot = load(&state, anchor)?;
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
