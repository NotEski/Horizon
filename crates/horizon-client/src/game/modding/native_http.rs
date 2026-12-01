//! `http_get`: a server mod's HTTP GET, run on a thread of its own and answered through the `http_response` hook
//! at the start of a later server tick, so the tick never waits for the network. What a mod may reach is the
//! server admin's `[mod_http]` table in `server.toml` (`horizon_server_files::mod_http`) together with the mod's own
//! `[native] http`; both must say yes, and by default neither does.
use super::Game;
use horizon_server_files::mod_http::{ModHttp, ModHttpRule, UrlRefusal};
use mod_api::{HttpFailure, HttpOutcome, HttpRefusal, HttpTicket, MAX_PENDING_HTTP};
use std::collections::HashMap;
use std::io::Read;
use std::sync::{
    RwLock,
    mpsc::{Receiver, Sender, channel},
};
use std::time::Duration;

/// The admin's tables, set once by the dedicated server's start. Without them (a client, a singleplayer world)
/// every table is empty and nothing is allowed.
static RULES: RwLock<ModHttp> = RwLock::new(ModHttp(std::collections::BTreeMap::new()));

impl Game<'_> {
    /// Installs the admin's `[mod_http]` tables (already checked) when the dedicated server starts.
    pub(in crate::game) fn set_mod_http(&mut self, rules: ModHttp) {
        *RULES.write().unwrap_or_else(|e| e.into_inner()) = rules;
    }
}

pub(super) fn rule_for(owner: &str) -> Option<ModHttpRule> {
    RULES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .rule(owner)
        .cloned()
}

/// A finished request, on its way back to the mod that made it.
pub(super) struct Done {
    pub(super) owner: &'static str,
    pub(super) ticket: HttpTicket,
    pub(super) token: u64,
    pub(super) outcome: HttpOutcome,
}

/// The requests of the running world: dropped whenever a world opens or closes, so an answer never reaches the
/// next world (the threads finish and find the channel closed).
pub(super) struct HttpQueue {
    next_id: u64,
    /// How many requests each mod has waiting for their answer.
    pending: HashMap<&'static str, usize>,
    send: Sender<Done>,
    receive: Receiver<Done>,
}

impl Default for HttpQueue {
    fn default() -> Self {
        let (send, receive) = channel();
        Self {
            next_id: 0,
            pending: HashMap::new(),
            send,
            receive,
        }
    }
}

impl HttpQueue {
    /// The world closed or opened: nothing carries over.
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Starts `url` for `owner` under `rule` (its admin table, none when it has no table) and returns its ticket.
    pub(super) fn start(
        &mut self,
        owner: &'static str,
        url: &str,
        token: u64,
        rule: Option<&ModHttpRule>,
    ) -> Result<HttpTicket, HttpRefusal> {
        // An absent table allows nothing, but a bad URL is still reported as one.
        let none = ModHttpRule::default();
        let rule = rule.unwrap_or(&none);
        let url = rule.allow(url).map_err(|refusal| match refusal {
            UrlRefusal::Invalid => HttpRefusal::InvalidUrl,
            UrlRefusal::HostNotAllowed => HttpRefusal::HostNotAllowed,
        })?;
        let waiting = self.pending.entry(owner).or_insert(0);
        if *waiting >= MAX_PENDING_HTTP {
            return Err(HttpRefusal::TooMany);
        }
        let (max_body, timeout) = (rule.max_body_bytes(), rule.timeout());
        let spawned = std::thread::Builder::new()
            .name("mod-http".into())
            .spawn({
                let send = self.send.clone();
                let ticket = HttpTicket(self.next_id + 1);
                move || {
                    let outcome = fetch(&url, max_body, timeout);
                    // A closed channel: the world is gone, nobody to tell.
                    let _ = send.send(Done {
                        owner,
                        ticket,
                        token,
                        outcome,
                    });
                }
            })
            // No thread to run it on: the same answer as a full queue.
            .map_err(|_| HttpRefusal::TooMany)?;
        drop(spawned);
        *waiting += 1;
        self.next_id += 1;
        Ok(HttpTicket(self.next_id))
    }

    /// The next finished request, in the order they finished, taken off the queue. One at a time, so a hook that
    /// panics leaves the rest waiting.
    pub(super) fn pop_done(&mut self) -> Option<Done> {
        let done = self.receive.try_recv().ok()?;
        if let Some(waiting) = self.pending.get_mut(done.owner) {
            *waiting = waiting.saturating_sub(1);
        }
        Some(done)
    }
}

