//! The storage of the OAuth server of `/mcp` (#459): the limits of a
//! registration, a code that works once, the rotation of a refresh token, and
//! what ends a login.
//!
//! Runs against the real compose Postgres. Time is a parameter, so no test
//! waits.

#[path = "common/scratch.rs"]
mod scratch;

use chrono::{DateTime, Duration, TimeZone as _, Utc};
use diesel::prelude::*;
use diesel::sql_query;
use uuid::Uuid;

use kairos_db::models::{NewOrganizationMember, NewUser, OrgRole, User};
use kairos_db::oauth::{self, CodeUse, Exchange, NewAuthorization, NewPair, RefreshUse, Refusal};
use kairos_db::run_public_migrations;
use kairos_db::schema::{
    oauth_authorizations, oauth_clients, oauth_grants, oauth_tokens, organization_members,
    organizations, users,
};

const DEFAULT_DATABASE_URL: &str = "postgres://kairos:kairos@localhost:41432/kairos";
const RESOURCE: &str = "https://acme.kairos.test/mcp";
const REDIRECT: &str = "http://127.0.0.1:5000/callback";

fn with_database(url: &str, db: &str) -> String {
    let (base, _) = url.rsplit_once('/').expect("a database in the URL");
    format!("{base}/{db}")
}

struct World {
    conn: PgConnection,
    _guard: scratch::ScratchGuard,
    org: Uuid,
    user: Uuid,
    client: Uuid,
    now: DateTime<Utc>,
}

fn world(name: &str) -> World {
    let db = scratch::scratch_db_name(name);
    let admin = std::env::var("DATABASE_URL").unwrap_or_else(|_| DEFAULT_DATABASE_URL.to_string());
    let mut root = PgConnection::establish(&admin).expect("connect admin");
    let _ = sql_query(format!("DROP DATABASE IF EXISTS {db} WITH (FORCE)")).execute(&mut root);
    sql_query(format!("CREATE DATABASE {db}"))
        .execute(&mut root)
        .expect("create scratch db");
    let guard = scratch::ScratchGuard::new(name);
    let mut conn = PgConnection::establish(&with_database(&admin, &db)).expect("connect scratch");
    run_public_migrations(&mut conn).expect("public migrations");
    let org: Uuid = diesel::insert_into(organizations::table)
        .values((
            organizations::slug.eq("acme"),
            organizations::name.eq("Acme"),
        ))
        .returning(organizations::id)
        .get_result(&mut conn)
        .expect("org");
    let user: User = diesel::insert_into(users::table)
        .values(NewUser {
            external_id: "sub-robin".into(),
            user_name: "robin".into(),
            email: "robin@acme.test".into(),
            display_name: "Robin".into(),
        })
        .returning(User::as_returning())
        .get_result(&mut conn)
        .expect("user");
    let now = Utc.with_ymd_and_hms(2027, 1, 1, 12, 0, 0).unwrap();
    let client = oauth::register_client(&mut conn, "Codex", &[REDIRECT.into()], None, now)
        .expect("register")
        .expect("under the limit")
        .id;
    let mut world = World {
        conn,
        _guard: guard,
        org,
        user: user.id,
        client,
        now,
    };
    world.join();
    world
}

impl World {
    fn join(&mut self) {
        diesel::insert_into(organization_members::table)
            .values(NewOrganizationMember {
                organization_id: self.org,
                user_id: self.user,
                role: OrgRole::Member,
            })
            .execute(&mut self.conn)
            .expect("join");
    }

    /// What an admin's removal does: the row, then the logins.
    fn remove(&mut self) -> usize {
        let (org, user) = (self.org, self.user);
        self.conn
            .transaction(|conn| {
                diesel::delete(
                    organization_members::table
                        .filter(organization_members::organization_id.eq(org))
                        .filter(organization_members::user_id.eq(user)),
                )
                .execute(conn)?;
                oauth::revoke_for_member(conn, org, user)
            })
            .expect("remove")
    }

