//! `/api/tasks` (KAIROS-S-0005) — see [`super`] for the shared T-0018
//! handler pattern.

use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use diesel::pg::PgConnection;
use diesel::prelude::*;
use kairos_client::types as dto;
use kairos_core::short_code::ItemType;
use kairos_db::models::enums::{TaskType, WorkClass};
use kairos_db::models::items::Task;
use kairos_db::{boards, items, repositories};
use serde_json::json;
use uuid::Uuid;

use super::convert::{IntoDto, attach_repositories, attach_repository};
use super::{
    Liveness, board_id_by_ref, clamp_list, map_board_error, map_item_error, opt_board_id_by_ref,
    parse_enum, parse_opt_uuid, parse_uuid, require_capability, require_item_edit,
};
use crate::app::AppState;
use crate::body::ApiJson;
use crate::error::ApiError;
use crate::input::ApiQuery;
use crate::middleware::auth::AuthContext;
use crate::middleware::tenant::TenantContext;

/// The A-0006 manage capability for this family. MCP `set_repository`
/// reads it from here, so the tool and the route name one capability
/// (COLLIERY-T-0220).
pub(crate) const MANAGE: &str = "manage_tasks";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/tasks", get(list_tasks).post(create_task))
        .route(
            "/api/tasks/{short_code}",
            get(get_task).patch(update_task).delete(delete_task),
        )
        .route("/api/tasks/{short_code}/transition", post(transition_task))
        .route("/api/tasks/move", post(move_tasks))
        .route("/api/tasks/{short_code}/move", post(move_task))
        .route("/api/tasks/{short_code}/claim", post(claim_task))
        .route("/api/tasks/{short_code}/hand-off", post(hand_off_task))
        .route(
            "/api/tasks/{short_code}/hand-off-targets",
            get(hand_off_targets),
        )
        .route("/api/tasks/{short_code}/release", post(release_task))
        .route("/api/tasks/{short_code}/cancel", post(cancel_task))
        .route("/api/tasks/{short_code}/reopen", post(reopen_task))
        .route("/api/tasks/{short_code}/back", post(move_task_back))
        .route("/api/tasks/{short_code}/purge", post(purge_task))
        .route("/api/tasks/{short_code}/work-class", post(set_work_class))
        .route(
            "/api/tasks/{short_code}/repository",
            axum::routing::put(set_repository),
        )
        .route(
            "/api/tasks/{short_code}/state",
            axum::routing::put(set_state),
        )
}

pub(crate) use kairos_db::repositories::TaskRoute;

/// [`RepositoryError`] → HTTP for the routing paths (422 for every
/// "you named something wrong", 500 for the database).
pub(crate) fn map_repository_error(e: repositories::RepositoryError) -> ApiError {
    use repositories::RepositoryError as E;
    match e {
        E::Database(e) => ApiError::internal(e),
        nothing @ E::NothingToRouteBy => ApiError::validation(nothing.to_string())
            .with_details(json!({ "field": "board", "fields": ["board", "team"] })),
        other => {
            let field = match &other {
                E::InvalidField(fault) => fault.field,
                E::SlugTaken(_) => "slug",
                E::AlreadyRegistered { .. } => "repo_full_name",
                E::TeamNotFound(_) | E::NoDeliveryBoard { .. } | E::TeamNotBoardTeam { .. } => {
                    "team"
                }
                _ => "repository",
            };
            ApiError::validation(other.to_string()).with_details(json!({ "field": field }))
        }
    }
}

/// The routing decision lives in `kairos_db::repositories::route_task`
/// (KAIROS-T-0112); this is its HTTP error mapping, shared by the task
/// handler, MCP `create_item`, and the board view.
pub(crate) fn resolve_routing(
    conn: &mut PgConnection,
    board_id: Option<Uuid>,
    team_id: Option<Uuid>,
    repository: Option<&str>,
) -> Result<TaskRoute, ApiError> {
    repositories::route_task(conn, board_id, team_id, repository).map_err(map_repository_error)
}

/// What [`require_task_create_capability`] decided about the caller of a
/// task create (COLLIERY-T-0218, COLLIERY-A-0023 decisions 7 and 8).
///
/// The decision is a value, not only a pass, because the rule has two
/// halves: who may create, and which lane the task is born in. HTTP and MCP
/// both take the lane from [`TaskCreateAccess::work_class`], so neither
/// holds a copy of the rule and the two cannot diverge (the KAIROS-T-0096
/// lesson).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TaskCreateAccess {
    /// The caller holds `manage_tasks` on the target board (or is an org
    /// admin). Any column, any work class, and the defaults of
    /// KAIROS-T-0077.
    Manager,
    /// The caller does not manage the target board. The task is a REQUEST
    /// to the team of that board: entry column, support lane.
    Request,
}

impl TaskCreateAccess {
    /// The work class to store on the created task.
    ///
    /// A manager gets what was always true (KAIROS-T-0077): the work class
    /// they sent, else `support` for a support-type task, else `planned`.
    ///
    /// A request is ALWAYS `support`, whatever its `task_type`
    /// (COLLIERY-A-0023 decision 8). A team plans its own work; a different
    /// team cannot put a card in its planned lane. The receiving team can
    /// move the card to the planned lane afterwards with the work-class
    /// endpoint. An explicit `planned` never reaches this function for a
    /// request: [`require_task_create_capability`] refuses it, so the answer
    /// here does not silently overrule what the caller asked for.
    pub(crate) fn work_class(self, requested: Option<WorkClass>, task_type: TaskType) -> WorkClass {
        match self {
            Self::Request => WorkClass::Support,
            Self::Manager => requested.unwrap_or(if task_type == TaskType::Support {
                WorkClass::Support
            } else {
                WorkClass::Planned
            }),
        }
    }
}

/// Authorize a task CREATE (KAIROS-T-0105, amended by COLLIERY-T-0218 for
/// COLLIERY-A-0023 decisions 7 and 8). `manage_tasks` on the target board
/// as always: that caller is a [`TaskCreateAccess::Manager`] and nothing
/// below applies to them.
///
/// Every other caller sends a REQUEST. Teams request work of each other; no
/// team pushes work to a different team. The computed `file_backlog`
/// applies ONLY when all of:
///
/// - the target board is a delivery board (the check inside
///   `abac::check_file_backlog`),
/// - the caller did not ask for the work class `planned`.
///
/// The column is not part of the decision: since KAIROS-T-0566 every task
/// starts in the entry column, whoever creates it ([`require_entry_column`],
/// checked before this function).
///
/// The repository is NOT part of the condition. Until COLLIERY-T-0218 it
/// was: a create with no repository was refused, because the rule was
/// written when a repository chose the board (KAIROS-A-0019 §4). Since
/// COLLIERY-T-0217 the repository is only a link, so it could no longer say
/// anything about whose board the task is on, and a request for work that
/// has no codebase yet had no way in.
///
/// An explicitly requested `planned` by a non-manager is a 403, never
/// silently re-routed: the request is well formed, and what the caller
/// lacks is `manage_tasks` on that board. Shared by HTTP and
/// MCP so the two entry points cannot diverge (the KAIROS-T-0096 lesson).
///
/// KAIROS-T-0426 (Dylan, 2026-10-14): `from_team` names the team that sends
/// the task. When it is not the team of the target board, the task is a
/// request whoever sends it, a manager of the board or an org admin too:
/// entry column, support lane. A person or an agent key that manages every
/// board says so with `from_team`; with no `from_team`, the rule above
/// stays.
pub(crate) fn require_task_create_capability(
    conn: &mut PgConnection,
    slug: &str,
    user: Uuid,
    route: &TaskRoute,
    requested_work_class: Option<WorkClass>,
    from_team: Option<&str>,
) -> Result<TaskCreateAccess, ApiError> {
    use kairos_db::abac;
    let from_other_team = match from_team.map(str::trim).filter(|team| !team.is_empty()) {
        Some(reference) => {
            let team = super::org::repositories::resolve_team(conn, reference)
                .map_err(|e| e.with_details(json!({ "field": "from_team" })))?;
            route.team_id != Some(team.id)
        }
        None => false,
    };
    let manages =
        abac::authorize(conn, slug, route.board_id, user, MANAGE).map_err(super::map_abac_error)?;
    if manages && !from_other_team {
        return Ok(TaskCreateAccess::Manager);
    }
    if requested_work_class == Some(WorkClass::Planned) && manages {
        return Err(ApiError::validation(
            "A task from a different team (from_team) is a request: it goes to the support \
             lane. Remove work_class, or send support. The receiving team moves it to the \
             planned lane when it takes it.",
        )
        .with_details(json!({ "field": "work_class" })));
    }
    if manages {
        return Ok(TaskCreateAccess::Request);
    }
    if requested_work_class == Some(WorkClass::Planned) {
        return Err(ApiError::forbidden(format!(
            "A request to a board that you do not manage goes to the support lane. \
             Remove `work_class`, or send `support`. \
             The work class `planned` requires capability {MANAGE:?} on board {}.",
            route.board_id
        ))
        .with_details(json!({
            "required_capability": MANAGE,
            "board_id": route.board_id,
        })));
    }
    require_capability(
        conn,
        slug,
        Some(route.board_id),
        user,
        kairos_core::abac::FILE_BACKLOG,
    )?;
    Ok(TaskCreateAccess::Request)
}

