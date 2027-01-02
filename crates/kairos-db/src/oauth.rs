//! The storage of the OAuth authorization server of `/mcp` (#459).
//!
//! Four public tables: the clients that registered themselves, the
//! authorization requests in progress, the logins (`oauth_grants`) and their
//! tokens. This module sees only hashes, never a token, a code or a cookie.
//! Time is a parameter.
//!
//! # Two rules against a race
//!
//! - The use of a code and the use of a refresh token each lock their row
//!   (`FOR UPDATE`), so of two requests with one value, one wins.
//! - Both lock the membership row (`FOR KEY SHARE`), and a member removal
//!   deletes that row BEFORE it calls [`revoke_for_member`]. So a login that
//!   starts during a removal is either refused or revoked. It cannot come
//!   back when the person is added again.

use chrono::{DateTime, Duration, Utc};
use diesel::pg::PgConnection;
use diesel::prelude::*;
use uuid::Uuid;

use crate::models::User;
use crate::schema::{
    oauth_authorizations as authorizations, oauth_clients as clients, oauth_grants as grants,
    oauth_tokens as tokens, organization_members, organizations, users,
};

/// How long a person has from `/oauth/authorize` to the answer on the
/// consent page.
pub const AUTHORIZATION_MINUTES: i64 = 10;
/// How long a code works.
pub const CODE_SECS: i64 = 60;
/// How long an access token works.
pub const ACCESS_SECS: i64 = 60 * 60;
/// How long a refresh token works.
pub const REFRESH_DAYS: i64 = 30;
/// How long a login lasts, however often its token is refreshed.
pub const GRANT_DAYS: i64 = 90;
/// For this time after a rotation, the old refresh token is refused and the
/// login stays: two sessions of one client can refresh at the same moment.
pub const REUSE_GRACE_SECS: i64 = 10;
/// How long a client lives that never completed a login.
pub const UNUSED_CLIENT_HOURS: i64 = 24;
/// How long a client lives after its last use.
pub const CLIENT_DAYS: i64 = 90;
/// The registrations of one address in an hour.
pub const REGISTRATIONS_PER_SOURCE: i64 = 20;
/// The registrations of the deployment in an hour.
pub const REGISTRATIONS_PER_DEPLOYMENT: i64 = 300;

/// The advisory lock of a registration: the count and the insert are one step.
const REGISTRATION_LOCK: i64 = 0x6b61_6972_6f61_7574;

/// An access token works on `/mcp`; a refresh token gives a new pair.
const ACCESS: &str = "access";
const REFRESH: &str = "refresh";

/// A registered client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    pub id: Uuid,
    pub name: String,
    pub redirect_uris: Vec<String>,
    pub created_at: DateTime<Utc>,
}

type ClientRow = (Uuid, String, Vec<Option<String>>, DateTime<Utc>);

fn client_of((id, name, uris, created_at): ClientRow) -> Client {
    Client {
        id,
        name,
        redirect_uris: uris.into_iter().flatten().collect(),
        created_at,
    }
}

const CLIENT_COLUMNS: (
    clients::id,
    clients::name,
    clients::redirect_uris,
    clients::created_at,
) = (
    clients::id,
    clients::name,
    clients::redirect_uris,
    clients::created_at,
);

/// Register a client. `None`: the address or the deployment reached its limit
/// of an hour.
pub fn register_client(
    conn: &mut PgConnection,
    name: &str,
    redirect_uris: &[String],
    source_hash: Option<&str>,
    now: DateTime<Utc>,
) -> QueryResult<Option<Client>> {
    conn.transaction(|conn| {
        diesel::sql_query("SELECT pg_advisory_xact_lock($1)")
            .bind::<diesel::sql_types::BigInt, _>(REGISTRATION_LOCK)
            .execute(conn)?;
        let since = now - Duration::hours(1);
        let all: i64 = clients::table
            .filter(clients::created_at.gt(since))
            .count()
            .get_result(conn)?;
        let of_source: i64 = match source_hash {
            Some(hash) => clients::table
                .filter(clients::created_at.gt(since))
                .filter(clients::source_hash.eq(hash))
                .count()
                .get_result(conn)?,
            None => 0,
        };
        if all >= REGISTRATIONS_PER_DEPLOYMENT || of_source >= REGISTRATIONS_PER_SOURCE {
            return Ok(None);
        }
        diesel::insert_into(clients::table)
            .values((
                clients::name.eq(name),
                clients::redirect_uris.eq(redirect_uris
                    .iter()
                    .map(Some)
                    .collect::<Vec<Option<&String>>>()),
                clients::source_hash.eq(source_hash),
                clients::created_at.eq(now),
                clients::expires_at.eq(now + Duration::hours(UNUSED_CLIENT_HOURS)),
            ))
            .returning(CLIENT_COLUMNS)
            .get_result(conn)
            .map(|row| Some(client_of(row)))
    })
}

