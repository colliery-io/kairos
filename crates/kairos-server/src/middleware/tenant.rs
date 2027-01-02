//! Tenant resolution + org-membership enforcement (KAIROS-A-0005 §2,
//! KAIROS-A-0013, KAIROS-T-0017). Runs AFTER [`super::auth`].
//!
//! Resolution order:
//!
//! 1. `KAIROS_SINGLE_TENANT` — fixed slug, skips request inspection
//!    entirely (evaluation installs need no wildcard DNS, A-0013),
//! 2. `Host` subdomain against `KAIROS_BASE_DOMAIN`
//!    (`acme.kairos.example` → `acme`),
//! 3. `X-Tenant` header — the local-development fallback (A-0005 §2).
//!
//! The slug is resolved to `public.organizations` (404 `TENANT_NOT_FOUND`
//! otherwise), the authenticated user must hold an `organization_members`
//! row (403 `MEMBERSHIP_REQUIRED` with a "request access" message
//! otherwise, per A-0010), and handlers receive [`TenantContext`] plus a
//! [`TenantDb`] handle whose connections are pinned to the tenant schema.

use axum::extract::{Request, State};
use axum::http::HeaderMap;
use axum::middleware::Next;
use axum::response::Response;
use diesel::prelude::*;
use diesel_async::RunQueryDsl;
use kairos_db::models::OrgRole;
use kairos_db::schema::{organization_members, organizations};
use kairos_db::tenant::is_valid_tenant_slug;
use kairos_db::{TenantConnection, TenantPool};
use uuid::Uuid;

use tracing::Instrument as _;

use crate::app::AppState;
use crate::config::AppConfig;
use crate::error::ApiError;
use crate::middleware::auth::AuthContext;

/// The resolved tenant, inserted as a request extension for every request
/// that passes [`require_tenant`].
#[derive(Debug, Clone)]
pub struct TenantContext {
    /// `public.organizations.id`.
    pub org_id: Uuid,
    /// The organization slug (also the schema suffix: `org_{slug}`).
    pub slug: String,
    /// The caller's role in this organization.
    pub role: OrgRole,
}

/// A tenant-pinned pool handle: connections checked out through it have
/// `search_path = "org_{slug}", public` (see `kairos_db::pool`).
#[derive(Debug, Clone)]
pub struct TenantDb {
    pool: TenantPool,
    slug: String,
}

impl TenantDb {
    /// Check out a connection pinned to this tenant's schema.
    pub async fn conn(&self) -> Result<TenantConnection, ApiError> {
        self.pool
            .tenant(&self.slug)
            .await
            .map_err(ApiError::internal)
    }

    /// The tenant slug this handle is pinned to.
    pub fn slug(&self) -> &str {
        &self.slug
    }
}

/// The host part of a `Host` header value (port stripped; IPv6 literals
/// keep their brackets' contents intact and never match a subdomain).
fn host_without_port(host: &str) -> &str {
    if let Some(rest) = host.strip_prefix('[') {
        return rest.split(']').next().unwrap_or(rest);
    }
    host.split(':').next().unwrap_or(host)
}

/// The tenant that the deployment or the host fixes, if any: steps 1 and 2 of
/// the module-level order (`KAIROS_SINGLE_TENANT`, then the `Host` subdomain),
/// without the `X-Tenant` header. The docs sites take the tenant from the
/// path, which must agree with this (KAIROS-T-0403, KAIROS-D-0013).
pub fn fixed_slug(config: &AppConfig, headers: &HeaderMap) -> Option<String> {
    if let Some(slug) = &config.single_tenant {
        return Some(slug.clone());
    }
    let base = config.base_domain.as_ref()?;
    let host = headers.get("host").and_then(|v| v.to_str().ok())?;
    let host = host_without_port(host).to_ascii_lowercase();
    let label = host.strip_suffix(&format!(".{}", base.to_ascii_lowercase()))?;
    (!label.is_empty() && !label.contains('.')).then(|| label.to_string())
}

/// Resolve the tenant slug for a request per the module-level order.
/// Pure over `(config, headers)` so it is unit-testable without a server.
pub fn resolve_slug(config: &AppConfig, headers: &HeaderMap) -> Result<String, ApiError> {
    if let Some(slug) = fixed_slug(config, headers) {
        return Ok(slug);
    }

    if let Some(slug) = headers.get("x-tenant").and_then(|v| v.to_str().ok()) {
        let slug = slug.trim();
        if !slug.is_empty() {
            return Ok(slug.to_ascii_lowercase());
        }
    }

    Err(ApiError::tenant_not_found(
        "The request does not give an organization. Send the organization as the \
         subdomain of the host, or send the header X-Tenant.",
    ))
}

