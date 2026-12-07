use super::*;
use crate::SigningKey;
use crate::dist::Envelope;
use serde_json::json;
use std::collections::HashMap;

const PRIMARY: &str = "https://primary.test/{tag}/{file}";
const SECOND: &str = "https://second.test/{tag}/{file}";

fn key() -> SigningKey {
    SigningKey::generate().unwrap().0
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("dist-store-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn envelope(kind: Kind, payload: &[u8], keys: &[&SigningKey]) -> Vec<u8> {
    let mut envelope = Envelope::new(payload);
    for key in keys {
        envelope.sign(kind, key).unwrap();
    }
    envelope.to_bytes()
}

/// A test root of one key that also holds the releases role.
struct Chain {
    root: SigningKey,
    releases: SigningKey,
}

impl Chain {
    /// A chain whose root this test thread's client builds in.
    fn new() -> Self {
        let chain = Self {
            root: key(),
            releases: key(),
        };
        let root = Root::new(vec![chain.root.public()], 1).unwrap();
        TEST_ROOT.with(|r| *r.borrow_mut() = Some(root));
        chain
    }

    fn roles(&self, epoch: u64, floor: u64) -> Vec<u8> {
        let body = json!({
            "root": {"keys": [self.root.public_base64()], "threshold": 1},
            "releases": [self.releases.public_base64()],
            "launcher": [], "registry": [],
            "floors": {"releases": floor, "registry": 0},
        });
        let payload =
            dist::make_payload(Kind::Roles, epoch, 0, "t", body.to_string().as_bytes()).unwrap();
        envelope(Kind::Roles, &payload, &[&self.root])
    }

    fn releases(&self, epoch: u64, seq: u64, title: &str, bases: &[&str]) -> Vec<u8> {
        let body = json!({"tags": [{"tag": "nightly-2026-12-07-abcdef0", "title": title,
            "sums": "0".repeat(64), "files": []}], "bases": bases});
        let payload = dist::make_payload(
            Kind::Releases,
            epoch,
            seq,
            "2026-12-07",
            body.to_string().as_bytes(),
        )
        .unwrap();
        envelope(Kind::Releases, &payload, &[&self.releases])
    }
}

/// Hosts that serve what they were given, refusing past the cap as a transport must.
#[derive(Default)]
struct Hosts(HashMap<String, Vec<u8>>);

impl Hosts {
    fn put(&mut self, base: &str, name: &str, bytes: Vec<u8>) {
        self.0.insert(dist::fill(base, "dist", name), bytes);
    }

    fn fetch(&self) -> impl FnMut(&str, usize) -> Result<Vec<u8>, String> + '_ {
        |url, cap| match self.0.get(url) {
            Some(bytes) if bytes.len() <= cap => Ok(bytes.clone()),
            Some(_) => Err("too large".into()),
            None => Err("404".into()),
        }
    }
}

fn built_in(bases: &[&str]) -> Vec<String> {
    bases.iter().map(|b| b.to_string()).collect()
}

fn title(snapshot: &Snapshot) -> String {
    snapshot.releases().unwrap().tags[0].title.clone()
}

#[test]
fn the_built_in_root_is_the_one_root_key() {
    let keys = crate::parse_keys("M552DlGPycMhcT7WEZ9xWhkUE+tAUO1KSNOx1sdQ9lU=").unwrap();
    assert_eq!(root(), Root::new(keys, 1).unwrap());
    // With nothing stored and nothing embedded, the start is the built-in root at epoch 0.
    let roles = starting_roles(&folder("root"), None).unwrap();
    assert_eq!((roles.epoch, roles.root), (0, root()));
}