    /// A request with an Allow: its code is `code`.
    fn allowed(&mut self, code: &str) -> Uuid {
        let id = Uuid::new_v4();
        oauth::start_authorization(
            &mut self.conn,
            &NewAuthorization {
                id,
                client_id: self.client,
                organization_id: self.org,
                redirect_uri: REDIRECT.into(),
                client_state: Some("s".into()),
                code_challenge: "challenge".into(),
                resource: RESOURCE.into(),
                browser_hash: "browser".into(),
                upstream_state_hash: Some(format!("state-{code}")),
                upstream_nonce: Some("nonce".into()),
                upstream_verifier: Some("verifier".into()),
                expires_at: self.now + Duration::minutes(oauth::AUTHORIZATION_MINUTES),
            },
        )
        .expect("start");
        assert!(oauth::sign_in(&mut self.conn, id, self.user, self.now).expect("sign in"));
        oauth::set_form(&mut self.conn, id, "form").expect("form");
        oauth::answer(&mut self.conn, id, "browser", "form", Some(code), self.now)
            .expect("answer")
            .expect("the request is open");
        id
    }

    fn code<'a>(&self, code: &'a str) -> CodeUse<'a> {
        CodeUse {
            code_hash: code,
            client_id: self.client,
            redirect_uri: REDIRECT,
            code_challenge: "challenge",
            slug: "acme",
            resource: RESOURCE,
        }
    }

    fn exchange(&mut self, code: CodeUse<'_>, n: u32, at: DateTime<Utc>) -> Exchange {
        let (access, refresh) = (format!("access-{n}"), format!("refresh-{n}"));
        oauth::exchange_code(
            &mut self.conn,
            code,
            NewPair {
                access_hash: &access,
                refresh_hash: &refresh,
            },
            at,
        )
        .expect("exchange")
    }

    fn refresh(&mut self, token: u32, n: u32, at: DateTime<Utc>) -> Exchange {
        let used = RefreshUse {
            token_hash: &format!("refresh-{token}"),
            client_id: self.client,
            slug: "acme",
            resource: RESOURCE,
        };
        self.refresh_as(used, n, at)
    }

    fn refresh_as(&mut self, used: RefreshUse<'_>, n: u32, at: DateTime<Utc>) -> Exchange {
        let (access, refresh) = (format!("access-{n}"), format!("refresh-{n}"));
        oauth::refresh(
            &mut self.conn,
            used,
            NewPair {
                access_hash: &access,
                refresh_hash: &refresh,
            },
            at,
        )
        .expect("refresh")
    }

    fn works(&mut self, n: u32, at: DateTime<Utc>) -> bool {
        oauth::find_access_token(&mut self.conn, &format!("access-{n}"), at)
            .expect("find")
            .is_some()
    }
}

fn grant_of(exchange: &Exchange) -> Uuid {
    match exchange {
        Exchange::Issued { grant_id } => *grant_id,
        other => panic!("not issued: {other:?}"),
    }
}

fn refused(refusal: Refusal) -> Exchange {
    Exchange::Refused {
        refusal,
        ended: None,
    }
}

#[test]
fn a_registration_has_a_limit_for_each_address_and_for_the_deployment() {
    let mut w = world("kairos_oauth_limits_test");
    let now = w.now;
    let mut register = |source: &str, at| {
        oauth::register_client(&mut w.conn, "x", &[REDIRECT.into()], Some(source), at)
            .expect("register")
            .is_some()
    };
    for _ in 0..oauth::REGISTRATIONS_PER_SOURCE {
        assert!(register("a", now));
    }
    assert!(!register("a", now), "the address is at its limit");
    assert!(register("b", now), "another address is not");
    assert!(register("a", now + Duration::minutes(61)), "an hour later");

    // 1 from the setup, 20 and then 1 of `a`, 1 of `b`.
    let more = oauth::REGISTRATIONS_PER_DEPLOYMENT - oauth::REGISTRATIONS_PER_SOURCE - 3;
    for n in 0..more {
        assert!(register(&format!("c{n}"), now), "{n}");
    }
    assert!(!register("new", now), "the deployment is at its limit");
}

