//! `/api/documents` (KAIROS-S-0005) — see [`super`] for the shared T-0018
//! handler pattern. Documents do not live on boards and have no transition
//! route. A document has an OWNER, which is a board (COLLIERY-T-0269). Each
//! document has one (COLLIERY-T-3109), and its code has the prefix of that
//! board (COLLIERY-T-3099).
//!
//! # The owner contract (COLLIERY-T-0269, COLLIERY-T-3109)
//!
//! `POST /api/documents` needs `board`. With no board the request is
//! refused: 422 `VALIDATION`, and `details.field` is `board`. There is no
//! default board: Dylan decided on 2026-10-03 that the caller names it.
//! Until COLLIERY-T-3109 a `parent_short_code` alone was sufficient, and the
//! document then took the board of the parent as its owner and the prefix
//! of the tenant for its code.
//!
//! - `board` names a live board of each level. The document names that
//!   board as its owner, and `manage_documents` is checked against it. The
//!   document is not a card of the board: it has no column.
//! - `parent_short_code` (optional) names a live strategy, initiative, or
//!   task: the `supports` edge (parent = source, document = target, S-0004
//!   orientation) is written by the T-0013 graph service, with the link
//!   rule (COLLIERY-T-0228). An unknown parent, or a non-workflow parent,
//!   is 422 `VALIDATION`. The parent gives no authority over the document.
//!
//! That is the CREATE gate, and COLLIERY-T-0228 did not change it. Each
//! later write to the document (content, lifecycle, archive, an `impacts`
//! link) takes the edit rule ([`super::require_item_edit`]): its creator,
//! or `manage_documents` on the authorization board, or an org admin.
//!
//! The CHANGE OF THE OWNER is not an edit ([`change_board`]). As the move
//! of a task, it needs the capability on the two boards, and the creator
//! of the document gets no right to it.
//!
//! COLLIERY-T-0227: create + link run in ONE transaction
//! ([`super::atomically`]). They were two, on the reasoning that the parent
//! pre-checks made a link failure after the create unreachable. The checks
//! cannot see a parent that is archived after them, nor a database error,
//! and either one left a document with no parent: no board authorizes it,
//! so only an org admin could remove it.

use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use diesel::pg::PgConnection;
use diesel::prelude::*;
use kairos_client::types as dto;
use kairos_core::short_code::ItemType;
use kairos_db::models::boards::Board;
use kairos_db::models::enums::{DocumentLifecycle, RelationshipType};
use kairos_db::models::items::Document;
use kairos_db::{graph, items, repositories};
use serde_json::json;
use uuid::Uuid;

use super::convert::{IntoDto, attach_impact, attach_impacts};
use super::{
    Liveness, atomically, clamp_pagination, map_graph_error, map_item_error, parse_enum,
    parse_opt_uuid, require_capability, require_edge_write, require_item_edit,
};
use crate::app::AppState;
use crate::body::ApiJson;
use crate::error::ApiError;
use crate::input::ApiQuery;
use crate::middleware::auth::AuthContext;
use crate::middleware::tenant::TenantContext;

/// The A-0006 manage capability for this family.
const MANAGE: &str = "manage_documents";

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
            "/api/documents/{short_code}/board",
            axum::routing::patch(set_board),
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
/// document, holds `manage_documents` on the board of the document, or is an organization admin.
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
        (status = 403, description = "Refused by the edit rule: the caller did not create the item and lacks the capability", body = dto::ErrorEnvelope),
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
    let document = load(conn, short_code, Liveness::LiveOnly)?;
    require_item_edit(conn, role, user, document.id, ItemType::Document)?;
    let before = document.lifecycle;
    let updated = items::set_document_lifecycle(conn, document.id, lifecycle, user)
        .map_err(map_item_error)?;
    Ok((before, render(conn, updated)?))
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
    /// The name of the board input.
    pub board: &'static str,
    /// The name of the parent input.
    pub parent: &'static str,
}

