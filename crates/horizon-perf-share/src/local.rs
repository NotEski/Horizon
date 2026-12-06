use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use url::Url;

const MAX_BYTES: u64 = 64 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(120);
const REQUEST_HEAD: usize = 8 * 1024;

/// A capture waiting on 127.0.0.1 for the viewer to fetch it once.
pub struct Offer {
    /// The viewer page with the capture's local address in its fragment.
    pub url: String,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<bool>,
}

impl Offer {
    /// Blocks until the capture was fetched (`true`) or the offer ran out.
    pub fn wait(self) -> bool {
        self.thread.join().unwrap_or(false)
    }

    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Serves `file` once on 127.0.0.1, for `viewer` only, and gives the viewer link that fetches it.
pub fn offer(file: &Path, viewer: &str) -> Result<Offer, String> {
    offer_for(file, viewer, TIMEOUT)
}

pub(crate) fn offer_for(file: &Path, viewer: &str, timeout: Duration) -> Result<Offer, String> {
    let origin = Url::parse(viewer)
        .map_err(|e| format!("the viewer address is not a URL: {e}"))?
        .origin()
        .ascii_serialization();
    let mut bytes = Vec::new();
    std::fs::File::open(file)
        .map_err(|e| e.to_string())?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("the capture exceeds 64 MiB".into());
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let token = token()?;
    let url = format!("{viewer}#local=http://127.0.0.1:{port}/{token}");
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let thread = std::thread::Builder::new()
        .name("perf-open".into())
        .spawn(move || {
            serve(
                || listener.accept().map(|(stream, _)| stream),
                &token,
                &origin,
                &bytes,
                timeout,
                &flag,
            )
        })
        .map_err(|e| e.to_string())?;
    Ok(Offer { url, stop, thread })
}

fn token() -> Result<String, String> {
    let mut raw = [0u8; 16];
    getrandom::fill(&mut raw).map_err(|e| e.to_string())?;
    Ok(raw.iter().map(|b| format!("{b:02x}")).collect())
}

/// Whether the capture was handed over before the timeout or a stop; a failed accept (an aborted connection, a full file table) is retried until then.
fn serve(
    mut accept: impl FnMut() -> io::Result<TcpStream>,
    token: &str,
    origin: &str,
    bytes: &[u8],
    timeout: Duration,
    stop: &AtomicBool,
) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline && !stop.load(Ordering::Relaxed) {
        match accept() {
            Ok(stream) => {
                if answer(stream, token, origin, bytes).unwrap_or(false) {
                    return true;
                }
            }
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    false
}

struct Head {
    method: String,
    path: String,
    origin: Option<String>,
}

fn read_head(stream: &mut TcpStream) -> io::Result<Option<Head>> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        if buf.len() > REQUEST_HEAD {
            return Ok(None);
        }
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines = text.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let (Some(method), Some(path)) = (first.next(), first.next()) else {
        return Ok(None);
    };
    let origin = lines.find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("origin")
            .then(|| value.trim().to_owned())
    });
    Ok(Some(Head {
        method: method.to_owned(),
        path: path.to_owned(),
        origin,
    }))
}

/// Answers one connection; `true` when it carried the capture away.
fn answer(mut stream: TcpStream, token: &str, origin: &str, bytes: &[u8]) -> io::Result<bool> {
    let Some(head) = read_head(&mut stream)? else {
        return Ok(false);
    };
    let right_path = head.path.strip_prefix('/') == Some(token);
    let right_origin = head.origin.as_deref().is_none_or(|o| o == origin);
    let cors = format!(
        "Access-Control-Allow-Origin: {origin}\r\nAccess-Control-Allow-Private-Network: true\r\nVary: Origin\r\n"
    );
    if !right_path || !right_origin {
        stream.write_all(
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )?;
        return Ok(false);
    }
    match head.method.as_str() {
        "OPTIONS" => {
            write!(
                stream,
                "HTTP/1.1 204 No Content\r\n{cors}Access-Control-Allow-Methods: GET\r\nAccess-Control-Max-Age: 60\r\nConnection: close\r\n\r\n"
            )?;
            Ok(false)
        }
        "GET" => {
            write!(
                stream,
                "HTTP/1.1 200 OK\r\n{cors}Content-Type: application/octet-stream\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            )?;
            stream.write_all(bytes)?;
            stream.flush()?;
            Ok(true)
        }
        _ => {
            stream.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )?;
            Ok(false)
        }
    }
}