#[test]
fn a_refresh_follows_the_roles_and_stores_the_newest_list() {
    let chain = Chain::new();
    let dir = folder("fresh");
    let mut hosts = Hosts::default();
    hosts.put(PRIMARY, "roles-2.json", chain.roles(2, 0));
    hosts.put(
        PRIMARY,
        "releases.json",
        chain.releases(2, 5, "five", &[PRIMARY]),
    );
    let embedded = chain.roles(1, 0);
    // Nothing stored yet: nothing to download by.
    assert!(snapshot(&dir, Some(&embedded)).unwrap().releases().is_err());
    let done = refresh(&dir, Some(&embedded), &built_in(&[PRIMARY]), hosts.fetch()).unwrap();
    assert_eq!(done.roles, WalkEnd::Current);
    assert_eq!(done.snapshot.roles.epoch, 2);
    assert_eq!(title(&done.snapshot), "five");
    // A later operation reads the same records without fetching anything.
    let later = snapshot(&dir, Some(&embedded)).unwrap();
    assert_eq!((later.roles.epoch, title(&later).as_str()), (2, "five"));
}

#[test]
fn the_same_seq_with_other_bytes_is_refused_and_the_record_kept() {
    let chain = Chain::new();
    let dir = folder("conflict");
    let embedded = chain.roles(1, 0);
    let mut hosts = Hosts::default();
    hosts.put(
        PRIMARY,
        "releases.json",
        chain.releases(1, 3, "first", &[PRIMARY]),
    );
    refresh(&dir, Some(&embedded), &built_in(&[PRIMARY]), hosts.fetch()).unwrap();
    hosts.put(
        PRIMARY,
        "releases.json",
        chain.releases(1, 3, "other", &[PRIMARY]),
    );
    let done = refresh(&dir, Some(&embedded), &built_in(&[PRIMARY]), hosts.fetch()).unwrap();
    assert_eq!(title(&done.snapshot), "first");
    assert_eq!(done.refused.len(), 1, "{:?}", done.refused);
    // An older seq is refused too; a newer one rises.
    hosts.put(
        PRIMARY,
        "releases.json",
        chain.releases(1, 2, "older", &[PRIMARY]),
    );
    let done = refresh(&dir, Some(&embedded), &built_in(&[PRIMARY]), hosts.fetch()).unwrap();
    assert_eq!(title(&done.snapshot), "first");
    hosts.put(
        PRIMARY,
        "releases.json",
        chain.releases(1, 4, "newer", &[PRIMARY]),
    );
    let done = refresh(&dir, Some(&embedded), &built_in(&[PRIMARY]), hosts.fetch()).unwrap();
    assert_eq!(title(&done.snapshot), "newer");
}

#[test]
fn a_damaged_record_blocks_downloads_and_a_refresh_leaves_it() {
    let chain = Chain::new();
    let dir = folder("damaged");
    let embedded = chain.roles(1, 0);
    let mut hosts = Hosts::default();
    hosts.put(
        PRIMARY,
        "releases.json",
        chain.releases(1, 1, "one", &[PRIMARY]),
    );
    refresh(&dir, Some(&embedded), &built_in(&[PRIMARY]), hosts.fetch()).unwrap();
    let path = dir.join("releases.json");
    let mut bytes = fs::read(&path).unwrap();
    let at = bytes.len() / 2;
    bytes[at] ^= 1;
    fs::write(&path, &bytes).unwrap();
    let error = snapshot(&dir, Some(&embedded))
        .unwrap()
        .releases()
        .unwrap_err();
    assert!(error.contains("releases.json is damaged"), "{error}");
    hosts.put(
        PRIMARY,
        "releases.json",
        chain.releases(1, 2, "two", &[PRIMARY]),
    );
    let done = refresh(&dir, Some(&embedded), &built_in(&[PRIMARY]), hosts.fetch()).unwrap();
    assert!(done.snapshot.releases().is_err());
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn a_damaged_roles_checkpoint_fails_closed() {
    let chain = Chain::new();
    let dir = folder("damaged-roles");
    fs::create_dir_all(&dir).unwrap();
    let mut roles = chain.roles(2, 0);
    let at = roles.len() / 2;
    roles[at] ^= 1;
    fs::write(dir.join("roles.json"), roles).unwrap();
    let error = snapshot(&dir, Some(&chain.roles(1, 0))).unwrap_err();
    assert!(error.contains("roles.json is damaged"), "{error}");
}

#[test]
fn a_stored_checkpoint_is_where_the_roles_start() {
    let chain = Chain::new();
    let dir = folder("stored-checkpoint");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("roles.json"), chain.roles(3, 0)).unwrap();
    assert_eq!(
        starting_roles(&dir, Some(&chain.roles(1, 0)))
            .unwrap()
            .epoch,
        3
    );
    assert_eq!(starting_roles(&dir, None).unwrap().epoch, 3);
}

