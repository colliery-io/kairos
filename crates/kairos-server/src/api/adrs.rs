//! `/api/adrs` (KAIROS-S-0005) — see [`super`] for the shared T-0018
//! handler pattern. An ADR has an owner, a team or the organization
//! (KAIROS-A-0094), and a state: draft, decided or superseded
//! (KAIROS-A-0095). It has no board.
//!
//! - The create, the edits and the change of the owner have the rules of a
//!   document ([`super::documents`]).
//! - `decide` and `reopen` change the state, and `decision` corrects who
//!   decided and when. Each is an edit: the edit rule applies
//!   ([`require_item_edit`]). [`kairos_db::adrs`] has the rules of the state.
//! - `superseded` comes from a `supersedes` edge, and from no route.

use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use chrono::NaiveDate;
use diesel::pg::PgConnection;
use diesel::prelude::*;
use kairos_client::types as dto;
use kairos_core::short_code::ItemType;
use kairos_db::items;
use kairos_db::models::enums::{AdrState, RelationshipType};
use kairos_db::models::items::Adr;
use serde_json::json;
use uuid::Uuid;

use super::convert::{IntoDto, attach_impact, attach_impacts};
use super::documents::{
    BeforeWrite, CreateWording, Owner, OwnerInput, REST_WORDING, change_owner, clamp_impact_list,
    impacting_ids,
};
use super::{
    Liveness, atomically, map_graph_error, map_item_error, require_docs_write, require_edge_write,
    require_item_edit, resolve_live_ref,
};
use crate::app::AppState;
use crate::body::ApiJson;
use crate::error::ApiError;
use crate::input::ApiQuery;
use crate::middleware::auth::AuthContext;
use crate::middleware::tenant::TenantContext;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/adrs", get(list_adrs).post(create_adr))
        .route(
            "/api/adrs/{short_code}",
            get(get_adr).patch(update_adr).delete(delete_adr),
        )
        .route("/api/adrs/{short_code}/owner", patch(set_adr_owner))
        .route("/api/adrs/{short_code}/decide", post(decide_adr))
        .route("/api/adrs/{short_code}/reopen", post(reopen_adr))
        .route("/api/adrs/{short_code}/decision", patch(set_adr_decision))
}

/// An ADR as the wire type, with its `impacts` links (COLLIERY-T-0269).
fn render(conn: &mut PgConnection, adr: Adr) -> Result<dto::Adr, ApiError> {
    attach_impact(conn, adr.into_dto())
}

/// Load the live ADR with this short code, or 404.
fn load(conn: &mut PgConnection, short_code: &str, liveness: Liveness) -> Result<Adr, ApiError> {
    use kairos_db::schema::adrs::dsl;
    let mut query = dsl::adrs
        .filter(dsl::short_code.eq(short_code))
        .into_boxed();
    if liveness == Liveness::LiveOnly {
        query = query.filter(dsl::deleted_at.is_null());
    }
    let found = query
        .select(Adr::as_select())
        .first(conn)
        .optional()
        .map_err(ApiError::internal)?;
    // COLLIERY-T-3100: a read follows a retired code; a write is refused.
    super::found_or_follow_retired(conn, found, "adr", short_code, liveness, load)
}

