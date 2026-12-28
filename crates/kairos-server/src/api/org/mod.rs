//! The KAIROS-T-0019 organizational + admin endpoint families
//! (KAIROS-S-0005): boards (+columns/transitions/items/members), teams
//! (+members), delivery streams (+teams), organization membership, and
//! deployment-admin tenant provisioning.
//!
//! Follows the T-0018 handler pattern from [`super`] (one module per
//! family, DTOs from `kairos_client::types_org`, every write in one
//! blocking-pool closure with the ABAC check on the same connection).
//! Gating (decisions recorded in KAIROS-T-0019):
//!
//! - board config writes (PATCH board, columns, transitions):
//!   `configure_boards` on that board (A-0006);
//! - board member/capability writes: `administer_members` on that board;
//! - board create, teams, team members, repository delete: the structure
//!   of the organization → org admin, or `manage_structure` at the
//!   organization (KAIROS-T-0337, [`super::require_structure`]);
//! - grants of `manage_structure` ([`structure_grants`]): org admin only;
//! - streams, org membership: tenant-wide config → org-admin-only (the
//!   A-0006 fallback; the 403 names the pseudo-capability with
//!   `board_id: null`);
//! - reads stay open tenant-wide;
//! - `/api/admin/tenants` ([`admin`]) is cross-tenant: registered OUTSIDE
//!   the tenant middleware, gated by `KAIROS_DEPLOYMENT_ADMINS`.

pub mod admin;
pub mod boards;
pub mod code_index_query;
pub mod code_index_settings;
pub mod code_indexes;
pub mod dictionary;
pub mod dispatch;
pub mod flow;
pub mod forge;
pub mod jobs;
pub mod members;
pub mod org_read_tokens;
pub mod repositories;
pub mod repository_credentials;
pub mod repository_write_tokens;
pub mod retention;
pub mod sites;
pub mod streams;
pub mod structure_grants;
pub mod team_pages;
pub mod teams;
pub mod user_grants;

use axum::Router;
use diesel::pg::PgConnection;
use diesel::prelude::*;
use kairos_core::board::ColumnRuleError;
use kairos_db::models::boards::Board;
use kairos_db::{AbacError, BoardError};
use serde_json::json;
use uuid::Uuid;

use crate::app::AppState;
use crate::error::ApiError;

/// The tenant-scoped T-0019 families, merged (mounted behind the full
/// auth → tenant middleware stack; [`admin`] is registered separately).
pub fn router() -> Router<AppState> {
    Router::new()
        .merge(boards::router())
        .merge(flow::router())
        .merge(dispatch::router())
        .merge(forge::router())
        .merge(repositories::router())
        .merge(code_indexes::router())
        // KAIROS-T-0406: the published site of a repository.
        .merge(sites::router())
        .merge(code_index_settings::router())
        // KAIROS-T-0631: the retention settings and the last pass.
        .merge(retention::router())
        // KAIROS-T-0734: the dictionary of the organization (KAIROS-A-0079).
        .merge(dictionary::router())
        // KAIROS-T-0576: the job queue for an organization admin.
        .merge(jobs::router())
        .merge(code_index_query::router())
        .merge(repository_credentials::router())
        // KAIROS-T-0431: the read token of the organization for each host.
        .merge(org_read_tokens::router())
        .merge(repository_write_tokens::router())
        .merge(teams::router())
        .merge(team_pages::router())
        .merge(streams::router())
        .merge(structure_grants::router())
        .merge(members::router())
        .merge(user_grants::router())
}

// ---------------------------------------------------------------------------
// Capability vocabulary (KAIROS-A-0006, validated at the API layer)
// ---------------------------------------------------------------------------

/// The fixed A-0006 capability vocabulary plus its glob forms — the values
/// a grant may carry. ONE source of truth: `kairos_core::abac::{CAPABILITIES,
/// GLOBS}` (KAIROS-T-0116 removed the duplicated list). The ABAC layer
/// stores free text (extensible by design); the API layer is where the
/// vocabulary is enforced.
fn capability_vocabulary() -> impl Iterator<Item = &'static str> {
    kairos_core::abac::CAPABILITIES
        .iter()
        .chain(kairos_core::abac::GLOBS.iter())
        .copied()
}