/// The client with this id, if it did not expire.
pub fn find_client(
    conn: &mut PgConnection,
    id: Uuid,
    now: DateTime<Utc>,
) -> QueryResult<Option<Client>> {
    clients::table
        .filter(clients::id.eq(id))
        .filter(clients::expires_at.gt(now))
        .select(CLIENT_COLUMNS)
        .first(conn)
        .optional()
        .map(|row| row.map(client_of))
}

/// A client completed a login or used one: it lives for [`CLIENT_DAYS`] more.
fn touch_client(conn: &mut PgConnection, id: Uuid, now: DateTime<Utc>) -> QueryResult<usize> {
    diesel::update(clients::table.filter(clients::id.eq(id)))
        .set((
            clients::last_used_at.eq(now),
            clients::expires_at.eq(now + Duration::days(CLIENT_DAYS)),
        ))
        .execute(conn)
}

/// A new authorization request.
#[derive(Debug, Clone, Insertable)]
#[diesel(table_name = authorizations)]
pub struct NewAuthorization {
    pub id: Uuid,
    pub client_id: Uuid,
    pub redirect_uri: String,
    pub client_state: Option<String>,
    pub code_challenge: String,
    pub resource: String,
    pub browser_hash: String,
    pub upstream_state_hash: Option<String>,
    pub upstream_nonce: Option<String>,
    pub upstream_verifier: Option<String>,
    pub expires_at: DateTime<Utc>,
}

/// An authorization request in progress.
#[derive(Debug, Clone, PartialEq, Eq, Queryable, Selectable)]
#[diesel(table_name = authorizations)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct Authorization {
    pub id: Uuid,
    pub client_id: Uuid,
    pub redirect_uri: String,
    pub client_state: Option<String>,
    pub code_challenge: String,
    pub resource: String,
    pub browser_hash: String,
    pub upstream_nonce: Option<String>,
    pub upstream_verifier: Option<String>,
    pub user_id: Option<Uuid>,
    pub organization_id: Option<Uuid>,
    pub expires_at: DateTime<Utc>,
    pub used_at: Option<DateTime<Utc>>,
    pub grant_id: Option<Uuid>,
}

/// Start an authorization request.
pub fn start_authorization(conn: &mut PgConnection, new: &NewAuthorization) -> QueryResult<usize> {
    diesel::insert_into(authorizations::table)
        .values(new)
        .execute(conn)
}

/// The request `id` of the browser, if it has no answer yet and did not
/// expire.
pub fn find_open_authorization(
    conn: &mut PgConnection,
    id: Uuid,
    browser_hash: &str,
    now: DateTime<Utc>,
) -> QueryResult<Option<Authorization>> {
    authorizations::table
        .filter(authorizations::id.eq(id))
        .filter(authorizations::browser_hash.eq(browser_hash))
        .filter(authorizations::code_hash.is_null())
        .filter(authorizations::used_at.is_null())
        .filter(authorizations::expires_at.gt(now))
        .select(Authorization::as_select())
        .first(conn)
        .optional()
}

/// The id of the request with this state of the issuer. The caller reads the
/// cookie of that request next.
pub fn authorization_of_upstream_state(
    conn: &mut PgConnection,
    state_hash: &str,
) -> QueryResult<Option<Uuid>> {
    authorizations::table
        .filter(authorizations::upstream_state_hash.eq(state_hash))
        .select(authorizations::id)
        .first(conn)
        .optional()
}

/// Take the state of the issuer: it works once, for the browser that started
/// the request, before the sign-in. The row comes back with its nonce and its
/// verifier.
pub fn take_upstream(
    conn: &mut PgConnection,
    id: Uuid,
    state_hash: &str,
    browser_hash: &str,
    now: DateTime<Utc>,
) -> QueryResult<Option<Authorization>> {
    diesel::update(
        authorizations::table
            .filter(authorizations::id.eq(id))
            .filter(authorizations::upstream_state_hash.eq(state_hash))
            .filter(authorizations::browser_hash.eq(browser_hash))
            .filter(authorizations::user_id.is_null())
            .filter(authorizations::used_at.is_null())
            .filter(authorizations::expires_at.gt(now)),
    )
    .set(authorizations::upstream_state_hash.eq(None::<String>))
    .returning(Authorization::as_returning())
    .get_result(conn)
    .optional()
}

