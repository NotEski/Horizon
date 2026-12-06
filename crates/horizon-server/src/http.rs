//! Just enough HTTP/1.1 for the control API on 127.0.0.1 and the web panel (docs/server.md, sections 6 and
//! 8): one request per connection, bodies with a Content-Length. No async runtime and no dependency: a
//! thread per connection is plenty for a CLI, a panel tab and an MCP client.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    time::Duration,
};

/// The largest request body the API takes (a console command, a settings change).
const MAX_BODY: usize = 1 << 20;
/// The longest request line or header line taken.
const MAX_LINE: usize = 8 << 10;

pub struct Request {
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
    /// One `key=value` from the query string (no percent-decoding: the API's values are numbers and
    /// tokens).
    pub fn param(&self, key: &str) -> Option<&str> {
        self.query
            .split('&')
            .filter_map(|p| p.split_once('='))
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v)
    }
}

pub struct Response {
    pub status: u16,
    pub content_type: &'static str,
    pub headers: Vec<(&'static str, String)>,
    pub body: String,
    /// Writes the body itself instead of `body`, after the head (a file, a stream of events); the
    /// connection's end ends the body unless it sets a Content-Length.
    pub stream: Option<Box<dyn FnOnce(&TcpStream) + Send>>,
}

impl Response {
    pub fn json(status: u16, value: &serde_json::Value) -> Self {
        Self::text(status, "application/json", value.to_string())
    }
    pub fn error(status: u16, message: &str) -> Self {
        Self::json(status, &serde_json::json!({ "error": message }))
    }
    pub fn text(status: u16, content_type: &'static str, body: impl Into<String>) -> Self {
        Self {
            status,
            content_type,
            headers: Vec::new(),
            body: body.into(),
            stream: None,
        }
    }
    /// A file sent as it is read, for a download (`name` is what the browser saves it as).
    pub fn file(path: std::path::PathBuf, name: &str) -> Self {
        let Ok(length) = std::fs::metadata(&path).map(|m| m.len()) else {
            return Self::error(404, "no such file");
        };
        let mut response = Self::text(200, "application/octet-stream", "")
            .with("Content-Length", length.to_string())
            .with(
                "Content-Disposition",
                format!("attachment; filename=\"{name}\""),
            );
        response.stream = Some(Box::new(move |mut stream: &TcpStream| {
            if let Ok(mut file) = std::fs::File::open(&path) {
                let _ = std::io::copy(&mut file, &mut stream);
            }
        }));
        response
    }
    pub fn with(mut self, header: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((header, value.into()));
        self
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        303 => "See Other",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        _ => "Error",
    }
}

/// `read_line` under a limit: more than MAX_LINE without a '\n' is an error
/// (InvalidInput), not a line that grows for as long as the client streams.
fn read_line_bounded(reader: &mut impl BufRead, line: &mut String) -> std::io::Result<usize> {
    let n = reader.by_ref().take(MAX_LINE as u64 + 1).read_line(line)?;
    if n > MAX_LINE {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "line too long",
        ));
    }
    Ok(n)
}

/// How long a client has for its whole request (line, headers and body): the per-read timeout alone
/// let one byte every few seconds hold a connection, and its thread, without end.
pub const REQUEST_DEADLINE: Duration = Duration::from_secs(10);

/// Connections a listener serves at once ([`serve`], the management server); past it a new one is
/// closed unanswered.
pub const MAX_OPEN: usize = 64;

/// One of a listener's [`MAX_OPEN`] connections, given back when dropped.
pub struct Slot(std::sync::Arc<std::sync::atomic::AtomicUsize>);
impl Slot {
    /// A slot of `open`'s, or None when `max` are taken.
    pub fn take(open: &std::sync::Arc<std::sync::atomic::AtomicUsize>, max: usize) -> Option<Self> {
        use std::sync::atomic::Ordering;
        let mut n = open.load(Ordering::Acquire);
        while n < max {
            match open.compare_exchange_weak(n, n + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return Some(Self(open.clone())),
                Err(now) => n = now,
            }
        }
        None
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

/// Fails every read once `until` has passed: one deadline for a whole request.
struct Deadline<R> {
    inner: R,
    until: std::time::Instant,
}
impl<R: Read> Read for Deadline<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if std::time::Instant::now() >= self.until {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        self.inner.read(buf)
    }
}

/// Reads one request from a connection, plain or TLS (the management protocol's `websocket::Link`),
/// within [`REQUEST_DEADLINE`].
pub fn read_request(stream: impl Read) -> Result<Request, Response> {
    read_request_within(stream, REQUEST_DEADLINE)
}

fn read_request_within(stream: impl Read, deadline: Duration) -> Result<Request, Response> {
    fn bad(m: &str) -> Response {
        Response::error(400, m)
    }
    fn read_line(
        reader: &mut impl BufRead,
        line: &mut String,
        what: &str,
    ) -> Result<usize, Response> {
        read_line_bounded(reader, line).map_err(|e| {
            if e.kind() == std::io::ErrorKind::InvalidInput {
                bad("line too long")
            } else {
                bad(what)
            }
        })
    }
    let mut reader = BufReader::new(Deadline {
        inner: stream,
        until: std::time::Instant::now() + deadline,
    });
    let mut line = String::new();
    read_line(&mut reader, &mut line, "no request")?;
    let mut parts = line.split_whitespace();
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        return Err(bad("malformed request line"));
    };
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        if read_line(&mut reader, &mut line, "headers")? == 0 || line.trim().is_empty() {
            break;
        }
        if headers.len() > 64 {
            return Err(bad("too many headers"));
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_owned(), v.trim().to_owned()));
        }
    }
    let length = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .map_or(Ok(0), |(_, v)| v.parse::<usize>())
        .map_err(|_| bad("bad Content-Length"))?;
    if length > MAX_BODY {
        return Err(Response::error(413, "the body is too large"));
    }
    // Grown as the bytes come, not allocated whole for a Content-Length nobody sends.
    let mut body = Vec::new();
    match reader.take(length as u64).read_to_end(&mut body) {
        Ok(n) if n == length => {}
        _ => return Err(bad("the body is shorter than its Content-Length")),
    }
    Ok(Request {
        method: method.to_owned(),
        path: path.to_owned(),
        query: query.to_owned(),
        headers,
        body,
    })
}

