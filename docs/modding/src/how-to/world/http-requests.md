# HTTP requests

`host.http_get(url, token)` fetches a URL for a server mod without making the tick wait: it returns a ticket at once,
and `Hooks::http_response` brings the answer on a later tick. A mod that checks a ban list, posts a status or reads a
web API uses it. Nothing is allowed by default: both the mod and the server's admin have to say yes.

## Allowing it

The mod asks in its own manifest. This is the same kind of flag as `world_control` and `level_reset`: the
`capabilities` list is what a content mod adds to the world and stays `["registries"]`.

```toml
[native]
http = true
```

The admin lists the hosts in `server.toml`, one table per mod id. A mod with no table, or an empty `hosts`, reaches nothing.

```toml
[mod_http.my_mod]
hosts = ["api.example.com", "status.example.com:8443"]
max_body_kib = 512        # optional, 1 to 8192, default 1024
timeout_seconds = 10      # optional, 1 to 30, default 10
```

A host is a name or an IP address, exact and without case (no wildcards, schemes or paths); an IPv6 address is
`[::1]:8080`. `host` alone means the scheme's default port (80 for `http`, 443 for `https`); `host:port` means that
port only. Another host, a sub-domain or another port is refused. The section is checked when the server starts, and
a wrong one logs an error and allows nothing.

## Asking and answering

```rust,ignore
const STATUS: u64 = 1;

#[mod_api::horizon_mod]
impl Hooks for MyMod {
    fn player_logged_in(&self, host: &mut dyn ServerHost, _: &mut PlayerLoggedInEvent<'_>) {
        match host.http_get("https://api.example.com/status", STATUS) {
            Ok(ticket) => { /* keep it if the mod has several requests in flight */ }
            Err(HttpRefusal::HostNotAllowed) => { /* the admin's list does not name it */ }
            Err(_) => {}
        }
    }

    fn http_response(&self, _host: &mut dyn ServerHost, event: &mut HttpResponseEvent<'_>) {
        if event.token != STATUS {
            return;
        }
        match event.outcome {
            HttpOutcome::Response { status: 200, body } => { /* the whole body */ }
            HttpOutcome::Response { status, .. } => { /* any other status is a response too */ }
            HttpOutcome::Failed(why) => { /* Timeout, TooLarge or Connection */ }
        }
    }
}
```

| Call | Meaning |
| --- | --- |
| `host.http_get(url, token) -> Result<HttpTicket, HttpRefusal>` | Starts a GET and returns at once. |
| `Hooks::http_response(host, event)` | `event.owner`, `event.ticket`, `event.token`, `event.outcome`; only the asking mod hears it. |

**Refusals.** `NotInMod` outside a mod's hook; `NotPermitted` without `[native] http` in the calling mod's own
manifest (another mod's declaration does not count) and on a client; `InvalidUrl` for anything but an absolute `http`
or `https` URL, or one with a user name or password; `HostNotAllowed` for a host and port the admin did not list;
`TooMany` with `MAX_PENDING_HTTP` (8) requests of the mod still waiting. A refused call sends nothing.

**Timing.** The request runs on a thread of its own. Finished requests are answered at the start of a server tick, right
after `server_tick`'s start phase and after the due tasks, in the order they finished; never in the tick that asked.
The answer is dropped, not delayed, when the world closes.

**Limits.** The body limit and the time limit (the whole request, connecting and reading) come from the admin's table,
never above 8 MiB and 30 seconds. A longer body fails the request as `TooLarge` and none of it is given. Any status is a
response: a 404 or a 500 comes back as `Response`. Redirects are not followed (a 3xx comes back as it is, so a redirect
cannot leave the list), only `GET` is sent, and the mod cannot set headers.

**Not covered.** The list names hosts, not addresses: an admin who lists a name trusts its DNS, and one who lists
`127.0.0.1` or a private address lets the mod reach that service. Keep local services off the list unless the mod is
meant to talk to them.