/// The person signed in, as a member of the organization. False: the request
/// ended, or has a person already.
pub fn sign_in(
    conn: &mut PgConnection,
    id: Uuid,
    organization_id: Uuid,
    user_id: Uuid,
    now: DateTime<Utc>,
) -> QueryResult<bool> {
    diesel::update(
        authorizations::table
            .filter(authorizations::id.eq(id))
            .filter(authorizations::user_id.is_null())
            .filter(authorizations::used_at.is_null())
            .filter(authorizations::expires_at.gt(now)),
    )
    .set((
        authorizations::user_id.eq(user_id),
        authorizations::organization_id.eq(organization_id),
        authorizations::upstream_state_hash.eq(None::<String>),
        authorizations::upstream_nonce.eq(None::<String>),
        authorizations::upstream_verifier.eq(None::<String>),
    ))
    .execute(conn)
    .map(|n| n == 1)
}

/// Set the token of the consent form. Each view of the page makes a new one.
pub fn set_form(conn: &mut PgConnection, id: Uuid, form_hash: &str) -> QueryResult<usize> {
    diesel::update(authorizations::table.filter(authorizations::id.eq(id)))
        .set(authorizations::form_hash.eq(form_hash))
        .execute(conn)
}

/// The answer of the person. The form token works once. `code_hash`: the
/// code of an Allow; `None` is a Deny, which ends the request.
pub fn answer(
    conn: &mut PgConnection,
    id: Uuid,
    browser_hash: &str,
    form_hash: &str,
    code_hash: Option<&str>,
    now: DateTime<Utc>,
) -> QueryResult<Option<Authorization>> {
    let open = authorizations::table
        .filter(authorizations::id.eq(id))
        .filter(authorizations::browser_hash.eq(browser_hash))
        .filter(authorizations::form_hash.eq(form_hash))
        .filter(authorizations::user_id.is_not_null())
        .filter(authorizations::code_hash.is_null())
        .filter(authorizations::used_at.is_null())
        .filter(authorizations::expires_at.gt(now));
    let used_at = code_hash.is_none().then_some(now);
    diesel::update(open)
        .set((
            authorizations::form_hash.eq(None::<String>),
            authorizations::code_hash.eq(code_hash),
            authorizations::used_at.eq(used_at),
            authorizations::expires_at.eq(now + Duration::seconds(CODE_SECS)),
        ))
        .returning(Authorization::as_returning())
        .get_result(conn)
        .optional()
}

/// The hashes of a new pair of tokens.
#[derive(Debug, Clone, Copy)]
pub struct NewPair<'a> {
    pub access_hash: &'a str,
    pub refresh_hash: &'a str,
}

/// Why a token request is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Unknown, expired, used, revoked, or of another client.
    Grant,
    /// The `resource` is not the resource of the login.
    Target,
}

/// What a token request did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Exchange {
    /// The new tokens work.
    Issued { grant_id: Uuid },
    /// Refused. `ended`: the login that this request ended, because the value
    /// was used before.
    Refused {
        refusal: Refusal,
        ended: Option<Uuid>,
    },
}

impl Exchange {
    fn refused(refusal: Refusal) -> Self {
        Self::Refused {
            refusal,
            ended: None,
        }
    }
}

fn is_member(conn: &mut PgConnection, org: Uuid, user: Uuid) -> QueryResult<bool> {
    organization_members::table
        .filter(organization_members::organization_id.eq(org))
        .filter(organization_members::user_id.eq(user))
        .select(organization_members::user_id)
        .for_key_share()
        .first::<Uuid>(conn)
        .optional()
        .map(|row| row.is_some())
}

fn insert_pair(
    conn: &mut PgConnection,
    grant_id: Uuid,
    grant_expires: DateTime<Utc>,
    pair: NewPair<'_>,
    now: DateTime<Utc>,
) -> QueryResult<()> {
    let row = |kind: &'static str, hash: &str, life: Duration| {
        (
            tokens::grant_id.eq(grant_id),
            tokens::kind.eq(kind),
            tokens::token_hash.eq(hash.to_string()),
            tokens::created_at.eq(now),
            tokens::expires_at.eq((now + life).min(grant_expires)),
        )
    };
    diesel::insert_into(tokens::table)
        .values(vec![
            row(ACCESS, pair.access_hash, Duration::seconds(ACCESS_SECS)),
            row(REFRESH, pair.refresh_hash, Duration::days(REFRESH_DAYS)),
        ])
        .execute(conn)?;
    Ok(())
}

