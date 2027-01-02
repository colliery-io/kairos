//! The redirect URIs of an MCP client (#459): which ones a client can
//! register, and which one of a request matches.

use url::{Host, Url};

use super::site::is_loopback;

/// The longest redirect URI.
const MAX_LEN: usize = 2048;

/// Can a client register `uri`? HTTPS, or HTTP on this computer. Not a
/// scheme of an app, a fragment, a user name or a password.
pub fn may_register(uri: &str) -> bool {
    if uri.len() > MAX_LEN || uri.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let Ok(url) = Url::parse(uri) else {
        return false;
    };
    let Some(host) = url.host() else {
        return false;
    };
    let scheme_ok = match url.scheme() {
        "https" => true,
        "http" => is_loopback(&host),
        _ => false,
    };
    scheme_ok && url.fragment().is_none() && url.username().is_empty() && url.password().is_none()
}

/// The URL with no port, when it is HTTP on a loopback IP (RFC 8252 7.3).
/// Not for `localhost`: that is a name.
fn loopback_ip_without_port(uri: &str) -> Option<Url> {
    let mut url = Url::parse(uri).ok()?;
    let loopback_ip = match url.host()? {
        Host::Ipv4(ip) => ip.is_loopback(),
        Host::Ipv6(ip) => ip.is_loopback(),
        Host::Domain(_) => false,
    };
    if url.scheme() != "http" || !loopback_ip {
        return None;
    }
    url.set_port(None).ok()?;
    Some(url)
}

/// Is `requested` one of the `registered` URIs? The text must be the same.
/// On a loopback IP the port is free: an app gets a new port from the system
/// for each login.
pub fn matches(registered: &[String], requested: &str) -> bool {
    if !may_register(requested) {
        return false;
    }
    if registered.iter().any(|uri| uri == requested) {
        return true;
    }
    let Some(requested) = loopback_ip_without_port(requested) else {
        return false;
    };
    registered
        .iter()
        .filter_map(|uri| loopback_ip_without_port(uri))
        .any(|uri| uri == requested)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_and_this_computer_can_register() {
        for good in [
            "https://claude.ai/api/mcp/auth_callback",
            "http://127.0.0.1/callback",
            "http://127.0.0.1:5000/callback",
            "http://[::1]:5000/callback",
            "http://localhost:5000/callback",
            "https://app.example/cb?x=1",
        ] {
            assert!(may_register(good), "{good}");
        }
        for bad in [
            "",
            "/callback",
            "http://app.example/cb",
            "http://127.0.0.1.evil.test/cb",
            "http://localhost.evil.test/cb",
            "cursor://callback",
            "javascript:alert(1)",
            "data:text/html,x",
            "https://app.example/cb#x",
            "https://user@app.example/cb",
            "https://user:pw@app.example/cb",
            "https://app.example/c b",
            "https://app.example/cb\nx",
        ] {
            assert!(!may_register(bad), "{bad:?}");
        }
        assert!(!may_register(&format!(
            "https://a.test/{}",
            "x".repeat(2048)
        )));
    }

    #[test]
    fn a_loopback_ip_has_a_free_port_and_nothing_else_has() {
        let registered = |uri: &str| vec![uri.to_string()];
        let ip = registered("http://127.0.0.1/callback");
        assert!(matches(&ip, "http://127.0.0.1/callback"));
        assert!(matches(&ip, "http://127.0.0.1:53211/callback"));
        assert!(!matches(&ip, "http://127.0.0.1:53211/other"));
        assert!(!matches(&ip, "http://127.0.0.1:53211/callback?x=1"));
        assert!(!matches(&ip, "http://127.0.0.2:53211/callback"));
        assert!(!matches(&ip, "https://127.0.0.1:53211/callback"));
        assert!(!matches(&ip, "http://localhost:53211/callback"));
        assert!(matches(
            &registered("http://[::1]:1/callback"),
            "http://[::1]:2/callback"
        ));

        let name = registered("http://localhost:5000/callback");
        assert!(matches(&name, "http://localhost:5000/callback"));
        assert!(!matches(&name, "http://localhost:5001/callback"));

        let web = registered("https://app.example/cb");
        assert!(matches(&web, "https://app.example/cb"));
        for bad in [
            "https://app.example/cb/",
            "https://app.example:8443/cb",
            "https://app.example/cb?next=evil",
            "https://app.example/cb/../x",
            "https://app.example.evil.test/cb",
            "https://evil.test/cb",
        ] {
            assert!(!matches(&web, bad), "{bad}");
        }
    }
}
