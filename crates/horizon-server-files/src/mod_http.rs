//! The shared `[mod_http]` server settings: which hosts a mod may reach with `http_get`, per mod id.
//! Read by the supervisor (it keeps and checks the section) and by the game (it enforces it).
//!
//! ```toml
//! [mod_http.audit_mod]
//! hosts = ["api.example.com", "status.example.com:8443"]
//! max_body_kib = 512        # optional, 1 to 8192 (default 1024)
//! timeout_seconds = 10      # optional, 1 to 30 (default 10)
//! ```
//!
//! Nothing is allowed by default: a mod with no table, or an empty `hosts`, reaches nothing.
use std::collections::BTreeMap;

/// The most a response body may hold, whatever the table says: 8 MiB.
pub const HARD_MAX_BODY_KIB: u32 = 8192;
/// The default body limit: 1 MiB.
pub const DEFAULT_MAX_BODY_KIB: u32 = 1024;
/// The longest a request may take from connecting to the last body byte, whatever the table says.
pub const HARD_MAX_TIMEOUT_SECONDS: u32 = 30;
/// The default time limit.
pub const DEFAULT_TIMEOUT_SECONDS: u32 = 10;

/// `[mod_http]`: one table per mod id.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct ModHttp(pub BTreeMap<String, ModHttpRule>);

/// `[mod_http.<mod id>]`: what one mod may reach.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModHttpRule {
    /// `host` (the scheme's default port: 80 for http, 443 for https) or `host:port` (that port only); an IPv6
    /// address is written `[::1]:8080`. Exact names, compared without case; no wildcards, no paths, no schemes.
    pub hosts: Vec<String>,
    /// The longest response body, in KiB; a longer one fails the request.
    pub max_body_kib: u32,
    /// The longest a request may take, in seconds.
    pub timeout_seconds: u32,
}

impl Default for ModHttpRule {
    fn default() -> Self {
        Self {
            hosts: Vec::new(),
            max_body_kib: DEFAULT_MAX_BODY_KIB,
            timeout_seconds: DEFAULT_TIMEOUT_SECONDS,
        }
    }
}

/// Why a request URL was not allowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UrlRefusal {
    /// Not an absolute `http` or `https` URL with a host, or it carries a user name or password.
    Invalid,
    /// A well-formed URL whose host and port the mod's table does not list.
    HostNotAllowed,
}

impl ModHttp {
    pub fn is_default(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether the tables are well formed: a mod id of `[a-z0-9_]{1,64}`, valid host entries, limits in range.
    pub fn check(&self) -> Result<(), String> {
        for (id, rule) in &self.0 {
            let plain = !id.is_empty()
                && id.len() <= 64
                && id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
            if !plain {
                return Err(format!(
                    "mod_http.{id}: a mod id is 1 to 64 of a-z, 0-9 and _"
                ));
            }
            if !(1..=HARD_MAX_BODY_KIB).contains(&rule.max_body_kib) {
                return Err(format!(
                    "mod_http.{id}.max_body_kib must be from 1 to {HARD_MAX_BODY_KIB}"
                ));
            }
            if !(1..=HARD_MAX_TIMEOUT_SECONDS).contains(&rule.timeout_seconds) {
                return Err(format!(
                    "mod_http.{id}.timeout_seconds must be from 1 to {HARD_MAX_TIMEOUT_SECONDS}"
                ));
            }
            for entry in &rule.hosts {
                entry
                    .parse::<HostEntry>()
                    .map_err(|e| format!("mod_http.{id}.hosts: {entry:?}: {e}"))?;
            }
        }
        Ok(())
    }

    /// The table of mod `id`, if it has one.
    pub fn rule(&self, id: &str) -> Option<&ModHttpRule> {
        self.0.get(id)
    }
}

/// One `hosts` entry: a lowercase host and the port it names, if any.
#[derive(Debug, PartialEq, Eq)]
struct HostEntry {
    host: String,
    port: Option<u16>,
}

impl std::str::FromStr for HostEntry {
    type Err = &'static str;
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (host, port) = if let Some(rest) = text.strip_prefix('[') {
            let (inside, after) = rest.split_once(']').ok_or("an unclosed [")?;
            let port = match after {
                "" => None,
                _ => Some(after.strip_prefix(':').ok_or("text after ]")?),
            };
            let valid = !inside.is_empty() && inside.parse::<std::net::Ipv6Addr>().is_ok();
            if !valid {
                return Err("not an IPv6 address");
            }
            (format!("[{}]", inside.to_ascii_lowercase()), port)
        } else {
            let (host, port) = match text.rsplit_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (text, None),
            };
            let label_chars = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '.';
            if host.is_empty()
                || host.len() > 253
                || !host.chars().all(label_chars)
                || host.starts_with(['.', '-'])
                || host.ends_with(['.', '-'])
                || host.contains("..")
            {
                return Err(
                    "not a plain host name or IPv4 address (no scheme, path, user or wildcard)",
                );
            }
            (host.to_ascii_lowercase(), port)
        };
        let port = match port {
            None => None,
            Some(digits) => Some(
                digits
                    .parse::<u16>()
                    .ok()
                    .filter(|p| *p != 0 && !digits.starts_with('+'))
                    .ok_or("a port is 1 to 65535")?,
            ),
        };
        Ok(Self { host, port })
    }
}

