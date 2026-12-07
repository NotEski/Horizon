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
