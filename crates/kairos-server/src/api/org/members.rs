//! `/api/members` (KAIROS-T-0019 scope addition, day-zero review
//! 2026-07-10): organization membership administration. Tenant-scoped
//! (normal auth → tenant stack); writes are org-admin-only; the list stays
//! open tenant-wide per A-0006's read-open rule.
//!
//! Users are resolved by EMAIL from `public.users` — JIT provisioning
//! creates rows at first login, so "log in once first" is the contract for
//! unknown emails (404 with that guidance). An org must always retain at
//! least one admin: demoting or removing the last admin is 422
//! `LAST_ADMIN`.
//!
//! Activity rows (vocabulary decision recorded in the task doc): add →
//! `create`, remove → `delete`, both `entity_type='membership'`; role
//! changes log `update` with details `membership_role:{old}->{new}
//! user:{id}` (COLLIERY-T-0265; before that ticket the action was
//! `create`).

use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use diesel::pg::PgConnection;
use diesel::prelude::*;
use kairos_client::types::{ListEnvelope, Pagination};
use kairos_client::types_org as dto;
use kairos_db::models::enums::{ActivityAction, OrgRole};
use kairos_db::models::graph::NewActivityLogEntry;
use kairos_db::models::{NewOrganizationMember, OrganizationMember, User};
use uuid::Uuid;

use super::super::{clamp_pagination, parse_enum, require_capability};
use super::is_unique_violation;
use crate::app::AppState;
use crate::body::ApiJson;
use crate::error::ApiError;
use crate::input::ApiQuery;
use crate::middleware::auth::AuthContext;
use crate::middleware::tenant::TenantContext;

/// The pseudo-capability named in 403s for these org-admin-only writes.
const MANAGE: &str = "manage_org_members";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/members", get(list_members).post(add_member))
        .route(
            "/api/members/{user_id}",
            axum::routing::patch(update_member).delete(remove_member),
        )
}

/// One member's DTO view.
fn member_view(member: &OrganizationMember, user: &User) -> dto::OrgMember {
    dto::OrgMember {
        user_id: user.id.to_string(),
        external_id: user.external_id.clone(),
        email: user.email.clone(),
        display_name: user.display_name.clone(),
        role: member.role.to_string(),
        joined_at: member
            .joined_at
            .to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
    }
}

/// The id of the member that `reference` names (KAIROS-T-0589): a user
/// id, an email or a user name, as `DELETE /api/teams/{id}/members/{user}`.
/// A UUID is taken as it is, so a missing member is the 404 of
/// [`load_membership`].
fn member_by_ref(
    conn: &mut PgConnection,
    slug: &str,
    caller: Uuid,
    reference: &str,
) -> Result<Uuid, ApiError> {
    match Uuid::parse_str(reference.trim()) {
        Ok(id) => Ok(id),
        Err(_) => Ok(super::structure_grants::resolve_member(
            conn, slug, caller, reference, "user_id",
        )?
        .id),
    }
}

/// The org's membership row for `user_id`, or 404.
fn load_membership(
    conn: &mut PgConnection,
    org_id: Uuid,
    user_id: Uuid,
) -> Result<OrganizationMember, ApiError> {
    use kairos_db::schema::organization_members::dsl;
    dsl::organization_members
        .filter(dsl::organization_id.eq(org_id))
        .filter(dsl::user_id.eq(user_id))
        .select(OrganizationMember::as_select())
        .first(conn)
        .optional()
        .map_err(ApiError::internal)?
        .ok_or_else(|| {
            ApiError::not_found(format!(
                "The user {user_id} is not a member of this organization."
            ))
            .with_details(serde_json::json!({ "field": "user" }))
        })
}

/// How many admins the org currently has.
fn admin_count(conn: &mut PgConnection, org_id: Uuid) -> Result<i64, ApiError> {
    use kairos_db::schema::organization_members::dsl;
    dsl::organization_members
        .filter(dsl::organization_id.eq(org_id))
        .filter(dsl::role.eq(OrgRole::Admin))
        .count()
        .get_result(conn)
        .map_err(ApiError::internal)
}

/// The 422 guard: an org must always retain at least one admin.
fn last_admin_error() -> ApiError {
    ApiError::unprocessable(
        "LAST_ADMIN",
        "An organization must have one admin or more. Make a different member an admin. \
         Then change or remove this member.",
    )
}