/// List ADRs (open tenant-wide, S-0005 list envelope).
///
/// `?include_deleted=true` widens the listing to archived work, each row
/// marked with `archived_at` (KAIROS-A-0020 rule 2). Default false: rule 3
/// is that a listing nobody asked hides put-away work.
///
/// `?repository=` keeps the ADRs that impact that repository
/// (COLLIERY-T-0269). The value is the slug or the id of a live
/// repository. An unknown repository is a 422 `VALIDATION`.
#[utoipa::path(
    get,
    path = "/api/adrs",
    tag = "adrs",
    params(dto::ImpactListQuery),
    responses(
        (status = 200, description = "Page of ADRs", body = dto::ListEnvelope<dto::Adr>),
        (status = 401, description = "Missing/invalid token", body = dto::ErrorEnvelope),
        (status = 422, description = "Unknown repository", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn list_adrs(
    State(state): State<AppState>,
    Extension(tenant): Extension<TenantContext>,
    ApiQuery(query): ApiQuery<dto::ImpactListQuery>,
) -> Result<Json<dto::ListEnvelope<dto::Adr>>, ApiError> {
    let (limit, offset, liveness) = clamp_impact_list(&query);
    let envelope = state
        .blocking
        .run(&tenant.slug, move |conn| {
            use kairos_db::schema::adrs::dsl;
            let impacting = impacting_ids(conn, query.repository.as_deref())?;
            // ONE predicate, applied to both the count and the page
            // (KAIROS-T-0159): the two can never disagree.
            let visible = || {
                let mut query = dsl::adrs.into_boxed();
                if liveness == Liveness::LiveOnly {
                    query = query.filter(dsl::deleted_at.is_null());
                }
                if let Some(ids) = &impacting {
                    query = query.filter(dsl::id.eq_any(ids.clone()));
                }
                query
            };
            let total: i64 = visible()
                .count()
                .get_result(conn)
                .map_err(ApiError::internal)?;
            let rows: Vec<Adr> = visible()
                .order(dsl::short_code.asc())
                .limit(limit)
                .offset(offset)
                .select(Adr::as_select())
                .load(conn)
                .map_err(ApiError::internal)?;
            let mut items: Vec<dto::Adr> = rows.into_iter().map(IntoDto::into_dto).collect();
            attach_impacts(conn, &mut items)?;
            Ok(dto::ListEnvelope {
                items,
                total,
                limit,
                offset,
            })
        })
        .await?;
    Ok(Json(envelope))
}

/// Get one ADR by short code (open tenant-wide).
#[utoipa::path(
    get,
    path = "/api/adrs/{short_code}",
    tag = "adrs",
    params(("short_code" = String, Path, description = "ADR short code")),
    responses(
        (status = 200, description = "The ADR", body = dto::Adr),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn get_adr(
    State(state): State<AppState>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
) -> Result<Json<dto::Adr>, ApiError> {
    let adr = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let adr = load(conn, &short_code, Liveness::IncludeArchived)?;
            let mut adr = render(conn, adr)?;
            adr.notes = crate::api::item_notes(conn, &adr.id)?;
            Ok(adr)
        })
        .await?;
    Ok(Json(adr))
}

/// `decision_date` of a request, or 422 `VALIDATION` that names the form.
pub(crate) fn parse_decision_date(value: Option<&str>) -> Result<Option<NaiveDate>, ApiError> {
    value
        .map(|value| {
            value.trim().parse::<NaiveDate>().map_err(|_| {
                ApiError::validation(format!(
                    "The value {value:?} of decision_date is not a date. Send the date as \
                     YYYY-MM-DD."
                ))
                .with_details(json!({ "field": "decision_date" }))
            })
        })
        .transpose()
}

/// The inputs of an ADR create, from each surface.
#[derive(Clone, Copy)]
pub(crate) struct NewAdr<'a> {
    pub title: &'a str,
    pub content: &'a str,
    pub owner: OwnerInput<'a>,
    pub decision_maker: Option<&'a str>,
    pub decision_date: Option<NaiveDate>,
    /// The short code of the item that the ADR supports.
    pub parent: Option<&'a str>,
    /// A check of the surface, after the gate. `None`: no check.
    pub before_write: Option<BeforeWrite<'a>>,
}

/// What [`create`] made.
pub(crate) struct CreatedAdr {
    pub adr: Adr,
    pub owner: Owner,
    /// The current code of the item that the ADR supports, if one.
    pub parent: Option<String>,
    /// `OLD is now NEW.` when the parent came in with a retired code.
    pub parent_renamed: Option<String>,
}