impl ModHttpRule {
    /// The normalised URL (the text to request) when it is an `http` or `https` URL to a listed host. Only the
    /// mod's own `hosts` count; a URL with a user name or password, another scheme or no host is `Invalid`.
    pub fn allow(&self, url: &str) -> Result<String, UrlRefusal> {
        let url = url::Url::parse(url).map_err(|_| UrlRefusal::Invalid)?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(UrlRefusal::Invalid);
        }
        let host = url
            .host_str()
            .ok_or(UrlRefusal::Invalid)?
            .to_ascii_lowercase();
        let listed = self
            .hosts
            .iter()
            .filter_map(|entry| entry.parse::<HostEntry>().ok())
            .any(|entry| {
                entry.host == host
                    && match entry.port {
                        // The URL's own port, which the url crate drops when it is the scheme's default.
                        None => url.port().is_none(),
                        Some(port) => url.port_or_known_default() == Some(port),
                    }
            });
        if listed {
            Ok(url.into())
        } else {
            Err(UrlRefusal::HostNotAllowed)
        }
    }

    /// The body limit in bytes, within the hard maximum.
    pub fn max_body_bytes(&self) -> u64 {
        u64::from(self.max_body_kib.clamp(1, HARD_MAX_BODY_KIB)) * 1024
    }

    /// The time limit, within the hard maximum.
    pub fn timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(u64::from(
            self.timeout_seconds.clamp(1, HARD_MAX_TIMEOUT_SECONDS),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(hosts: &[&str]) -> ModHttpRule {
        ModHttpRule {
            hosts: hosts.iter().map(|h| h.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn nothing_is_allowed_by_default() {
        let none = ModHttp::default();
        assert!(none.is_default() && none.rule("any").is_none());
        assert_eq!(
            rule(&[]).allow("https://example.com/").unwrap_err(),
            UrlRefusal::HostNotAllowed
        );
    }

    #[test]
    fn a_host_entry_names_a_host_and_its_port() {
        let r = rule(&["Example.com", "127.0.0.1:8080", "[::1]:9"]);
        assert!(r.allow("https://example.com/a?b=c#d").is_ok());
        // No port in the entry: the scheme's default port only, over either scheme.
        assert!(r.allow("http://EXAMPLE.com:80/").is_ok());
        assert!(r.allow("https://example.com:443/").is_ok());
        for other in ["https://example.com:8443/", "https://www.example.com/"] {
            assert_eq!(
                r.allow(other).unwrap_err(),
                UrlRefusal::HostNotAllowed,
                "{other}"
            );
        }
        assert!(r.allow("http://127.0.0.1:8080/x").is_ok());
        assert_eq!(
            r.allow("http://127.0.0.1/").unwrap_err(),
            UrlRefusal::HostNotAllowed
        );
        assert!(r.allow("http://[::1]:9/").is_ok());
    }

    #[test]
    fn a_url_cannot_smuggle_another_host_past_the_list() {
        let r = rule(&["example.com"]);
        for bad in [
            "https://example.com@evil.test/",
            "https://user:pw@example.com/",
            "ftp://example.com/",
            "file:///etc/passwd",
            "example.com",
        ] {
            assert_eq!(r.allow(bad).unwrap_err(), UrlRefusal::Invalid, "{bad}");
        }
        for other in [
            "https://example.com.evil.test/",
            "https://evil.test/?example.com",
            "https://example.com%2eevil.test/",
            // The URL crate reads this as host `x`, and the request goes to the URL it normalised.
            "https:///x",
        ] {
            assert!(r.allow(other).is_err(), "{other}");
        }
    }

    #[test]
    fn the_tables_are_checked() {
        let parse = |text: &str| toml::from_str::<ModHttp>(text).unwrap();
        assert!(
            parse("[a_mod]\nhosts = [\"example.com\", \"[::1]:80\"]\n")
                .check()
                .is_ok()
        );
        for bad in [
            "[Bad]\nhosts = []\n",
            "[a]\nhosts = [\"https://example.com\"]\n",
            "[a]\nhosts = [\"*.example.com\"]\n",
            "[a]\nhosts = [\"example.com/path\"]\n",
            "[a]\nhosts = [\"example.com:0\"]\n",
            "[a]\nhosts = [\"example.com:99999\"]\n",
            "[a]\nhosts = [\"::1\"]\n",
            "[a]\nmax_body_kib = 0\n",
            "[a]\nmax_body_kib = 8193\n",
            "[a]\ntimeout_seconds = 31\n",
        ] {
            assert!(parse(bad).check().is_err(), "{bad}");
        }
        assert!(toml::from_str::<ModHttp>("[a]\nhost = []\n").is_err());
    }

    #[test]
    fn limits_stay_inside_the_hard_maximum() {
        let mut r = rule(&[]);
        assert_eq!(r.max_body_bytes(), 1 << 20);
        assert_eq!(r.timeout().as_secs(), 10);
        r.max_body_kib = u32::MAX;
        r.timeout_seconds = u32::MAX;
        assert_eq!(r.max_body_bytes(), 8 << 20);
        assert_eq!(r.timeout().as_secs(), 30);
    }
}