fn write_response(mut stream: &TcpStream, mut response: Response) {
    let _ = write_head(stream, &response);
    if let Some(body) = response.stream.take() {
        body(stream);
        let _ = stream.flush();
    }
}

/// The status line, the headers and `body`: all of a response but its `stream`.
pub fn write_head(mut out: impl Write, response: &Response) -> std::io::Result<()> {
    // A WebSocket upgrade: only the headers the handshake needs, then the socket is the stream's.
    let mut head = if response.status == 101 {
        "HTTP/1.1 101 Switching Protocols\r\n".to_owned()
    } else {
        format!(
            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nCache-Control: no-store\r\nConnection: close\r\n",
            response.status,
            reason(response.status),
            response.content_type,
        )
    };
    if response.stream.is_none() && response.status != 101 {
        head.push_str(&format!("Content-Length: {}\r\n", response.body.len()));
    }
    for (name, value) in &response.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    out.write_all(head.as_bytes())?;
    out.write_all(response.body.as_bytes())?;
    out.flush()
}

/// How long one write to a client may block ([`serve`]). It limits each write, not a whole
/// download: a slow reader that takes its bytes keeps going, one that stops reading is dropped.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(30);

/// Serves `handle` on `listener` until the process ends, a thread per connection.
pub fn serve(
    listener: TcpListener,
    handle: impl Fn(&Request) -> Response + Send + Sync + 'static,
) -> std::io::Result<()> {
    serve_with_write_timeout(listener, WRITE_TIMEOUT, handle)
}

/// [`serve`] with its own per-write timeout.
fn serve_with_write_timeout(
    listener: TcpListener,
    write_timeout: Duration,
    handle: impl Fn(&Request) -> Response + Send + Sync + 'static,
) -> std::io::Result<()> {
    let handle = std::sync::Arc::new(handle);
    std::thread::Builder::new()
        .name("api".into())
        .spawn(move || {
            let open = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            for stream in listener.incoming().flatten() {
                let Some(slot) = Slot::take(&open, MAX_OPEN) else {
                    continue;
                };
                let handle = handle.clone();
                let _ = std::thread::Builder::new()
                    .name("api-client".into())
                    .spawn(move || {
                        let _slot = slot;
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                        // Without it a client that never reads holds this slot in a write for good.
                        let _ = stream.set_write_timeout(Some(write_timeout));
                        let response = match read_request(&stream) {
                            Ok(request) => handle(&request),
                            Err(response) => response,
                        };
                        write_response(&stream, response);
                    });
            }
        })?;
    Ok(())
}

/// One request to `address`, with a bearer token; the status and the body.
pub fn request(
    address: SocketAddr,
    token: &str,
    method: &str,
    path: &str,
    body: Option<&serde_json::Value>,
    timeout: Duration,
) -> std::io::Result<(u16, String)> {
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(5))?;
    stream.set_read_timeout(Some(timeout))?;
    let body = body.map(ToString::to_string).unwrap_or_default();
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    stream.flush()?;
    let mut text = String::new();
    stream.read_to_string(&mut text)?;
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| std::io::Error::other("not an HTTP response"))?;
    Ok((status, body.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_that_never_comes_is_not_allocated_up_front() {
        let request = b"POST /x HTTP/1.1\r\nContent-Length: 1000000\r\n\r\nabc";
        assert!(read_request(&request[..]).is_err_and(|r| r.status == 400));
    }

    #[test]
    fn slots_cap_open_connections_and_come_back() {
        let open = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let taken: Vec<_> = (0..3).filter_map(|_| Slot::take(&open, 2)).collect();
        assert_eq!(taken.len(), 2);
        drop(taken);
        assert!(Slot::take(&open, 2).is_some());
    }
}