/// Whether a request for the missing tenant `slug` provisions it: only the
/// tenant `KAIROS_SINGLE_TENANT` pins, and only for a deployment admin.
///
/// A single-tenant deployment serves one organization and nothing works until
/// it exists, so its first deployment admin to log in creates it and becomes
/// its admin, rather than calling `POST /api/admin/tenants` with a hand-carried
/// bearer token. The authority is the one that route already requires; anyone
/// else still gets 404 `TENANT_NOT_FOUND`.
fn provisions_on_first_login(config: &AppConfig, auth: &AuthContext, slug: &str) -> bool {
    config.single_tenant.as_deref() == Some(slug)
        && crate::api::org::admin::is_deployment_admin(config, &auth.external_id)
}

/// Provision the pinned tenant with the caller as its first admin. The name is
/// `KAIROS_SINGLE_TENANT_NAME`, or the slug when that is unset.
async fn provision_pinned_tenant(
    state: &AppState,
    auth: &AuthContext,
    slug: &str,
) -> Result<(), ApiError> {
    let slug = slug.to_string();
    let name = state
        .config
        .single_tenant_name
        .clone()
        .unwrap_or_else(|| slug.clone());
    let user_id = auth.user_id;
    let report = state
        .blocking
        .run_public(move |conn| {
            crate::api::org::admin::provision_for_user(conn, &slug, &name, user_id)
        })
        .await?;
    tracing::info!(
        tenant = %report.slug,
        user_id = %report.initial_admin.user_id,
        "provisioned the single tenant on the first login of a deployment admin, \
         who is its first admin"
    );
    Ok(())
}

/// The `KAIROS_AUTO_JOIN_DOMAINS` entry that lets this caller join the
/// tenant `slug` on their own, if any: only the pinned single tenant, and only
/// for an email the issuer verified on this request.
///
/// Without it every new person signs in, is refused with
/// `MEMBERSHIP_REQUIRED`, waits for an org admin to add them by email, and
/// signs in again. An organization whose issuer only admits its own staff
/// (a Google Workspace "Internal" app, an Okta tenant) gains nothing from
/// that step.
fn auto_join_domain<'a>(config: &'a AppConfig, auth: &AuthContext, slug: &str) -> Option<&'a str> {
    if !auth.email_verified || config.single_tenant.as_deref() != Some(slug) {
        return None;
    }
    let (_, domain) = auth.email.rsplit_once('@')?;
    config
        .auto_join_domains
        .iter()
        .find(|d| d.eq_ignore_ascii_case(domain))
        .map(String::as_str)
}

/// Why auto-join does not let this caller in (KAIROS-T-0784), when the
/// deployment has `KAIROS_AUTO_JOIN_DOMAINS`. `None` when it lets them in,
/// or when no domain is set. Pure, unit-tested.
fn auto_join_refusal(config: &AppConfig, auth: &AuthContext, slug: &str) -> Option<&'static str> {
    if config.auto_join_domains.is_empty() {
        return None;
    }
    if config.single_tenant.as_deref() != Some(slug) {
        return Some("not the pinned tenant");
    }
    if !auth.email_verified {
        return Some(
            "the issuer did not verify the email (no email_verified, and no Google hd of the domain)",
        );
    }
    let domain = auth.email.rsplit_once('@').map(|(_, d)| d).unwrap_or("");
    if !config
        .auto_join_domains
        .iter()
        .any(|d| d.eq_ignore_ascii_case(domain))
    {
        return Some("the domain of the email is not in KAIROS_AUTO_JOIN_DOMAINS");
    }
    None
}

/// [`crate::api::org::members::auto_join`] on a connection pinned to the
/// tenant: the caller becomes a `member`, unless they were removed before.
async fn auto_join(
    state: &AppState,
    auth: &AuthContext,
    slug: &str,
    org_id: Uuid,
) -> Result<Option<OrgRole>, ApiError> {
    let user_id = auth.user_id;
    let email = auth.email.clone();
    let joined = state
        .blocking
        .run(slug, move |conn| {
            crate::api::org::members::auto_join(conn, org_id, user_id, &email)
        })
        .await?;
    if joined.is_some() {
        tracing::info!(
            tenant = %slug,
            user_id = %user_id,
            "a verified email at an auto-join domain joined the organization as a member"
        );
    } else {
        // KAIROS-T-0784: the cause of the refusal is in the log.
        tracing::info!(
            tenant = %slug,
            user_id = %user_id,
            reason = "an admin or SCIM removed the person from the organization before",
            "auto-join refused"
        );
    }
    Ok(joined)
}