/// Insert one `activity_log` row for a membership mutation (tenant-schema
/// table; the connection is tenant-pinned).
fn log_membership_activity(
    conn: &mut PgConnection,
    actor_id: Uuid,
    action: ActivityAction,
    user_id: Uuid,
    details: String,
) -> Result<(), ApiError> {
    diesel::insert_into(kairos_db::schema::activity_log::table)
        .values(NewActivityLogEntry {
            actor_id,
            action,
            entity_id: Some(user_id),
            entity_type: Some("membership".to_string()),
            details,
        })
        .execute(conn)
        .map_err(ApiError::internal)?;
    Ok(())
}

/// Auto-join (`KAIROS_AUTO_JOIN_DOMAINS`, see
/// [`crate::middleware::tenant`]): make `user_id` a `member` of `org_id`,
/// unless a membership of theirs was removed before. A removal is an admin's
/// (or SCIM's) decision, and joining again on the next request would quietly
/// undo it. Returns the role held afterwards, or `None` when they stay out.
///
/// `conn` is pinned to the tenant, where the activity log is.
pub(crate) fn auto_join(
    conn: &mut PgConnection,
    org_id: Uuid,
    user_id: Uuid,
    email: &str,
) -> Result<Option<OrgRole>, ApiError> {
    use kairos_db::schema::{activity_log, organization_members};

    let removed_before: bool = diesel::select(diesel::dsl::exists(
        activity_log::table
            .filter(activity_log::entity_type.eq("membership"))
            .filter(activity_log::entity_id.eq(user_id))
            .filter(activity_log::action.eq(ActivityAction::Delete)),
    ))
    .get_result(conn)
    .map_err(ApiError::internal)?;
    if removed_before {
        return Ok(None);
    }
    // DO NOTHING: concurrent first requests race to the same row, and the
    // loser reads the winner's role below.
    let inserted = diesel::insert_into(organization_members::table)
        .values(NewOrganizationMember {
            organization_id: org_id,
            user_id,
            role: OrgRole::Member,
        })
        .on_conflict_do_nothing()
        .execute(conn)
        .map_err(ApiError::internal)?;
    if inserted == 1 {
        log_membership_activity(
            conn,
            user_id,
            ActivityAction::Create,
            user_id,
            format!("member:{email} role:member auto_join"),
        )?;
    }
    organization_members::table
        .filter(organization_members::organization_id.eq(org_id))
        .filter(organization_members::user_id.eq(user_id))
        .select(organization_members::role)
        .first(conn)
        .optional()
        .map_err(ApiError::internal)
}

/// List the organization's members (open tenant-wide, paginated, ordered
/// by email).
#[utoipa::path(
    get,
    path = "/api/members",
    tag = "members",
    params(Pagination),
    responses(
        (status = 200, description = "Page of members", body = ListEnvelope<dto::OrgMember>),
        (status = 401, description = "Missing/invalid token", body = kairos_client::types::ErrorEnvelope),
    ),
)]
pub(crate) async fn list_members(
    State(state): State<AppState>,
    Extension(tenant): Extension<TenantContext>,
    ApiQuery(pagination): ApiQuery<Pagination>,
) -> Result<Json<ListEnvelope<dto::OrgMember>>, ApiError> {
    let (limit, offset) = clamp_pagination(&pagination);
    let org_id = tenant.org_id;
    let envelope = state
        .blocking
        .run(&tenant.slug, move |conn| {
            use kairos_db::schema::{organization_members, users};
            let total: i64 = organization_members::table
                .filter(organization_members::organization_id.eq(org_id))
                .count()
                .get_result(conn)
                .map_err(ApiError::internal)?;
            let rows: Vec<(OrganizationMember, User)> = organization_members::table
                .inner_join(users::table)
                .filter(organization_members::organization_id.eq(org_id))
                .order(users::email.asc())
                .limit(limit)
                .offset(offset)
                .select((OrganizationMember::as_select(), User::as_select()))
                .load(conn)
                .map_err(ApiError::internal)?;
            Ok(ListEnvelope {
                items: rows
                    .iter()
                    .map(|(member, user)| member_view(member, user))
                    .collect(),
                total,
                limit,
                offset,
            })
        })
        .await?;
    Ok(Json(envelope))
}

