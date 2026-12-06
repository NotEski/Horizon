use super::*;
use std::sync::atomic::AtomicUsize;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    net::TcpListener,
};
type Request = (String, Option<(u64, u64)>);
#[derive(Default)]
struct State {
    active: AtomicUsize,
    peak: AtomicUsize,
    accepted: AtomicUsize,
    requests: Mutex<Vec<Request>>,
    faults: AtomicUsize,
}
struct Server {
    url: String,
    _state: Arc<State>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Server {
    async fn new(data: Vec<u8>, delay: Duration) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(State::default());
        let kept = state.clone();
        let data = Arc::new(data);
        let task = tokio::spawn(async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    break;
                };
                kept.accepted.fetch_add(1, Relaxed);
                let state = kept.clone();
                let data = data.clone();
                tokio::spawn(async move {
                    let (read, mut write) = socket.into_split();
                    let mut read = BufReader::new(read);
                    loop {
                        let mut line = String::new();
                        if read.read_line(&mut line).await.unwrap_or(0) == 0 {
                            break;
                        }
                        let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
                        let mut range = None;
                        loop {
                            line.clear();
                            if read.read_line(&mut line).await.unwrap_or(0) == 0 {
                                return;
                            }
                            if line == "\r\n" {
                                break;
                            }
                            if let Some(value) =
                                line.to_ascii_lowercase().strip_prefix("range: bytes=")
                            {
                                range = value.trim().split_once('-').and_then(|(a, b)| {
                                    Some((a.parse::<u64>().ok()?, b.parse::<u64>().ok()?))
                                });
                            }
                        }
                        state.requests.lock().unwrap().push((path.clone(), range));
                        let active = state.active.fetch_add(1, Relaxed) + 1;
                        state.peak.fetch_max(active, Relaxed);
                        tokio::time::sleep(delay).await;
                        let fault = path == "/retry"
                            && range.is_some_and(|(start, _)| start > 0)
                            && state.faults.fetch_add(1, Relaxed) == 0;
                        let throttle =
                            path == "/throttle" && state.faults.fetch_add(1, Relaxed) == 0;
                        let reject = path == "/reject" && range.is_some();
                        let (status, extra, body) = if path == "/missing" {
                            ("404 Not Found", String::new(), Vec::new())
                        } else if path == "/redirect" {
                            ("302 Found", "Location: /file\r\n".into(), Vec::new())
                        } else if throttle {
                            (
                                "429 Too Many Requests",
                                "Retry-After: 1\r\n".into(),
                                Vec::new(),
                            )
                        } else if fault {
                            ("503 Unavailable", String::new(), Vec::new())
                        } else if reject {
                            ("416 Range Not Satisfiable", String::new(), Vec::new())
                        } else if let Some((start, end)) = range.filter(|_| path != "/ignore") {
                            if end >= data.len() as u64 || start > end {
                                return;
                            }
                            (
                                "206 Partial Content",
                                format!(
                                    "Content-Range: bytes {}-{end}/{}\r\n",
                                    if path == "/bad-range" {
                                        start + 1
                                    } else {
                                        start
                                    },
                                    data.len()
                                ),
                                data[start as usize..=end as usize].to_vec(),
                            )
                        } else {
                            ("200 OK", String::new(), data.to_vec())
                        };
                        let header=format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nETag: \"fixture\"\r\n{extra}\r\n",body.len());
                        if write.write_all(header.as_bytes()).await.is_err() {
                            state.active.fetch_sub(1, Relaxed);
                            return;
                        }
                        if path == "/truncate"
                            && range.is_none()
                            && state.faults.fetch_add(1, Relaxed) == 0
                        {
                            let _ = write.write_all(&body[..body.len() / 2]).await;
                            state.active.fetch_sub(1, Relaxed);
                            return;
                        }
                        let mut body = body;
                        if path == "/corrupt" && !body.is_empty() {
                            body[0] ^= 1;
                        }
                        for chunk in body.chunks(1024) {
                            if path == "/slow" {
                                tokio::time::sleep(Duration::from_millis(10)).await;
                            }
                            if write.write_all(chunk).await.is_err() {
                                break;
                            }
                        }
                        state.active.fetch_sub(1, Relaxed);
                    }
                });
            }
        });
        Self {
            url,
            _state: state,
            task,
        }
    }
}
#[test]
fn retry_after_seconds_and_dates_are_bounded() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    for value in [
        "86400".to_owned(),
        u64::MAX.to_string(),
        httpdate::fmt_http_date(now + Duration::from_secs(86400)),
    ] {
        assert_eq!(retry_after(&value, now), Duration::from_secs(60));
    }
    assert_eq!(retry_after("5", now), Duration::from_secs(5));
    assert_eq!(
        retry_after(&httpdate::fmt_http_date(now + Duration::from_secs(7)), now),
        Duration::from_secs(7)
    );
    assert_eq!(
        retry_after(&httpdate::fmt_http_date(now - Duration::from_secs(1)), now),
        Duration::ZERO
    );
    assert_eq!(retry_after("invalid", now), Duration::ZERO);
}
#[test]
fn http_installation_matches_the_existing_layout_and_runtime() {
    let body = br#"{"objects":{}}"#.to_vec();
    let server = run(Server::new(body.clone(), Duration::ZERO));
    let legacy = tempfile::tempdir().unwrap();
    let concurrent = tempfile::tempdir().unwrap();
    let hash = format!("{:x}", Sha1::digest(&body));
    let file = |route: &str| serde_json::json!({"url":format!("{}{route}",server.url),"sha1":hash,"size":body.len(),"path":"org/fake/library.jar"});
    let manifest=serde_json::json!({"downloads":{"client":file("/client")},"libraries":[{"downloads":{"artifact":file("/library")}}],"assetIndex":{"id":"test","url":format!("{}/index",server.url),"sha1":hash,"size":body.len()}}).to_string();
    let pins = crate::sources::Pins::for_version(
        "test",
        &format!("{:x}", Sha1::digest(manifest.as_bytes())),
    );
    let cancel = AtomicBool::new(false);
    let fetch = |url: &str| {
        Ok(if url.ends_with("test.json") {
            manifest.as_bytes().to_vec()
        } else {
            body.clone()
        })
    };
    crate::mojang::download(&pins, legacy.path(), "osx", 2, &fetch, &cancel, &|_| {}).unwrap();
    crate::mojang::download_http(
        &pins,
        concurrent.path(),
        "osx",
        16,
        &fetch,
        &cancel,
        &|_| {},
    )
    .unwrap();
    for path in [
        "versions/test/test.json",
        "versions/test/test.jar",
        "libraries/org/fake/library.jar",
        "assets/indexes/test.json",
    ] {
        assert_eq!(
            std::fs::read(legacy.path().join(path)).unwrap(),
            std::fs::read(concurrent.path().join(path)).unwrap()
        );
    }
    let platform = crate::mojang::java_platform().unwrap();
    let runtime_manifest=serde_json::json!({"files":{"bin/java":{"type":"file","executable":true,"downloads":{"raw":file("/java")}}}}).to_string();
    let index=serde_json::json!({platform:{"test-runtime":[{"version":{"name":"test"},"manifest":{"url":"https://manifest.test/runtime","sha1":format!("{:x}",Sha1::digest(runtime_manifest.as_bytes()))}}]}}).to_string();
    let runtime_fetch = |url: &str| {
        Ok(if url.ends_with("all.json") {
            index.as_bytes().to_vec()
        } else if url == "https://manifest.test/runtime" {
            runtime_manifest.as_bytes().to_vec()
        } else {
            body.clone()
        })
    };
    let old = crate::mojang::java_runtime(
        "test-runtime",
        legacy.path(),
        2,
        &runtime_fetch,
        &cancel,
        &|_| {},
    )
    .unwrap();
    let new = crate::mojang::java_runtime_http(
        "test-runtime",
        concurrent.path(),
        16,
        &runtime_fetch,
        &cancel,
        &|_| {},
    )
    .unwrap();
    assert_eq!(
        std::fs::read(old.join("bin/java")).unwrap(),
        std::fs::read(new.join("bin/java")).unwrap()
    );
}

#[test]
fn cancelled_install_does_not_cancel_independent_metadata() {
    let server = run(Server::new(b"metadata".to_vec(), Duration::ZERO));
    crate::mojang::CANCEL.store(true, Relaxed);
    let result = get_bytes(&format!("{}/file", server.url));
    crate::mojang::CANCEL.store(false, Relaxed);
    assert_eq!(result.unwrap(), b"metadata");
}
