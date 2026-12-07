//! Host method declarations; access defaults and game forwarders are generated.
#![allow(unused_variables)]
use crate::*;
/// The server host's methods of the `http` area, implemented by the game and reached through [`ServerHost`].
#[horizon_mod_api_macros::host_area]
pub trait HttpServerHost {
    /// Side: server.
    /// Starts an HTTP GET of `url` and returns at once: the answer comes later, to this mod only, through
    /// `Hooks::http_response` with the returned ticket and `token`, on the server thread at the start of a
    /// later tick. The tick never waits for the network. Redirects are not followed, and no header but the
    /// engine's own is sent.
    ///
    /// Nothing is allowed by default. The call needs both the calling mod's own manifest, `[native] http = true`
    /// (another mod's declaration does not count), and the server admin's `[mod_http.<mod id>] hosts` in
    /// `server.toml` naming the URL's host and port. The admin's `max_body_kib` (default 1024, at most 8192)
    /// bounds the body and `timeout_seconds` (default 10, at most 30) the whole request.
    ///
    /// Refused with `NotInMod` outside a mod's hook, `NotPermitted` without the manifest declaration (also on a
    /// client and for an unidentified caller), `InvalidUrl` for anything but an absolute `http` or `https` URL
    /// without a user name or password, `HostNotAllowed` for a host or port the admin did not list, and `TooMany`
    /// with `MAX_PENDING_HTTP` requests of the mod still waiting. Only a request that was started is answered;
    /// the answer is dropped with the world.
    #[access(WorldOnly)]
    fn http_get(&mut self, url: &str, token: u64) -> Result<HttpTicket, HttpRefusal>;
}
