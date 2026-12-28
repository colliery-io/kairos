//! `/api/documents` (KAIROS-S-0005) — see [`super`] for the shared T-0018
//! handler pattern. Documents do not live on boards and have no transition
//! route. A document has one OWNER: a team, or the organization
//! (KAIROS-A-0094, KAIROS-T-0893).
//!
//! # The owner contract
//!
//! `POST /api/documents` names the owner: `team` (slug or UUID), or
//! `organization: true`. None, or the two, is a 422 `VALIDATION`, and
//! `details.field` is `team`. There is no default owner: the caller names
//! it. A `board` is an unknown field, and the refusal names `team`
//! ([`crate::body::shape_error`]).
//!
//! - The owner gives the right to write the document
//!   ([`require_docs_write`]) and the prefix of its code
//!   ([`items::code_prefix_of_owner`]).
//! - `parent_short_code` (optional) names a live strategy, initiative, or
//!   task: the `supports` edge (parent = source, document = target, S-0004
//!   orientation) is written by the T-0013 graph service, with the link
//!   rule (COLLIERY-T-0228). An unknown parent, or a non-workflow parent,
//!   is 422 `VALIDATION`. The parent gives no authority over the document.
//!
//! That is the CREATE gate. Each later write to the document (content,
//! lifecycle, archive, an `impacts` link) takes the edit rule
//! ([`super::require_item_edit`]): its creator, a member of the owner team,
//! or an org admin.
//!
//! The CHANGE OF THE OWNER is not an edit ([`change_owner`]). As the move
//! of a task, it needs the right on the two sides, and the creator of the
//! document gets no right to it.
//!
//! COLLIERY-T-0227: create + link run in ONE transaction
//! ([`super::atomically`]). They were two, on the reasoning that the parent
//! pre-checks made a link failure after the create unreachable. The checks
//! cannot see a parent that is archived after them, nor a database error,
//! and either one left a document without the edge that the caller asked for.

use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use diesel::pg::PgConnection;
use diesel::prelude::*;
use kairos_client::types as dto;
use kairos_core::short_code::ItemType;
use kairos_db::models::enums::{DocumentLifecycle, RelationshipType};
use kairos_db::models::items::Document;
use kairos_db::models::teams::Team;
use kairos_db::{abac, graph, items, repositories};
use serde_json::json;
use uuid::Uuid;

use super::convert::{IntoDto, attach_impact, attach_impacts};
use super::{
    Liveness, atomically, clamp_pagination, map_graph_error, map_item_error, parse_enum,
    parse_opt_uuid, require_docs_write, require_edge_write, require_item_edit,
};
use crate::app::AppState;
use crate::body::ApiJson;
use crate::error::ApiError;
use crate::input::ApiQuery;
use crate::middleware::auth::AuthContext;
use crate::middleware::tenant::TenantContext;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/documents", get(list_documents).post(create_document))
        .route(
            "/api/documents/{short_code}",
            get(get_document)
                .patch(update_document)
                .delete(delete_document),
        )
        .route(
            "/api/documents/{short_code}/lifecycle",
            axum::routing::patch(set_lifecycle),
        )
        .route(
            "/api/documents/{short_code}/owner",
            axum::routing::patch(set_owner),
        )
}

/// A document as the wire type, with its `impacts` links
/// (COLLIERY-T-0269).
fn render(conn: &mut PgConnection, document: Document) -> Result<dto::Document, ApiError> {
    attach_impact(conn, document.into_dto())
}