/// What the client sends with a code.
#[derive(Debug, Clone, Copy)]
pub struct CodeUse<'a> {
    pub code_hash: &'a str,
    pub client_id: Uuid,
    pub redirect_uri: &'a str,
    /// The S256 challenge of the `code_verifier` that the client sent.
    pub code_challenge: &'a str,
    /// The slug of the organization of the host.
    pub slug: &'a str,
    /// The resource of the host.
    pub resource: &'a str,
}

/// Exchange a code for the first tokens of a login. A code that was used
/// before ends the login that it made.
pub fn exchange_code(
    conn: &mut PgConnection,
    code: CodeUse<'_>,
    pair: NewPair<'_>,
    now: DateTime<Utc>,
) -> QueryResult<Exchange> {
    conn.transaction(|conn| {
        let Some(row) = authorizations::table
            .filter(authorizations::code_hash.eq(code.code_hash))
            .select(Authorization::as_select())
            .for_update()
            .first(conn)
            .optional()?
        else {
            return Ok(Exchange::refused(Refusal::Grant));
        };
        if row.used_at.is_some() {
            if let Some(grant_id) = row.grant_id {
                revoke_grant(conn, grant_id, now)?;
            }
            return Ok(Exchange::Refused {
                refusal: Refusal::Grant,
                ended: row.grant_id,
            });
        }
        let (Some(user_id), Some(organization_id)) = (row.user_id, row.organization_id) else {
            return Ok(Exchange::refused(Refusal::Grant));
        };
        let slug: String = organizations::table
            .filter(organizations::id.eq(organization_id))
            .select(organizations::slug)
            .first(conn)?;
        let good = row.expires_at > now
            && row.client_id == code.client_id
            && row.redirect_uri == code.redirect_uri
            && row.code_challenge == code.code_challenge
            && slug == code.slug
            && is_member(conn, organization_id, user_id)?;
        if !good {
            return Ok(Exchange::refused(Refusal::Grant));
        }
        if row.resource != code.resource {
            return Ok(Exchange::refused(Refusal::Target));
        }
        let expires_at = now + Duration::days(GRANT_DAYS);
        let grant_id: Uuid = diesel::insert_into(grants::table)
            .values((
                grants::client_id.eq(row.client_id),
                grants::user_id.eq(user_id),
                grants::organization_id.eq(organization_id),
                grants::resource.eq(&row.resource),
                grants::created_at.eq(now),
                grants::expires_at.eq(expires_at),
                grants::last_used_at.eq(now),
            ))
            .returning(grants::id)
            .get_result(conn)?;
        insert_pair(conn, grant_id, expires_at, pair, now)?;
        diesel::update(authorizations::table.filter(authorizations::id.eq(row.id)))
            .set((
                authorizations::used_at.eq(now),
                authorizations::grant_id.eq(grant_id),
            ))
            .execute(conn)?;
        touch_client(conn, row.client_id, now)?;
        Ok(Exchange::Issued { grant_id })
    })
}

/// What the client sends with a refresh token.
#[derive(Debug, Clone, Copy)]
pub struct RefreshUse<'a> {
    pub token_hash: &'a str,
    pub client_id: Uuid,
    pub slug: &'a str,
    pub resource: &'a str,
}