/// A task starts in the entry column of its board, for every caller
/// (KAIROS-T-0566, the lead's choice; Dylan may reverse it). A create is
/// not a move: it runs no claim, no WIP warning and no transition row, so a
/// create into Active or Completed skipped them. The board rules reach a
/// task only by a move, as for an initiative (KAIROS-T-0643).
///
/// `None` and the entry column pass. Any other column is a 422 on
/// `column_id` that names the entry column. A column that is not on the
/// board is left to the create, which names it.
pub(crate) fn require_entry_column(
    conn: &mut PgConnection,
    board_id: Uuid,
    column_id: Option<Uuid>,
) -> Result<(), ApiError> {
    use kairos_db::schema::board_columns;
    let Some(column_id) = column_id else {
        return Ok(());
    };
    let Some(entry) = boards::entry_column(conn, board_id).map_err(ApiError::internal)? else {
        return Ok(());
    };
    if entry == column_id {
        return Ok(());
    }
    let on_board: bool = diesel::select(diesel::dsl::exists(
        board_columns::table
            .filter(board_columns::id.eq(column_id))
            .filter(board_columns::board_id.eq(board_id))
            .filter(board_columns::deleted_at.is_null()),
    ))
    .get_result(conn)
    .map_err(ApiError::internal)?;
    if !on_board {
        return Ok(());
    }
    let entry_name: String = board_columns::table
        .filter(board_columns::id.eq(entry))
        .select(board_columns::name)
        .first(conn)
        .map_err(ApiError::internal)?;
    Err(ApiError::validation(format!(
        "A task starts in the entry column of its board ({entry_name}). Leave out \
         column_id, or send the entry column. Then move the task with a transition."
    ))
    .with_details(json!({
        "field": "column_id",
        "entry_column": entry_name,
        "entry_column_id": entry,
    })))
}

/// Load the task with this short code, or 404. Archived work is served only
/// when the caller asks for it (KAIROS-A-0020) — every write path passes
/// [`Liveness::LiveOnly`], which is what keeps archived work read-only
/// without a second guard.
///
/// KAIROS-T-0626: one statement finds the task by its code, upper-cased
/// (KAIROS-T-0560), or by a retired code (a code is held or retired, never
/// the two). Liveness is decided on the row. Only a miss takes the longer
/// path of [`super::found_or_follow_retired`], for its 404.
fn load(conn: &mut PgConnection, short_code: &str, liveness: Liveness) -> Result<Task, ApiError> {
    use kairos_db::schema::{retired_codes, tasks::dsl};
    let upper = crate::references::short_code(short_code);
    let found = dsl::tasks
        .filter(
            dsl::short_code.eq(&upper).or(dsl::id.eq_any(
                retired_codes::table
                    .filter(retired_codes::code.eq(&upper))
                    .select(retired_codes::item_id),
            )),
        )
        .select(Task::as_select())
        .first(conn)
        .optional()
        .map_err(ApiError::internal)?;
    match found {
        // COLLIERY-T-3100: a read follows a retired code; a write is refused.
        Some(task) if task.short_code != upper => match liveness {
            Liveness::IncludeArchived => Ok(task),
            Liveness::LiveOnly => Err(super::retired_code_refused(&upper, &task.short_code)),
        },
        // KAIROS-T-0560: a write to an archived task says so.
        Some(task) if liveness == Liveness::LiveOnly && task.deleted_at.is_some() => {
            Err(super::archived_write_refused(&upper))
        }
        Some(task) => Ok(task),
        None => super::found_or_follow_retired(conn, None, "task", short_code, liveness, load),
    }
}

/// The task DTO of a response, with the repository, the claim
/// (KAIROS-T-0359), the cancel mark (KAIROS-T-0362) and the live state
/// (KAIROS-T-0506) embedded.
fn embed(conn: &mut PgConnection, task: dto::Task) -> Result<dto::Task, ApiError> {
    let task = attach_repository(conn, task).map_err(ApiError::internal)?;
    let mut task = crate::claims::attach_claim(conn, task).map_err(ApiError::internal)?;
    crate::cancel::attach_cancellations(conn, std::slice::from_mut(&mut task))
        .map_err(ApiError::internal)?;
    crate::task_state::attach_states(conn, std::slice::from_mut(&mut task))
        .map_err(ApiError::internal)?;
    Ok(task)
}

