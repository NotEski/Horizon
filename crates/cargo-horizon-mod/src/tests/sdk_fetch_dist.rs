//! `sdk_fetch`'s signed-list tests: listed pins, the `nightly` alias, host failover.
use super::*;

/// A releases list offering `tags`, each with the pins of its folder's files in `base`.
fn listing(base: &Path, tags: &[&str]) -> Releases {
    let tags = tags
        .iter()
        .map(|tag| dist::Tag {
            tag: tag.to_string(),
            title: tag.to_string(),
            sums: String::new(),
            files: fs::read_dir(base.join(tag))
                .into_iter()
                .flatten()
                .map(|entry| {
                    let entry = entry.unwrap();
                    let bytes = fs::read(entry.path()).unwrap();
                    dist::File {
                        name: entry.file_name().into_string().unwrap(),
                        sha256: format!("{:x}", Sha256::digest(&bytes)),
                        size: bytes.len() as u64,
                    }
                })
                .collect(),
        })
        .collect();
    Releases {
        tags,
        objects: Default::default(),
        links: serde_json::Value::Null,
        bases: Vec::new(),
    }
}

/// A listed SDK is checked against the releases list's pins, with no signature or key: the list
/// is the trust. A `sdk.json` other than the pinned one is refused.
#[test]
fn a_listed_sdk_is_checked_against_the_lists_pins() {
    let (base, _) = release(None);
    let folder = base.path().join(format!("sdk-{BUILD}"));
    fs::remove_file(folder.join(horizon_release_sign::SIGNATURE)).unwrap();
    let trust = Trust {
        keys: Vec::new(),
        list: Some(listing(base.path(), &[&format!("sdk-{BUILD}")])),
    };
    let project = tempfile::tempdir().unwrap();
    let source = Base::Folder(base.path().to_owned());
    fetch(&source, &trust, BUILD, &project.path().join(DIR), true).unwrap();
    let index = fs::read_to_string(folder.join(sdk::INDEX)).unwrap();
    fs::write(
        folder.join(sdk::INDEX),
        index.replacen("\"ab\"", "\"cd\"", 1),
    )
    .unwrap();
    let error = fetch(&source, &trust, BUILD, &project.path().join("other"), false).unwrap_err();
    assert!(
        error.contains("is not the one Horizon's releases list pins"),
        "{error}"
    );
}

/// `nightly` is the newest full Nightly listed, and its SDK the listed one that starts with its
/// commit and says it is that day's Nightly: not merely the first sharing 7 digits.
#[test]
fn a_nightly_is_the_listed_sdk_that_says_it_is_that_nightly() {
    let base = tempfile::tempdir().unwrap();
    let twin = "0123456000000000000000000000000000000000";
    release_in(base.path(), BUILD, Some("nightly-2026-12-06"));
    release_in(base.path(), twin, Some("nightly-2026-12-05"));
    let tags = [
        "nightly-2026-12-05-0123456",
        "nightly-2026-12-06-0123456",
        // Not a full Nightly name: never the newest.
        "nightly-2026-12-09",
        &format!("sdk-{BUILD}"),
        &format!("sdk-{twin}"),
        "sdk-0123456",
    ];
    let trust = Trust {
        keys: Vec::new(),
        list: Some(listing(base.path(), &tags)),
    };
    let source = Base::Folder(base.path().to_owned());
    assert_eq!(resolve(&source, &trust, "nightly").unwrap(), BUILD);
    assert_eq!(
        resolve(&source, &trust, "nightly-2026-12-05").unwrap(),
        twin
    );
    let error = resolve(&source, &trust, "nightly-2026-12-07").unwrap_err();
    assert!(
        error.contains("offers no Nightly nightly-2026-12-07"),
        "{error}"
    );
    // A short sha names the listed SDK builds it starts; `sdk-0123456` names no full build.
    let names = tags.map(str::to_owned);
    let error = sdk_starting(&names, "0123456").unwrap_err();
    assert!(error.contains("names 2 SDK builds"), "{error}");
    assert_eq!(sdk_starting(&names, "0123456789").unwrap(), BUILD);
    assert!(
        sdk_starting(&names[5..], "0123456")
            .unwrap_err()
            .contains("no SDK release for a build starting 0123456")
    );
}