/// Add a member by email. The user must have logged in once already (JIT
/// provisioning creates `public.users` rows at first login) — unknown
/// email is 404 with that guidance. Org-admin-only.
#[utoipa::path(
    post,
    path = "/api/members",
    tag = "members",
    request_body = dto::AddOrgMemberRequest,
    responses(
        (status = 201, description = "Added", body = dto::OrgMember),
        (status = 403, description = "Not an org admin", body = kairos_client::types::ErrorEnvelope),
        (status = 404, description = "No user with this email has logged in yet", body = kairos_client::types::ErrorEnvelope),
        (status = 409, description = "Already a member", body = kairos_client::types::ErrorEnvelope),
        (status = 422, description = "Bad role", body = kairos_client::types::ErrorEnvelope),
    ),
)]
pub(crate) async fn add_member(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    ApiJson(body): ApiJson<dto::AddOrgMemberRequest>,
) -> Result<(StatusCode, Json<dto::OrgMember>), ApiError> {
    let role = body
        .role
        .as_deref()
        .map(|v| parse_enum::<OrgRole>(v, "role", OrgRole::ALL))
        .transpose()?
        .unwrap_or(OrgRole::Member);
    let org_id = tenant.org_id;
    let user = auth.user_id;
    let slug = tenant.slug.clone();
    let member = state
        .blocking
        .run(&tenant.slug, move |conn| {
            use kairos_db::schema::{organization_members, users};
            require_capability(conn, &slug, None, user, MANAGE)?;
            let target: Option<User> = users::table
                .filter(users::email.eq(&body.email))
                .select(User::as_select())
                .first(conn)
                .optional()
                .map_err(ApiError::internal)?;
            let target = target.ok_or_else(|| {
                ApiError::not_found(format!(
                    "No user has the email {:?}. The server makes a user at the first \
                     login. Tell the person to log in one time. Then add the person.",
                    body.email
                ))
                .with_details(serde_json::json!({ "field": "email" }))
            })?;
            diesel::insert_into(organization_members::table)
                .values(NewOrganizationMember {
                    organization_id: org_id,
                    user_id: target.id,
                    role,
                })
                .execute(conn)
                .map_err(|e| {
                    if is_unique_violation(&e) {
                        ApiError::conflict(format!(
                            "{:?} is a member of this organization already.",
                            body.email
                        ))
                    } else {
                        ApiError::internal(e)
                    }
                })?;
            log_membership_activity(
                conn,
                user,
                ActivityAction::Create,
                target.id,
                format!("member:{} role:{role}", target.email),
            )?;
            let membership = load_membership(conn, org_id, target.id)?;
            Ok(member_view(&membership, &target))
        })
        .await?;
    Ok((StatusCode::CREATED, Json(member)))
}

/// Change a member's role. Demoting the LAST admin is rejected (422
/// `LAST_ADMIN`). Org-admin-only.
#[utoipa::path(
    patch,
    path = "/api/members/{user_id}",
    tag = "members",
    params(("user_id" = String, Path, description = "The member: a user id (UUID), an email or a user name")),
    request_body = dto::UpdateOrgMemberRequest,
    responses(
        (status = 200, description = "Updated", body = dto::OrgMember),
        (status = 403, description = "Not an org admin", body = kairos_client::types::ErrorEnvelope),
        (status = 404, description = "Not a member", body = kairos_client::types::ErrorEnvelope),
        (status = 422, description = "LAST_ADMIN or bad role", body = kairos_client::types::ErrorEnvelope),
    ),
)]
pub(crate) async fn update_member(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(user_id): Path<String>,
    ApiJson(body): ApiJson<dto::UpdateOrgMemberRequest>,
) -> Result<Json<dto::OrgMember>, ApiError> {
    let new_role = parse_enum::<OrgRole>(&body.role, "role", OrgRole::ALL)?;
    let org_id = tenant.org_id;
    let user = auth.user_id;
    let slug = tenant.slug.clone();
    let (member, target) = state
        .blocking
        .run(&tenant.slug, move |conn| {
            use kairos_db::schema::organization_members::dsl;
            use kairos_db::schema::users;
            require_capability(conn, &slug, None, user, MANAGE)?;
            let target = member_by_ref(conn, &slug, user, &user_id)?;
            let membership = load_membership(conn, org_id, target)?;
            if membership.role == OrgRole::Admin
                && new_role != OrgRole::Admin
                && admin_count(conn, org_id)? <= 1
            {
                return Err(last_admin_error());
            }
            if membership.role != new_role {
                diesel::update(
                    dsl::organization_members
                        .filter(dsl::organization_id.eq(org_id))
                        .filter(dsl::user_id.eq(target)),
                )
                .set(dsl::role.eq(new_role))
                .execute(conn)
                .map_err(ApiError::internal)?;
                log_membership_activity(
                    conn,
                    user,
                    // COLLIERY-T-0265: a change is an update, not a create.
                    ActivityAction::Update,
                    target,
                    format!(
                        "membership_role:{}->{new_role} user:{target}",
                        membership.role
                    ),
                )?;
            }
            let membership = load_membership(conn, org_id, target)?;
            let identity: User = users::table
                .filter(users::id.eq(target))
                .select(User::as_select())
                .first(conn)
                .map_err(ApiError::internal)?;
            Ok((member_view(&membership, &identity), target))
        })
        .await?;
    // KAIROS-T-0609: the next request of the member sees the role.
    state.auth_cache.drop_role(org_id, target);
    Ok(Json(member))
}