#[test]
fn a_new_epoch_supersedes_the_old_list_until_its_own_arrives() {
    let chain = Chain::new();
    let dir = folder("superseded");
    let embedded = chain.roles(1, 0);
    let mut hosts = Hosts::default();
    hosts.put(
        PRIMARY,
        "releases.json",
        chain.releases(1, 9, "old", &[PRIMARY]),
    );
    refresh(&dir, Some(&embedded), &built_in(&[PRIMARY]), hosts.fetch()).unwrap();
    // The new roles arrive before the publisher re-signed the list: nothing to download by.
    hosts.put(PRIMARY, "roles-2.json", chain.roles(2, 0));
    let done = refresh(&dir, Some(&embedded), &built_in(&[PRIMARY]), hosts.fetch()).unwrap();
    assert_eq!(
        done.snapshot.releases,
        Some(Record::Superseded { epoch: 1 })
    );
    assert!(done.snapshot.releases().is_err());
    // Any list of the new epoch outranks it, whatever its seq.
    hosts.put(
        PRIMARY,
        "releases.json",
        chain.releases(2, 0, "new", &[PRIMARY]),
    );
    let done = refresh(&dir, Some(&embedded), &built_in(&[PRIMARY]), hosts.fetch()).unwrap();
    assert_eq!(title(&done.snapshot), "new");
}

#[test]
fn a_capped_walk_keeps_its_last_epoch_and_resumes_from_it() {
    let chain = Chain::new();
    let dir = folder("capped");
    let embedded = chain.roles(1, 0);
    let mut hosts = Hosts::default();
    let last = 2 + dist::MAX_STEPS as u64;
    for epoch in 2..=last {
        hosts.put(
            PRIMARY,
            &format!("roles-{epoch}.json"),
            chain.roles(epoch, 0),
        );
    }
    let done = refresh(&dir, Some(&embedded), &built_in(&[PRIMARY]), hosts.fetch()).unwrap();
    assert_eq!(done.roles, WalkEnd::Capped);
    assert_eq!(done.snapshot.roles.epoch, last - 1);
    let done = refresh(&dir, Some(&embedded), &built_in(&[PRIMARY]), hosts.fetch()).unwrap();
    assert_eq!(done.roles, WalkEnd::Current);
    assert_eq!(done.snapshot.roles.epoch, last);
}

#[test]
fn a_cold_start_with_the_primary_blocked_recovers_through_the_second_base() {
    let chain = Chain::new();
    let dir = folder("second-base");
    let embedded = chain.roles(1, 0);
    let mut hosts = Hosts::default();
    hosts.put(SECOND, "roles-2.json", chain.roles(2, 0));
    hosts.put(
        SECOND,
        "releases.json",
        chain.releases(2, 1, "second", &[PRIMARY, SECOND]),
    );
    let bases = built_in(&[PRIMARY, SECOND]);
    let done = refresh(&dir, Some(&embedded), &bases, hosts.fetch()).unwrap();
    assert_eq!(
        (done.snapshot.roles.epoch, title(&done.snapshot).as_str()),
        (2, "second")
    );
}