/// The wording of `POST /api/documents`.
pub(crate) const REST_WORDING: CreateWording = CreateWording {
    request: "request",
    details_key: "field",
    board: "board",
    parent: "parent_short_code",
};

/// A check that [`create`] runs after its create gate and before the first
/// write, with the id of the owner board (KAIROS-T-0730: the typed sections
/// of an MCP create).
pub(crate) type BeforeWrite<'a> = &'a dyn Fn(&mut PgConnection, Uuid) -> Result<(), ApiError>;

/// The inputs of a document create, from each surface.
#[derive(Clone, Copy)]
pub(crate) struct NewDocument<'a> {
    pub title: &'a str,
    pub content: Option<&'a str>,
    pub template_id: Option<Uuid>,
    /// The owner board, by slug or UUID. Required (COLLIERY-T-3109): the
    /// type is an `Option` so that [`create`] gives the refusal of each
    /// surface.
    pub board: Option<&'a str>,
    /// The short code of the item that the document supports.
    pub parent: Option<&'a str>,
    /// A check of the surface, after the gate. `None`: no check.
    pub before_write: Option<BeforeWrite<'a>>,
}

/// What [`create`] made.
pub(crate) struct CreatedDocument {
    pub document: Document,
    /// The owner board of the document.
    pub board: Board,
    /// The current short code of the item that the document supports, if
    /// one.
    pub parent: Option<String>,
    /// `OLD is now NEW.` when the parent came in with a retired code
    /// (KAIROS-T-0560).
    pub parent_renamed: Option<String>,
}

/// A live board by slug or UUID, or the 404 of [`super::board_id_by_ref`].
fn board_by_ref(conn: &mut PgConnection, reference: &str) -> Result<Board, ApiError> {
    let id = super::board_id_by_ref(conn, reference)?;
    board_by_id(conn, id)
}

/// A board by id, deleted or not.
fn board_by_id(conn: &mut PgConnection, id: Uuid) -> Result<Board, ApiError> {
    use kairos_db::schema::boards::dsl;
    dsl::boards
        .filter(dsl::id.eq(id))
        .select(Board::as_select())
        .first(conn)
        .map_err(ApiError::internal)
}

/// `manage_documents` on the board that a document names, or will name
/// (COLLIERY-T-0269). An org admin passes. The refusal is the 403 of
/// [`require_capability`], with the same `details`, and a text that names
/// the board by its slug and says what the board is to the document.
fn require_manage_on_owner(
    conn: &mut PgConnection,
    slug: &str,
    user: Uuid,
    board: &Board,
    role: &str,
) -> Result<(), ApiError> {
    let refusal = match require_capability(conn, slug, Some(board.id), user, MANAGE) {
        Ok(()) => return Ok(()),
        Err(refusal) => refusal,
    };
    if refusal.code != "FORBIDDEN" {
        return Err(refusal);
    }
    Err(ApiError::forbidden(format!(
        "This action requires the capability {MANAGE:?} on the board {:?}, {role}. You do \
         not have that capability on that board. An organization admin has each \
         capability.",
        board.slug
    ))
    .with_details(refusal.details))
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
    slug: &str,
    role: kairos_db::models::OrgRole,
    user: Uuid,
    input: NewDocument<'_>,
    wording: CreateWording,
) -> Result<CreatedDocument, ApiError> {
    let CreateWording {
        request,
        details_key,
        board: board_field,
        parent: parent_field,
    } = wording;
    // Each surface sends `field` (KAIROS-T-0561).
    debug_assert_eq!(details_key, "field");
    let Some(board) = input.board.map(str::trim).filter(|board| !board.is_empty()) else {
        return Err(ApiError::validation(format!(
            "The {request} has no {board_field}. Each document must have an owner board. \
             Send {board_field}: the slug or the id of the board that owns the document. \
             The code of the document gets the prefix of that board."
        ))
        .with_details(json!({ "field": "board" })));
    };
    let board = board_by_ref(conn, board)?;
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

    // THE CREATE GATE. The owner board of the document is the gate.
    require_manage_on_owner(
        conn,
        slug,
        user,
        &board,
        "which the document names as its owner",
    )?;
    if let Some(check) = input.before_write {
        check(conn, board.id)?;
    }

    let created = items::create_document(
        conn,
        items::CreateDocument {
            board_id: board.id,
            title: input.title,
            content: input.content,
            template_id: input.template_id,
        },
        user,
    )
    .map_err(map_item_error)?;
    if let Some((_, parent_id, parent_type)) = parent {
        // The gate above was about the board and not about the parent. WHO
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
        board,
        parent_renamed: parent.as_ref().and_then(|(p, ..)| p.renamed()),
        parent: parent.map(|(p, ..)| p.code),
    })
}