/// List tasks (open tenant-wide, S-0005 list envelope).
///
/// `?include_deleted=true` widens the listing to archived work, each row
/// marked with `archived_at` (KAIROS-A-0020 rule 2). Default false: rule 3
/// is that a listing nobody asked hides put-away work.
#[utoipa::path(
    get,
    path = "/api/tasks",
    tag = "tasks",
    params(dto::ListQuery),
    responses(
        (status = 200, description = "Page of tasks", body = dto::ListEnvelope<dto::Task>),
        (status = 401, description = "Missing/invalid token", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn list_tasks(
    State(state): State<AppState>,
    Extension(tenant): Extension<TenantContext>,
    ApiQuery(query): ApiQuery<dto::ListQuery>,
) -> Result<Json<dto::ListEnvelope<dto::Task>>, ApiError> {
    let (limit, offset, liveness) = clamp_list(&query);
    let envelope = state
        .blocking
        .run(&tenant.slug, move |conn| {
            use kairos_db::schema::tasks::dsl;
            // ONE predicate, applied to both the count and the page: a
            // list that reports 40 and returns 12 is a worse bug than the
            // one the opt-in exists to fix (KAIROS-T-0159).
            let visible = || {
                let mut query = dsl::tasks.into_boxed();
                if liveness == Liveness::LiveOnly {
                    query = query.filter(dsl::deleted_at.is_null());
                }
                query
            };
            let total: i64 = visible()
                .count()
                .get_result(conn)
                .map_err(ApiError::internal)?;
            let rows: Vec<Task> = visible()
                .order(dsl::short_code.asc())
                .limit(limit)
                .offset(offset)
                .select(Task::as_select())
                .load(conn)
                .map_err(ApiError::internal)?;
            let mut items: Vec<dto::Task> = rows.into_iter().map(IntoDto::into_dto).collect();
            attach_repositories(conn, &mut items).map_err(ApiError::internal)?;
            crate::claims::attach_claims(conn, &mut items).map_err(ApiError::internal)?;
            crate::cancel::attach_cancellations(conn, &mut items).map_err(ApiError::internal)?;
            crate::task_state::attach_states(conn, &mut items).map_err(ApiError::internal)?;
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

/// Get one task by short code (open tenant-wide).
#[utoipa::path(
    get,
    path = "/api/tasks/{short_code}",
    tag = "tasks",
    params(("short_code" = String, Path, description = "Task short code")),
    responses(
        (status = 200, description = "The task", body = dto::Task),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn get_task(
    State(state): State<AppState>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
) -> Result<Json<dto::Task>, ApiError> {
    let task = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let task = load(conn, &short_code, Liveness::IncludeArchived)?.into_dto();
            let mut task = embed(conn, task)?;
            task.notes = crate::api::item_notes(conn, &task.id)?;
            Ok(task)
        })
        .await?;
    Ok(Json(task))
}

/// Create a task. `task_type` defaults to `task`.
///
/// A task starts in the entry column of its board (KAIROS-T-0566). A
/// `column_id` of another column gives a 422. Create the task there, then
/// move it. The move runs the claim, the WIP warning and the dispatch rules
/// of the column. The dispatch rules of the entry column fire for the
/// create.
///
/// A caller with `manage_tasks` on the target board can use any work class.
/// Every other member of the tenant sends a request (`file_backlog`,
/// COLLIERY-T-0218, COLLIERY-A-0023): the target is a delivery board, and
/// the work class is `support`.
///
/// Name the board with `board_id`, or name a team with `team_id` to use
/// the delivery board of that team (COLLIERY-T-0217, COLLIERY-A-0023).
/// `repository` is an optional link. It can be any live repository, and it
/// does not choose the board.
///
/// `parent` (KAIROS-T-0572) is the short code of the parent initiative.
/// Kairos writes the task and the edge in one transaction: a refused
/// parent leaves no task. The link rule applies to the edge; the creator of the
/// task can edit it, so it passes. In a claims column, `parent_gate`
/// applies (KAIROS-A-0040).
#[utoipa::path(
    post,
    path = "/api/tasks",
    tag = "tasks",
    params(("Idempotency-Key" = Option<String>, Header, description = super::idempotency::HEADER_DOC)),
    request_body = dto::CreateTaskRequest,
    responses(
        (status = 201, description = "Created", body = dto::Task),
        (status = 409, description = "REQUEST_KEY_REUSED: the Idempotency-Key was used for a different request", body = dto::ErrorEnvelope),
        (status = 403, description = "Missing capability. For a caller without `manage_tasks` on the board: the work class `planned`, or a board that is not a delivery board", body = dto::ErrorEnvelope),
        (status = 422, description = "No board and no team, a team that is not the team of the board, a team without exactly one delivery board, unknown board/column/repository/parent, a column that is not the entry column of the board, a parent that is not an initiative, PARENT_NOT_ACTIVE (a claims column under an inactive parent), or bad enum value", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn create_task(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    idempotency: super::idempotency::IdempotencyKey,
    ApiJson(body): ApiJson<dto::CreateTaskRequest>,
) -> Result<super::idempotency::Answer<dto::Task>, ApiError> {
    let keyed = idempotency.bind(&body)?;
    // KAIROS-T-0150: slug or UUID; resolved in the closure below.
    let column_id = parse_opt_uuid(body.column_id.as_deref(), "column_id")?;
    let team_id = parse_opt_uuid(body.team_id.as_deref(), "team_id")?;
    let repository = body.repository.clone();
    let task_type = body
        .task_type
        .as_deref()
        .map(|v| parse_enum(v, "task_type", TaskType::ALL))
        .transpose()?
        .unwrap_or(TaskType::Task);
    // The caller's wish only. Which work class is STORED depends on who the
    // caller is on the target board, so it is decided below, after the
    // capability check (COLLIERY-T-0218). Until then the KAIROS-T-0077
    // default was applied here, before anyone had asked who was calling.
    let requested_work_class = body
        .work_class
        .as_deref()
        .map(|v| parse_enum(v, "work_class", WorkClass::ALL))
        .transpose()?;
    let user = auth.user_id;
    let slug = tenant.slug.clone();
    let role = tenant.role;
    let created = state
        .blocking
        .run(&tenant.slug, move |conn| {
            super::idempotency::run(conn, keyed, StatusCode::CREATED, |conn| {
                let board_id = opt_board_id_by_ref(conn, body.board_id.as_deref())?;
                let route = resolve_routing(conn, board_id, team_id, repository.as_deref())?;
                require_entry_column(conn, route.board_id, column_id)?;
                let access = require_task_create_capability(
                    conn,
                    &slug,
                    user,
                    &route,
                    requested_work_class,
                    body.from_team.as_deref(),
                )?;
                let work_class = access.work_class(requested_work_class, task_type);
                // KAIROS-T-0572: the parent is checked before the first write.
                let parent = body
                    .parent
                    .as_deref()
                    .map(|code| {
                        super::meta::relationships::parent_for_create(conn, code, ItemType::Task)
                    })
                    .transpose()?;
                // The task and its parent edge are one transaction: a refused
                // edge leaves no task (COLLIERY-T-0227).
                super::atomically(conn, |conn| {
                    // KAIROS-T-0794 (KAIROS-A-0088): content on a create is refused.
                    if !body.content.trim().is_empty() {
                        return Err(crate::claims::content_on_create_refused(false));
                    }
                    let created = items::create_task(
                        conn,
                        items::CreateTask {
                            board_id: route.board_id,
                            column_id,
                            title: &body.title,
                            content: &body.content,
                            task_type,
                            work_class,
                            repository_id: route.repository_id,
                        },
                        user,
                    )
                    .map_err(map_item_error)?;
                    if let Some(parent) = &parent {
                        super::meta::relationships::link_created_parent(
                            conn,
                            role,
                            user,
                            parent,
                            (created.id, ItemType::Task),
                        )?;
                        // KAIROS-A-0040: a create into a claims column is a move
                        // into it, and the task has a parent now.
                        kairos_db::board_policy::check_active_parent(
                            conn,
                            created.id,
                            created.column_id,
                        )
                        .map_err(map_board_error)?;
                    }
                    // KAIROS-T-0566: an entry column over its WIP limit warns,
                    // as for a move.
                    crate::claims::note_wip(conn, created.column_id, &created.short_code)?;
                    embed(conn, created.into_dto())
                })
            })
        })
        .await?;
    Ok(created)
}

/// Update task content (KAIROS-A-0004 optimistic concurrency).
///
/// The edit rule applies (COLLIERY-T-0228). The caller created the
/// task, holds `manage_tasks` on its board, or is an organization admin.
#[utoipa::path(
    patch,
    path = "/api/tasks/{short_code}",
    tag = "tasks",
    params(("short_code" = String, Path, description = "Task short code")),
    request_body = dto::UpdateContentRequest,
    responses(
        (status = 200, description = "Updated (new version)", body = dto::Task),
        (status = 403, description = "Refused by the edit rule: the caller did not create the item and lacks the capability", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 409, description = "Stale version; details.current carries the current entity", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn update_task(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
    ApiJson(body): ApiJson<dto::UpdateContentRequest>,
) -> Result<Json<dto::Task>, ApiError> {
    let user = auth.user_id;
    let role = tenant.role;
    let updated = state
        .blocking
        .run(&tenant.slug, move |conn| {
            // KAIROS-T-0635: the rights need no content.
            let (task_id, _) = crate::api::meta::resolve_family_item(
                conn,
                "tasks",
                &short_code,
                Liveness::LiveOnly,
            )?;
            require_item_edit(conn, role, user, task_id, ItemType::Task)?;
            let update = items::ContentUpdate {
                new_title: body.title.as_deref(),
                new_content: &body.content,
                expected_version: body.version,
            };
            match items::update_item_content(conn, ItemType::Task, task_id, update, user) {
                Ok(_) => {
                    let task = load(conn, &short_code, Liveness::LiveOnly)?.into_dto();
                    embed(conn, task)
                }
                Err(items::ItemError::VersionConflict {
                    expected_version,
                    current_version,
                    ..
                }) => {
                    let current = load(conn, &short_code, Liveness::LiveOnly)?.into_dto();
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

/// Archive a task (a soft delete, KAIROS-A-0001). A restore brings it
/// back. To delete a task for good, use `POST /api/tasks/{short_code}/purge`.
///
/// The edit rule applies (COLLIERY-T-0228). The caller created the
/// task, holds `manage_tasks` on its board, or is an organization admin.
/// Intake is a support-lane task in the entry column, and its archive is
/// a "won't do". Kairos refuses an agent's archive of intake with
/// `AGENT_TRIAGE_OFF` while the board lets a person decide
/// (KAIROS-T-0537).
#[utoipa::path(
    delete,
    path = "/api/tasks/{short_code}",
    tag = "tasks",
    params(("short_code" = String, Path, description = "Task short code")),
    responses(
        (status = 200, description = "Archived; notes the cascade. A restore brings the task back", body = dto::DeleteResponse),
        (status = 403, description = "Refused by the edit rule: the caller did not create the item and lacks the capability, or AGENT_TRIAGE_OFF (an agent's archive of intake)", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn delete_task(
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
            let task = load(conn, &short_code, Liveness::LiveOnly)?;
            // KAIROS-T-0537: an archive of intake is a triage (won't do).
            // The edit rule first, so a caller with no right gets its 403.
            super::require_item_archive(conn, role, user, task.id, ItemType::Task)?;
            let triaged = crate::agent_triage::check(
                conn,
                &auth,
                task.id,
                crate::agent_triage::TriageMove::Cancel,
            )?;
            // The edit rule for the task, and then for each descendant
            // (COLLIERY-T-0234): `archive_item` does the two.
            let outcome =
                super::cascade::archive_item(conn, &slug, role, user, task.id, ItemType::Task)?;
            crate::agent_triage::record(conn, &auth, task.id, triaged)?;
            Ok(super::cascade::delete_response(outcome))
        })
        .await?;
    Ok(Json(outcome))
}

/// Move a task between the Planned/Support lanes (KAIROS-T-0077;
/// requires `transition_items` on the task's board — lane moves are
/// board moves in UX terms, though the rules engine is never consulted).
/// The creator of the task gets no right here (COLLIERY-T-0228).
#[utoipa::path(
    post,
    path = "/api/tasks/{short_code}/work-class",
    tag = "tasks",
    params(("short_code" = String, Path, description = "Task short code")),
    request_body = dto::SetWorkClassRequest,
    responses(
        (status = 200, description = "Lane updated", body = dto::Task),
        (status = 403, description = "Missing capability", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 422, description = "Bad work_class value", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn set_work_class(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
    ApiJson(body): ApiJson<dto::SetWorkClassRequest>,
) -> Result<Json<dto::Task>, ApiError> {
    let work_class = parse_enum(&body.work_class, "work_class", WorkClass::ALL)?;
    let slug = tenant.slug.clone();
    let updated = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let task = load(conn, &short_code, Liveness::LiveOnly)?;
            let updated = change_task_lane(conn, &slug, &auth, task.id, task.board_id, work_class)?;
            embed(conn, updated.into_dto())
        })
        .await?;
    Ok(Json(updated))
}

/// Change the lane of a task: the ONE write path of
/// `POST /api/tasks/{short_code}/work-class` and of MCP `set_work_class`
/// (KAIROS-T-0433). A lane the task already has changes nothing.
pub(crate) fn change_task_lane(
    conn: &mut PgConnection,
    slug: &str,
    auth: &AuthContext,
    task_id: Uuid,
    board_id: Uuid,
    work_class: WorkClass,
) -> Result<Task, ApiError> {
    let user = auth.user_id;
    // NOT an edit (COLLIERY-T-0228): creation grants no right here.
    // The creator of an item needs this capability as all others do,
    // because a team controls its own plan (COLLIERY-T-0218).
    require_capability(conn, slug, Some(board_id), user, "transition_items")?;
    // KAIROS-T-0428: an agent's move of intake into the planned lane.
    let triaged = match crate::agent_triage::lane_move(work_class) {
        Some(triage) => crate::agent_triage::check(conn, auth, task_id, triage)?,
        None => None,
    };
    crate::claims::note(conn, task_id, user)?;
    let task =
        items::set_task_work_class(conn, task_id, work_class, user).map_err(map_item_error)?;
    crate::agent_triage::record(conn, auth, task_id, triaged)?;
    Ok(task)
}

/// Set or clear the link from a task to a repository: the ONE write path of
/// `PUT /api/tasks/{short_code}/repository` and of MCP `set_repository`
/// (COLLIERY-T-0220, COLLIERY-A-0023).
///
/// The two entry points load the task in their own way, and each calls the
/// edit rule (`require_item_edit`, COLLIERY-T-0228). All that follows the gate is
/// here, so the two cannot give different results (the KAIROS-T-0096 lesson):
/// which repository a reference names, what "unknown" means, and the write.
///
/// `repository` is a slug or a UUID. `None` clears the link, and so does a
/// reference that is empty or only whitespace (COLLIERY-T-0231). That rule
/// is HERE, not in the callers. COLLIERY-T-0220 put it in the MCP tool
/// alone, so MCP cleared the link for `""` while REST looked for a
/// repository with an empty name and answered 422: two entry points, one
/// input, two results, which is what this function exists to prevent.
///
/// COLLIERY-T-0217 (COLLIERY-A-0023): the repository is a link, so the only
/// question is whether it is live. Until then this went through
/// `resolve_routing` with the board of the task, which refused a repository
/// owned by any team but the team of that board. The owner is not read now,
/// and the board and the team of the task are not written.
pub(crate) fn link_task_to_repository(
    conn: &mut PgConnection,
    task_id: Uuid,
    repository: Option<&str>,
    user: Uuid,
) -> Result<Task, ApiError> {
    let repository_id = repository
        .map(str::trim)
        .filter(|reference| !reference.is_empty())
        .map(|reference| repositories::resolve(conn, reference).map(|found| found.id))
        .transpose()
        .map_err(map_repository_error)?;
    items::set_task_repository(conn, task_id, repository_id, user).map_err(map_item_error)
}

/// Set the repository a task links to, or clear it (KAIROS-T-0104).
/// The link can be any live repository. The board and the team of the task
/// do not change (COLLIERY-T-0217, COLLIERY-A-0023).
///
/// The edit rule applies (COLLIERY-T-0228). The caller created the
/// task, holds `manage_tasks` on its board, or is an organization admin.
#[utoipa::path(
    put,
    path = "/api/tasks/{short_code}/repository",
    tag = "tasks",
    params(("short_code" = String, Path, description = "Task short code")),
    request_body = kairos_client::types_repositories::SetTaskRepositoryRequest,
    responses(
        (status = 200, description = "Repository link updated. `null` or an empty string clears it", body = dto::Task),
        (status = 403, description = "Refused by the edit rule: the caller did not create the item and lacks the capability", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 422, description = "Unknown repository", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn set_repository(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
    ApiJson(body): ApiJson<kairos_client::types_repositories::SetTaskRepositoryRequest>,
) -> Result<Json<dto::Task>, ApiError> {
    let user = auth.user_id;
    let role = tenant.role;
    let updated = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let task = load(conn, &short_code, Liveness::LiveOnly)?;
            require_item_edit(conn, role, user, task.id, ItemType::Task)?;
            let updated = link_task_to_repository(conn, task.id, body.repository.as_deref(), user)?;
            embed(conn, updated.into_dto())
        })
        .await?;
    Ok(Json(updated))
}

/// Write the live state of a task (KAIROS-T-0506): branch, last commit,
/// pushed, PR, next step. Each task has one state. The state is not
/// content: no new version of the task. The edit rule applies: the
/// creator of the task, the holder of its claim, or `manage_tasks` on its
/// board.
///
/// The write is a patch (KAIROS-T-0533). A field that you send gets the
/// value. `null` clears the field. A field that you do not send keeps its
/// value. Send at least one field. `expected_updated_at` refuses a write
/// over a state that changed since.
///
/// A write that changes a field writes one activity row with the names of
/// the fields (KAIROS-T-0557).
#[utoipa::path(
    put,
    path = "/api/tasks/{short_code}/state",
    tag = "tasks",
    params(("short_code" = String, Path, description = "Task short code")),
    request_body = dto::SetTaskStateRequest,
    responses(
        (status = 200, description = "The task, with its state", body = dto::Task),
        (status = 403, description = "Refused by the edit rule: the caller did not create the task, has no claim on it, and lacks manage_tasks", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code, or the task is archived", body = dto::ErrorEnvelope),
        (status = 409, description = "The state changed after expected_updated_at; details.state is the current state", body = dto::ErrorEnvelope),
        (status = 422, description = "The body has no field, a bad expected_updated_at, or an unknown field", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn set_state(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
    ApiJson(body): ApiJson<dto::SetTaskStateRequest>,
) -> Result<Json<dto::Task>, ApiError> {
    let user = auth.user_id;
    let role = tenant.role;
    let updated = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let task = load(conn, &short_code, Liveness::LiveOnly)?;
            crate::task_state::write_state(conn, role, user, task.id, &body)?;
            embed(conn, task.into_dto())
        })
        .await?;
    Ok(Json(updated))
}

/// Move a task to another DELIVERY board (KAIROS-I-0012): it lands in the
/// target's entry column and follows the target's team. Requires
/// `manage_tasks` on the current board AND on the target (org admins
/// bypass, as everywhere). The move does not look at the repository of the
/// task, and the task keeps it (COLLIERY-T-0217, COLLIERY-A-0023). The
/// creator of the task gets no right here (COLLIERY-T-0228).
///
/// `rename: true` (COLLIERY-T-3101) also gives the task the next code of the
/// target board, in the same transaction. Kairos retires the old code. Each
/// reference to the old code in the text of the items changes to the new
/// code, one time. A code in a URL or a path does not change. The response
/// has the new code. Without `rename`, the task keeps its code.
///
/// A task in a done column (completed or cancelled) does not move: 422
/// `TASK_DONE` (KAIROS-T-0564). Reopen it first
/// (`POST /api/tasks/{short_code}/reopen`), then move it.
///
/// `keep_state: true` (KAIROS-A-0097) keeps the state of the task. The task
/// goes to the column of the same name. It keeps its claim, its start date
/// and its completion date. A done task moves too: to the done column of the
/// same name, or to the first done column. An open task with no column of
/// the same name goes to the entry column. The board policies and the
/// dispatch rules do not apply to a move that keeps the column.
#[utoipa::path(
    post,
    path = "/api/tasks/{short_code}/move",
    tag = "tasks",
    params(("short_code" = String, Path, description = "Task short code"), ("Idempotency-Key" = Option<String>, Header, description = crate::api::idempotency::HEADER_DOC)),
    request_body = dto::MoveTaskRequest,
    responses(
        (status = 200, description = "Moved (new board; the entry column, or the same column with keep_state)", body = dto::Task),
        (status = 403, description = "Missing manage_tasks on either board", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code or board", body = dto::ErrorEnvelope),
        (status = 409, description = "REQUEST_KEY_REUSED: the Idempotency-Key was used for a different request", body = dto::ErrorEnvelope),
        (status = 422, description = "SAME_BOARD | NOT_DELIVERY_BOARD | NO_ENTRY_COLUMN | RENAME_NOT_NEEDED (the code has the prefix of the target board) | TASK_DONE (the task is in a done column: reopen it first, or send keep_state) | NO_DONE_COLUMN (keep_state: the task is done and the target board has no done column) | PARENT_NOT_ACTIVE", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn move_task(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
    idempotency: crate::api::idempotency::IdempotencyKey,
    ApiJson(body): ApiJson<dto::MoveTaskRequest>,
) -> Result<crate::api::idempotency::Answer<dto::Task>, ApiError> {
    let keyed = idempotency.bind(&body)?;
    let slug = tenant.slug.clone();
    let moved = state
        .blocking
        .run(&tenant.slug, move |conn| {
            crate::api::idempotency::run(conn, keyed, StatusCode::OK, |conn| {
                let target = board_id_by_ref(conn, &body.board)?;
                let options = boards::MoveOptions {
                    rename: body.rename,
                    keep_state: body.keep_state,
                };
                let (code, _) = move_one(conn, &auth, &slug, &short_code, target, options)?;
                let moved = load(conn, &code, Liveness::LiveOnly)?.into_dto();
                embed(conn, moved)
            })
        })
        .await?;
    Ok(moved)
}

/// Move one task to the delivery board `target`: the rule and the move of
/// `POST /api/tasks/{short_code}/move`, for one task or for each task of a
/// bulk move (KAIROS-T-0776). The code of the task after the move, and
/// [`kept_state_note`].
fn move_one(
    conn: &mut PgConnection,
    auth: &AuthContext,
    slug: &str,
    short_code: &str,
    target: Uuid,
    options: boards::MoveOptions,
) -> Result<(String, Option<&'static str>), ApiError> {
    let user = auth.user_id;
    let task = load(conn, short_code, Liveness::LiveOnly)?;
    // Two-sided: the work leaves one team's board and lands on
    // another's, so the caller needs the capability on the two.
    // NOT an edit (COLLIERY-T-0228): creation grants no right here.
    // The creator of a task needs the capability on the two boards
    // as all others do, because a team controls its own plan
    // (COLLIERY-T-0218).
    require_capability(conn, slug, Some(task.board_id), user, MANAGE)?;
    require_capability(conn, slug, Some(target), user, MANAGE)?;
    // KAIROS-T-0456: a move to another team is a triage of intake.
    let triaged = crate::agent_triage::check(
        conn,
        auth,
        task.id,
        crate::agent_triage::TriageMove::Board(target),
    )?;
    crate::claims::note(conn, task.id, user)?;
    let moved =
        boards::move_task_with(conn, task.id, target, user, options).map_err(map_board_error)?;
    crate::agent_triage::record(conn, auth, task.id, triaged)?;
    let code = moved
        .rename
        .as_ref()
        .map_or_else(|| task.short_code.clone(), |rename| rename.new_code.clone());
    // KAIROS-T-0371, KAIROS-T-0565: the WIP limit and the open
    // blockers of the entry column.
    crate::claims::note_board_move(conn, task.id, &moved, &code)?;
    let note = kept_state_note(options, &moved);
    Ok((code, note))
}

/// The part of the state that a move with `keep_state` did not keep
/// (KAIROS-A-0097): the caller asked for it, so each surface says so.
/// `None`: the move kept the state, or did not have the option.
pub(crate) fn kept_state_note(
    options: boards::MoveOptions,
    moved: &boards::TaskMove,
) -> Option<&'static str> {
    if options.keep_state && !moved.kept_state {
        Some(
            "The board has no column with the name of the old column, so the task is in the \
             entry column.",
        )
    } else if moved.claim_ended {
        Some("The column holds no claims on this board, so the claim of the task ended.")
    } else {
        None
    }
}

/// The most tasks of one bulk move (KAIROS-T-0776).
pub(crate) const MOVE_TASKS_LIMIT: usize = 200;

/// The error of one task of a bulk move, inside its savepoint.
enum OneMove {
    Api(ApiError),
    Db(diesel::result::Error),
}

impl From<diesel::result::Error> for OneMove {
    fn from(e: diesel::result::Error) -> Self {
        OneMove::Db(e)
    }
}

/// Move each task of `short_codes` to the delivery board `board`, each in
/// its own savepoint (KAIROS-T-0776). A task that the rule refuses is in
/// `refused` with the reason; the others move. Shared by REST and MCP.
pub(crate) fn move_many(
    conn: &mut PgConnection,
    auth: &AuthContext,
    slug: &str,
    short_codes: &[String],
    board: &str,
    options: boards::MoveOptions,
) -> Result<dto::MoveTasksResult, ApiError> {
    let mut codes: Vec<String> = Vec::new();
    for code in short_codes {
        let code = code.trim().to_string();
        if !code.is_empty() && !codes.contains(&code) {
            codes.push(code);
        }
    }
    if codes.is_empty() || codes.len() > MOVE_TASKS_LIMIT {
        return Err(ApiError::validation(format!(
            "Send 1 to {MOVE_TASKS_LIMIT} short codes in `short_codes`. The call has {}.",
            codes.len()
        ))
        .with_details(json!({ "field": "short_codes" })));
    }
    let target = board_id_by_ref(conn, board)?;
    let mut result = dto::MoveTasksResult {
        moved: Vec::new(),
        refused: Vec::new(),
    };
    for code in codes {
        let one = conn.transaction::<_, OneMove, _>(|conn| {
            move_one(conn, auth, slug, &code, target, options).map_err(OneMove::Api)
        });
        match one {
            Ok((new_code, note)) => result.moved.push(dto::MovedTask {
                from: code,
                short_code: new_code,
                note: note.map(str::to_string),
            }),
            Err(OneMove::Api(e)) => result.refused.push(dto::RefusedMove {
                short_code: code,
                code: e.code.to_string(),
                message: e.message,
            }),
            Err(OneMove::Db(e)) => return Err(ApiError::internal(e)),
        }
    }
    Ok(result)
}

/// Move many tasks to another delivery board in one call (KAIROS-T-0776).
/// Each task lands in the entry column of the board and takes the team of
/// the board. By default each task takes the next code of the new board
/// (`rename`, default true). The rule of each task is the rule of
/// `POST /api/tasks/{short_code}/move`. Each task moves in its own
/// transaction. A refused task is in `refused` with its reason, and the
/// others move. 1 to 200 codes.
///
/// `keep_state` keeps the state of each task, as for one task
/// (KAIROS-A-0097).
#[utoipa::path(
    post,
    path = "/api/tasks/move",
    tag = "tasks",
    request_body = dto::MoveTasksRequest,
    responses(
        (status = 200, description = "The tasks that moved and the tasks that did not", body = dto::MoveTasksResult),
        (status = 404, description = "Unknown board", body = dto::ErrorEnvelope),
        (status = 422, description = "VALIDATION: no code, or more than 200", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn move_tasks(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    ApiJson(body): ApiJson<dto::MoveTasksRequest>,
) -> Result<Json<dto::MoveTasksResult>, ApiError> {
    let slug = tenant.slug.clone();
    let result = state
        .blocking
        .run(&tenant.slug, move |conn| {
            move_many(
                conn,
                &auth,
                &slug,
                &body.short_codes,
                &body.board,
                boards::MoveOptions {
                    rename: body.rename,
                    keep_state: body.keep_state,
                },
            )
        })
        .await?;
    Ok(Json(result))
}

/// Move a task to another column (requires `transition_items` on the
/// task's board). The creator of the task gets no right here
/// (COLLIERY-T-0228).
#[utoipa::path(
    post,
    path = "/api/tasks/{short_code}/transition",
    tag = "tasks",
    params(("short_code" = String, Path, description = "Task short code"), ("Idempotency-Key" = Option<String>, Header, description = crate::api::idempotency::HEADER_DOC)),
    request_body = dto::TransitionRequest,
    responses(
        (status = 200, description = "Transitioned (new column)", body = dto::Task),
        (status = 403, description = "Missing capability", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 409, description = "REQUEST_KEY_REUSED: the Idempotency-Key was used for a different request", body = dto::ErrorEnvelope),
        (status = 422, description = "Invalid transition; details.allowed_targets lists valid moves", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn transition_task(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
    idempotency: crate::api::idempotency::IdempotencyKey,
    ApiJson(body): ApiJson<dto::TransitionRequest>,
) -> Result<crate::api::idempotency::Answer<dto::Task>, ApiError> {
    let keyed = idempotency.bind(&body)?;
    let to_column_id = parse_uuid(&body.to_column_id, "to_column_id")?;
    let user = auth.user_id;
    let slug = tenant.slug.clone();
    let transitioned = state
        .blocking
        .run(&tenant.slug, move |conn| {
            crate::api::idempotency::run(conn, keyed, StatusCode::OK, |conn| {
                let task = load(conn, &short_code, Liveness::LiveOnly)?;
                // KAIROS-T-0774: a move to the column before is a move back,
                // with its own rule (the claimant or a board manager). The
                // board drags a card back through this route.
                if boards::back_column(conn, task.board_id, task.column_id)
                    .map_err(ApiError::internal)?
                    .is_some_and(|(id, _)| id == to_column_id)
                {
                    crate::move_back::move_back(conn, &auth, &slug, task.id, task.board_id)?;
                    let task = load(conn, &short_code, Liveness::LiveOnly)?.into_dto();
                    return embed(conn, task);
                }
                // NOT an edit (COLLIERY-T-0228): creation grants no right here.
                // The creator of an item needs this capability as all others do,
                // because a team controls its own plan (COLLIERY-T-0218).
                require_capability(conn, &slug, Some(task.board_id), user, "transition_items")?;
                // KAIROS-T-0428: an agent's triage of intake.
                let triaged = crate::agent_triage::check(
                    conn,
                    &auth,
                    task.id,
                    crate::agent_triage::TriageMove::Column(to_column_id),
                )?;
                crate::claims::note(conn, task.id, user)?;
                boards::transition_task(conn, task.id, to_column_id, user)
                    .map_err(map_board_error)?;
                crate::agent_triage::record(conn, &auth, task.id, triaged)?;
                // KAIROS-T-0371, KAIROS-T-0565: the WIP limit and the open
                // blockers.
                crate::claims::note_task_move(conn, task.id, to_column_id, &short_code)?;
                let task = load(conn, &short_code, Liveness::LiveOnly)?.into_dto();
                embed(conn, task)
            })
        })
        .await?;
    Ok(transitioned)
}

/// Give the claim of a task in Active to a person (KAIROS-T-0359,
/// KAIROS-A-0024). `to` is a user id, an email or a user name of a person
/// of the organization, or `me`. The task stays in Active, and the person
/// gets the claim. A service account cannot have a claim.
///
/// The person must hold `transition_items` on the board of the task
/// (KAIROS-T-0530). The team of the board gives it, and so do a grant and
/// the organization admin role. Else the answer is 422 VALIDATION on `to`.
///
/// The person who has the claim may hand it off. Any other caller needs
/// `transition_items` on the board of the task. That capability moves the
/// task into and out of Active. The creator of the task gets no right
/// here.
#[utoipa::path(
    post,
    path = "/api/tasks/{short_code}/hand-off",
    tag = "tasks",
    params(("short_code" = String, Path, description = "Task short code")),
    request_body = dto::HandOffRequest,
    responses(
        (status = 200, description = "The person has the claim", body = dto::Task),
        (status = 403, description = "The caller does not have the claim and does not have transition_items", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 409, description = "The person has the claim already", body = dto::ErrorEnvelope),
        (status = 422, description = "NOT_CLAIMABLE (the task is not in Active), or VALIDATION (`to` is not a person of the organization, or does not hold transition_items on the board of the task)", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn hand_off_task(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
    ApiJson(body): ApiJson<dto::HandOffRequest>,
) -> Result<Json<dto::Task>, ApiError> {
    let user = auth.user_id;
    let slug = tenant.slug.clone();
    let task = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let task = load(conn, &short_code, Liveness::LiveOnly)?;
            crate::claims::require_claim_change(conn, &slug, task.id, task.board_id, user)?;
            let to = crate::claims::resolve_person(conn, &slug, &body.to, user)?;
            crate::claims::require_claim_target(
                conn,
                &slug,
                task.board_id,
                to,
                &body.to,
                &short_code,
            )?;
            kairos_db::task_claims::hand_off(conn, task.id, to, user)
                .map_err(crate::claims::map_claim_error)?;
            let task = load(conn, &short_code, Liveness::LiveOnly)?.into_dto();
            embed(conn, task)
        })
        .await?;
    Ok(Json(task))
}

/// The persons who can get the claim of a task (KAIROS-T-0530). Each
/// person holds `transition_items` on the board of the task. The team of
/// the board gives it, and so do a grant and the organization admin role.
/// The list is in the order of the email. It has no service account.
///
/// Each member of the organization can read the list, as with the
/// members of a board (KAIROS-A-0006).
#[utoipa::path(
    get,
    path = "/api/tasks/{short_code}/hand-off-targets",
    tag = "tasks",
    params(("short_code" = String, Path, description = "Task short code")),
    responses(
        (status = 200, description = "The persons who can get the claim", body = [dto::HandOffTarget]),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn hand_off_targets(
    State(state): State<AppState>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
) -> Result<Json<Vec<dto::HandOffTarget>>, ApiError> {
    let slug = tenant.slug.clone();
    let targets = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let task = load(conn, &short_code, Liveness::LiveOnly)?;
            crate::claims::hand_off_targets(conn, &slug, task.board_id)
        })
        .await?;
    Ok(Json(targets))
}

/// Take the claim of a task in Active that has no claim (KAIROS-T-0528).
/// The caller must be a person. The claim names the caller, with the agent
/// key of the request when an agent made it (KAIROS-A-0024).
///
/// Requires `transition_items` on the board of the task (KAIROS-T-0642):
/// the edit rule gives no claim. No body.
#[utoipa::path(
    post,
    path = "/api/tasks/{short_code}/claim",
    tag = "tasks",
    params(("short_code" = String, Path, description = "Task short code")),
    responses(
        (status = 200, description = "The caller has the claim", body = dto::Task),
        (status = 403, description = "The caller does not hold transition_items on the board of the task", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 409, description = "CLAIMED (a different person has the claim; the details name the holder), or CONFLICT (the caller has it already)", body = dto::ErrorEnvelope),
        (status = 422, description = "NOT_CLAIMABLE (the task is not in Active), or VALIDATION (the caller is a service account)", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn claim_task(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
) -> Result<Json<dto::Task>, ApiError> {
    let user = auth.user_id;
    let slug = tenant.slug.clone();
    let task = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let task = load(conn, &short_code, Liveness::LiveOnly)?;
            crate::claims::require_claim_take(conn, &slug, task.board_id, user)?;
            kairos_db::task_claims::claim(conn, task.id, user)
                .map_err(crate::claims::map_claim_error)?;
            let task = load(conn, &short_code, Liveness::LiveOnly)?.into_dto();
            embed(conn, task)
        })
        .await?;
    Ok(Json(task))
}

/// End the claim of a task in Active (KAIROS-T-0359, KAIROS-A-0024). The
/// task stays in Active with no claim. It is free for anyone: a claim
/// (`POST .../claim`) or a move to Active takes it.
///
/// The person who has the claim may release it. Any other caller needs
/// `transition_items` on the board of the task. No body.
#[utoipa::path(
    post,
    path = "/api/tasks/{short_code}/release",
    tag = "tasks",
    params(("short_code" = String, Path, description = "Task short code")),
    responses(
        (status = 200, description = "The task has no claim", body = dto::Task),
        (status = 403, description = "The caller does not have the claim and does not have transition_items", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 422, description = "NOT_CLAIMABLE (the task is not in Active), or NO_CLAIM (the task has no claim)", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn release_task(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
) -> Result<Json<dto::Task>, ApiError> {
    let user = auth.user_id;
    let slug = tenant.slug.clone();
    let task = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let task = load(conn, &short_code, Liveness::LiveOnly)?;
            crate::claims::require_claim_change(conn, &slug, task.id, task.board_id, user)?;
            kairos_db::task_claims::release(conn, task.id, user)
                .map_err(crate::claims::map_claim_error)?;
            let task = load(conn, &short_code, Liveness::LiveOnly)?.into_dto();
            embed(conn, task)
        })
        .await?;
    Ok(Json(task))
}

/// Cancel a task (KAIROS-T-0362): a "won't do", with a reason. The task
/// moves to the done column of its board, and it gets the cancel mark
/// with the reason. The transition rules of the board do not apply. You
/// can cancel a task from each column that is not done. A cancel ends the
/// claim of the task.
///
/// A move of the task out of the done column removes the mark. The
/// history keeps the reason (the activity row `cancel`).
///
/// Requires `transition_items` on the board of the task, the capability
/// of a move. The creator of the task gets no right here.
#[utoipa::path(
    post,
    path = "/api/tasks/{short_code}/cancel",
    tag = "tasks",
    params(("short_code" = String, Path, description = "Task short code")),
    request_body = dto::CancelTaskRequest,
    responses(
        (status = 200, description = "Cancelled: the task is in the done column, with the mark", body = dto::Task),
        (status = 403, description = "Missing capability", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 422, description = "VALIDATION (`reason` is empty; details.field names it), TASK_DONE (the task is in a done column), or NO_DONE_COLUMN (the board has no done column)", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn cancel_task(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
    ApiJson(body): ApiJson<dto::CancelTaskRequest>,
) -> Result<Json<dto::Task>, ApiError> {
    let user = auth.user_id;
    let slug = tenant.slug.clone();
    let task = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let task = load(conn, &short_code, Liveness::LiveOnly)?;
            // KAIROS-T-0456: a cancel is a triage of intake (won't do).
            let triaged = crate::agent_triage::check(
                conn,
                &auth,
                task.id,
                crate::agent_triage::TriageMove::Cancel,
            )?;
            crate::cancel::cancel(conn, &slug, task.id, task.board_id, &body.reason, user)?;
            crate::agent_triage::record(conn, &auth, task.id, triaged)?;
            let task = load(conn, &task.short_code, Liveness::LiveOnly)?.into_dto();
            embed(conn, task)
        })
        .await?;
    Ok(Json(task))
}

/// Reopen a done task (KAIROS-T-0564): a completed task or a cancelled
/// task. The task moves to the first column of its board that is not done,
/// by position. On a seeded delivery board, that column is Backlog.
///
/// The transition rules of the board do not apply. The board policy
/// `parent_gate` applies to that column, as for a transition. The reopen
/// removes the cancel mark, and the history keeps the reason. The event is
/// `item_transitioned`. No body.
///
/// Requires `transition_items` on the board of the task, the capability
/// of a move. The creator of the task gets no right here.
#[utoipa::path(
    post,
    path = "/api/tasks/{short_code}/reopen",
    tag = "tasks",
    params(("short_code" = String, Path, description = "Task short code")),
    responses(
        (status = 200, description = "Reopened: the task is in the first column that is not done", body = dto::Task),
        (status = 403, description = "Missing capability", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 422, description = "TASK_NOT_DONE (the task is not in a done column), NO_OPEN_COLUMN (each column of the board is done), or PARENT_NOT_ACTIVE (the column holds claims and the initiative is not active)", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn reopen_task(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
) -> Result<Json<dto::Task>, ApiError> {
    let user = auth.user_id;
    let slug = tenant.slug.clone();
    let task = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let task = load(conn, &short_code, Liveness::LiveOnly)?;
            crate::reopen::reopen(conn, &slug, task.id, task.board_id, user)?;
            let task = load(conn, &task.short_code, Liveness::LiveOnly)?.into_dto();
            embed(conn, task)
        })
        .await?;
    Ok(Json(task))
}

/// Move a task back one column (KAIROS-T-0774): Active → Todo, Todo →
/// Backlog, after a false start. The target is the first column, by
/// position, with a transition into the column of the task. The board
/// needs no transition for the move. A move out of Active ends the claim.
/// No body.
///
/// Requires `transition_items` on the board. Only the claimant moves a
/// claimed task back. A board manager (`configure_boards`) can move back
/// the task of a different person. A done task comes back by a reopen.
#[utoipa::path(
    post,
    path = "/api/tasks/{short_code}/back",
    tag = "tasks",
    params(("short_code" = String, Path, description = "Task short code")),
    responses(
        (status = 200, description = "Moved back: the task is in the column before", body = dto::Task),
        (status = 403, description = "Missing capability, or CLAIMED (a different person has the claim, and the caller is not a board manager)", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 422, description = "TASK_DONE (reopen it instead), or NO_COLUMN_BACK (no column comes before)", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn move_task_back(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
) -> Result<Json<dto::Task>, ApiError> {
    let slug = tenant.slug.clone();
    let task = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let task = load(conn, &short_code, Liveness::LiveOnly)?;
            crate::move_back::move_back(conn, &auth, &slug, task.id, task.board_id)?;
            let task = load(conn, &task.short_code, Liveness::LiveOnly)?.into_dto();
            embed(conn, task)
        })
        .await?;
    Ok(Json(task))
}

/// Delete an archived task for good (KAIROS-T-0362). Nothing can bring it
/// back. Archive the task first (`DELETE /api/tasks/{short_code}`). Kairos
/// refuses a live task with `TASK_LIVE` (KAIROS-T-0570).
///
/// The purge removes these rows of the task:
///
/// - the task, its history and its metadata;
/// - its edges and its edge proposals;
/// - its forge links, its external references and its embeddings;
/// - its retired codes and its forge intake row;
/// - its claim and its cancel mark.
///
/// The items at the other end of the edges stay. The activity rows about
/// the task stay. One new row (`purge`) names the code and the title. A
/// new import of the issue of an intake task makes a task again.
///
/// This is a separate route, and not a flag of `DELETE`. `DELETE`
/// archives. A purge must not be one query parameter away from an
/// archive.
///
/// Requires `purge` on the board of the task. Team membership does not
/// give it, and `manage_tasks` is not enough. An organization admin has
/// it. The creator of the task gets no right here.
///
/// Intake is a
/// support-lane task in the entry column. Kairos refuses an agent's purge
/// of intake with `AGENT_TRIAGE_OFF` while the board lets a person decide
/// (KAIROS-T-0537). Send the current code. The route does not follow a
/// retired code.
#[utoipa::path(
    post,
    path = "/api/tasks/{short_code}/purge",
    tag = "tasks",
    params(("short_code" = String, Path, description = "Task short code (the current code)")),
    responses(
        (status = 200, description = "Deleted for good", body = dto::PurgeTaskResponse),
        (status = 403, description = "Missing purge on the board of the task, or AGENT_TRIAGE_OFF (an agent's purge of intake)", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 422, description = "TASK_LIVE: the task is not archived. Archive it first", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn purge_task(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
) -> Result<Json<dto::PurgeTaskResponse>, ApiError> {
    let slug = tenant.slug.clone();
    let purged = state
        .blocking
        .run(&tenant.slug, move |conn| {
            purge(conn, &slug, &short_code, &auth)
        })
        .await?;
    Ok(Json(purged))
}

/// The ONE purge of the server: REST `POST /api/tasks/{short_code}/purge`
/// and MCP `purge_task`. The task by its current code (no retired code),
/// `purge` on its board, an archived task (KAIROS-T-0570), the triage gate
/// of intake (KAIROS-T-0537), and the purge.
pub(crate) fn purge(
    conn: &mut PgConnection,
    slug: &str,
    short_code: &str,
    auth: &AuthContext,
) -> Result<dto::PurgeTaskResponse, ApiError> {
    use kairos_db::schema::tasks::dsl;
    let user = auth.user_id;
    let found: Option<(Uuid, Uuid, Option<chrono::DateTime<chrono::Utc>>)> = dsl::tasks
        .filter(dsl::short_code.eq(short_code))
        .select((dsl::id, dsl::board_id, dsl::deleted_at))
        .first(conn)
        .optional()
        .map_err(ApiError::internal)?;
    let Some((task_id, board_id, archived_at)) = found else {
        return Err(ApiError::not_found(format!(
            "No task has the code {short_code}. Send the current code of the task."
        ))
        .with_details(json!({ "field": "short_code" })));
    };
    require_capability(conn, slug, Some(board_id), user, kairos_core::abac::PURGE)?;
    if archived_at.is_none() {
        return Err(ApiError::unprocessable(
            "TASK_LIVE",
            format!(
                "The task {short_code} is live. Archive it first, and then purge it. \
                 A restore brings back an archived task, and no restore brings back a \
                 purged task."
            ),
        ));
    }
    // KAIROS-T-0537: a purge of intake is a triage (won't do). An archived
    // task keeps its column, so the gate reads it as for a live task.
    let triaged =
        crate::agent_triage::check(conn, auth, task_id, crate::agent_triage::TriageMove::Cancel)?;
    let purged = kairos_db::purge::purge_task(conn, task_id, user).map_err(|e| match e {
        kairos_db::purge::PurgeError::TaskNotFound(_) => {
            ApiError::not_found(e.to_string()).with_details(json!({ "field": "short_code" }))
        }
        kairos_db::purge::PurgeError::Database(db) => ApiError::internal(db),
    })?;
    crate::agent_triage::record(conn, auth, task_id, triaged)?;
    Ok(dto::PurgeTaskResponse {
        short_code: purged.short_code,
        title: purged.title,
    })
}

#[cfg(test)]
mod task_create_access_tests {
    //! COLLIERY-T-0218: the lane half of the create rule, with no database.
    //! The capability half needs one and is covered by
    //! `tests/file_backlog.rs`.
    use super::*;

    #[test]
    fn a_manager_keeps_the_defaults_of_kairos_t_0077() {
        let manager = TaskCreateAccess::Manager;
        assert_eq!(manager.work_class(None, TaskType::Task), WorkClass::Planned);
        assert_eq!(manager.work_class(None, TaskType::Bug), WorkClass::Planned);
        assert_eq!(
            manager.work_class(None, TaskType::Support),
            WorkClass::Support
        );
    }

    #[test]
    fn a_manager_gets_the_work_class_they_sent() {
        let manager = TaskCreateAccess::Manager;
        assert_eq!(
            manager.work_class(Some(WorkClass::Support), TaskType::Task),
            WorkClass::Support
        );
        assert_eq!(
            manager.work_class(Some(WorkClass::Planned), TaskType::Support),
            WorkClass::Planned
        );
    }

    #[test]
    fn a_request_is_support_for_every_task_type() {
        let request = TaskCreateAccess::Request;
        for task_type in TaskType::ALL {
            assert_eq!(
                request.work_class(None, *task_type),
                WorkClass::Support,
                "{task_type:?}"
            );
            assert_eq!(
                request.work_class(Some(WorkClass::Support), *task_type),
                WorkClass::Support,
                "{task_type:?}"
            );
        }
    }
}