#[test]
fn a_client_expires_when_no_login_completes_and_after_its_last_use() {
    let mut w = world("kairos_oauth_client_expiry_test");
    let (now, client) = (w.now, w.client);
    let day = now + Duration::hours(oauth::UNUSED_CLIENT_HOURS);
    let found = |w: &mut World, at| {
        oauth::find_client(&mut w.conn, client, at)
            .expect("find")
            .is_some()
    };
    assert!(found(&mut w, now));
    assert!(!found(&mut w, day), "no login completed");

    w.allowed("code");
    let code = w.code("code");
    grant_of(&w.exchange(code, 1, now));
    assert!(found(&mut w, now + Duration::days(89)));
    assert!(!found(&mut w, now + Duration::days(oauth::CLIENT_DAYS)));
}

#[test]
fn a_code_works_once_and_its_second_use_ends_the_login() {
    let mut w = world("kairos_oauth_code_test");
    let now = w.now;
    w.allowed("code");
    let code = w.code("code");
    let first = w.exchange(code, 1, now);
    let grant = grant_of(&first);
    assert!(w.works(1, now));

    let second = w.exchange(code, 2, now + Duration::seconds(5));
    assert_eq!(
        second,
        Exchange::Refused {
            refusal: Refusal::Grant,
            ended: Some(grant)
        }
    );
    assert!(!w.works(1, now), "the login of the code ended");
    assert!(!w.works(2, now));
    assert_eq!(w.refresh(1, 3, now), refused(Refusal::Grant));
}

#[test]
fn a_code_is_bound_to_its_request() {
    let mut w = world("kairos_oauth_code_binding_test");
    let now = w.now;
    let other = oauth::register_client(&mut w.conn, "Other", &[REDIRECT.into()], None, now)
        .expect("register")
        .expect("under the limit")
        .id;
    w.allowed("code");
    let good = w.code("code");
    let bad = [
        CodeUse {
            code_hash: "unknown",
            ..good
        },
        CodeUse {
            client_id: other,
            ..good
        },
        CodeUse {
            redirect_uri: "http://127.0.0.1:5001/callback",
            ..good
        },
        CodeUse {
            code_challenge: "another",
            ..good
        },
        CodeUse {
            slug: "beta",
            ..good
        },
    ];
    for code in bad {
        assert_eq!(
            w.exchange(code, 1, now),
            refused(Refusal::Grant),
            "{code:?}"
        );
    }
    let target = CodeUse {
        resource: "https://beta.kairos.test/mcp",
        ..good
    };
    assert_eq!(w.exchange(target, 1, now), refused(Refusal::Target));
    let late = now + Duration::seconds(oauth::CODE_SECS);
    assert_eq!(w.exchange(good, 1, late), refused(Refusal::Grant));
    // None of them used the code.
    grant_of(&w.exchange(good, 1, now + Duration::seconds(59)));
}

#[test]
fn a_refresh_token_is_replaced_and_its_reuse_ends_the_login() {
    let mut w = world("kairos_oauth_refresh_test");
    let now = w.now;
    w.allowed("code");
    let code = w.code("code");
    let grant = grant_of(&w.exchange(code, 1, now));
    let hour = now + Duration::hours(1);
    assert!(!w.works(1, hour), "an access token works for one hour");

    assert_eq!(grant_of(&w.refresh(1, 2, hour)), grant);
    assert!(w.works(2, hour));

    // Two sessions of one client at the same moment: refused, no more.
    let same_moment = hour + Duration::seconds(oauth::REUSE_GRACE_SECS);
    assert_eq!(w.refresh(1, 3, same_moment), refused(Refusal::Grant));
    assert!(w.works(2, same_moment), "the login stays");

    let later = same_moment + Duration::seconds(1);
    assert_eq!(
        w.refresh(1, 3, later),
        Exchange::Refused {
            refusal: Refusal::Grant,
            ended: Some(grant)
        }
    );
    assert!(!w.works(2, later), "the login ended");
    assert_eq!(w.refresh(2, 4, later), refused(Refusal::Grant));
}