/// Serves `roots[i]`'s files as `http://127.0.0.1:<port>/<i>/<path>`: the port.
fn serve(roots: Vec<PathBuf>) -> u16 {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let mut header = String::new();
            while reader.read_line(&mut header).unwrap() > 2 {
                header.clear();
            }
            let path = line.split(' ').nth(1).unwrap_or_default();
            let body = path
                .trim_start_matches('/')
                .split_once('/')
                .and_then(|(i, rest)| fs::read(roots[i.parse::<usize>().ok()?].join(rest)).ok());
            let _ = match body {
                Some(body) => write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .and_then(|()| stream.write_all(&body)),
                None => stream.write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                ),
            };
        }
    });
    port
}

/// Horizon's hosts are tried in order, file by file: a host serving a wrong `sdk.json` or a wrong
/// archive is passed over for the next one's, as one serving none is. They are asked over https
/// only, redirects included.
#[test]
fn a_wrong_copy_on_one_host_falls_over_to_the_next() {
    let (good, key) = release(None);
    let bad = tempfile::tempdir().unwrap();
    let (from, to) = (
        good.path().join(format!("sdk-{BUILD}")),
        bad.path().join(format!("sdk-{BUILD}")),
    );
    fs::create_dir_all(&to).unwrap();
    for entry in fs::read_dir(&from).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
    }
    let index = fs::read_to_string(to.join(sdk::INDEX)).unwrap();
    fs::write(to.join(sdk::INDEX), index.replacen("\"ab\"", "\"cd\"", 1)).unwrap();
    let mut archive = fs::read(to.join(API_SOURCE)).unwrap();
    archive[0] ^= 1;
    fs::write(to.join(API_SOURCE), archive).unwrap();
    let port = serve(vec![bad.path().to_owned(), good.path().to_owned()]);
    let base = Base::Dist {
        bases: (0..2)
            .map(|i| format!("http://127.0.0.1:{port}/{i}/{{tag}}/{{file}}"))
            .collect(),
        records: PathBuf::new(),
    };
    let project = tempfile::tempdir().unwrap();
    let dir = project.path().join(DIR);
    fetch(&base, &trusting(key), BUILD, &dir, true).unwrap();
    assert!(dir.join("api/deps/a.rmeta").is_file());
    let url = format!("http://127.0.0.1:{port}/1/sdk-{BUILD}/{}", sdk::INDEX);
    assert!(dist_agent(&url, true).get(&url).call().is_err());
    assert!(dist_agent(&url, false).get(&url).call().is_ok());
}

/// Horizon's hosts are the releases list's bases once there is one, and the built-in ones before.
#[test]
fn the_hosts_are_the_lists_bases_once_there_is_one() {
    let base = Base::Dist {
        bases: vec!["https://built.in/{tag}/{file}".into()],
        records: PathBuf::new(),
    };
    let urls = |trust: &Trust| -> Vec<String> {
        base.hosts(trust)
            .iter()
            .map(|host| host.url("t", "f"))
            .collect()
    };
    let mut trust = Trust {
        keys: Vec::new(),
        list: None,
    };
    assert_eq!(urls(&trust), ["https://built.in/t/f"]);
    let mut list = listing(Path::new("nowhere"), &[]);
    list.bases = vec!["https://moved.to/{tag}/{file}".into()];
    trust.list = Some(list);
    assert_eq!(urls(&trust), ["https://moved.to/t/f"]);
}