/// Exchange a refresh token for a new pair. The old one stops. An old one
/// that comes back after [`REUSE_GRACE_SECS`] ends the login.
pub fn refresh(
    conn: &mut PgConnection,
    used: RefreshUse<'_>,
    pair: NewPair<'_>,
    now: DateTime<Utc>,
) -> QueryResult<Exchange> {
    conn.transaction(|conn| {
        type Row = (Uuid, Uuid, DateTime<Utc>, Option<DateTime<Utc>>);
        let Some((token_id, grant_id, expires_at, replaced_at)): Option<Row> = tokens::table
            .filter(tokens::token_hash.eq(used.token_hash))
            .filter(tokens::kind.eq(REFRESH))
            .select((
                tokens::id,
                tokens::grant_id,
                tokens::expires_at,
                tokens::replaced_at,
            ))
            .for_update()
            .first(conn)
            .optional()?
        else {
            return Ok(Exchange::refused(Refusal::Grant));
        };
        if let Some(replaced_at) = replaced_at {
            let ended = now > replaced_at + Duration::seconds(REUSE_GRACE_SECS);
            if ended {
                revoke_grant(conn, grant_id, now)?;
            }
            return Ok(Exchange::Refused {
                refusal: Refusal::Grant,
                ended: ended.then_some(grant_id),
            });
        }
        let (grant, slug): (Grant, String) = grants::table
            .inner_join(organizations::table)
            .filter(grants::id.eq(grant_id))
            .select((Grant::as_select(), organizations::slug))
            .first(conn)?;
        let good = expires_at > now
            && grant.is_live_at(now)
            && grant.client_id == used.client_id
            && slug == used.slug
            && is_member(conn, grant.organization_id, grant.user_id)?;
        if !good {
            return Ok(Exchange::refused(Refusal::Grant));
        }
        if grant.resource != used.resource {
            return Ok(Exchange::refused(Refusal::Target));
        }
        diesel::update(tokens::table.filter(tokens::id.eq(token_id)))
            .set(tokens::replaced_at.eq(now))
            .execute(conn)?;
        insert_pair(conn, grant_id, grant.expires_at, pair, now)?;
        diesel::update(grants::table.filter(grants::id.eq(grant_id)))
            .set(grants::last_used_at.eq(now))
            .execute(conn)?;
        touch_client(conn, grant.client_id, now)?;
        Ok(Exchange::Issued { grant_id })
    })
}

/// A login of a person with a client.
#[derive(Debug, Clone, PartialEq, Eq, Queryable, Selectable)]
#[diesel(table_name = grants)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct Grant {
    pub id: Uuid,
    pub client_id: Uuid,
    pub user_id: Uuid,
    pub organization_id: Uuid,
    pub resource: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
}

impl Grant {
    /// Does the login still work at `now`?
    pub fn is_live_at(&self, now: DateTime<Utc>) -> bool {
        self.revoked_at.is_none() && self.expires_at > now
    }
}

/// A live access token: its login, its person and its organization.
#[derive(Debug, Clone)]
pub struct AccessToken {
    pub grant: Grant,
    pub user: User,
    /// The slug of the organization of the login.
    pub slug: String,
    pub expires_at: DateTime<Utc>,
}

/// The access token with this hash, if it and its login work at `now`.
pub fn find_access_token(
    conn: &mut PgConnection,
    token_hash: &str,
    now: DateTime<Utc>,
) -> QueryResult<Option<AccessToken>> {
    let row: Option<(Grant, User, String, DateTime<Utc>)> = tokens::table
        .inner_join(
            grants::table
                .inner_join(users::table)
                .inner_join(organizations::table),
        )
        .filter(tokens::token_hash.eq(token_hash))
        .filter(tokens::kind.eq(ACCESS))
        .filter(tokens::expires_at.gt(now))
        .filter(grants::revoked_at.is_null())
        .filter(grants::expires_at.gt(now))
        .select((
            Grant::as_select(),
            User::as_select(),
            organizations::slug,
            tokens::expires_at,
        ))
        .first(conn)
        .optional()?;
    Ok(row.map(|(grant, user, slug, expires_at)| AccessToken {
        grant,
        user,
        slug,
        expires_at,
    }))
}

/// Record that a login was used, when the last record is older than
/// `older_than`.
pub fn touch_grant(
    conn: &mut PgConnection,
    id: Uuid,
    older_than: DateTime<Utc>,
    now: DateTime<Utc>,
) -> QueryResult<usize> {
    diesel::update(
        grants::table.filter(grants::id.eq(id)).filter(
            grants::last_used_at
                .is_null()
                .or(grants::last_used_at.lt(older_than)),
        ),
    )
    .set(grants::last_used_at.eq(now))
    .execute(conn)
}

/// End a login. The number that ended now: 0 or 1.
pub fn revoke_grant(conn: &mut PgConnection, id: Uuid, now: DateTime<Utc>) -> QueryResult<usize> {
    diesel::update(
        grants::table
            .filter(grants::id.eq(id))
            .filter(grants::revoked_at.is_null()),
    )
    .set(grants::revoked_at.eq(now))
    .execute(conn)
}

/// End the login of a token, access or refresh, for its own client (RFC
/// 7009). The login that ended.
pub fn revoke_by_token(
    conn: &mut PgConnection,
    token_hash: &str,
    client_id: Uuid,
    now: DateTime<Utc>,
) -> QueryResult<Option<Uuid>> {
    let found: Option<Uuid> = tokens::table
        .inner_join(grants::table)
        .filter(tokens::token_hash.eq(token_hash))
        .filter(grants::client_id.eq(client_id))
        .select(grants::id)
        .first(conn)
        .optional()?;
    if let Some(id) = found {
        revoke_grant(conn, id, now)?;
    }
    Ok(found)
}