/// One GET: any status is a response, a redirect is not followed, and the body is read only up to `max_body`
/// bytes within `timeout` for the whole request.
pub(super) fn fetch(url: &str, max_body: u64, timeout: Duration) -> HttpOutcome {
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(timeout)
        .user_agent("Horizon-Mod-Http")
        .build();
    let response = match agent.get(url).call() {
        Ok(response) | Err(ureq::Error::Status(_, response)) => response,
        Err(ureq::Error::Transport(transport)) => {
            return HttpOutcome::Failed(failure(&transport));
        }
    };
    let status = response.status();
    let announced = response
        .header("content-length")
        .and_then(|length| length.trim().parse::<u64>().ok());
    if announced.is_some_and(|length| length > max_body) {
        return HttpOutcome::Failed(HttpFailure::TooLarge);
    }
    let mut body = Vec::new();
    if let Err(error) = response
        .into_reader()
        .take(max_body + 1)
        .read_to_end(&mut body)
    {
        return HttpOutcome::Failed(failure(&error));
    }
    if body.len() as u64 > max_body {
        return HttpOutcome::Failed(HttpFailure::TooLarge);
    }
    HttpOutcome::Response { status, body }
}

/// A timeout anywhere in the error's chain is `Timeout`, anything else `Connection`.
fn failure(error: &(dyn std::error::Error + 'static)) -> HttpFailure {
    let mut next = Some(error);
    while let Some(error) = next {
        if let Some(io) = error.downcast_ref::<std::io::Error>()
            && matches!(
                io.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            )
        {
            return HttpFailure::Timeout;
        }
        next = error.source();
    }
    HttpFailure::Connection
}

impl Game<'_> {
    /// `http_get`: check the request now, run it on a thread, answer it through `http_response` later.
    pub(in crate::game) fn http_get(
        &mut self,
        url: &str,
        token: u64,
    ) -> Result<HttpTicket, HttpRefusal> {
        let owner = mod_api::content::crash::current_native_mod().ok_or(HttpRefusal::NotInMod)?;
        // The caller's own manifest, never another mod's; and only a server makes requests for its mods.
        if self.remote.is_some() || self.native_grant(|native| native.http).is_none() {
            log::warn!("mod {owner}: http_get: refused (no `[native] http` in its manifest)");
            return Err(HttpRefusal::NotPermitted);
        }
        let result = self.http_start_for(owner, url, token);
        if let Err(refusal) = &result {
            log::warn!("mod {owner}: http_get: refused ({refusal:?})");
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    /// A local server that answers each connection with `reply` once it has read the request head; with a
    /// `stall`, it holds the connection open that long first.
    fn serve(replies: Vec<(Vec<u8>, Duration)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let mut lines = Vec::new();
            for (reply, stall) in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                reader.read_line(&mut first).unwrap();
                lines.push(first.trim().to_string());
                while reader.read_line(&mut String::new()).unwrap() > 2 {}
                std::thread::sleep(stall);
                let _ = stream.write_all(&reply);
            }
            lines
        });
        (format!("127.0.0.1:{}", address.port()), handle)
    }

    fn reply(status: &str, extra: &str, body: &[u8]) -> Vec<u8> {
        let mut out = format!(
            "HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        out.extend_from_slice(body);
        out
    }

    fn rule(hosts: &[&str]) -> ModHttpRule {
        ModHttpRule {
            hosts: hosts.iter().map(|h| h.to_string()).collect(),
            ..Default::default()
        }
    }

    fn wait(queue: &mut HttpQueue) -> Done {
        for _ in 0..500 {
            if let Some(done) = queue.pop_done() {
                return done;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("no answer in 10 s");
    }

    /// A request is answered later, with its ticket and token, the status and the whole body; a 404 is a response.
    #[test]
    fn a_listed_host_is_fetched_and_answered_later() {
        let (host, server) = serve(vec![
            (reply("200 OK", "", b"hello"), Duration::ZERO),
            (reply("404 Not Found", "", b"gone"), Duration::ZERO),
        ]);
        let rule = rule(&[&host]);
        let mut queue = HttpQueue::default();
        let first = queue
            .start("mod_a", &format!("http://{host}/one?x=1"), 7, Some(&rule))
            .unwrap();
        // Returned at once: nothing is answered before the thread is done and the tick polls.
        let done = wait(&mut queue);
        assert_eq!((done.owner, done.ticket, done.token), ("mod_a", first, 7));
        assert_eq!(
            done.outcome,
            HttpOutcome::Response {
                status: 200,
                body: b"hello".to_vec()
            }
        );
        let second = queue
            .start("mod_a", &format!("http://{host}/two"), 8, Some(&rule))
            .unwrap();
        assert_ne!(first, second);
        let done = wait(&mut queue);
        assert_eq!((done.ticket, done.token), (second, 8));
        assert_eq!(
            done.outcome,
            HttpOutcome::Response {
                status: 404,
                body: b"gone".to_vec()
            }
        );
        assert_eq!(
            server.join().unwrap(),
            ["GET /one?x=1 HTTP/1.1", "GET /two HTTP/1.1"]
        );
    }

    /// Nothing is allowed by default, and nothing outside the list: the listener below is never contacted.
    #[test]
    fn an_unlisted_host_is_refused_before_anything_is_sent() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://127.0.0.1:{port}/");
        let mut queue = HttpQueue::default();
        assert_eq!(
            queue.start("mod_a", &url, 1, None),
            Err(HttpRefusal::HostNotAllowed)
        );
        let other = rule(&["127.0.0.1:1", "localhost"]);
        assert_eq!(
            queue.start("mod_a", &url, 1, Some(&other)),
            Err(HttpRefusal::HostNotAllowed)
        );
        assert_eq!(
            queue.start("mod_a", "gopher://127.0.0.1/", 1, Some(&other)),
            Err(HttpRefusal::InvalidUrl)
        );
        std::thread::sleep(Duration::from_millis(100));
        assert!(listener.accept().is_err(), "a connection was made");
        assert!(queue.pop_done().is_none());
    }

    /// A redirect is handed to the mod as it is, never followed to a host the list does not name.
    #[test]
    fn a_redirect_is_not_followed() {
        let (host, server) = serve(vec![(
            reply(
                "302 Found",
                "Location: http://127.0.0.1:1/elsewhere\r\n",
                b"",
            ),
            Duration::ZERO,
        )]);
        let outcome = fetch(&format!("http://{host}/"), 1024, Duration::from_secs(5));
        assert_eq!(
            outcome,
            HttpOutcome::Response {
                status: 302,
                body: Vec::new()
            }
        );
        server.join().unwrap();
    }

    #[test]
    fn a_body_over_the_limit_fails_whether_announced_or_not() {
        let big = vec![b'x'; 2048];
        let streamed = {
            // No Content-Length: the body ends when the connection closes.
            let mut r = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
            r.extend_from_slice(&big);
            r
        };
        let (host, server) = serve(vec![
            (reply("200 OK", "", &big), Duration::ZERO),
            (streamed, Duration::ZERO),
            (reply("200 OK", "", &big[..1024]), Duration::ZERO),
        ]);
        let url = format!("http://{host}/");
        let limit = Duration::from_secs(5);
        assert_eq!(
            fetch(&url, 1024, limit),
            HttpOutcome::Failed(HttpFailure::TooLarge)
        );
        assert_eq!(
            fetch(&url, 1024, limit),
            HttpOutcome::Failed(HttpFailure::TooLarge)
        );
        // Exactly the limit is fine.
        assert!(matches!(
            fetch(&url, 1024, limit),
            HttpOutcome::Response { status: 200, body } if body.len() == 1024
        ));
        server.join().unwrap();
    }

    #[test]
    fn a_slow_host_times_out_and_a_closed_port_is_a_connection_failure() {
        let (host, server) = serve(vec![(
            reply("200 OK", "", b"late"),
            Duration::from_millis(1500),
        )]);
        let url = format!("http://{host}/");
        assert_eq!(
            fetch(&url, 1024, Duration::from_millis(300)),
            HttpOutcome::Failed(HttpFailure::Timeout)
        );
        server.join().unwrap();
        // The listener is gone: nothing accepts there.
        assert_eq!(
            fetch(&url, 1024, Duration::from_secs(2)),
            HttpOutcome::Failed(HttpFailure::Connection)
        );
    }

    /// A mod has `MAX_PENDING_HTTP` requests waiting at most, counted per mod; an answer frees a place.
    #[test]
    fn a_mod_may_have_only_so_many_requests_waiting() {
        let stall = Duration::from_millis(200);
        let (host, _server) = serve(vec![
            (reply("200 OK", "", b"ok"), stall);
            MAX_PENDING_HTTP + 2
        ]);
        let rule = rule(&[&host]);
        let url = format!("http://{host}/");
        let mut queue = HttpQueue::default();
        for _ in 0..MAX_PENDING_HTTP {
            queue.start("busy", &url, 0, Some(&rule)).unwrap();
        }
        assert_eq!(
            queue.start("busy", &url, 0, Some(&rule)),
            Err(HttpRefusal::TooMany)
        );
        // Another mod's count is its own.
        assert!(queue.start("other", &url, 0, Some(&rule)).is_ok());
        let _ = wait(&mut queue);
        assert!(queue.start("busy", &url, 0, Some(&rule)).is_ok());
    }

    /// The world closing drops what is waiting: nothing is answered to the next world.
    #[test]
    fn clearing_the_queue_drops_the_answers() {
        let (host, server) = serve(vec![(reply("200 OK", "", b"x"), Duration::ZERO)]);
        let rule = rule(&[&host]);
        let mut queue = HttpQueue::default();
        queue
            .start("mod_a", &format!("http://{host}/"), 1, Some(&rule))
            .unwrap();
        queue.clear();
        server.join().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(queue.pop_done().is_none());
    }
}