/// Set a document's editorial lifecycle (KAIROS-T-0078): a free-transition
/// label — draft | review | published | archived.
///
/// The edit rule applies (COLLIERY-T-0228). The caller created the
/// document, is a member of its owner team, or is an organization admin.
/// The lifecycle is a label and not a column, so this write is an edit and
/// not a move. Not a
/// content edit: no version bump, no history row; activity-logged and
/// announced via the existing `item_updated` thin event.
#[utoipa::path(
    patch,
    path = "/api/documents/{short_code}/lifecycle",
    tag = "documents",
    params(("short_code" = String, Path, description = "Document short code")),
    request_body = dto::SetLifecycleRequest,
    responses(
        (status = 200, description = "Lifecycle updated", body = dto::Document),
        (status = 403, description = "Refused by the edit rule: the caller did not create the document, and is not a member of its owner team", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 422, description = "Bad lifecycle value", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn set_lifecycle(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
    ApiJson(body): ApiJson<dto::SetLifecycleRequest>,
) -> Result<Json<dto::Document>, ApiError> {
    let lifecycle = parse_lifecycle(&body.lifecycle)?;
    let user = auth.user_id;
    let role = tenant.role;
    let (_, updated) = state
        .blocking
        .run(&tenant.slug, move |conn| {
            change_lifecycle(conn, role, user, &short_code, lifecycle)
        })
        .await?;
    Ok(Json(updated))
}

/// The lifecycle of the request, or 422 `VALIDATION` that names the value
/// and lists the four values (KAIROS-A-0018).
pub(crate) fn parse_lifecycle(value: &str) -> Result<DocumentLifecycle, ApiError> {
    parse_enum(value, "lifecycle", DocumentLifecycle::ALL)
}

/// Set the lifecycle of the live document `short_code` (KAIROS-T-0078).
/// The edit rule applies. REST `PATCH .../lifecycle` and the MCP tool
/// `set_lifecycle` call this function (KAIROS-T-0555). The answer is the
/// lifecycle before the call, and the document after it. The same value
/// changes nothing.
pub(crate) fn change_lifecycle(
    conn: &mut PgConnection,
    role: kairos_db::models::OrgRole,
    user: Uuid,
    short_code: &str,
    lifecycle: DocumentLifecycle,
) -> Result<(DocumentLifecycle, dto::Document), ApiError> {
    atomically(conn, |conn| {
        let document = load(conn, short_code, Liveness::LiveOnly)?;
        require_item_edit(conn, role, user, document.id, ItemType::Document)?;
        // The row is locked now: the lifecycle that the answer names.
        let before = load_by_id(conn, document.id)?.lifecycle;
        let updated = items::set_document_lifecycle(conn, document.id, lifecycle, user)
            .map_err(map_item_error)?;
        Ok((before, render(conn, updated)?))
    })
}

/// Load the live document with this short code, or 404.
fn load(
    conn: &mut PgConnection,
    short_code: &str,
    liveness: Liveness,
) -> Result<Document, ApiError> {
    use kairos_db::schema::documents::dsl;
    let mut query = dsl::documents
        .filter(dsl::short_code.eq(short_code))
        .into_boxed();
    if liveness == Liveness::LiveOnly {
        query = query.filter(dsl::deleted_at.is_null());
    }
    let found = query
        .select(Document::as_select())
        .first(conn)
        .optional()
        .map_err(ApiError::internal)?;
    // COLLIERY-T-3100: a read follows a retired code; a write is refused.
    super::found_or_follow_retired(conn, found, "document", short_code, liveness, load)
}

/// List documents (open tenant-wide, S-0005 list envelope).
///
/// `?include_deleted=true` widens the listing to archived work, each row
/// marked with `archived_at` (KAIROS-A-0020 rule 2). Default false: rule 3
/// is that a listing nobody asked hides put-away work. Note this is the
/// `deleted_at` sense of archived, not the editorial `lifecycle` value of
/// the same name (KAIROS-T-0078) — a published document can be
/// editorially archived and perfectly live.
///
/// `?repository=` keeps the documents that impact that repository
/// (COLLIERY-T-0269). The value is the slug or the id of a live
/// repository. An unknown repository is a 422 `VALIDATION`.
#[utoipa::path(
    get,
    path = "/api/documents",
    tag = "documents",
    params(dto::ImpactListQuery),
    responses(
        (status = 200, description = "Page of documents", body = dto::ListEnvelope<dto::Document>),
        (status = 401, description = "Missing/invalid token", body = dto::ErrorEnvelope),
        (status = 422, description = "Unknown repository", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn list_documents(
    State(state): State<AppState>,
    Extension(tenant): Extension<TenantContext>,
    ApiQuery(query): ApiQuery<dto::ImpactListQuery>,
) -> Result<Json<dto::ListEnvelope<dto::Document>>, ApiError> {
    let (limit, offset, liveness) = clamp_impact_list(&query);
    let envelope = state
        .blocking
        .run(&tenant.slug, move |conn| {
            use kairos_db::schema::documents::dsl;
            let impacting = impacting_ids(conn, query.repository.as_deref())?;
            // ONE predicate, applied to both the count and the page
            // (KAIROS-T-0159): the two can never disagree.
            let visible = || {
                let mut query = dsl::documents.into_boxed();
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
            let rows: Vec<Document> = visible()
                .order(dsl::short_code.asc())
                .limit(limit)
                .offset(offset)
                .select(Document::as_select())
                .load(conn)
                .map_err(ApiError::internal)?;
            let mut items: Vec<dto::Document> = rows.into_iter().map(IntoDto::into_dto).collect();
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

/// Clamp the query of the list of documents, or of ADRs, to `(limit,
/// offset, liveness)`: [`super::clamp_list`] for [`dto::ImpactListQuery`]
/// (COLLIERY-T-0269).
pub(crate) fn clamp_impact_list(query: &dto::ImpactListQuery) -> (i64, i64, Liveness) {
    let (limit, offset) = clamp_pagination(&dto::Pagination {
        limit: query.limit,
        offset: query.offset,
    });
    let liveness = if query.include_deleted {
        Liveness::IncludeArchived
    } else {
        Liveness::LiveOnly
    };
    (limit, offset, liveness)
}

/// The ids of the items that impact the repository of a `?repository=`
/// filter (COLLIERY-T-0269). `None` = the request has no filter. The
/// repository must be live: 422 `VALIDATION` names the one that is not,
/// as the filter of the items of a board does.
pub(crate) fn impacting_ids(
    conn: &mut PgConnection,
    repository: Option<&str>,
) -> Result<Option<Vec<Uuid>>, ApiError> {
    let Some(reference) = repository else {
        return Ok(None);
    };
    let repository =
        repositories::resolve(conn, reference).map_err(super::tasks::map_repository_error)?;
    kairos_db::impacts::item_ids_of_repository(conn, repository.id)
        .map(Some)
        .map_err(ApiError::internal)
}

/// Get one document by short code (open tenant-wide).
#[utoipa::path(
    get,
    path = "/api/documents/{short_code}",
    tag = "documents",
    params(("short_code" = String, Path, description = "Document short code")),
    responses(
        (status = 200, description = "The document", body = dto::Document),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn get_document(
    State(state): State<AppState>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
) -> Result<Json<dto::Document>, ApiError> {
    let document = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let document = load(conn, &short_code, Liveness::IncludeArchived)?;
            let id = document.id;
            let mut document = render(conn, document)?;
            document.notes = crate::api::item_notes(conn, &document.id)?;
            // KAIROS-T-0731: the mark of the typed sections.
            document.section_check = section_check(conn, id)?;
            Ok(document)
        })
        .await?;
    Ok(Json(document))
}

/// The stored check of the typed sections of a document, as its DTO
/// (KAIROS-T-0731). `None` when the document has no check.
fn section_check(
    conn: &mut PgConnection,
    document_id: Uuid,
) -> Result<Option<kairos_client::types::SectionCheck>, ApiError> {
    Ok(kairos_db::section_checks::of_document(conn, document_id)
        .map_err(ApiError::internal)?
        .map(super::convert::section_check_dto))
}

/// The names that a surface gives to the inputs of a document create, for
/// the text of a refusal (COLLIERY-T-0269). REST and the MCP tool
/// `create_item` call one function ([`create`]), and each refusal names
/// the field as the caller sent it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CreateWording {
    /// `request` or `call`.
    pub request: &'static str,
    /// The key of `details` that names an input in a refusal: `field`, for
    /// a body and for a tool (KAIROS-T-0561).
    pub details_key: &'static str,
    /// The name of the input of the owner team.
    pub team: &'static str,
    /// How to name the organization as the owner.
    pub organization: &'static str,
    /// The name of the parent input.
    pub parent: &'static str,
}

/// The type of an item with an owner, in a refusal: `A document` or `An ADR`.
fn an_owned(item_type: ItemType) -> &'static str {
    match item_type {
        ItemType::Adr => "An ADR",
        _ => "A document",
    }
}

/// The wording of `POST /api/documents`.
pub(crate) const REST_WORDING: CreateWording = CreateWording {
    request: "request",
    details_key: "field",
    team: "team",
    organization: "organization: true",
    parent: "parent_short_code",
};

/// A check that [`create`] runs after its create gate and before the first
/// write (KAIROS-T-0730: the typed sections of an MCP create).
pub(crate) type BeforeWrite<'a> = &'a dyn Fn(&mut PgConnection) -> Result<(), ApiError>;

/// The owner of a document or an ADR as a request names it: `team` by slug or UUID,
/// and `organization`. Exactly one is an owner; [`Owner::resolve`] refuses
/// the rest, so that each surface gives the same refusal.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct OwnerInput<'a> {
    pub team: Option<&'a str>,
    pub organization: bool,
}

/// The owner of a document or an ADR (KAIROS-A-0094): a live team, or the
/// organization (`None`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Owner(pub Option<Team>);

impl Owner {
    /// The owner that `input` names. A caller learns from one refusal what
    /// to send: the two forms, in the words of its surface.
    pub(crate) fn resolve(
        conn: &mut PgConnection,
        item_type: ItemType,
        input: OwnerInput<'_>,
        wording: CreateWording,
    ) -> Result<Self, ApiError> {
        let CreateWording {
            request,
            team: team_field,
            organization,
            ..
        } = wording;
        let team = input.team.map(str::trim).filter(|team| !team.is_empty());
        let refused = |fault: &str| {
            ApiError::validation(format!(
                "The {request} {fault}. {} has one owner: a team or the \
                 organization. Send {team_field}, the slug or the id of the owner team. For \
                 the organization, send {organization} (only an organization admin can).",
                an_owned(item_type)
            ))
            .with_details(json!({ "field": field_name(team_field) }))
        };
        match (team, input.organization) {
            (None, false) => Err(refused("names no owner")),
            (Some(_), true) => Err(refused("names two owners")),
            (None, true) => Ok(Owner(None)),
            (Some(reference), false) => crate::references::team(conn, reference)?
                .map(|team| Owner(Some(team)))
                .ok_or_else(|| {
                    ApiError::not_found(format!(
                        "No live team has the slug or the id {reference:?}."
                    ))
                    .with_details(json!({ "field": field_name(team_field) }))
                }),
        }
    }

    /// The owner with this `team_id`, for a document that exists. The team
    /// can be deleted.
    fn of_id(conn: &mut PgConnection, team_id: Option<Uuid>) -> Result<Self, ApiError> {
        use kairos_db::schema::teams::dsl;
        let Some(team_id) = team_id else {
            return Ok(Owner(None));
        };
        dsl::teams
            .filter(dsl::id.eq(team_id))
            .select(Team::as_select())
            .first(conn)
            .map(|team| Owner(Some(team)))
            .map_err(ApiError::internal)
    }

    /// `documents.team_id` of this owner.
    pub fn team_id(&self) -> Option<Uuid> {
        self.0.as_ref().map(|team| team.id)
    }

    /// The owner for a text: `team web`, or `the organization`.
    pub fn words(&self) -> String {
        match &self.0 {
            Some(team) => format!("team {}", team.slug),
            None => "the organization".to_string(),
        }
    }
}

/// The name of an input without the marks of its surface, for
/// `details.field`.
fn field_name(field: &str) -> &str {
    field.trim_matches('`')
}

/// The inputs of a document create, from each surface.
#[derive(Clone, Copy)]
pub(crate) struct NewDocument<'a> {
    pub title: &'a str,
    pub content: Option<&'a str>,
    pub template_id: Option<Uuid>,
    /// The owner. Required: [`create`] gives the refusal of each surface.
    pub owner: OwnerInput<'a>,
    /// The short code of the item that the document supports.
    pub parent: Option<&'a str>,
    /// A check of the surface, after the gate. `None`: no check.
    pub before_write: Option<BeforeWrite<'a>>,
}

/// What [`create`] made.
pub(crate) struct CreatedDocument {
    pub document: Document,
    pub owner: Owner,
    /// The current short code of the item that the document supports, if
    /// one.
    pub parent: Option<String>,
    /// `OLD is now NEW.` when the parent came in with a retired code
    /// (KAIROS-T-0560).
    pub parent_renamed: Option<String>,
}

/// Create a document as `user`: the ONE implementation of
/// `POST /api/documents` and of the MCP tool `create_item` for a document
/// (COLLIERY-T-0269). The rule and the refusals are here, so the two
/// surfaces cannot disagree. See the module docs for the owner contract.
///
/// The caller runs this in ONE transaction ([`atomically`],
/// COLLIERY-T-0227): the document and its edge, or neither. Each check
/// that can refuse the request runs before the first write.
pub(crate) fn create(
    conn: &mut PgConnection,
    role: kairos_db::models::OrgRole,
    user: Uuid,
    input: NewDocument<'_>,
    wording: CreateWording,
) -> Result<CreatedDocument, ApiError> {
    let parent_field = wording.parent;
    // Each surface sends `field` (KAIROS-T-0561).
    debug_assert_eq!(wording.details_key, "field");
    let owner = Owner::resolve(conn, ItemType::Document, input.owner, wording)?;
    let parent = input
        .parent
        .map(|parent_code| {
            // KAIROS-T-0560: a retired code follows to its item.
            let parent = super::resolve_live_ref(conn, parent_code, parent_field)?;
            let (parent_id, parent_type) = parent.typed();
            let parent_code = parent.code.as_str();
            if !matches!(
                parent_type,
                ItemType::Strategy | ItemType::Initiative | ItemType::Task
            ) {
                return Err(ApiError::validation(format!(
                    "The item {parent_code:?} of {parent_field} has the type {parent_type}. \
                     The parent of a document is a strategy, an initiative, or a task."
                ))
                .with_details(json!({ "field": parent_field })));
            }
            Ok((parent, parent_id, parent_type))
        })
        .transpose()?;

    // THE CREATE GATE: the right to write the documents of the owner.
    let scope_board =
        abac::scope_board_of_owner(conn, owner.team_id()).map_err(super::map_abac_error)?;
    require_docs_write(conn, role, user, owner.team_id(), scope_board)?;
    if let Some(check) = input.before_write {
        check(conn)?;
    }

    let created = items::create_document(
        conn,
        items::CreateDocument {
            team_id: owner.team_id(),
            title: input.title,
            content: input.content,
            template_id: input.template_id,
        },
        user,
    )
    .map_err(map_item_error)?;
    if let Some((_, parent_id, parent_type)) = parent {
        // The gate above was about the owner and not about the parent. WHO
        // may write the edge is the link rule (COLLIERY-T-0228), as for an
        // ADR with a parent: the caller created the document, so the caller
        // can link it.
        require_edge_write(
            conn,
            role,
            user,
            RelationshipType::Supports.as_str(),
            (parent_id, parent_type),
            (created.id, ItemType::Document),
        )?;
        graph::link_items(
            conn,
            parent_id,
            created.id,
            RelationshipType::Supports,
            user,
        )
        .map_err(map_graph_error)?;
    }
    Ok(CreatedDocument {
        document: created,
        owner,
        parent_renamed: parent.as_ref().and_then(|(p, ..)| p.renamed()),
        parent: parent.map(|(p, ..)| p.code),
    })
}

/// Create a document. It needs one owner (KAIROS-A-0094, see the module
/// docs): `team`, or `organization: true`. The code of the document gets the
/// prefix of the delivery board of the team. For the organization, it gets
/// the prefix of the organization.
///
/// The caller must be a member of the owner team, or an organization admin.
/// For the organization, only an admin can. With
/// `parent_short_code`, the document also supports that item. With
/// `template_id`, the template's content and metadata defaults are stamped
/// (KAIROS-A-0003).
#[utoipa::path(
    post,
    path = "/api/documents",
    tag = "documents",
    params(("Idempotency-Key" = Option<String>, Header, description = crate::api::idempotency::HEADER_DOC)),
    request_body = dto::CreateDocumentRequest,
    responses(
        (status = 201, description = "Created. With parent_short_code, the supports edge is written", body = dto::Document),
        (status = 403, description = "The caller is not a member of the owner team, or not an organization admin for a document of the organization", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown team", body = dto::ErrorEnvelope),
        (status = 409, description = "REQUEST_KEY_REUSED: the Idempotency-Key was used for a different request. DICTIONARY_EXISTS: the template is dictionary, and the organization has a live dictionary already (details.existing names it)", body = dto::ErrorEnvelope),
        (status = 422, description = "No owner or two owners (details.field is team), a board, unknown parent, non-workflow parent, or unknown template. DICTIONARY_OF_TEAM: the template is dictionary, and the owner is a team", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn create_document(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    idempotency: crate::api::idempotency::IdempotencyKey,
    ApiJson(body): ApiJson<dto::CreateDocumentRequest>,
) -> Result<crate::api::idempotency::Answer<dto::Document>, ApiError> {
    let keyed = idempotency.bind(&body)?;
    let template_id = parse_opt_uuid(body.template_id.as_deref(), "template_id")?;
    let user = auth.user_id;
    let role = tenant.role;
    let created = state
        .blocking
        .run(&tenant.slug, move |conn| {
            crate::api::idempotency::run(conn, keyed, StatusCode::CREATED, |conn| {
                // KAIROS-T-0794 (KAIROS-A-0088): content on a create is refused.
                if body
                    .content
                    .as_deref()
                    .is_some_and(|c| !c.trim().is_empty())
                {
                    return Err(crate::claims::content_on_create_refused(false));
                }
                // COLLIERY-T-0227: the document and its edge, or neither.
                let created = atomically(conn, |conn| {
                    create(
                        conn,
                        role,
                        user,
                        NewDocument {
                            title: &body.title,
                            content: body.content.as_deref(),
                            template_id,
                            owner: OwnerInput {
                                team: body.team.as_deref(),
                                organization: body.organization,
                            },
                            parent: body.parent_short_code.as_deref(),
                            before_write: None,
                        },
                        REST_WORDING,
                    )
                })?;
                render(conn, created.document)
            })
        })
        .await?;
    Ok(created)
}

/// What [`change_owner`] did.
pub(crate) struct OwnerChange {
    /// The owner before the call.
    pub from: Owner,
    /// The owner after the call.
    pub to: Owner,
    /// The call changed the item. `false` = the item had that owner already,
    /// and the call wrote nothing.
    pub changed: bool,
    /// The rename of a call with `rename` (COLLIERY-T-3101).
    pub rename: Option<kairos_db::code_rename::CodeRename>,
}

/// THE CHANGE OF THE OWNER of a document or an ADR (KAIROS-T-0893,
/// KAIROS-T-0894, KAIROS-A-0094). The ONE implementation of
/// `PATCH /api/documents/{short_code}/owner`, `PATCH /api/adrs/{short_code}/owner`
/// and the MCP tool `move_item` for the two. Each has one owner at all times:
/// a request that names none is refused ([`Owner::resolve`]).
///
/// WHO. The change is a MOVE and not an edit, and the rule is that of the
/// move of a task: the principal needs the right to write the items of
/// the owner NOW and of the NEW owner ([`require_docs_write`]). The creator
/// of the item gets no right here: creation does not grant movement
/// ([`super::require_item_edit`]). The refusal is 403 `FORBIDDEN`.
///
/// WHY the two. With only the owner NOW, a member of one team could give an
/// item to a team that did not ask for it. With only the owner AFTER, a
/// member of one team could take each document and ADR of the tenant.
///
/// The owner that the item has already is a success that writes
/// nothing. The rule WHO is asked first for that call too.
///
/// With `rename` (COLLIERY-T-3101), the item also gets the next code of
/// its new owner, in the same transaction
/// ([`kairos_db::code_rename::rename_item`]). A rename needs a new owner: a
/// call with the owner that the item has already is refused before
/// anything changes.
pub(crate) fn change_owner(
    conn: &mut PgConnection,
    role: kairos_db::models::OrgRole,
    user: Uuid,
    (item_id, item_type): (Uuid, ItemType),
    owner: OwnerInput<'_>,
    rename: bool,
    wording: CreateWording,
) -> Result<OwnerChange, ApiError> {
    atomically(conn, |conn| {
        let to = Owner::resolve(conn, item_type, owner, wording)?;
        // The lock comes before the read of the owner: a change of owner at
        // the same time ends first, and this one is checked on its result.
        items::lock_owned_row(conn, item_type, item_id).map_err(ApiError::internal)?;
        let (code, team_id) = owned_row(conn, item_id, item_type)?;
        let from = Owner::of_id(conn, team_id)?;

        // WHO: the owner now, and the new owner when it is a different one.
        require_owner_change(conn, role, user, &code, &from, "the owner now")?;
        if to.team_id() != from.team_id() {
            require_owner_change(conn, role, user, &code, &to, "the new owner")?;
        }

        let changed = match item_type {
            ItemType::Adr => {
                kairos_db::adrs::set_adr_owner(conn, item_id, to.team_id(), user)
                    .map_err(map_item_error)?
                    .changed
            }
            _ => {
                items::set_document_owner(conn, item_id, to.team_id(), user)
                    .map_err(map_item_error)?
                    .changed
            }
        };
        let mut renamed = None;
        if rename {
            if !changed {
                return Err(ApiError::unprocessable(
                    "RENAME_NOT_NEEDED",
                    format!(
                        "The owner of {code} does not change. A rename happens only on a change \
                         to a different owner."
                    ),
                )
                .with_details(json!({ "field": "rename" })));
            }
            let prefix = items::code_prefix_of_owner(conn, to.team_id()).map_err(map_item_error)?;
            renamed = Some(
                kairos_db::code_rename::rename_item(
                    conn,
                    item_type,
                    item_id,
                    &prefix,
                    user,
                    &format!("The {item_type} moved to {}.", to.words()),
                )
                .map_err(crate::api::map_rename_error)?,
            );
        }
        Ok(OwnerChange {
            from,
            to,
            changed,
            rename: renamed,
        })
    })
}

/// The code and the owner team of a live document or ADR.
fn owned_row(
    conn: &mut PgConnection,
    item_id: Uuid,
    item_type: ItemType,
) -> Result<(String, Option<Uuid>), ApiError> {
    use kairos_db::schema::{adrs, documents};
    macro_rules! row {
        ($table:ident) => {
            $table::table
                .filter($table::id.eq(item_id))
                .filter($table::deleted_at.is_null())
                .select(($table::short_code, $table::team_id))
                .first(conn)
                .optional()
        };
    }
    let row: Option<(String, Option<Uuid>)> = match item_type {
        ItemType::Adr => row!(adrs),
        _ => row!(documents),
    }
    .map_err(ApiError::internal)?;
    row.ok_or_else(|| {
        ApiError::not_found(format!("The {item_type} {item_id} does not exist."))
            .with_details(json!({ "field": "short_code" }))
    })
}

/// The rule WHO of [`change_owner`] for one owner. `side` says which one.
fn require_owner_change(
    conn: &mut PgConnection,
    role: kairos_db::models::OrgRole,
    user: Uuid,
    code: &str,
    owner: &Owner,
    side: &str,
) -> Result<(), ApiError> {
    let scope_board =
        abac::scope_board_of_owner(conn, owner.team_id()).map_err(super::map_abac_error)?;
    let refusal = match require_docs_write(conn, role, user, owner.team_id(), scope_board) {
        Ok(()) => return Ok(()),
        Err(refusal) => refusal,
    };
    if refusal.code != "FORBIDDEN" {
        return Err(refusal);
    }
    let missing = match &owner.0 {
        Some(team) => format!("You are not a member of the team {:?}, {side}.", team.slug),
        None => {
            format!("The organization is {side}, and only an admin writes its documents and ADRs.")
        }
    };
    Err(ApiError::forbidden(format!(
        "To change the owner of {code}, you must be a member of the owner team now and of \
         the new owner team. {missing} The creator of an item gets no right to change its \
         owner. An organization admin can change it."
    ))
    .with_details(refusal.details))
}

/// The live document with this id.
fn load_by_id(conn: &mut PgConnection, id: Uuid) -> Result<Document, ApiError> {
    use kairos_db::schema::documents::dsl;
    dsl::documents
        .filter(dsl::id.eq(id))
        .filter(dsl::deleted_at.is_null())
        .select(Document::as_select())
        .first(conn)
        .optional()
        .map_err(ApiError::internal)?
        .ok_or_else(|| {
            ApiError::not_found(format!("The document {id} does not exist."))
                .with_details(json!({ "field": "short_code" }))
        })
}

/// Change the owner of a document (KAIROS-A-0094): to a team (`team`), or to
/// the organization (`organization: true`). Send exactly one.
///
/// This is a move and not an edit. The caller must be a member of the owner
/// team now and of the new owner team. An organization admin can make each
/// change. Only an admin can give a document to the organization, or take
/// one from it. The creator of the document gets no right to change its
/// owner.
///
/// The owner that the document has changes nothing: the response is 200,
/// and the server writes nothing. Not a content edit: no version bump and
/// no history row. The activity log gets one entry with the action
/// `update`.
///
/// `rename: true` (COLLIERY-T-3101) also gives the document the next code
/// of the new owner. Kairos retires the old code. The references to the old
/// code in the text of the items change one time. The server refuses a
/// rename (422 `RENAME_NOT_NEEDED`) when the owner does not change. It also
/// refuses it when the code has the prefix of the new owner.
#[utoipa::path(
    patch,
    path = "/api/documents/{short_code}/owner",
    tag = "documents",
    params(("short_code" = String, Path, description = "Document short code")),
    request_body = dto::SetOwnerRequest,
    responses(
        (status = 200, description = "The document, with its owner", body = dto::Document),
        (status = 403, description = "The caller is not a member of the owner team now, or of the new owner team", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code, or unknown team", body = dto::ErrorEnvelope),
        (status = 409, description = "DICTIONARY_EXISTS: the document is a dictionary, and the organization has a live dictionary already (details.existing names it)", body = dto::ErrorEnvelope),
        (status = 422, description = "VALIDATION: no owner, or two owners (details.field is team). RENAME_NOT_NEEDED: a rename with no change of owner, or to the prefix of the code. DICTIONARY_OF_TEAM: the document is a dictionary, and the new owner is a team", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn set_owner(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
    ApiJson(body): ApiJson<dto::SetOwnerRequest>,
) -> Result<Json<dto::Document>, ApiError> {
    let user = auth.user_id;
    let role = tenant.role;
    let updated = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let document = load(conn, &short_code, Liveness::LiveOnly)?;
            let owner = OwnerInput {
                team: body.team.as_deref(),
                organization: body.organization,
            };
            change_owner(
                conn,
                role,
                user,
                (document.id, ItemType::Document),
                owner,
                body.rename,
                REST_WORDING,
            )?;
            let document = load_by_id(conn, document.id)?;
            render(conn, document)
        })
        .await?;
    Ok(Json(updated))
}

/// Update document content (KAIROS-A-0004 optimistic concurrency).
///
/// The edit rule applies (COLLIERY-T-0228). The caller created the
/// document, is a member of its owner team, or is an organization admin.
#[utoipa::path(
    patch,
    path = "/api/documents/{short_code}",
    tag = "documents",
    params(("short_code" = String, Path, description = "Document short code")),
    request_body = dto::UpdateContentRequest,
    responses(
        (status = 200, description = "Updated (new version)", body = dto::Document),
        (status = 403, description = "Refused by the edit rule: the caller did not create the document, and is not a member of its owner team", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 409, description = "Stale version; details.current carries the current entity", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn update_document(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
    ApiJson(body): ApiJson<dto::UpdateContentRequest>,
) -> Result<Json<dto::Document>, ApiError> {
    let user = auth.user_id;
    let role = tenant.role;
    let updated = state
        .blocking
        .run(&tenant.slug, move |conn| {
            atomically(conn, |conn| {
                // KAIROS-T-0635: the rights need no content.
                let (document_id, _) = crate::api::meta::resolve_family_item(
                    conn,
                    "documents",
                    &short_code,
                    Liveness::LiveOnly,
                )?;
                require_item_edit(conn, role, user, document_id, ItemType::Document)?;
                let update = items::ContentUpdate {
                    new_title: body.title.as_deref(),
                    new_content: &body.content,
                    expected_version: body.version,
                };
                match items::update_item_content(
                    conn,
                    ItemType::Document,
                    document_id,
                    update,
                    user,
                ) {
                    Ok(_) => {
                        let updated = load(conn, &short_code, Liveness::LiveOnly)?;
                        let mut updated = render(conn, updated)?;
                        // KAIROS-T-0731: the write wrote the check; the page
                        // shows the new mark (or none) at once.
                        updated.section_check = section_check(conn, document_id)?;
                        Ok(updated)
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

/// Soft-delete a document.
///
/// The edit rule applies (COLLIERY-T-0228). The caller created the
/// document, is a member of its owner team, or is an organization admin.
/// The archive removes no `impacts` link, and the restore needs no
/// repair (COLLIERY-T-0269).
#[utoipa::path(
    delete,
    path = "/api/documents/{short_code}",
    tag = "documents",
    params(("short_code" = String, Path, description = "Document short code")),
    responses(
        (status = 200, description = "Soft-deleted; notes the cascade", body = dto::DeleteResponse),
        (status = 403, description = "Refused by the edit rule: the caller did not create the document, and is not a member of its owner team", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn delete_document(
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
            let document = load(conn, &short_code, Liveness::LiveOnly)?;
            // The edit rule for the document, and then for each descendant
            // (COLLIERY-T-0234): `archive_item` does the two.
            let outcome = super::cascade::archive_item(
                conn,
                &slug,
                role,
                user,
                document.id,
                ItemType::Document,
            )?;
            Ok(super::cascade::delete_response(outcome))
        })
        .await?;
    Ok(Json(outcome))
}