/// Create an ADR as `user`: the ONE implementation of `POST /api/adrs`, of
/// the MCP tool `create_item` for an ADR and of the promote of a note. The
/// owner contract is that of a document ([`super::documents::create`]).
///
/// The caller runs this in ONE transaction ([`atomically`]): the ADR and its
/// edge, or neither.
pub(crate) fn create(
    conn: &mut PgConnection,
    role: kairos_db::models::OrgRole,
    user: Uuid,
    input: NewAdr<'_>,
    wording: CreateWording,
) -> Result<CreatedAdr, ApiError> {
    let owner = Owner::resolve(conn, ItemType::Adr, input.owner, wording)?;
    // KAIROS-T-0591: the parent is checked before the first write.
    let parent = input
        .parent
        .map(|code| supported_item(conn, code))
        .transpose()?;
    let team_id = owner.0.as_ref().map(|team| team.id);
    let scope_board =
        kairos_db::abac::scope_board_of_owner(conn, team_id).map_err(super::map_abac_error)?;
    require_docs_write(conn, role, user, team_id, scope_board)?;
    if let Some(check) = input.before_write {
        check(conn)?;
    }
    let created = items::create_adr(
        conn,
        items::CreateAdr {
            team_id,
            title: input.title,
            content: input.content,
            decision_maker: input
                .decision_maker
                .map(str::trim)
                .filter(|maker| !maker.is_empty()),
            decision_date: input.decision_date,
        },
        user,
    )
    .map_err(map_item_error)?;
    if let Some(parent) = &parent {
        // The link rule, by the function that `POST /api/relationships`
        // asks. The creator can edit the new ADR, so the rule lets the
        // creator through.
        require_edge_write(
            conn,
            role,
            user,
            RelationshipType::Supports.as_str(),
            parent.typed(),
            (created.id, ItemType::Adr),
        )?;
        kairos_db::graph::link_items(
            conn,
            parent.id,
            created.id,
            RelationshipType::Supports,
            user,
        )
        .map_err(map_graph_error)?;
    }
    Ok(CreatedAdr {
        adr: created,
        owner,
        parent_renamed: parent.as_ref().and_then(super::LiveRef::renamed),
        parent: parent.map(|parent| parent.code),
    })
}