/// 422 `VALIDATION` unless every entry is in the A-0006 vocabulary (list
/// must be non-empty).
pub fn validate_capabilities(capabilities: &[String]) -> Result<(), ApiError> {
    if capabilities.is_empty() {
        return Err(ApiError::validation(
            "The list capabilities is empty. Send one capability or more.",
        )
        .with_details(json!({ "field": "capabilities" })));
    }
    for capability in capabilities {
        // KAIROS-T-0337: `manage_structure` is not a board capability. Its
        // grants have their own route, and the refusal says where.
        if capability == kairos_core::abac::MANAGE_STRUCTURE {
            return Err(ApiError::validation(format!(
                "{capability:?} is not a board capability. An organization admin grants it \
                 with POST /api/structure-grants (on the organization or on one board), with \
                 `kairos grants add`, or with the MCP tool grant_capability."
            ))
            .with_details(json!({ "field": "capabilities" })));
        }
        // KAIROS-A-0094: the right on documents and ADRs is not a grant.
        if kairos_core::abac::REMOVED_DOC_CAPABILITIES.contains(&capability.as_str())
            || capability == kairos_core::abac::WRITE_DOCS
        {
            return Err(ApiError::validation(format!(
                "{capability:?} is not a board capability. A member of a team writes the \
                 documents and the ADRs of the team. To give a person that right, add the \
                 person to the team."
            ))
            .with_details(json!({ "field": "capabilities" })));
        }
        if !capability_vocabulary().any(|known| known == capability.as_str()) {
            return Err(ApiError::validation(format!(
                "{capability:?} is not a capability. The capabilities are: {}.",
                capability_vocabulary().collect::<Vec<_>>().join(", ")
            ))
            .with_details(json!({ "field": "capabilities" })));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Shared loading + error mapping
// ---------------------------------------------------------------------------

/// 422 `VALIDATION` for a slug that does not have the form of a slug
/// (COLLIERY-T-0258, COLLIERY-T-0260, [`kairos_core::slug::is_valid_slug`]).
/// `kind` is `board`, `team` or `delivery stream`. The refusal gives the
/// rule. The check is for a slug that the caller sent: the server does not
/// apply it to the slug `<team-slug>-delivery` that it makes with a team.
pub fn check_slug_form(kind: &str, slug: &str) -> Result<(), ApiError> {
    if kairos_core::slug::is_valid_slug(slug) {
        return Ok(());
    }
    Err(ApiError::validation(format!(
        "The {kind} slug {slug:?} is not correct. A {kind} slug must match {}, and it cannot \
         have the form of a UUID. Send a different slug.",
        kairos_core::slug::SLUG_RULE
    ))
    .with_details(json!({ "field": "slug" })))
}

/// The release that refuses a slug of a template or of a metadata
/// definition that breaks the rule of the slugs (KAIROS-T-0884,
/// KAIROS-T-0889). The server took each text before 0.27.0, so 0.27, 0.28
/// and 0.29 take it with a warning (KAIROS-A-0088). Then the writes call
/// [`check_slug_form`].
pub const LOOSE_SLUG_REFUSED_IN: &str = "0.30.0";

/// The warning for a slug of a `kind` that breaks the rule, `None` for a
/// correct one. Pure, host-tested.
fn loose_slug_warning(kind: &str, slug: &str) -> Option<String> {
    (!kairos_core::slug::is_valid_slug(slug)).then(|| {
        format!(
            "The {kind} slug {slug:?} is not correct. A {kind} slug must match {}, and it \
             cannot have the form of a UUID. Kairos refuses it from {LOOSE_SLUG_REFUSED_IN}. \
             Send a different slug.",
            kairos_core::slug::SLUG_RULE
        )
    })
}

/// Note a slug of a `kind` (`template`, `metadata definition`) that breaks
/// the rule: the answer of the write has the warning, on REST and on MCP.
pub fn note_loose_slug(kind: &str, slug: &str) {
    if let Some(text) = loose_slug_warning(kind, slug) {
        crate::claims::note_deprecated(&text, &format!("Warning: {text}"));
    }
}

/// [`check_slug_form`] for a team, and the slug must not be one of the names
/// that the docs sites use as path segments (KAIROS-T-0403,
/// [`kairos_core::slug::SITE_RESERVED_SLUGS`]).
pub fn check_team_slug(slug: &str) -> Result<(), ApiError> {
    check_slug_form("team", slug)?;
    if kairos_core::slug::is_site_reserved(slug) {
        return Err(ApiError::validation(format!(
            "You cannot use the team slug {slug:?}: the docs sites use {} in their paths. \
             Send a different slug.",
            kairos_core::slug::SITE_RESERVED_SLUGS.join(", ")
        ))
        .with_details(json!({ "field": "slug" })));
    }
    Ok(())
}

/// Load a live board by id, or 404.
pub fn load_board(conn: &mut PgConnection, board_id: Uuid) -> Result<Board, ApiError> {
    use kairos_db::schema::boards::dsl;
    dsl::boards
        .filter(dsl::id.eq(board_id))
        .filter(dsl::deleted_at.is_null())
        .select(Board::as_select())
        .first(conn)
        .optional()
        .map_err(ApiError::internal)?
        .ok_or_else(|| {
            ApiError::not_found(format!("No live board has the id {board_id}."))
                .with_details(json!({ "field": "board" }))
        })
}

/// Load a live board by a reference, or 404 (COLLIERY-T-0265). The
/// reference is the slug or the id of the board, as for
/// [`crate::api::board_id_by_ref`]: the function reads a reference with the
/// form of a UUID as an id, and each other reference as a slug. The READ
/// routes of a board use it, so that a client that has the slug of a board
/// does not read the list of the boards. The write routes take the id only:
/// a write can change the slug.
pub fn load_board_by_ref(conn: &mut PgConnection, reference: &str) -> Result<Board, ApiError> {
    // KAIROS-T-0689: the forms of crate::references::BOARD_FORMS.
    let reference = crate::references::text(reference);
    // An id gets the refusal that names the id.
    if let Ok(board_id) = Uuid::parse_str(reference) {
        return load_board(conn, board_id);
    }
    crate::references::board(conn, reference)?.ok_or_else(|| {
        ApiError::not_found(format!(
            "No live board has the slug or the id {reference:?}."
        ))
        .with_details(json!({ "field": "board" }))
    })
}

/// How many LIVE workflow items (strategies/initiatives/tasks/ADRs) sit on
/// `board_id`. Non-zero blocks team and board deletion (422
/// `BOARD_NOT_EMPTY`).
///
/// KAIROS-I-0012 (Dylan, 2026-09-22: "all cards must be archived or moved
/// to delete a team"): soft-deleted rows no longer count. They used to,
/// on the T-0010 argument that a deleted item still holds the FK and
/// would orphan on restore — but no restore path exists, so the rule made
/// every team permanent once a card had touched its board. Deleted items
/// keep their FK to the (also soft-deleted) board; a restore must refuse
/// while the board is gone.
///
/// `remove_column` used to be the exception that counted archived rows
/// too, because `column_id` has no `ON DELETE` clause and a hard delete
/// would simply have failed. KAIROS-T-0161 removed the exception by
/// removing its cause: a column is soft-deleted now, so the FK survives
/// and `count_items_in_column` asks the same question this does — is
/// there still LIVE work here? (ADR-20 rule 5.) The two counts differ
/// only in scope, a column versus a whole board.
pub fn count_live_board_items(conn: &mut PgConnection, board_id: Uuid) -> Result<i64, ApiError> {
    use kairos_db::schema::{adrs, initiatives, strategies, tasks};

    let mut total: i64 = 0;
    total += strategies::table
        .filter(strategies::board_id.eq(board_id))
        .filter(strategies::deleted_at.is_null())
        .count()
        .get_result::<i64>(conn)
        .map_err(ApiError::internal)?;
    total += initiatives::table
        .filter(initiatives::board_id.eq(board_id))
        .filter(initiatives::deleted_at.is_null())
        .count()
        .get_result::<i64>(conn)
        .map_err(ApiError::internal)?;
    total += tasks::table
        .filter(tasks::board_id.eq(board_id))
        .filter(tasks::deleted_at.is_null())
        .count()
        .get_result::<i64>(conn)
        .map_err(ApiError::internal)?;
    total += adrs::table
        .filter(adrs::board_id.eq(board_id))
        .filter(adrs::deleted_at.is_null())
        .count()
        .get_result::<i64>(conn)
        .map_err(ApiError::internal)?;
    Ok(total)
}

/// Refuse the delete of a team that OWNS live documents or ADRs
/// (KAIROS-A-0094): 422 `TEAM_OWNS_DOCS`. Each one has an owner, and a
/// deleted team is none. `details.items` has 20 short codes at most.
///
/// Call it in the transaction of the delete, after
/// `kairos_db::boards_for_team_delete`, which locks the team: no document can
/// get this owner between the check and the delete.
pub fn check_team_owns_no_docs(
    conn: &mut PgConnection,
    team_id: Uuid,
    team_name: &str,
) -> Result<(), ApiError> {
    let docs = kairos_db::items::live_docs_of_team(conn, team_id).map_err(ApiError::internal)?;
    if docs.is_empty() {
        return Ok(());
    }
    let count = docs.len();
    let named: Vec<String> = docs.into_iter().take(20).collect();
    Err(ApiError::unprocessable(
        "TEAM_OWNS_DOCS",
        format!(
            "The team {team_name:?} owns {count} live document{} or ADR{}: [{}]. Archive each \
             one, or give a document to a different owner (PATCH \
             /api/documents/{{code}}/owner). Then delete the team.",
            if count == 1 { "" } else { "s" },
            if count == 1 { "" } else { "s" },
            named.join(", ")
        ),
    )
    .with_details(serde_json::json!({
        "team_id": team_id,
        "item_count": count,
        "items": named,
    })))
}

/// The short codes of the live cards on `board_id` (at most `limit`), for
/// a `BOARD_NOT_EMPTY` refusal that names what to move or delete.
pub fn live_board_item_codes(
    conn: &mut PgConnection,
    board_id: Uuid,
    limit: i64,
) -> Result<Vec<String>, ApiError> {
    use kairos_db::schema::{adrs, initiatives, strategies, tasks};
    let mut codes: Vec<String> = strategies::table
        .filter(strategies::board_id.eq(board_id))
        .filter(strategies::deleted_at.is_null())
        .order(strategies::short_code.asc())
        .select(strategies::short_code)
        .load::<String>(conn)
        .map_err(ApiError::internal)?;
    codes.extend(
        initiatives::table
            .filter(initiatives::board_id.eq(board_id))
            .filter(initiatives::deleted_at.is_null())
            .order(initiatives::short_code.asc())
            .select(initiatives::short_code)
            .load::<String>(conn)
            .map_err(ApiError::internal)?,
    );
    codes.extend(
        tasks::table
            .filter(tasks::board_id.eq(board_id))
            .filter(tasks::deleted_at.is_null())
            .order(tasks::short_code.asc())
            .select(tasks::short_code)
            .load::<String>(conn)
            .map_err(ApiError::internal)?,
    );
    codes.extend(
        adrs::table
            .filter(adrs::board_id.eq(board_id))
            .filter(adrs::deleted_at.is_null())
            .order(adrs::short_code.asc())
            .select(adrs::short_code)
            .load::<String>(conn)
            .map_err(ApiError::internal)?,
    );
    codes.truncate(limit.max(0) as usize);
    Ok(codes)
}

/// Run `f` inside ONE database transaction, keeping `ApiError` as the
/// handler error type (diesel's `transaction` needs `From<DieselError>`,
/// which `ApiError` deliberately does not implement — internal mapping
/// stays explicit).
pub fn run_in_transaction<T, F>(conn: &mut PgConnection, f: F) -> Result<T, ApiError>
where
    F: FnOnce(&mut PgConnection) -> Result<T, ApiError>,
{
    enum TxError {
        Api(ApiError),
        Db(diesel::result::Error),
    }
    impl From<diesel::result::Error> for TxError {
        fn from(e: diesel::result::Error) -> Self {
            TxError::Db(e)
        }
    }
    match conn.transaction::<_, TxError, _>(|conn| f(conn).map_err(TxError::Api)) {
        Ok(value) => Ok(value),
        Err(TxError::Api(e)) => Err(e),
        Err(TxError::Db(e)) => Err(ApiError::internal(e)),
    }
}

/// Whether a diesel error is a unique-constraint violation (mapped to 409
/// `CONFLICT` at call sites where the colliding value is a client input,
/// e.g. team/board/stream slugs).
pub fn is_unique_violation(e: &diesel::result::Error) -> bool {
    matches!(
        e,
        diesel::result::Error::DatabaseError(diesel::result::DatabaseErrorKind::UniqueViolation, _)
    )
}

/// [`BoardError`] → HTTP for the BOARD CONFIGURATION endpoints (columns /
/// transitions / board creation), where T-0010's typed rule errors are
/// client mistakes: `COLUMN_NOT_EMPTY`, `DUPLICATE_COLUMN_NAME`,
/// `DUPLICATE_COLUMN_POSITION`, `DUPLICATE_TRANSITION` (all 422); path ids
/// that resolve to nothing are 404; malformed body references are 422
/// `VALIDATION`.
pub fn map_config_error(e: BoardError) -> ApiError {
    match e {
        BoardError::BoardNotFound(id) => {
            ApiError::not_found(format!("No live board has the id {id}."))
                .with_details(json!({ "field": "board" }))
        }
        BoardError::ColumnNotFound(id) => {
            ApiError::not_found(format!("The column {id} does not exist."))
                .with_details(json!({ "field": "column" }))
        }
        BoardError::TransitionNotFound { board_id, from, to } => ApiError::not_found(format!(
            "The board {board_id} has no transition from {from} to {to}."
        ))
        .with_details(json!({
            "field": "from_column_id",
            "fields": ["from_column_id", "to_column_id"],
        })),
        BoardError::Rule(rule) => map_column_rule_error(rule),
        // COLLIERY-T-0230: the caller left out the team of a delivery
        // board. That is a mistake in the request, so it is a 422 that says
        // which field to send.
        e @ BoardError::DeliveryBoardNeedsTeam => {
            ApiError::validation(e.to_string()).with_details(json!({ "field": "team_id" }))
        }
        // COLLIERY-T-0240: a rule of the data, so a 422 with its own code.
        // The details name the board that the team has.
        BoardError::TeamHasDeliveryBoard {
            team_id,
            board_id,
            ref board_name,
            ref board_slug,
        } => {
            ApiError::unprocessable("TEAM_HAS_DELIVERY_BOARD", e.to_string()).with_details(json!({
                "team_id": team_id,
                "board": { "id": board_id, "name": board_name, "slug": board_slug },
            }))
        }
        // COLLIERY-T-3102: a team has at most one ADR board. The same form
        // as TEAM_HAS_DELIVERY_BOARD.
        BoardError::TeamHasAdrBoard {
            team_id,
            board_id,
            ref board_name,
            ref board_slug,
        } => ApiError::unprocessable("TEAM_HAS_ADR_BOARD", e.to_string()).with_details(json!({
            "team_id": team_id,
            "board": { "id": board_id, "name": board_name, "slug": board_slug },
        })),
        BoardError::TeamAdrBoardPrefix { ref expected, .. } => ApiError::validation(e.to_string())
            .with_details(json!({ "field": "code_prefix", "expected": expected })),
        // COLLIERY-T-0241.
        BoardError::LastDeliveryBoard {
            board_id,
            team_id,
            ref team_name,
        } => ApiError::unprocessable("LAST_DELIVERY_BOARD", e.to_string()).with_details(json!({
            "board_id": board_id,
            "team": { "id": team_id, "name": team_name },
        })),
        // COLLIERY-T-0243. The details give the team that the board has.
        BoardError::BoardTeamIsFixed { board_id, team_id } => {
            ApiError::unprocessable("BOARD_TEAM_IS_FIXED", e.to_string())
                .with_details(json!({ "board_id": board_id, "team_id": team_id }))
        }
        // COLLIERY-T-0255: a live board has the slug. 409 `CONFLICT`, the
        // refusal of the slug of a team. The details name the board.
        BoardError::SlugTaken {
            ref slug,
            board_id,
            ref board_name,
        } => ApiError::conflict(e.to_string()).with_details(json!({
            "slug": slug,
            "board": { "id": board_id, "name": board_name },
        })),
        // COLLIERY-T-3099: the prefix of a new board.
        e @ BoardError::InvalidCodePrefix(_) => {
            ApiError::validation(e.to_string()).with_details(json!({ "field": "code_prefix" }))
        }
        BoardError::CodePrefixTaken {
            ref code_prefix,
            board_id,
            ref board_name,
            ref board_slug,
            ..
        } => ApiError::conflict(e.to_string()).with_details(json!({
            "field": "code_prefix",
            "code_prefix": code_prefix,
            "board": { "id": board_id, "name": board_name, "slug": board_slug },
        })),
        e @ (BoardError::MissingDefaults(_) | BoardError::InvalidDefaults { .. }) => {
            // Provisioning seeds all four default configs; absence is an
            // operator/data problem, not a client mistake.
            ApiError::internal(e)
        }
        // Item/transition/move errors cannot arise from configuration calls.
        e @ (BoardError::ItemNotFound { .. }
        | BoardError::ItemNotOnBoard { .. }
        | BoardError::Transition(_)
        | BoardError::SameBoard(_)
        | BoardError::NotDeliveryBoard(_)
        | BoardError::NoEntryColumn(_)
        | BoardError::ParentNotActive { .. }
        | BoardError::OwnerRequired { .. }
        | BoardError::Blocked { .. }
        | BoardError::TaskDone { .. }
        | BoardError::TaskNotDone { .. }
        | BoardError::NoOpenColumn { .. }
        | BoardError::NoColumnBack { .. }
        | BoardError::DoneItemBack { .. }
        | BoardError::Rename(_)) => ApiError::internal(e),
        BoardError::Database(e) => ApiError::internal(e),
    }
}

/// The T-0010 column/transition rule violations as typed 422s.
fn map_column_rule_error(e: ColumnRuleError) -> ApiError {
    match e {
        ColumnRuleError::ColumnNotEmpty { column, item_count } => ApiError::unprocessable(
            "COLUMN_NOT_EMPTY",
            format!(
                "The column {:?} has items. The number of items is {item_count}. Move \
                 each item to a different column. Then remove the column.",
                column.name
            ),
        )
        .with_details(json!({
            "column": {"id": column.id, "name": column.name},
            "item_count": item_count,
        })),
        ColumnRuleError::DuplicateName(name) => ApiError::unprocessable(
            "DUPLICATE_COLUMN_NAME",
            format!("The board has a column with the name {name:?} already."),
        ),
        ColumnRuleError::DuplicatePosition(position) => ApiError::unprocessable(
            "DUPLICATE_COLUMN_POSITION",
            format!("The board has a column at the position {position} already."),
        ),
        ColumnRuleError::DuplicateTransition => ApiError::unprocessable(
            "DUPLICATE_TRANSITION",
            "The board has this transition already.",
        ),
        e @ (ColumnRuleError::UnknownColumn(_)
        | ColumnRuleError::EmptyName
        | ColumnRuleError::NegativePosition(_)
        | ColumnRuleError::ReorderLengthMismatch { .. }
        | ColumnRuleError::ReorderDuplicateColumn(_)
        | ColumnRuleError::SelfTransition) => {
            // KAIROS-T-0698: the field of the request that the rule refuses.
            // A reorder comes from the position of a moved column.
            let field = match &e {
                ColumnRuleError::UnknownColumn(_) => "column",
                ColumnRuleError::EmptyName => "name",
                ColumnRuleError::SelfTransition => "to_column_id",
                _ => "position",
            };
            ApiError::validation(e.to_string()).with_details(json!({ "field": field }))
        }
    }
}

/// [`AbacError`] → HTTP for the board-member GRANT/REVOKE endpoints, where
/// T-0011's typed errors are client-visible: duplicate grant → 409
/// `CONFLICT`, missing grant → 404.
pub fn map_grant_error(e: AbacError) -> ApiError {
    match e {
        AbacError::AlreadyGranted {
            user_id,
            capability,
            ..
        } => ApiError::conflict(format!(
            "The user {user_id} has the capability {capability:?} on this board already."
        )),
        AbacError::GrantNotFound {
            user_id,
            capability,
            ..
        } => ApiError::not_found(format!(
            "The user {user_id} does not have the capability {capability:?} on this board."
        ))
        .with_details(json!({ "field": "capability" })),
        AbacError::EmptyCapability => {
            ApiError::validation("The capability is empty. Send the name of a capability.")
                .with_details(json!({ "field": "capability" }))
        }
        e @ AbacError::StructureAlreadyGranted { .. } => ApiError::conflict(e.to_string()),
        e @ AbacError::StructureGrantNotFound(_) => {
            ApiError::not_found(e.to_string()).with_details(json!({ "field": "grant" }))
        }
        AbacError::Database(e) => ApiError::internal(e),
    }
}

/// Load a `public.users` row by id; 422 `VALIDATION` when it does not exist
/// (the id came from a request body).
pub fn require_user_exists(
    conn: &mut PgConnection,
    user_id: Uuid,
) -> Result<kairos_db::models::User, ApiError> {
    use kairos_db::schema::users;
    users::table
        .filter(users::id.eq(user_id))
        .select(kairos_db::models::User::as_select())
        .first(conn)
        .optional()
        .map_err(ApiError::internal)?
        .ok_or_else(|| {
            ApiError::validation(format!("The user {user_id} does not exist."))
                .with_details(json!({ "field": "user" }))
        })
}

#[cfg(test)]
mod vocabulary_tests {
    //! KAIROS-T-0182: a capability nobody checks looks exactly like one nobody
    //! has used yet.
    //!
    //! `configure_templates` and `configure_metadata` sat in the grantable
    //! vocabulary for their whole life, rendered as checkboxes beside two that
    //! worked, and were consulted by no handler anywhere. An admin could grant
    //! one, see it granted, and the grantee got 403 on everything it named.
    //!
    //! This test is the reason that cannot recur. It scans the server source
    //! for every member of the vocabulary, which is crude but catches exactly
    //! the failure that happened: a word in a list that nothing reads.

    use super::capability_vocabulary;
    use std::collections::BTreeSet;

    /// Every `.rs` file under the server's `src/`, where request handling lives.
    fn server_sources() -> Vec<std::path::PathBuf> {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).expect("readable dir") {
                let path = entry.expect("dir entry").path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push(path);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut out = Vec::new();
        walk(&root, &mut out);
        out
    }

    #[test]
    fn every_grantable_capability_is_consulted_somewhere() {
        // This file names the removed two in prose and holds the vocabulary
        // itself, so reading it would make the scan trivially pass. Skip it.
        let haystack: String = server_sources()
            .into_iter()
            .filter(|p| !p.ends_with("api/org/mod.rs"))
            .map(|p| std::fs::read_to_string(&p).expect("readable source"))
            .collect();

        let unchecked: BTreeSet<&str> = kairos_core::abac::CAPABILITIES
            .iter()
            .copied()
            .filter(|capability| !haystack.contains(*capability))
            .collect();

        assert!(
            unchecked.is_empty(),
            "these capabilities are grantable and no handler mentions them, so \
             granting one authorises nothing while the admin UI shows it \
             granted: {unchecked:?}\n\
             Either gate the relevant handlers on them, or remove them from \
             kairos_core::abac::CAPABILITIES. A vocabulary that promises \
             delegation the model does not support is worse than a shorter one."
        );
    }

    #[test]
    fn the_two_capabilities_that_authorised_nothing_are_gone() {
        // Named explicitly so a future re-add has to argue with a test rather
        // than slip in beside the working ones. Re-adding either is only
        // correct alongside a board_id on `templates` / `metadata_definitions`
        // — without that, a (board_id, user_id, capability) grant cannot scope
        // a tenant-wide resource.
        for gone in ["configure_templates", "configure_metadata"] {
            assert!(
                !capability_vocabulary().any(|known| known == gone),
                "{gone} is back in the vocabulary; see KAIROS-T-0182"
            );
        }
    }

    #[test]
    fn the_configure_glob_still_covers_board_configuration() {
        // GLOB_CONFIGURE lost two of its three members. It must still match the
        // remaining one, or an admin holding `configure_*` silently loses board
        // configuration.
        assert!(kairos_core::abac::capability_matches(
            kairos_core::abac::GLOB_CONFIGURE,
            kairos_core::abac::CONFIGURE_BOARDS,
        ));
    }
}

#[cfg(test)]
mod loose_slug_tests {
    use super::*;

    /// KAIROS-T-0884, KAIROS-T-0889: the warning gives the kind, the rule
    /// and the release, and a correct slug has none.
    #[test]
    fn a_slug_that_breaks_the_rule_has_a_warning() {
        for slug in [
            "Not A Slug",
            "x",
            "9lives",
            "0192b0a0-0000-7000-8000-000000000000",
        ] {
            let text = loose_slug_warning("template", slug).unwrap_or_else(|| panic!("{slug:?}"));
            assert!(text.starts_with("The template slug "), "{text}");
            assert!(text.contains(&format!("{slug:?}")), "{text}");
            assert!(text.contains(kairos_core::slug::SLUG_RULE), "{text}");
            assert!(text.contains(LOOSE_SLUG_REFUSED_IN), "{text}");
        }
        for template in kairos_db::default_templates::DEFAULT_TEMPLATES {
            assert_eq!(loose_slug_warning("template", template.slug), None);
        }
    }
}