/// Remove a member. Removing the LAST admin is rejected (422 `LAST_ADMIN`).
/// Kairos revokes the agent keys of the member in the same transaction
/// (KAIROS-T-0388). Then the strategies and the initiatives of the member
/// have no owner (KAIROS-T-0411). The tasks that the member has the claim
/// on are free (KAIROS-T-0531). Org-admin-only.
#[utoipa::path(
    delete,
    path = "/api/members/{user_id}",
    tag = "members",
    params(("user_id" = String, Path, description = "The member: a user id (UUID), an email or a user name")),
    responses(
        (status = 200, description = "Removed", body = dto::RemoveOrgMemberResponse),
        (status = 403, description = "Not an org admin", body = kairos_client::types::ErrorEnvelope),
        (status = 404, description = "Not a member", body = kairos_client::types::ErrorEnvelope),
        (status = 422, description = "LAST_ADMIN", body = kairos_client::types::ErrorEnvelope),
    ),
)]
pub(crate) async fn remove_member(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(user_id): Path<String>,
) -> Result<Json<dto::RemoveOrgMemberResponse>, ApiError> {
    let org_id = tenant.org_id;
    let user = auth.user_id;
    let slug = tenant.slug.clone();
    let outcome = state
        .blocking
        .run(&tenant.slug, move |conn| {
            use kairos_db::schema::organization_members::dsl;
            require_capability(conn, &slug, None, user, MANAGE)?;
            let target = member_by_ref(conn, &slug, user, &user_id)?;
            super::run_in_transaction(conn, |conn| {
                let membership = load_membership(conn, org_id, target)?;
                if membership.role == OrgRole::Admin && admin_count(conn, org_id)? <= 1 {
                    return Err(last_admin_error());
                }
                diesel::delete(
                    dsl::organization_members
                        .filter(dsl::organization_id.eq(org_id))
                        .filter(dsl::user_id.eq(target)),
                )
                .execute(conn)
                .map_err(ApiError::internal)?;
                log_membership_activity(
                    conn,
                    user,
                    ActivityAction::Delete,
                    target,
                    format!("member_remove:{target}"),
                )?;
                // KAIROS-T-0388: a person who leaves keeps no working agent key.
                for key in kairos_db::api_keys::revoke_person_keys(conn, target)
                    .map_err(ApiError::internal)?
                {
                    diesel::insert_into(kairos_db::schema::activity_log::table)
                        .values(NewActivityLogEntry {
                            actor_id: user,
                            action: ActivityAction::Delete,
                            entity_id: Some(key.id),
                            entity_type: Some("api_key".to_string()),
                            details: format!("agent_key_revoke_on_remove:{}", key.name),
                        })
                        .execute(conn)
                        .map_err(ApiError::internal)?;
                }
                // #459: nor a working MCP login. After the delete of the
                // membership, as `kairos_db::oauth` says.
                kairos_db::oauth::revoke_for_member(conn, org_id, target)
                    .map_err(ApiError::internal)?;
                // KAIROS-T-0411 (KAIROS-A-0025 decision 7): the strategies
                // and the initiatives of the person have no owner now.
                // KAIROS-T-0531: the claims of the person end.
                crate::owners::drop_on_leave(conn, target, user).map_err(ApiError::internal)?;
                Ok(dto::RemoveOrgMemberResponse {
                    user_id: target.to_string(),
                    removed: true,
                })
            })
            .map(|outcome| (outcome, target))
        })
        .await?;
    let (outcome, target) = outcome;
    // KAIROS-T-0609: the next request of the person is refused.
    state.auth_cache.drop_user(target);
    Ok(Json(outcome))
}
