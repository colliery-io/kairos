//! The OAuth issuer and the resource of one organization (#459).
//!
//! Both come from the settings, and never from the `Host` of the request
//! alone: with one fixed tenant the issuer is `KAIROS_PUBLIC_URL`; with a base
//! domain it is the host of the organization, with the scheme and the port of
//! `KAIROS_PUBLIC_URL`. The `Host` only says which organization it is, as it
//! does for each other request (`middleware::tenant`).

use axum::http::HeaderMap;
use kairos_db::tenant::is_valid_tenant_slug;
use url::{Host, Url};

use crate::config::AppConfig;

/// One organization, as the authorization server sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    /// The issuer: an origin with no `/` at the end.
    pub issuer: String,
    /// The slug of the organization.
    pub slug: String,
}

impl Site {
    /// The site of a request. `None`: the setting is off, or the host names
    /// no organization.
    pub fn of(config: &AppConfig, headers: &HeaderMap) -> Option<Self> {
        if !config.mcp_oauth {
            return None;
        }
        let slug = crate::middleware::tenant::fixed_slug(config, headers)
            .filter(|slug| is_valid_tenant_slug(slug))?;
        let public = public_origin(config.public_url.as_deref()?)?;
        let issuer = match (&config.single_tenant, &config.base_domain) {
            (Some(_), _) | (None, None) => public.origin().ascii_serialization(),
            (None, Some(base)) => {
                let port = public.port().map(|p| format!(":{p}")).unwrap_or_default();
                format!(
                    "{}://{slug}.{}{port}",
                    public.scheme(),
                    base.to_ascii_lowercase()
                )
            }
        };
        Some(Self { issuer, slug })
    }

    /// The identifier of the protected resource (RFC 8707): the `/mcp` URL.
    pub fn resource(&self) -> String {
        format!("{}/mcp", self.issuer)
    }

    /// The URL of a path of this site.
    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.issuer)
    }

    /// Does the `resource` of a client name this `/mcp`? The profile of the
    /// tools (`/mcp?profile=admin`) and a `/` at the end name the same
    /// resource.
    pub fn is_resource(&self, resource: &str) -> bool {
        let (Ok(given), Ok(own)) = (Url::parse(resource), Url::parse(&self.resource())) else {
            return false;
        };
        given.fragment().is_none()
            && given.username().is_empty()
            && given.password().is_none()
            && given.origin() == own.origin()
            && given.path().strip_suffix('/').unwrap_or(given.path()) == own.path()
            && given.query_pairs().all(|(name, _)| name == "profile")
    }
}

/// Is this host the computer itself: a loopback IP, or `localhost`?
pub fn is_loopback(host: &Host<&str>) -> bool {
    match host {
        Host::Ipv4(ip) => ip.is_loopback(),
        Host::Ipv6(ip) => ip.is_loopback(),
        Host::Domain(name) => name.eq_ignore_ascii_case("localhost"),
    }
}

/// `KAIROS_PUBLIC_URL` as an OAuth issuer: https, or http on this computer,
/// and only an origin. `None`: it cannot be one.
pub fn public_origin(public_url: &str) -> Option<Url> {
    let url = Url::parse(public_url.trim()).ok()?;
    let secure = match url.scheme() {
        "https" => true,
        "http" => is_loopback(&url.host()?),
        _ => false,
    };
    (secure
        && url.host().is_some()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(more: &[(&'static str, &'static str)]) -> AppConfig {
        let mut vars = vec![
            ("DATABASE_URL", "postgres://x/y"),
            ("KAIROS_LOCAL_AUTH", "true"),
        ];
        vars.extend_from_slice(more);
        AppConfig::from_lookup(|name| {
            vars.iter()
                .find(|(var, _)| *var == name)
                .map(|(_, value)| value.to_string())
        })
        .expect("valid config")
    }

    fn host(name: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert("host", name.parse().expect("host"));
        headers
    }

    #[test]
    fn one_tenant_has_the_public_url_whatever_the_host_says() {
        let config = config(&[
            ("KAIROS_MCP_OAUTH", "true"),
            ("KAIROS_PUBLIC_URL", "https://Kairos.example.com/"),
            ("KAIROS_SINGLE_TENANT", "acme"),
        ]);
        let site = Site::of(&config, &host("evil.test")).expect("site");
        assert_eq!(site.issuer, "https://kairos.example.com");
        assert_eq!(site.resource(), "https://kairos.example.com/mcp");
        assert_eq!(site.slug, "acme");
    }

    #[test]
    fn a_base_domain_has_one_issuer_for_each_organization() {
        let config = config(&[
            ("KAIROS_MCP_OAUTH", "true"),
            ("KAIROS_PUBLIC_URL", "https://kairos.test:8443"),
            ("KAIROS_BASE_DOMAIN", "Kairos.test"),
        ]);
        let site = Site::of(&config, &host("ACME.kairos.test:8443")).expect("site");
        assert_eq!(site.issuer, "https://acme.kairos.test:8443");
        assert_eq!(site.slug, "acme");
        // No organization: no site. X-Tenant names none here.
        let mut headers = host("kairos.test");
        headers.insert("x-tenant", "acme".parse().expect("slug"));
        assert_eq!(Site::of(&config, &headers), None);
        assert_eq!(Site::of(&config, &host("acme.evil.test")), None);
    }

    #[test]
    fn the_setting_off_is_no_site() {
        let config = config(&[
            ("KAIROS_PUBLIC_URL", "https://kairos.example.com"),
            ("KAIROS_SINGLE_TENANT", "acme"),
        ]);
        assert_eq!(Site::of(&config, &host("kairos.example.com")), None);
    }

    #[test]
    fn only_mcp_of_this_site_is_the_resource() {
        let site = Site {
            issuer: "https://acme.kairos.test".into(),
            slug: "acme".into(),
        };
        for good in [
            "https://acme.kairos.test/mcp",
            "https://acme.kairos.test/mcp/",
            "https://acme.kairos.test:443/mcp",
            "https://acme.kairos.test/mcp?profile=admin",
        ] {
            assert!(site.is_resource(good), "{good}");
        }
        for bad in [
            "https://beta.kairos.test/mcp",
            "http://acme.kairos.test/mcp",
            "https://acme.kairos.test",
            "https://acme.kairos.test/api",
            "https://acme.kairos.test/mcp#x",
            "https://acme.kairos.test/mcp?x=1",
            "https://u@acme.kairos.test/mcp",
            "mcp",
            "",
        ] {
            assert!(!site.is_resource(bad), "{bad}");
        }
    }
}