/// The org of `slug` and the role of `user_id` in it, as one LEFT JOIN
/// (KAIROS-T-0609). `None`: no organization has the slug.
async fn org_and_role(
    state: &AppState,
    slug: &str,
    user_id: Uuid,
) -> Result<Option<(Uuid, Option<OrgRole>)>, ApiError> {
    let mut conn = state.pool.public_conn().await.map_err(ApiError::internal)?;
    organizations::table
        .left_join(
            organization_members::table.on(organization_members::organization_id
                .eq(organizations::id)
                .and(organization_members::user_id.eq(user_id))),
        )
        .filter(organizations::slug.eq(slug))
        .select((organizations::id, organization_members::role.nullable()))
        .first::<(Uuid, Option<OrgRole>)>(&mut conn)
        .await
        .optional()
        .map_err(ApiError::internal)
}

/// The role of `user_id` in the org, when the org is known already.
async fn membership(
    state: &AppState,
    org_id: Uuid,
    user_id: Uuid,
) -> Result<Option<OrgRole>, ApiError> {
    let mut conn = state.pool.public_conn().await.map_err(ApiError::internal)?;
    organization_members::table
        .filter(organization_members::organization_id.eq(org_id))
        .filter(organization_members::user_id.eq(user_id))
        .select(organization_members::role)
        .first(&mut conn)
        .await
        .optional()
        .map_err(ApiError::internal)
}

/// [`org_and_role`], with the first-login provisioning of the pinned single
/// tenant. 404 `TENANT_NOT_FOUND` when no organization has the slug.
async fn org_and_membership(
    state: &AppState,
    auth: &AuthContext,
    slug: &str,
) -> Result<(Uuid, Option<OrgRole>), ApiError> {
    let mut found = org_and_role(state, slug, auth.user_id).await?;
    let mut provision_error = None;
    if found.is_none() && provisions_on_first_login(&state.config, auth, slug) {
        if let Err(e) = provision_pinned_tenant(state, auth, slug).await {
            provision_error = Some(e);
        }
        // Read again either way: a concurrent first request may have
        // provisioned it, and then this one's failure does not matter.
        found = org_and_role(state, slug, auth.user_id).await?;
    }
    match (found, provision_error) {
        (Some(found), _) => Ok(found),
        (None, Some(e)) => Err(e),
        (None, None) => Err(ApiError::tenant_not_found(format!(
            "No organization has the slug {slug:?}."
        ))),
    }
}

/// The organization of `slug` and the role of the caller in it, by the rules
/// of the tenant layer: the pinned tenant that the first login of a
/// deployment admin makes, the membership, and the auto-join. 403
/// `MEMBERSHIP_REQUIRED` when the caller is no member. The sign-in of an MCP
/// client uses it too (#459). `org_id`: the org, when the caller knows it.
///
/// KAIROS-T-0609: the org and the role come from the auth cache when it has
/// them. On a miss both are one LEFT JOIN. A missing membership is not
/// cached: an added member works at once.
pub(crate) async fn enter(
    state: &AppState,
    auth: &AuthContext,
    slug: &str,
    org_id: Option<Uuid>,
) -> Result<(Uuid, OrgRole), ApiError> {
    let cache = &state.auth_cache;
    let known_org = org_id.or_else(|| cache.org(slug));
    let known_role = known_org.and_then(|org_id| cache.role(org_id, auth.user_id));
    let (org_id, role) = match (known_org, known_role) {
        (Some(org_id), Some(role)) => (org_id, Some(role)),
        (Some(org_id), None) => (org_id, membership(state, org_id, auth.user_id).await?),
        (None, _) => {
            let (org_id, role) = org_and_membership(state, auth, slug).await?;
            cache.put_org(slug.to_string(), org_id);
            (org_id, role)
        }
    };
    let role = match role {
        Some(role) => role,
        None if auto_join_domain(&state.config, auth, slug).is_some() => {
            auto_join(state, auth, slug, org_id)
                .await?
                .ok_or_else(|| ApiError::membership_required(slug))?
        }
        None => {
            // KAIROS-T-0784: the cause of the refusal is in the log.
            if let Some(reason) = auto_join_refusal(&state.config, auth, slug) {
                tracing::info!(
                    tenant = %slug,
                    user_id = %auth.user_id,
                    reason,
                    "auto-join refused"
                );
            }
            return Err(ApiError::membership_required(slug));
        }
    };
    cache.put_role(org_id, auth.user_id, role);
    Ok((org_id, role))
}