/// Create an ADR. It needs one owner (KAIROS-A-0094): `team`, or
/// `organization: true`. The code of the ADR gets the prefix of the delivery
/// board of the team. For the organization, it gets the prefix of the
/// organization.
///
/// The caller must be a member of the owner team, or an organization admin.
/// For the organization, only an admin can. The new ADR is a draft, also with
/// a `decision_maker` and a `decision_date`
/// (`POST /api/adrs/{short_code}/decide` gives the mark).
///
/// `parent` (KAIROS-T-0591) is the short code of the item that the ADR
/// supports: a strategy, an initiative or a task. The ADR and its
/// `supports` edge are one transaction: a refused parent leaves no ADR.
#[utoipa::path(
    post,
    path = "/api/adrs",
    tag = "adrs",
    params(("Idempotency-Key" = Option<String>, Header, description = crate::api::idempotency::HEADER_DOC)),
    request_body = dto::CreateAdrRequest,
    responses(
        (status = 201, description = "Created", body = dto::Adr),
        (status = 403, description = "The caller is not a member of the owner team, or not an organization admin for an ADR of the organization", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown team", body = dto::ErrorEnvelope),
        (status = 409, description = "REQUEST_KEY_REUSED: the Idempotency-Key was used for a different request", body = dto::ErrorEnvelope),
        (status = 422, description = "No owner or two owners (details.field is team), a board, an unknown parent, a parent that is not a strategy, an initiative or a task, or bad date", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn create_adr(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    idempotency: crate::api::idempotency::IdempotencyKey,
    ApiJson(body): ApiJson<dto::CreateAdrRequest>,
) -> Result<crate::api::idempotency::Answer<dto::Adr>, ApiError> {
    let keyed = idempotency.bind(&body)?;
    let decision_date = parse_decision_date(body.decision_date.as_deref())?;
    let user = auth.user_id;
    let role = tenant.role;
    let created = state
        .blocking
        .run(&tenant.slug, move |conn| {
            crate::api::idempotency::run(conn, keyed, StatusCode::CREATED, |conn| {
                atomically(conn, |conn| {
                    // KAIROS-T-0794 (KAIROS-A-0088): content on a create is refused.
                    if !body.content.trim().is_empty() {
                        return Err(crate::claims::content_on_create_refused(false));
                    }
                    let created = create(
                        conn,
                        role,
                        user,
                        NewAdr {
                            title: &body.title,
                            content: &body.content,
                            owner: OwnerInput {
                                team: body.team.as_deref(),
                                organization: body.organization,
                            },
                            decision_maker: body.decision_maker.as_deref(),
                            decision_date,
                            parent: body.parent.as_deref(),
                            before_write: None,
                        },
                        REST_WORDING,
                    )?;
                    render(conn, created.adr)
                })
            })
        })
        .await?;
    Ok(created)
}

/// A change of the state or of the decision, from each surface.
#[derive(Debug, Clone, Default)]
pub(crate) struct AdrWrite {
    /// `None` leaves the state.
    pub state: Option<AdrState>,
    pub decision: kairos_db::adrs::DecisionChange,
    /// The metadata `accepted_commit`, with the mark only.
    pub accepted_commit: Option<String>,
}

/// Write the state or the decision of the live ADR `id` as `user`: the ONE
/// implementation of `decide`, `reopen` and `decision` and of the MCP tool
/// `set_adr_state`. The state, the decision and `accepted_commit` are one
/// transaction.
///
/// The right is that of the owner team (KAIROS-A-0095, point 3), not the edit
/// rule: a person who created the ADR and is not in the team edits its text,
/// and decides nothing.
pub(crate) fn write_state(
    conn: &mut PgConnection,
    role: kairos_db::models::OrgRole,
    user: Uuid,
    id: Uuid,
    write: AdrWrite,
) -> Result<kairos_db::adrs::AdrChange, ApiError> {
    atomically(conn, |conn| {
        // The row is locked: the owner of the check is the owner of the write.
        let owner = kairos_db::adrs::lock_owner(conn, id).map_err(map_adr_error)?;
        let scope_board =
            kairos_db::abac::scope_board_of_owner(conn, owner).map_err(super::map_abac_error)?;
        require_docs_write(conn, role, user, owner, scope_board)?;
        let change = match write.state {
            Some(AdrState::Decided) => kairos_db::adrs::decide(conn, id, &write.decision, user),
            Some(AdrState::Draft) => {
                // The decision first: a draft can keep it, change it or lose it.
                kairos_db::adrs::reopen(conn, id, user).and_then(|back| {
                    let set = kairos_db::adrs::set_decision(conn, id, &write.decision, user)?;
                    Ok(kairos_db::adrs::AdrChange {
                        changed: back.changed || set.changed,
                        from: back.from,
                        adr: set.adr,
                    })
                })
            }
            Some(AdrState::Superseded) => return Err(superseded_by_hand()),
            None => kairos_db::adrs::set_decision(conn, id, &write.decision, user),
        }
        .map_err(map_adr_error)?;
        if let Some(commit) = &write.accepted_commit {
            set_accepted_commit(conn, id, commit, user)?;
        }
        Ok(change)
    })
}

/// The refusal of `superseded` as a state that a caller sets.
pub(crate) fn superseded_by_hand() -> ApiError {
    ApiError::validation(
        "Nobody sets the state superseded. It comes from a supersedes edge: link the new ADR to \
         this one with the relationship supersedes, and mark the new ADR as decided.",
    )
    .with_details(json!({
        "field": "state", "value": "superseded", "allowed": ["draft", "decided"]
    }))
}

/// Set the metadata `accepted_commit` (KAIROS-A-0070), as the metadata route
/// does.
fn set_accepted_commit(
    conn: &mut PgConnection,
    id: Uuid,
    commit: &str,
    user: Uuid,
) -> Result<(), ApiError> {
    let values = [("accepted_commit".to_string(), Some(commit.to_string()))].into();
    let ops = super::meta::validated_metadata_ops(conn, ItemType::Adr, &values)?;
    super::meta::apply_metadata_ops(conn, id, ItemType::Adr.entity_type(), &ops, user)
        .map_err(ApiError::internal)?;
    kairos_db::events::emit_item_event_by_id(
        conn,
        kairos_db::events::EventKind::MetadataChanged,
        ItemType::Adr.entity_type(),
        id,
        user,
    )
    .map_err(ApiError::internal)
}

/// [`kairos_db::adrs::AdrError`] → HTTP. Each refusal says what to send.
pub(crate) fn map_adr_error(e: kairos_db::adrs::AdrError) -> ApiError {
    use kairos_db::adrs::AdrError;
    match e {
        AdrError::NotFound(id) => ApiError::not_found(format!("The adr {id} does not exist."))
            .with_details(json!({ "field": "short_code" })),
        AdrError::DecisionIncomplete {
            short_code,
            missing,
        } => ApiError::validation(format!(
            "{short_code} has no {}. A decided ADR names who decided it and when. Send \
             decision_maker, the name of the person or the group, and decision_date, the date as \
             YYYY-MM-DD.",
            missing.join(" and no ")
        ))
        .with_details(json!({ "field": missing.first(), "missing": missing })),
        AdrError::Superseded { short_code, by } => ApiError::unprocessable(
            "ADR_SUPERSEDED",
            format!(
                "{by} supersedes {short_code}. The state of {short_code} changes only with that \
                 edge: remove the supersedes edge from {by}, or put {by} back to \
                 draft. To correct who decided {short_code} and when, send the two fields with \
                 no state."
            ),
        )
        .with_details(json!({ "short_code": short_code, "superseded_by": by })),
        AdrError::Database(e) => ApiError::internal(e),
    }
}

/// Run [`write_state`] for a route, and give the ADR.
async fn state_route(
    state: AppState,
    auth: AuthContext,
    tenant: TenantContext,
    short_code: String,
    write: AdrWrite,
) -> Result<Json<dto::Adr>, ApiError> {
    let user = auth.user_id;
    let role = tenant.role;
    let adr = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let adr = load(conn, &short_code, Liveness::LiveOnly)?;
            let change = write_state(conn, role, user, adr.id, write)?;
            render(conn, change.adr)
        })
        .await?;
    Ok(Json(adr))
}

/// Mark an ADR as decided (KAIROS-A-0095), with who decided and when.
///
/// The mark needs `decision_maker` and `decision_date`. A field that the body
/// leaves out keeps the value of the ADR. With none, the answer is 422
/// `VALIDATION`, and `details.missing` names each missing field. The state, the
/// two fields and `accepted_commit` are one write.
///
/// The caller must be a member of the owner team, or an organization admin.
/// The creator of the ADR gets no right to it. On a decided ADR, this corrects
/// the fields. Each ADR that this one supersedes becomes superseded.
#[utoipa::path(
    post,
    path = "/api/adrs/{short_code}/decide",
    tag = "adrs",
    params(("short_code" = String, Path, description = "ADR short code")),
    request_body = dto::DecideAdrRequest,
    responses(
        (status = 200, description = "The decided ADR", body = dto::Adr),
        (status = 403, description = "The caller is not a member of the owner team", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 422, description = "VALIDATION: no decision_maker, no decision_date, or a bad date. ADR_SUPERSEDED: a different ADR supersedes this one (details.superseded_by)", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn decide_adr(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
    ApiJson(body): ApiJson<dto::DecideAdrRequest>,
) -> Result<Json<dto::Adr>, ApiError> {
    let write = AdrWrite {
        state: Some(AdrState::Decided),
        decision: kairos_db::adrs::DecisionChange {
            maker: body.decision_maker.map(Some),
            date: parse_decision_date(body.decision_date.as_deref())?.map(Some),
        },
        accepted_commit: body.accepted_commit,
    };
    state_route(state, auth, tenant, short_code, write).await
}

/// Take the mark back: a decided ADR is a draft again (KAIROS-A-0095).
///
/// For a mark that was a mistake. The right is that of the mark. The ADR keeps who
/// decided and when. An ADR that this one supersedes gets its state from
/// before. A draft changes nothing.
#[utoipa::path(
    post,
    path = "/api/adrs/{short_code}/reopen",
    tag = "adrs",
    params(("short_code" = String, Path, description = "ADR short code")),
    responses(
        (status = 200, description = "The draft", body = dto::Adr),
        (status = 403, description = "The caller is not a member of the owner team", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 422, description = "ADR_SUPERSEDED: a different ADR supersedes this one (details.superseded_by)", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn reopen_adr(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
) -> Result<Json<dto::Adr>, ApiError> {
    let write = AdrWrite {
        state: Some(AdrState::Draft),
        ..Default::default()
    };
    state_route(state, auth, tenant, short_code, write).await
}

/// Set or correct who decided an ADR and when (KAIROS-T-0894).
///
/// The state does not change. A field that the body leaves out stays, and
/// `null` clears it. A decided or a superseded ADR keeps the two fields: a
/// `null` there is 422 `VALIDATION`. The right is that of the mark.
#[utoipa::path(
    patch,
    path = "/api/adrs/{short_code}/decision",
    tag = "adrs",
    params(("short_code" = String, Path, description = "ADR short code")),
    request_body = dto::SetAdrDecisionRequest,
    responses(
        (status = 200, description = "The ADR", body = dto::Adr),
        (status = 403, description = "The caller is not a member of the owner team", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 422, description = "A bad date, or a decided ADR would lose a field", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn set_adr_decision(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
    ApiJson(body): ApiJson<dto::SetAdrDecisionRequest>,
) -> Result<Json<dto::Adr>, ApiError> {
    let date = match &body.decision_date {
        Some(value) => Some(parse_decision_date(value.as_deref())?),
        None => None,
    };
    let write = AdrWrite {
        state: None,
        decision: kairos_db::adrs::DecisionChange {
            maker: body.decision_maker,
            date,
        },
        accepted_commit: None,
    };
    state_route(state, auth, tenant, short_code, write).await
}

/// Change the owner of an ADR (KAIROS-A-0094): to a team (`team`), or to the
/// organization (`organization: true`). Send exactly one.
///
/// The rule is that of a document (`PATCH /api/documents/{short_code}/owner`).
/// The caller must be a member of the owner team now and of the new owner
/// team. Only an organization admin can give an ADR to the organization, or
/// take one from it.
///
/// `rename: true` also gives the ADR the next code of the new owner.
#[utoipa::path(
    patch,
    path = "/api/adrs/{short_code}/owner",
    tag = "adrs",
    params(("short_code" = String, Path, description = "ADR short code")),
    request_body = dto::SetOwnerRequest,
    responses(
        (status = 200, description = "The ADR, with its owner", body = dto::Adr),
        (status = 403, description = "The caller is not a member of the owner team now, or of the new owner team", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code, or unknown team", body = dto::ErrorEnvelope),
        (status = 422, description = "VALIDATION: no owner, or two owners (details.field is team). RENAME_NOT_NEEDED: a rename with no change of owner, or to the prefix of the code", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn set_adr_owner(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
    ApiJson(body): ApiJson<dto::SetOwnerRequest>,
) -> Result<Json<dto::Adr>, ApiError> {
    let user = auth.user_id;
    let role = tenant.role;
    let updated = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let adr = load(conn, &short_code, Liveness::LiveOnly)?;
            let owner = OwnerInput {
                team: body.team.as_deref(),
                organization: body.organization,
            };
            let change = change_owner(
                conn,
                role,
                user,
                (adr.id, ItemType::Adr),
                owner,
                body.rename,
                REST_WORDING,
            )?;
            let code = change
                .rename
                .map_or(adr.short_code, |rename| rename.new_code);
            let adr = load(conn, &code, Liveness::LiveOnly)?;
            render(conn, adr)
        })
        .await?;
    Ok(Json(updated))
}

/// The `parent` of an ADR create (KAIROS-T-0591): a live strategy,
/// initiative or task, the source of the `supports` edge. A retired code
/// finds its item. Each refusal is a 422 `VALIDATION` with
/// `details.field` = `parent`.
fn supported_item(conn: &mut PgConnection, code: &str) -> Result<super::LiveRef, ApiError> {
    let found = resolve_live_ref(conn, code, "parent")
        .map_err(|e| e.with_details(json!({ "field": "parent" })))?;
    kairos_core::graph::check_link(
        kairos_core::graph::Relationship::Supports,
        found.item_type,
        ItemType::Adr,
    )
    .map_err(|e| ApiError::validation(e.to_string()).with_details(json!({ "field": "parent" })))?;
    Ok(found)
}

/// Update ADR content (KAIROS-A-0004 optimistic concurrency).
///
/// The edit rule applies (COLLIERY-T-0228). The caller created the
/// ADR, is a member of its owner team, or is an organization admin.
#[utoipa::path(
    patch,
    path = "/api/adrs/{short_code}",
    tag = "adrs",
    params(("short_code" = String, Path, description = "ADR short code")),
    request_body = dto::UpdateContentRequest,
    responses(
        (status = 200, description = "Updated (new version)", body = dto::Adr),
        (status = 403, description = "Refused by the edit rule: the caller did not create the ADR, and is not a member of its owner team", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 409, description = "Stale version; details.current carries the current entity", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn update_adr(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
    ApiJson(body): ApiJson<dto::UpdateContentRequest>,
) -> Result<Json<dto::Adr>, ApiError> {
    let user = auth.user_id;
    let role = tenant.role;
    let updated = state
        .blocking
        .run(&tenant.slug, move |conn| {
            atomically(conn, |conn| {
                // KAIROS-T-0635: the rights need no content.
                let (adr_id, _) = crate::api::meta::resolve_family_item(
                    conn,
                    "adrs",
                    &short_code,
                    Liveness::LiveOnly,
                )?;
                require_item_edit(conn, role, user, adr_id, ItemType::Adr)?;
                let update = items::ContentUpdate {
                    new_title: body.title.as_deref(),
                    new_content: &body.content,
                    expected_version: body.version,
                };
                match items::update_item_content(conn, ItemType::Adr, adr_id, update, user) {
                    Ok(_) => {
                        let updated = load(conn, &short_code, Liveness::LiveOnly)?;
                        render(conn, updated)
                    }
                    Err(items::ItemError::VersionConflict {
                        expected_version,
                        current_version,
                        ..
                    }) => {
                        let current = load(conn, &short_code, Liveness::LiveOnly)?;
                        let current = render(conn, current)?;
                        Err(ApiError::conflict(format!(
                            "The request has the version {expected_version}, and the current \
                         version is {current_version}. Get the item again, and make the \
                         edit on the current version."
                        ))
                        .with_details(json!({ "current": current })))
                    }
                    Err(e) => Err(map_item_error(e)),
                }
            })
        })
        .await?;
    Ok(Json(updated))
}

/// Soft-delete an ADR.
///
/// The edit rule applies (COLLIERY-T-0228). The caller created the
/// ADR, is a member of its owner team, or is an organization admin.
#[utoipa::path(
    delete,
    path = "/api/adrs/{short_code}",
    tag = "adrs",
    params(("short_code" = String, Path, description = "ADR short code")),
    responses(
        (status = 200, description = "Soft-deleted; notes the cascade", body = dto::DeleteResponse),
        (status = 403, description = "Refused by the edit rule: the caller did not create the ADR, and is not a member of its owner team", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn delete_adr(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
) -> Result<Json<dto::DeleteResponse>, ApiError> {
    let user = auth.user_id;
    let slug = tenant.slug.clone();
    let role = tenant.role;
    let outcome = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let adr = load(conn, &short_code, Liveness::LiveOnly)?;
            // The edit rule for the ADR, and then for each descendant
            // (COLLIERY-T-0234): `archive_item` does the two.
            let outcome =
                super::cascade::archive_item(conn, &slug, role, user, adr.id, ItemType::Adr)?;
            Ok(super::cascade::delete_response(outcome))
        })
        .await?;
    Ok(Json(outcome))
}