#[test]
fn a_list_named_base_is_tried_after_the_built_in_ones() {
    let chain = Chain::new();
    let dir = folder("named-base");
    let embedded = chain.roles(1, 0);
    let mut hosts = Hosts::default();
    hosts.put(
        PRIMARY,
        "releases.json",
        chain.releases(1, 1, "one", &[PRIMARY, SECOND]),
    );
    refresh(&dir, Some(&embedded), &built_in(&[PRIMARY]), hosts.fetch()).unwrap();
    // The primary goes away; the base the stored list names still serves the next list.
    let mut hosts = Hosts::default();
    hosts.put(
        SECOND,
        "releases.json",
        chain.releases(1, 2, "two", &[SECOND]),
    );
    let done = refresh(&dir, Some(&embedded), &built_in(&[PRIMARY]), hosts.fetch()).unwrap();
    assert_eq!(title(&done.snapshot), "two");
}

#[test]
fn the_built_in_bases_keep_their_tries() {
    let named: Vec<String> = (0..6)
        .map(|i| format!("https://n{i}/{{tag}}/{{file}}"))
        .collect();
    let named: Vec<&String> = named.iter().collect();
    let tried = tried_bases(&built_in(&[PRIMARY, SECOND]), &named);
    assert_eq!(tried.len(), MAX_BASES);
    assert_eq!(&tried[..2], &[PRIMARY.to_string(), SECOND.to_string()]);
    // A base named twice is tried once.
    let again = [&tried[0]];
    assert_eq!(
        tried_bases(&built_in(&[PRIMARY]), &again),
        vec![PRIMARY.to_string()]
    );
}

#[test]
fn the_highest_copy_the_bases_serve_is_stored() {
    let chain = Chain::new();
    let dir = folder("highest");
    let embedded = chain.roles(1, 0);
    let mut hosts = Hosts::default();
    hosts.put(
        PRIMARY,
        "releases.json",
        chain.releases(1, 3, "three", &[PRIMARY]),
    );
    hosts.put(
        SECOND,
        "releases.json",
        chain.releases(1, 5, "five", &[PRIMARY]),
    );
    let done = refresh(
        &dir,
        Some(&embedded),
        &built_in(&[PRIMARY, SECOND]),
        hosts.fetch(),
    )
    .unwrap();
    assert_eq!(title(&done.snapshot), "five");
}

#[test]
fn every_fetch_is_capped_at_an_envelope() {
    let chain = Chain::new();
    let dir = folder("cap");
    let embedded = chain.roles(1, 0);
    let mut caps = Vec::new();
    refresh(&dir, Some(&embedded), &built_in(&[PRIMARY]), |_, cap| {
        caps.push(cap);
        Err("404".into())
    })
    .unwrap();
    assert!(!caps.is_empty());
    assert!(
        caps.iter().all(|&cap| cap == dist::MAX_ENVELOPE),
        "{caps:?}"
    );
}

#[test]
fn a_refresh_holds_the_folders_lock() {
    let chain = Chain::new();
    let dir = folder("lock");
    let embedded = chain.roles(1, 0);
    let mut held = Vec::new();
    refresh(&dir, Some(&embedded), &built_in(&[PRIMARY]), |_, _| {
        let other = fs::File::open(dir.join(LOCK_FILE)).unwrap();
        held.push(other.try_lock().is_err());
        Err("404".into())
    })
    .unwrap();
    assert!(!held.is_empty() && held.iter().all(|&h| h), "{held:?}");
    // Released once the refresh is done.
    assert!(
        fs::File::open(dir.join(LOCK_FILE))
            .unwrap()
            .try_lock()
            .is_ok()
    );
}

#[test]
fn embedded_roles_signed_by_another_root_are_refused() {
    let other = Chain::new();
    let chain = Chain::new();
    let dir = folder("other-root");
    let forged = other.roles(1, 0);
    let error = starting_roles(&dir, Some(&forged)).unwrap_err();
    assert!(error.contains("the built-in roles"), "{error}");
    assert!(snapshot(&dir, Some(&forged)).is_err());
    assert_eq!(
        starting_roles(&dir, Some(&chain.roles(1, 0)))
            .unwrap()
            .epoch,
        1
    );
}