/// The tenant layer: resolve the slug, load the organization, require
/// membership, and hand the request its [`TenantContext`] + [`TenantDb`].
pub async fn require_tenant(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let auth = req
        .extensions()
        .get::<AuthContext>()
        .cloned()
        .ok_or_else(|| ApiError::internal("tenant middleware ran without AuthContext"))?;

    // A service-account API key carries its own tenant (KAIROS-A-0017): pin
    // that slug instead of resolving one from the Host/X-Tenant. Membership is
    // still enforced below, so a key only works on the org it belongs to.
    // KAIROS-T-0609: the key brings its org id too, so the org is not read
    // again here.
    let pinned = req
        .extensions()
        .get::<crate::service_accounts::auth::ApiKeyTenant>()
        .cloned();
    let slug = match &pinned {
        Some(pinned) => pinned.slug.clone(),
        None => resolve_slug(&state.config, req.headers())?,
    };
    if !is_valid_tenant_slug(&slug) {
        return Err(ApiError::tenant_not_found(format!(
            "{slug:?} is not the slug of an organization. A slug must match ^[a-z][a-z0-9_-]{{1,62}}$."
        )));
    }

    // KAIROS-T-0199: this lookup happens on EVERY request, so without a span it is
    // invisible time between the request starting and the handler's first query.
    // Named for what it is rather than `db.query` — the function does more than
    // one statement, and "tenant.resolve took 4ms" is the useful sentence.
    let tenant_span = tracing::info_span!(
        "tenant.resolve",
        otel.kind = "client",
        db.system = "postgresql",
        kairos.tenant = %slug,
    );
    let (org_id, role) = enter(
        &state,
        &auth,
        &slug,
        pinned.as_ref().map(|pinned| pinned.org_id),
    )
    .instrument(tenant_span)
    .await?;

    // KAIROS-T-0330: a tenant whose schema did not migrate at startup is
    // refused (503 TENANT_NOT_READY), and checked again from time to time.
    state.tenant_readiness.require_ready(&state, &slug).await?;

    let context = TenantContext {
        org_id,
        slug: slug.clone(),
        role,
    };
    req.extensions_mut().insert(context.clone());
    req.extensions_mut().insert(TenantDb {
        pool: state.pool.clone(),
        slug,
    });
    // Stamp the resolved tenant onto the RESPONSE so the outer HTTP-metrics
    // layer (KAIROS-T-0049) can attribute the per-tenant counter — request
    // extensions set here are not visible to an outer layer.
    // KAIROS-T-0359: the writes of the request record its agent key
    // (`crate::blocking` module docs).
    // KAIROS-T-0359: a write to a task that a different person has the
    // claim on gets the header Kairos-Warning (`crate::claims`).
    let (mut response, warnings) = crate::claims::collect(crate::blocking::with_agent_key(
        auth.agent_key,
        auth.key_scope.clone().map(|scope| (auth.user_id, scope)),
        next.run(req),
    ))
    .await;
    if response.status().is_success() {
        crate::claims::add_header(response.headers_mut(), &warnings);
    }
    response.extensions_mut().insert(context);
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderName, HeaderValue};

    fn config(single_tenant: Option<&str>, base_domain: Option<&str>) -> AppConfig {
        AppConfig {
            database_url: "postgres://unused".to_string(),
            pool_size: 16,
            pool_min_idle: 0,
            job_pool_size: 6,
            bind_addr: "127.0.0.1:0".parse().expect("addr"),
            oidc_issuer_url: Some("http://unused".to_string()),
            oidc_audience: Some("unused".to_string()),
            base_domain: base_domain.map(str::to_string),
            single_tenant: single_tenant.map(str::to_string),
            single_tenant_name: None,
            auto_join_domains: vec![],
            deployment_admins: vec![],
            log_level: "info".to_string(),
            log_format: crate::config::LogFormat::Json,
            embed_refresh_secs: 0,
            code_index_dir: None,
            role: Default::default(),
            code_index_poll_secs: 0,
            code_index_threads: 4,
            code_index_min_rebuild_secs: 0,
            code_index_ref_days: 30,
            code_index_deps_cap_mb: 10240,
            code_index_min_free_mb: 5120,
            code_index_scip_memory_mib: 0,
            code_index_deps_env: Vec::new(),
            code_index_tool_downloads: false,
            dev_ui: false,
            web_dist: None,
            web_client_id: "kairos-web".to_string(),
            api_bearer: crate::config::ApiBearer::AccessToken,
            web_client_secret: None,
            public_url: None,
            webhook_signing_key: None,
            secrets_key: None,
            otel_endpoint: None,
            otel_sample_ratio: 1.0,
            auth_max_failures: 5,
            auth_failure_window_secs: 300,
            auth_lockout_secs: 60,
            auth_cache_secs: 60,
            request_timeout_secs: 30,
            trusted_proxy: false,
            local_auth: false,
            mcp_oauth: false,
            session_ttl_secs: 14 * 24 * 60 * 60,
            api_key_ttl_days: 90,
            stale_claim_days: 14,
            notice_limit_per_hour: 20,
            image_upload_limit_per_hour: 60,
            api_key_rotation_grace_secs: 24 * 60 * 60,
            jobs: Default::default(),
            webhooks: Default::default(),
            writeback: Default::default(),
            cli_download_url: None,
            cli_dir: None,
            pages: Default::default(),
            images: Default::default(),
            bootstrap_admin: None,
            bootstrap_password: None,
            bootstrap_password_hash: None,
        }
    }

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (k, v) in pairs {
            map.insert(
                HeaderName::from_bytes(k.as_bytes()).expect("header name"),
                HeaderValue::from_str(v).expect("header value"),
            );
        }
        map
    }

    #[test]
    fn single_tenant_mode_wins_over_everything() {
        let config = config(Some("fixed"), Some("kairos.example"));
        let headers = headers(&[("host", "acme.kairos.example"), ("x-tenant", "other")]);
        assert_eq!(resolve_slug(&config, &headers).unwrap(), "fixed");
    }

    #[test]
    fn host_subdomain_resolves_against_base_domain() {
        let config = config(None, Some("kairos.example"));
        for host in ["acme.kairos.example", "ACME.Kairos.Example:8080"] {
            let headers = headers(&[("host", host), ("x-tenant", "ignored")]);
            assert_eq!(resolve_slug(&config, &headers).unwrap(), "acme", "{host}");
        }
    }

    #[test]
    fn non_matching_hosts_fall_through_to_x_tenant() {
        let config = config(None, Some("kairos.example"));
        for host in [
            "kairos.example",      // bare base domain: no subdomain
            "a.b.kairos.example",  // nested label is not a tenant
            "acme.other.example",  // different domain
            "localhost:8080",      // dev
            "[::1]:8080",          // IPv6 literal
            "kairos.example.evil", // suffix trick
        ] {
            let headers = headers(&[("host", host), ("x-tenant", "Acme")]);
            assert_eq!(resolve_slug(&config, &headers).unwrap(), "acme", "{host}");
        }
    }

    #[test]
    fn x_tenant_is_the_fallback_without_base_domain() {
        let config = config(None, None);
        let headers = headers(&[("host", "acme.kairos.example"), ("x-tenant", "widgets")]);
        assert_eq!(resolve_slug(&config, &headers).unwrap(), "widgets");
    }

    #[test]
    fn unresolvable_requests_are_tenant_not_found() {
        let config = config(None, Some("kairos.example"));
        let err = resolve_slug(&config, &headers(&[("host", "localhost")])).unwrap_err();
        assert_eq!(err.code, "TENANT_NOT_FOUND");
        assert_eq!(err.status, axum::http::StatusCode::NOT_FOUND);
    }

    /// KAIROS-T-0784: the cause of each auto-join refusal, for the log.
    #[test]
    fn the_cause_of_an_auto_join_refusal() {
        let auth = |email: &str, verified: bool| AuthContext {
            user_id: Uuid::nil(),
            external_id: "sub".into(),
            email: email.into(),
            display_name: "Robin".into(),
            email_verified: verified,
            agent_key: None,
            key_scope: None,
        };
        let mut on = config(Some("acme"), None);
        on.auto_join_domains = vec!["example.com".into()];
        assert_eq!(
            auto_join_refusal(&on, &auth("robin@example.com", true), "acme"),
            None
        );
        assert_eq!(
            auto_join_refusal(&on, &auth("robin@example.com", false), "acme"),
            Some(
                "the issuer did not verify the email (no email_verified, and no Google hd of the domain)"
            )
        );
        assert_eq!(
            auto_join_refusal(&on, &auth("robin@other.com", true), "acme"),
            Some("the domain of the email is not in KAIROS_AUTO_JOIN_DOMAINS")
        );
        assert_eq!(
            auto_join_refusal(&on, &auth("robin@example.com", true), "beta"),
            Some("not the pinned tenant")
        );
        let off = config(Some("acme"), None);
        assert_eq!(
            auto_join_refusal(&off, &auth("robin@other.com", false), "acme"),
            None
        );
    }
}