#[test]
fn a_refresh_token_is_bound_and_expires_and_a_login_ends_after_90_days() {
    let mut w = world("kairos_oauth_refresh_binding_test");
    let now = w.now;
    w.allowed("code");
    let code = w.code("code");
    grant_of(&w.exchange(code, 1, now));
    let good = RefreshUse {
        token_hash: "refresh-1",
        client_id: w.client,
        slug: "acme",
        resource: RESOURCE,
    };
    for bad in [
        RefreshUse {
            client_id: Uuid::new_v4(),
            ..good
        },
        RefreshUse {
            slug: "beta",
            ..good
        },
        // An access token is not a refresh token.
        RefreshUse {
            token_hash: "access-1",
            ..good
        },
    ] {
        assert_eq!(
            w.refresh_as(bad, 9, now),
            refused(Refusal::Grant),
            "{bad:?}"
        );
    }
    let target = RefreshUse {
        resource: "https://beta.kairos.test/mcp",
        ..good
    };
    assert_eq!(w.refresh_as(target, 9, now), refused(Refusal::Target));
    let month = now + Duration::days(oauth::REFRESH_DAYS);
    assert_eq!(w.refresh(1, 9, month), refused(Refusal::Grant));

    // A login that refreshes each 29 days still ends after 90.
    let mut at = now;
    for n in 1..=3 {
        at += Duration::days(29);
        grant_of(&w.refresh(n, n + 1, at));
    }
    let end = now + Duration::days(oauth::GRANT_DAYS);
    assert!(at < end);
    assert_eq!(w.refresh(4, 5, end), refused(Refusal::Grant));
}

#[test]
fn a_removed_member_has_no_login_and_a_return_does_not_restore_it() {
    let mut w = world("kairos_oauth_removed_member_test");
    let now = w.now;
    w.allowed("one");
    w.allowed("two");
    let code = w.code("one");
    grant_of(&w.exchange(code, 1, now));
    assert_eq!(w.remove(), 1);
    assert!(!w.works(1, now));
    assert_eq!(w.refresh(1, 2, now), refused(Refusal::Grant));

    w.join();
    assert!(!w.works(1, now));
    assert_eq!(w.refresh(1, 2, now), refused(Refusal::Grant));
    // The code that waited for its exchange ended too.
    let code = w.code("two");
    assert_eq!(w.exchange(code, 3, now), refused(Refusal::Grant));
}

#[test]
fn the_revoke_of_each_session_and_a_new_password_end_the_logins() {
    let mut w = world("kairos_oauth_password_test");
    let (now, user) = (w.now, w.user);
    for (n, end) in [
        (
            1,
            kairos_db::local_auth::revoke_all_sessions_for_user as fn(&mut _, _) -> _,
        ),
        (2, |conn: &mut PgConnection, user| {
            kairos_db::local_auth::set_password(conn, user, "hash")
        }),
    ] {
        let name = format!("code-{n}");
        w.allowed(&name);
        let code = w.code(&name);
        grant_of(&w.exchange(code, n, now));
        assert!(w.works(n, now));
        end(&mut w.conn, user).expect("end");
        assert!(!w.works(n, now), "{n}");
    }
}

#[test]
fn a_client_ends_only_its_own_login_and_a_person_sees_live_logins() {
    let mut w = world("kairos_oauth_revoke_test");
    let (now, client) = (w.now, w.client);
    w.allowed("code");
    let code = w.code("code");
    let grant = grant_of(&w.exchange(code, 1, now));
    let list = |w: &mut World| -> Vec<(Uuid, String)> {
        oauth::live_grants(&mut w.conn, w.org, w.user, now)
            .expect("list")
            .into_iter()
            .map(|(grant, name)| (grant.id, name))
            .collect()
    };
    assert_eq!(list(&mut w), vec![(grant, "Codex".to_string())]);

    let other = oauth::revoke_by_token(&mut w.conn, "refresh-1", Uuid::new_v4(), now);
    assert_eq!(other.expect("revoke"), None);
    assert!(w.works(1, now));
    let own = oauth::revoke_by_token(&mut w.conn, "refresh-1", client, now);
    assert_eq!(own.expect("revoke"), Some(grant));
    assert!(!w.works(1, now));
    assert_eq!(list(&mut w), vec![]);
}