/// A cached SDK authorizes no new download by itself: once the roles no longer hold the key that
/// signed it, its missing build data is refused, and under that key it is still fetched.
#[test]
fn a_cached_sdk_is_checked_again_before_it_authorizes_a_download() {
    let (base, key) = release(None);
    let source = Base::Folder(base.path().to_owned());
    let project = tempfile::tempdir().unwrap();
    let dir = project.path().join(CACHE).join(BUILD);
    fetch(&source, &trusting(key), BUILD, &dir, false).unwrap();
    let cached = || [STAMP, sdk::INDEX, SURFACE].map(|name| fs::read(dir.join(name)).unwrap());
    let before = cached();
    let rotated = release_in(tempfile::tempdir().unwrap().path(), BUILD, None);
    // The cache stays stamped under the old key throughout, as if another call had restored it:
    // each fetch is still checked under the rotated key, and refused.
    for _ in 0..2 {
        let error =
            build_data_from(&source, &trusting(rotated), project.path(), BUILD).unwrap_err();
        assert!(error.contains("signature doesn't match"), "{error}");
        assert!(!dir.join(BUILD_DATA).exists());
        // A failed fetch leaves the cache as it was, for offline reads, and no staging folder.
        assert_eq!(cached(), before);
        assert_eq!(fs::read_dir(dir.parent().unwrap()).unwrap().count(), 1);
    }
    // A cache kept without its signature (from before they were kept) is fetched again, and the
    // checked files replace it.
    for name in [horizon_release_sign::SUMS, horizon_release_sign::SIGNATURE] {
        fs::remove_file(dir.join(name)).unwrap();
    }
    build_data_from(&source, &trusting(key), project.path(), BUILD).unwrap();
    assert!(dir.join(BUILD_DATA).is_dir());
    assert!(dir.join(horizon_release_sign::SIGNATURE).is_file());
    assert_eq!(fs::read_dir(dir.parent().unwrap()).unwrap().count(), 1);
}

/// A listed SDK's surface, API source and build data must be the files the releases list pins,
/// not only the ones its `sdk.json` pins.
#[test]
fn a_listed_sdk_file_must_be_the_one_the_list_pins() {
    let (base, _) = release(None);
    let source = Base::Folder(base.path().to_owned());
    let tag = format!("sdk-{BUILD}");
    for name in [SURFACE, API_SOURCE, build_data::ARCHIVE] {
        let mut list = listing(base.path(), &[&tag]);
        let pin = list.tags[0]
            .files
            .iter_mut()
            .find(|f| f.name == name)
            .unwrap();
        pin.sha256 = "00".repeat(32);
        let trust = Trust {
            keys: Vec::new(),
            list: Some(list),
        };
        let project = tempfile::tempdir().unwrap();
        let error = if name == build_data::ARCHIVE {
            build_data_from(&source, &trust, project.path(), BUILD).unwrap_err()
        } else {
            fetch(&source, &trust, BUILD, &project.path().join(DIR), true).unwrap_err()
        };
        assert!(
            error.contains(&format!("pin different {name} files")),
            "{name}: {error}"
        );
    }
}

/// On Horizon's hosts only the signed releases list names a Nightly: with none, `nightly` is
/// refused rather than read from an unsigned pointer.
#[test]
fn a_nightly_needs_the_signed_list_on_horizons_hosts() {
    let base = Base::Dist {
        bases: vec!["http://127.0.0.1:9/{tag}/{file}".into()],
        records: PathBuf::new(),
    };
    let trust = Trust {
        keys: Vec::new(),
        list: None,
    };
    for text in ["nightly", "nightly-2026-12-06"] {
        let error = resolve(&base, &trust, text).unwrap_err();
        assert!(
            error.contains("only Horizon's signed releases list names"),
            "{error}"
        );
    }
}

/// A cached listed SDK is checked against today's list before it authorizes a download: once the
/// list pins another `sdk.json`, the cached one is fetched again, and refused.
#[test]
fn a_cached_listed_sdk_is_checked_against_todays_list() {
    let (base, _) = release(None);
    let source = Base::Folder(base.path().to_owned());
    let tag = format!("sdk-{BUILD}");
    let list = listing(base.path(), &[&tag]);
    let trust = |list: Releases| Trust {
        keys: Vec::new(),
        list: Some(list),
    };
    let project = tempfile::tempdir().unwrap();
    let dir = project.path().join(CACHE).join(BUILD);
    fetch(&source, &trust(list.clone()), BUILD, &dir, false).unwrap();
    let mut moved = list.clone();
    let pin = moved.tags[0]
        .files
        .iter_mut()
        .find(|f| f.name == sdk::INDEX)
        .unwrap();
    pin.sha256 = "00".repeat(32);
    let error = build_data_from(&source, &trust(moved), project.path(), BUILD).unwrap_err();
    assert!(
        error.contains("is not the one Horizon's releases list pins"),
        "{error}"
    );
    build_data_from(&source, &trust(list), project.path(), BUILD).unwrap();
}