/// Create a document. It needs `board`: the board that owns the document
/// (COLLIERY-T-3109, see the module docs). The code of the document gets
/// the prefix of that board.
///
/// The caller needs `manage_documents` on that board. With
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
        (status = 403, description = "Missing manage_documents on the board that the document names", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown board", body = dto::ErrorEnvelope),
        (status = 409, description = "REQUEST_KEY_REUSED: the Idempotency-Key was used for a different request. DICTIONARY_EXISTS: the template is dictionary, and the board strategy owns a live dictionary already (details.existing names it)", body = dto::ErrorEnvelope),
        (status = 422, description = "No board (details.field is board), unknown parent, non-workflow parent, or unknown template. DICTIONARY_NOT_ON_STRATEGY: the template is dictionary, and the board is not the board strategy (KAIROS-A-0079)", body = dto::ErrorEnvelope),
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
    let slug = tenant.slug.clone();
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
                        &slug,
                        role,
                        user,
                        NewDocument {
                            title: &body.title,
                            content: body.content.as_deref(),
                            template_id,
                            board: Some(body.board.as_str()),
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

/// What [`change_board`] did.
pub(crate) struct BoardChange {
    /// The document after the call.
    pub document: Document,
    /// The board that the document named before the call.
    pub from: Board,
    /// The board that the document names after the call.
    pub to: Board,
    /// The call changed the document. `false` = the document named that
    /// board already, and the call wrote nothing.
    pub changed: bool,
    /// The rename of a call with `rename` (COLLIERY-T-3101).
    pub rename: Option<kairos_db::code_rename::CodeRename>,
}

/// The refusal of a change of the owner board with no board
/// (COLLIERY-T-3109): each document has an owner board, so the board
/// cannot be removed. `details_key` is `field` (KAIROS-T-0561), and
/// `name` is the name of the input on that surface
/// (`board`, or `to_board` for `move_item`).
pub(crate) fn board_is_required(details_key: &str, name: &str) -> ApiError {
    ApiError::validation(format!(
        "Each document has an owner board, and you cannot remove it. Send {name}: the \
         slug or the id of the new owner board."
    ))
    .with_details({
        // Each caller sends `field` (KAIROS-T-0561).
        debug_assert_eq!(details_key, "field");
        json!({ "field": name })
    })
}

/// THE CHANGE OF THE OWNER of a document (COLLIERY-T-0269): change the
/// board that the document names. The ONE implementation of
/// `PATCH /api/documents/{short_code}/board` and of the MCP tool
/// `move_item` for a document. The board cannot be removed
/// (COLLIERY-T-3109): the caller refuses a request with no board
/// ([`board_is_required`]) before it calls this function.
///
/// WHO. The change is a MOVE and not an edit, and the rule is that of the
/// move of a task: the principal needs `manage_documents` on the board that
/// owns the document NOW and on the NEW board. An organization admin
/// passes. The creator of the document gets no right here: creation does
/// not grant movement ([`super::require_item_edit`]). The refusal is 403
/// `FORBIDDEN`.
///
/// WHY the two. With only the board NOW, a manager of one board could give
/// a document to a board whose team did not ask for it. With only the
/// board AFTER, a manager of one board could take each document of the
/// tenant.
///
/// The board that the document names already is a success that writes
/// nothing. The rule WHO is asked first for that call too.
///
/// With `rename` (COLLIERY-T-3101), the document also gets the next code of
/// its new board, in the same transaction
/// ([`kairos_db::code_rename::rename_item`]). A rename needs a new board:
/// a call with the board that the document names already is refused
/// before anything changes.
pub(crate) fn change_board(
    conn: &mut PgConnection,
    slug: &str,
    user: Uuid,
    document_id: Uuid,
    board: &str,
    rename: bool,
) -> Result<BoardChange, ApiError> {
    atomically(conn, |conn| {
        let document = load_by_id(conn, document_id)?;
        let from = board_by_id(conn, document.board_id)?;
        let to = board_by_ref(conn, board)?;

        // WHO: the board now, and the new board when it is a different one.
        require_owner_change(conn, slug, user, &document, &from, "now")?;
        if to.id != from.id {
            require_owner_change(conn, slug, user, &document, &to, "after")?;
        }

        let change =
            items::set_document_board(conn, document_id, to.id, user).map_err(map_item_error)?;
        let mut document = change.document;
        let mut renamed = None;
        if rename {
            if !change.changed {
                return Err(ApiError::unprocessable(
                    "RENAME_NOT_NEEDED",
                    format!(
                        "The owner board of {} does not change. A rename happens only on a \
                         move to a different board.",
                        document.short_code
                    ),
                )
                .with_details(json!({ "field": "rename" })));
            }
            renamed = Some(
                kairos_db::code_rename::rename_item(
                    conn,
                    kairos_core::short_code::ItemType::Document,
                    document_id,
                    Some(to.id),
                    user,
                    &format!("The document moved to the owner board {}.", to.slug),
                )
                .map_err(crate::api::map_rename_error)?,
            );
            document = load_by_id(conn, document_id)?;
        }
        Ok(BoardChange {
            document,
            from,
            to,
            changed: change.changed,
            rename: renamed,
        })
    })
}

/// The rule WHO of [`change_board`] for one board: `manage_documents` on
/// it. `side` is `now` (the board that owns the document now) or `after`
/// (the new board).
fn require_owner_change(
    conn: &mut PgConnection,
    slug: &str,
    user: Uuid,
    document: &Document,
    board: &Board,
    side: &str,
) -> Result<(), ApiError> {
    let refusal = match require_capability(conn, slug, Some(board.id), user, MANAGE) {
        Ok(()) => return Ok(()),
        Err(refusal) => refusal,
    };
    if refusal.code != "FORBIDDEN" {
        return Err(refusal);
    }
    let code = &document.short_code;
    let which = if side == "now" {
        "the board that owns the document now"
    } else {
        "the new board"
    };
    Err(ApiError::forbidden(format!(
        "To change the owner board of {code}, you need {MANAGE:?} on the board that owns \
         it now and on the new board. You do not have it on the board {:?}, {which}. The \
         creator of a document gets no right to change its owner. An organization admin \
         can change it.",
        board.slug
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

/// The board of a [`dto::SetDocumentBoardRequest`], or of the argument of
/// a tool. A null and an empty string name no board: the caller refuses
/// them ([`board_is_required`], COLLIERY-T-3109).
pub(crate) fn board_to_set(board: Option<&str>) -> Option<&str> {
    board.map(str::trim).filter(|board| !board.is_empty())
}

/// Change the owner board of a document (COLLIERY-T-0269).
///
/// This is a move and not an edit. The caller needs `manage_documents` on
/// two boards: the board that owns the document now, and the new board.
/// An organization admin needs no capability. The creator of the document
/// gets no right to change its owner.
///
/// Each document has an owner board (COLLIERY-T-3109), and you cannot
/// remove it. The server refuses a null or an empty `board`: 422
/// `VALIDATION`, and `details.field` is `board`.
///
/// The board that the document has changes nothing: the response is 200,
/// and the server writes nothing. Not a content edit: no version bump and
/// no history row. The activity log gets one entry with the action
/// `update`.
///
/// `rename: true` (COLLIERY-T-3101) also gives the document the next code
/// of the new board. Kairos retires the old code. The references to the old
/// code in the text of the items change one time. The server refuses a
/// rename (422 `RENAME_NOT_NEEDED`) when the board does not change. It also
/// refuses it when the code has the prefix of the new board.
#[utoipa::path(
    patch,
    path = "/api/documents/{short_code}/board",
    tag = "documents",
    params(("short_code" = String, Path, description = "Document short code")),
    request_body = dto::SetDocumentBoardRequest,
    responses(
        (status = 200, description = "The document, with its owner board", body = dto::Document),
        (status = 403, description = "Missing manage_documents on the board that owns the document now, or on the new board", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code, or unknown board", body = dto::ErrorEnvelope),
        (status = 409, description = "DICTIONARY_EXISTS: the document is a dictionary, and the board strategy owns a live dictionary already (details.existing names it)", body = dto::ErrorEnvelope),
        (status = 422, description = "VALIDATION: the body has no board, or a null or empty board (details.field is board). RENAME_NOT_NEEDED: a rename with no change of board, or to the prefix of the code. DICTIONARY_NOT_ON_STRATEGY: the document is a dictionary, and the new board is not the board strategy (KAIROS-A-0079)", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn set_board(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
    ApiJson(body): ApiJson<dto::SetDocumentBoardRequest>,
) -> Result<Json<dto::Document>, ApiError> {
    // A body with no field is an input that does nothing (the rule of the
    // update of a repository, COLLIERY-T-0267).
    let board = board_to_set(Some(body.board.as_str()))
        .map(str::to_string)
        .ok_or_else(|| board_is_required("field", "board"))?;
    let user = auth.user_id;
    let slug = tenant.slug.clone();
    let updated = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let document = load(conn, &short_code, Liveness::LiveOnly)?;
            let change = change_board(conn, &slug, user, document.id, &board, body.rename)?;
            render(conn, change.document)
        })
        .await?;
    Ok(Json(updated))
}

/// Update document content (KAIROS-A-0004 optimistic concurrency).
///
/// The edit rule applies (COLLIERY-T-0228). The caller created the
/// document, holds `manage_documents` on the board of the document, or is an organization admin.
/// The board of the document is its owner board (COLLIERY-T-0269).
#[utoipa::path(
    patch,
    path = "/api/documents/{short_code}",
    tag = "documents",
    params(("short_code" = String, Path, description = "Document short code")),
    request_body = dto::UpdateContentRequest,
    responses(
        (status = 200, description = "Updated (new version)", body = dto::Document),
        (status = 403, description = "Refused by the edit rule: the caller did not create the item and lacks the capability", body = dto::ErrorEnvelope),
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
            match items::update_item_content(conn, ItemType::Document, document_id, update, user) {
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
        .await?;
    Ok(Json(updated))
}

/// Soft-delete a document.
///
/// The edit rule applies (COLLIERY-T-0228). The caller created the
/// document, holds `manage_documents` on the board of the document, or is an organization admin.
/// The archive removes no `impacts` link, and the restore needs no
/// repair (COLLIERY-T-0269).
#[utoipa::path(
    delete,
    path = "/api/documents/{short_code}",
    tag = "documents",
    params(("short_code" = String, Path, description = "Document short code")),
    responses(
        (status = 200, description = "Soft-deleted; notes the cascade", body = dto::DeleteResponse),
        (status = 403, description = "Refused by the edit rule: the caller did not create the item and lacks the capability", body = dto::ErrorEnvelope),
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