/// End each login of a person in an organization, and each request in
/// progress. Call it AFTER the delete of the membership row, in the same
/// transaction (module docs).
pub fn revoke_for_member(
    conn: &mut PgConnection,
    organization_id: Uuid,
    user_id: Uuid,
) -> QueryResult<usize> {
    diesel::delete(
        authorizations::table
            .filter(authorizations::organization_id.eq(organization_id))
            .filter(authorizations::user_id.eq(user_id))
            .filter(authorizations::used_at.is_null()),
    )
    .execute(conn)?;
    diesel::update(
        grants::table
            .filter(grants::organization_id.eq(organization_id))
            .filter(grants::user_id.eq(user_id))
            .filter(grants::revoked_at.is_null()),
    )
    .set(grants::revoked_at.eq(diesel::dsl::now))
    .execute(conn)
}

/// End each login of a person, in each organization, and each request in
/// progress.
pub fn revoke_for_user(conn: &mut PgConnection, user_id: Uuid) -> QueryResult<usize> {
    diesel::delete(
        authorizations::table
            .filter(authorizations::user_id.eq(user_id))
            .filter(authorizations::used_at.is_null()),
    )
    .execute(conn)?;
    diesel::update(
        grants::table
            .filter(grants::user_id.eq(user_id))
            .filter(grants::revoked_at.is_null()),
    )
    .set(grants::revoked_at.eq(diesel::dsl::now))
    .execute(conn)
}

/// The live logins of a person in an organization, newest first, each with
/// the name of its client.
pub fn live_grants(
    conn: &mut PgConnection,
    organization_id: Uuid,
    user_id: Uuid,
    now: DateTime<Utc>,
) -> QueryResult<Vec<(Grant, String)>> {
    grants::table
        .inner_join(clients::table)
        .filter(grants::organization_id.eq(organization_id))
        .filter(grants::user_id.eq(user_id))
        .filter(grants::revoked_at.is_null())
        .filter(grants::expires_at.gt(now))
        .order((grants::created_at.desc(), grants::id))
        .select((Grant::as_select(), clients::name))
        .load(conn)
}

/// Remove the rows that can change no decision. The retention pass calls it.
///
/// A used code and a revoked login stay for one more day: the code still
/// finds the login that its second use ends. A replaced refresh token stays
/// until it expires.
pub fn delete_expired(conn: &mut PgConnection, now: DateTime<Utc>) -> QueryResult<usize> {
    let yesterday = now - Duration::days(1);
    let mut deleted =
        diesel::delete(tokens::table.filter(tokens::expires_at.le(now))).execute(conn)?;
    deleted +=
        diesel::delete(authorizations::table.filter(authorizations::expires_at.le(yesterday)))
            .execute(conn)?;
    deleted += diesel::delete(
        grants::table.filter(
            grants::expires_at
                .le(now)
                .or(grants::revoked_at.le(yesterday).assume_not_null()),
        ),
    )
    .execute(conn)?;
    deleted += diesel::delete(clients::table.filter(clients::expires_at.le(now))).execute(conn)?;
    Ok(deleted)
}

/// What the consent page shows of a request: the client, the person and the
/// organization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsentView {
    pub client: String,
    pub email: String,
    pub organization: String,
}

/// The [`ConsentView`] of a request after its sign-in. `None`: a row of it is
/// gone, or the person is no member any more.
pub fn consent_view(
    conn: &mut PgConnection,
    request: &Authorization,
) -> QueryResult<Option<ConsentView>> {
    let (Some(user_id), Some(organization_id)) = (request.user_id, request.organization_id) else {
        return Ok(None);
    };
    let person: Option<(String, String)> = organization_members::table
        .inner_join(users::table)
        .inner_join(organizations::table)
        .filter(organization_members::user_id.eq(user_id))
        .filter(organization_members::organization_id.eq(organization_id))
        .select((users::email, organizations::name))
        .first(conn)
        .optional()?;
    let client: Option<String> = clients::table
        .filter(clients::id.eq(request.client_id))
        .select(clients::name)
        .first(conn)
        .optional()?;
    Ok(person
        .zip(client)
        .map(|((email, organization), client)| ConsentView {
            client,
            email,
            organization,
        }))
}