#[test]
fn a_browser_step_works_once_and_only_in_its_browser() {
    let mut w = world("kairos_oauth_browser_test");
    let now = w.now;
    let id = Uuid::new_v4();
    let new = NewAuthorization {
        id,
        client_id: w.client,
        organization_id: w.org,
        redirect_uri: REDIRECT.into(),
        client_state: None,
        code_challenge: "challenge".into(),
        resource: RESOURCE.into(),
        browser_hash: "browser".into(),
        upstream_state_hash: Some("state".into()),
        upstream_nonce: Some("nonce".into()),
        upstream_verifier: Some("verifier".into()),
        expires_at: now + Duration::minutes(oauth::AUTHORIZATION_MINUTES),
    };
    let user = w.user;
    let conn = &mut w.conn;
    oauth::start_authorization(conn, &new).expect("start");
    let found = oauth::authorization_of_upstream_state(conn, "state").expect("find");
    assert_eq!(found, Some(id));

    let late = now + Duration::minutes(oauth::AUTHORIZATION_MINUTES);
    assert!(
        oauth::take_upstream(conn, id, "state", "other", now)
            .unwrap()
            .is_none()
    );
    assert!(
        oauth::take_upstream(conn, id, "other", "browser", now)
            .unwrap()
            .is_none()
    );
    assert!(
        oauth::take_upstream(conn, id, "state", "browser", late)
            .unwrap()
            .is_none()
    );
    let taken = oauth::take_upstream(conn, id, "state", "browser", now)
        .unwrap()
        .expect("the first use");
    assert_eq!(taken.upstream_nonce.as_deref(), Some("nonce"));
    assert_eq!(taken.upstream_verifier.as_deref(), Some("verifier"));
    assert!(
        oauth::take_upstream(conn, id, "state", "browser", now)
            .unwrap()
            .is_none()
    );

    // No answer before the sign-in, and one person for each request.
    oauth::set_form(conn, id, "form").unwrap();
    assert!(
        oauth::answer(conn, id, "browser", "form", Some("c"), now)
            .unwrap()
            .is_none()
    );
    assert!(oauth::sign_in(conn, id, user, now).unwrap());
    assert!(!oauth::sign_in(conn, id, user, now).unwrap());

    assert!(
        oauth::find_open_authorization(conn, id, "other", now)
            .unwrap()
            .is_none()
    );
    assert!(
        oauth::find_open_authorization(conn, id, "browser", late)
            .unwrap()
            .is_none()
    );
    assert!(
        oauth::find_open_authorization(conn, id, "browser", now)
            .unwrap()
            .is_some()
    );

    assert!(
        oauth::answer(conn, id, "other", "form", None, now)
            .unwrap()
            .is_none()
    );
    assert!(
        oauth::answer(conn, id, "browser", "old", None, now)
            .unwrap()
            .is_none()
    );
    assert!(
        oauth::answer(conn, id, "browser", "form", None, now)
            .unwrap()
            .is_some()
    );
    // The Deny ended it.
    assert!(
        oauth::answer(conn, id, "browser", "form", Some("c"), now)
            .unwrap()
            .is_none()
    );
    assert!(
        oauth::find_open_authorization(conn, id, "browser", now)
            .unwrap()
            .is_none()
    );
}

#[test]
fn the_retention_removes_only_what_ended() {
    let mut w = world("kairos_oauth_retention_test");
    let now = w.now;
    w.allowed("code");
    let code = w.code("code");
    grant_of(&w.exchange(code, 1, now));
    assert_eq!(oauth::delete_expired(&mut w.conn, now).expect("sweep"), 0);

    // Two days later: the access token and the used request.
    let later = now + Duration::days(2);
    assert_eq!(oauth::delete_expired(&mut w.conn, later).expect("sweep"), 2);
    grant_of(&w.refresh(1, 2, later));

    // After the whole login: each row.
    let end = later + Duration::days(oauth::CLIENT_DAYS);
    oauth::delete_expired(&mut w.conn, end).expect("sweep");
    let counts: [i64; 4] = [
        oauth_clients::table
            .count()
            .get_result(&mut w.conn)
            .unwrap(),
        oauth_authorizations::table
            .count()
            .get_result(&mut w.conn)
            .unwrap(),
        oauth_grants::table.count().get_result(&mut w.conn).unwrap(),
        oauth_tokens::table.count().get_result(&mut w.conn).unwrap(),
    ];
    assert_eq!(counts, [0, 0, 0, 0]);
}
