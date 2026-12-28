//! Pure unified-search request semantics (KAIROS-A-0007, KAIROS-T-0014):
//! the typed `POST /api/search` request model (mirroring the KAIROS-S-0005
//! Unified Search shape exactly), request validation, server caps, and the
//! metadata-glob LIKE translation.
//!
//! Per KAIROS-A-0009 everything here is a function over in-memory data — no
//! diesel, no I/O. `kairos-db::search::execute_search` validates a request
//! through [`validate`] and then runs the A-0007 pipeline (traverse → type
//! resolution → bounded hydration → filter → full-text → sort/paginate).
//!
//! # Validation contract
//!
//! - At least one of `q`/`filter`/`traverse` must be present and must
//!   actually say something: a blank `q` or an empty `filter` does not count
//!   ([`SearchValidationError::NoCapability`]). `filter.include_deleted`
//!   does count, on its own — see [`SearchFilter::is_constraining`].
//! - `traverse.depth` is required (A-0007) and server-capped at
//!   [`MAX_TRAVERSE_DEPTH`]; `traverse.from` names exactly one of
//!   `short_code`/`id`; `traverse.relationships` must be non-empty.
//! - `limit` and `offset` have no refusal (COLLIERY-T-0264). A `limit`
//!   out of `1..=` [`MAX_LIMIT`] becomes the nearest limit of the range
//!   (default [`DEFAULT_LIMIT`]). An `offset` below 0 becomes 0. Each list
//!   route does the same, and the response gives the values that were used.
//! - Date ranges must be sane: `created_after < created_before` when both
//!   are given.
//! - Unknown entity types, task types, relationships, directions, and sort
//!   fields are unrepresentable: the vocabulary is typed enums, so serde
//!   rejects them at the boundary.
//! - `sort.field = relevance` requires `q` (KAIROS-T-0186): there is nothing to
//!   be relevant to otherwise, and quietly falling back to `created_at` would
//!   hand a caller who asked for ranking a chronological list without saying so.
//!
//! # Metadata globs (the T-0011 LIKE translation, exactly)
//!
//! Metadata string values support glob patterns with `*`
//! (KAIROS-A-0007/S-0005, e.g. `"component": "auth*"`). The sanctioned glob
//! position is a trailing `*`; [`metadata_like_pattern`] mirrors the
//! KAIROS-T-0011 capability-glob translation: LIKE's own metacharacters
//! (`%`, `_`, `\`) in the value are escaped so they match themselves
//! literally, then every `*` becomes `%`. A value without `*` therefore
//! translates to a LIKE pattern equivalent to equality.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::short_code::ItemType;

/// Server cap on `traverse.depth` (A-0007: "server-capped to prevent
/// runaway queries").
pub const MAX_TRAVERSE_DEPTH: u32 = 10;

/// Server cap on `limit`.
pub const MAX_LIMIT: i64 = 100;

/// Default `limit` when the request omits it (the S-0005 examples' page
/// size).
pub const DEFAULT_LIMIT: i64 = 25;

// ---------------------------------------------------------------------------
// Request model (S-0005 Unified Search, field for field)
// ---------------------------------------------------------------------------

/// The `POST /api/search` request body (KAIROS-A-0007 / S-0005). All
/// top-level fields are optional; at least one of `q`/`filter`/`traverse`
/// must be present ([`validate`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchRequest {
    /// Full-text search over the `searchable_items` view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub q: Option<String>,
    /// Structured filter over entity attributes and metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<SearchFilter>,
    /// Graph traversal over `item_relationships`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traverse: Option<Traverse>,
    /// Sort order for the combined result set (default: `relevance desc` when
    /// `q` is present, else `created_at desc` — see [`Self::effective_sort`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort: Option<Sort>,
    /// Page size (default [`DEFAULT_LIMIT`], capped at [`MAX_LIMIT`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<i64>,
    /// Offset into the combined result set (default 0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<i64>,
}

impl SearchRequest {
    /// The page size to use: `limit` or [`DEFAULT_LIMIT`], in the range
    /// `1..=` [`MAX_LIMIT`]. A value out of the range becomes the nearest
    /// limit of the range (COLLIERY-T-0264).
    pub fn effective_limit(&self) -> i64 {
        self.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT)
    }

    /// The offset to use: `offset` or 0. A value below 0 becomes 0
    /// (COLLIERY-T-0264).
    pub fn effective_offset(&self) -> i64 {
        self.offset.unwrap_or(0).max(0)
    }

    /// The sort to use: `sort` if given, else the default for this request.
    ///
    /// The default is **relevance when `q` is present** and `created_at desc`
    /// otherwise (KAIROS-T-0186). A ranked search that has to be asked for is a
    /// ranked search nobody uses, and the agent callers this exists for will not
    /// know to ask; `created_at desc` stays the default where there is no query
    /// and relevance would be meaningless.
    pub fn effective_sort(&self) -> Sort {
        self.sort.unwrap_or(Sort {
            field: if self.q.is_some() {
                SortField::Relevance
            } else {
                SortField::CreatedAt
            },
            order: SortOrder::Desc,
        })
    }
}

/// The `filter` capability (A-0007: fields are AND with each other; array
/// values are OR within a field).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchFilter {
    /// Restrict to these entity types.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_type: Option<Vec<SearchEntityType>>,
    /// Restrict to items on this board (excludes documents and ADRs, which
    /// have no board).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_id: Option<Uuid>,
    /// Restrict to items in this board column (excludes documents and ADRs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column_id: Option<Uuid>,
    /// Restrict to the tasks of this team, and the documents and the ADRs
    /// that it owns (KAIROS-T-0893). Strategies and initiatives are
    /// excluded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<Uuid>,
    /// Restrict to the items of this repository (KAIROS-T-0104, A-0019,
    /// COLLIERY-T-0269): the tasks that link to it, and the documents and
    /// the ADRs that impact it. Strategies and initiatives are excluded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository_id: Option<Uuid>,
    /// Restrict to tasks of these types (excludes non-task entities).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_type: Option<Vec<SearchTaskType>>,
    /// Restrict to tasks in these Planned/Support lanes (KAIROS-T-0077;
    /// `work_class` is a task-level attribute; other entity types are
    /// excluded).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_class: Option<Vec<SearchWorkClass>>,
    /// Restrict to the ADRs in these states (KAIROS-A-0095; excludes each
    /// other type).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<Vec<SearchAdrState>>,
    /// Restrict to (non-)bucket initiatives (`is_bucket` is an
    /// initiative-level attribute; other entity types are excluded).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_bucket: Option<bool>,
    /// Metadata equality/glob conditions, keyed by `metadata_definitions`
    /// slug; string values support trailing-`*` globs (module docs). All
    /// entries must match (AND).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<BTreeMap<String, String>>,
    /// Only items created strictly after this instant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_after: Option<DateTime<Utc>>,
    /// Only items created strictly before this instant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_before: Option<DateTime<Utc>>,
    /// Only items last changed strictly after this instant (`updated_at`,
    /// KAIROS-T-0368).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_after: Option<DateTime<Utc>>,
    /// Only items last changed strictly before this instant (`updated_at`,
    /// KAIROS-T-0368): "untouched for 90 days" is `updated_before` = now
    /// minus 90 days.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_before: Option<DateTime<Utc>>,
    /// Only items that have NO value for each of these metadata definitions
    /// (slugs, KAIROS-T-0368): "bugs without a priority" is
    /// `metadata_missing: ["priority"]`. An unknown slug is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata_missing: Option<Vec<String>>,
    /// Only the tasks that this user has the claim on (KAIROS-T-0488). A
    /// claim that an agent key of the user made counts: the claim names the
    /// person. Other entity types are excluded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_by: Option<Uuid>,
    /// Only the strategies and the initiatives that this user owns
    /// (KAIROS-T-0488). Other entity types are excluded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owned_by: Option<Uuid>,
    /// Only the items that this user created (KAIROS-T-0488).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by: Option<Uuid>,
    /// Include soft-deleted items (default false — soft-deleted are
    /// excluded everywhere by default).
    #[serde(default)]
    pub include_deleted: bool,
}

impl SearchFilter {
    /// Whether this filter says anything at all — the at-least-one-capability
    /// rule's test for a `filter` that is worth running.
    ///
    /// `include_deleted` counts (KAIROS-A-0020, KAIROS-T-0157). It widens
    /// rather than narrows, which is why it used to be excluded; but "show
    /// me the archived work" is a legitimate whole question under ADR-20,
    /// and the rule exists to reject a request that asked for *nothing*, not
    /// to reject one that asked for something broad. A genuinely empty
    /// `filter {}` is still rejected, because it still says nothing.
    pub fn is_constraining(&self) -> bool {
        self.include_deleted
            || self.entity_type.is_some()
            || self.board_id.is_some()
            || self.column_id.is_some()
            || self.team_id.is_some()
            || self.repository_id.is_some()
            || self.task_type.is_some()
            || self.work_class.is_some()
            || self.state.is_some()
            || self.is_bucket.is_some()
            || self.metadata.as_ref().is_some_and(|m| !m.is_empty())
            || self.created_after.is_some()
            || self.created_before.is_some()
            || self.updated_after.is_some()
            || self.updated_before.is_some()
            || self.metadata_missing.is_some()
            || self.claimed_by.is_some()
            || self.owned_by.is_some()
            || self.created_by.is_some()
    }
}

/// The `filter.entity_type` vocabulary (the five S-0004 entity tables).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchEntityType {
    /// `strategies`.
    Strategy,
    /// `initiatives`.
    Initiative,
    /// `tasks`.
    Task,
    /// `documents`.
    Document,
    /// `adrs`.
    Adr,
}

impl SearchEntityType {
    /// The corresponding [`ItemType`].
    pub fn item_type(self) -> ItemType {
        match self {
            SearchEntityType::Strategy => ItemType::Strategy,
            SearchEntityType::Initiative => ItemType::Initiative,
            SearchEntityType::Task => ItemType::Task,
            SearchEntityType::Document => ItemType::Document,
            SearchEntityType::Adr => ItemType::Adr,
        }
    }
}

/// The `filter.task_type` vocabulary (`tasks.task_type` CHECK set).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchTaskType {
    /// `'task'`.
    Task,
    /// `'bug'`.
    Bug,
    /// `'tech_debt'`.
    TechDebt,
    /// `'support'` (KAIROS-T-0077).
    Support,
    /// `'spike'` (KAIROS-A-0089).
    Spike,
}

impl SearchTaskType {
    /// The TEXT value stored in `tasks.task_type`.
    pub fn as_str(self) -> &'static str {
        match self {
            SearchTaskType::Task => "task",
            SearchTaskType::Bug => "bug",
            SearchTaskType::TechDebt => "tech_debt",
            SearchTaskType::Support => "support",
            SearchTaskType::Spike => "spike",
        }
    }
}

/// A `tasks.work_class` lane in a search filter (KAIROS-T-0077).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchWorkClass {
    /// `'planned'`.
    Planned,
    /// `'support'`.
    Support,
}

impl SearchWorkClass {
    /// The TEXT value stored in `tasks.work_class`.
    pub fn as_str(self) -> &'static str {
        match self {
            SearchWorkClass::Planned => "planned",
            SearchWorkClass::Support => "support",
        }
    }
}

/// The `filter.state` vocabulary: the states of an ADR (`adrs.state`,
/// KAIROS-A-0095).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchAdrState {
    /// `'draft'`.
    Draft,
    /// `'decided'`.
    Decided,
    /// `'superseded'`.
    Superseded,
}

impl SearchAdrState {
    /// The TEXT value stored in `adrs.state`.
    pub fn as_str(self) -> &'static str {
        match self {
            SearchAdrState::Draft => "draft",
            SearchAdrState::Decided => "decided",
            SearchAdrState::Superseded => "superseded",
        }
    }
}

/// The `traverse` capability (A-0007: recursive walk of
/// `item_relationships` from a starting node).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Traverse {
    /// The starting entity, identified by `short_code` or `id` (exactly
    /// one).
    pub from: TraverseFrom,
    /// Which relationship types to follow (non-empty).
    pub relationships: Vec<SearchRelationship>,
    /// Which edge direction(s) to walk.
    pub direction: Direction,
    /// Maximum traversal depth — required (A-0007), `1..=`
    /// [`MAX_TRAVERSE_DEPTH`]. `Option` so a missing depth is the typed
    /// [`SearchValidationError::TraverseDepthRequired`] rather than a serde
    /// error.
    #[serde(default)]
    pub depth: Option<u32>,
}

/// `traverse.from`: exactly one of `short_code`/`id` (enforced by
/// [`validate`], not serde, so the error is typed).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TraverseFrom {
    /// The starting entity's short code (e.g. `"ACME-S-0001"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_code: Option<String>,
    /// The starting entity's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Uuid>,
}

/// The `traverse.relationships` vocabulary (`item_relationships.
/// relationship` CHECK set, KAIROS-A-0001).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchRelationship {
    /// `'parent'` (strategy → initiative, initiative → task).
    Parent,
    /// `'supports'` (workflow item → document/ADR).
    Supports,
    /// `'informs'` (document/ADR → workflow item, or task → task).
    Informs,
    /// `'supersedes'` (ADR → ADR).
    Supersedes,
    /// `'amends'` (ADR → ADR, KAIROS-A-0069).
    Amends,
    /// `'blocks'` (workflow item → workflow item).
    Blocks,
}

impl SearchRelationship {
    /// The TEXT value stored in `item_relationships.relationship`.
    pub fn as_str(self) -> &'static str {
        match self {
            SearchRelationship::Parent => "parent",
            SearchRelationship::Supports => "supports",
            SearchRelationship::Informs => "informs",
            SearchRelationship::Supersedes => "supersedes",
            SearchRelationship::Amends => "amends",
            SearchRelationship::Blocks => "blocks",
        }
    }
}

/// `traverse.direction` (A-0007).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// Follow edges source → target.
    Outbound,
    /// Follow edges target → source.
    Inbound,
    /// Follow edges in both directions.
    Both,
}

/// The `sort` clause; applies to the combined cross-type result set before
/// pagination (A-0007).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sort {
    /// The column to sort by.
    pub field: SortField,
    /// Ascending or descending.
    pub order: SortOrder,
}

/// Sortable fields — attributes every entity type carries, so the combined
/// sort is total.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortField {
    /// `created_at`.
    CreatedAt,
    /// `updated_at`.
    UpdatedAt,
    /// `title` (lexicographic, case-sensitive).
    Title,
    /// How well the row matches `q` (KAIROS-T-0186). Requires `q`: relevance
    /// to no query is not a thing, so asking for it is a 400 rather than a
    /// silent fallback ([`SearchValidationError::RelevanceWithoutQuery`]).
    Relevance,
}

impl SortField {
    /// Whether this field needs `q` present to mean anything.
    pub fn requires_query(&self) -> bool {
        matches!(self, SortField::Relevance)
    }
}

/// Sort direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortOrder {
    /// Ascending.
    Asc,
    /// Descending.
    Desc,
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

/// A structurally invalid search request (HTTP 400 at the API layer).
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum SearchValidationError {
    /// None of `q`/`filter`/`traverse` is present and constraining.
    #[error("The request has no q, no filter and no traverse. Send one or more of them.")]
    NoCapability,
    /// `q` is present but blank.
    #[error("The value of q is empty. Send the text to find.")]
    BlankQuery,
    /// `filter.entity_type` is present but empty (would match nothing by
    /// accident; an explicit empty OR-list is almost certainly a bug).
    #[error(
        "The list filter.entity_type is empty. Send one entity type or more, or remove the field."
    )]
    EmptyEntityTypes,
    /// `filter.task_type` is present but empty.
    #[error("The list filter.task_type is empty. Send one task type or more, or remove the field.")]
    EmptyTaskTypes,
    /// `filter.work_class` is present but empty (KAIROS-T-0077).
    #[error(
        "The list filter.work_class is empty. Send one work class or more, or remove the field."
    )]
    EmptyWorkClasses,
    /// `filter.state` is present but empty (KAIROS-T-0894).
    #[error("The list filter.state is empty. Send one state or more, or remove the field.")]
    EmptyStates,
    /// A `filter.metadata` key is blank.
    #[error(
        "A key of filter.metadata is empty. Send the slug of a metadata definition as the key."
    )]
    BlankMetadataKey,
    /// `created_after`/`created_before` do not form a sane range.
    #[error(
        "The value {after} of created_after is not before the value {before} of created_before. Send an earlier created_after."
    )]
    InvertedDateRange {
        /// The submitted `created_after`.
        after: DateTime<Utc>,
        /// The submitted `created_before`.
        before: DateTime<Utc>,
    },
    /// `updated_after`/`updated_before` do not form a sane range
    /// (KAIROS-T-0368).
    #[error(
        "The value {after} of updated_after is not before the value {before} of updated_before. Send an earlier updated_after."
    )]
    InvertedUpdateRange {
        /// The submitted `updated_after`.
        after: DateTime<Utc>,
        /// The submitted `updated_before`.
        before: DateTime<Utc>,
    },
    /// `filter.metadata_missing` is empty, or has a blank slug
    /// (KAIROS-T-0368).
    #[error(
        "The list filter.metadata_missing is empty or has an empty slug. Send the slug of one metadata definition or more."
    )]
    BlankMetadataMissing,
    /// `traverse.from` names neither `short_code` nor `id`.
    #[error("The object traverse.from has no short_code and no id. Send one of them.")]
    TraverseFromMissing,
    /// `traverse.from` names both `short_code` and `id`.
    #[error("The object traverse.from has a short_code and an id. Send only one of them.")]
    TraverseFromAmbiguous,
    /// `traverse.relationships` is empty.
    #[error("The list traverse.relationships is empty. Send one relationship or more.")]
    NoRelationships,
    /// `traverse.depth` is missing (required per A-0007).
    #[error("The request has no traverse.depth. Send a depth.")]
    TraverseDepthRequired,
    /// `traverse.depth` is outside `1..=` [`MAX_TRAVERSE_DEPTH`].
    #[error(
        "The value {depth} of traverse.depth is not correct. The depth is a number from 1 to {cap}."
    )]
    TraverseDepthOutOfRange {
        /// The submitted depth.
        depth: u32,
        /// The server cap ([`MAX_TRAVERSE_DEPTH`]).
        cap: u32,
    },
    /// `sort.field` is `relevance` but there is no `q` to be relevant to
    /// (KAIROS-T-0186).
    #[error("The sort field relevance needs q. Send q, or send a different sort field.")]
    RelevanceWithoutQuery,
}

/// Validate a [`SearchRequest`] against the module-docs contract. Pure;
/// `kairos-db::search::execute_search` calls this before touching the
/// database.
pub fn validate(request: &SearchRequest) -> Result<(), SearchValidationError> {
    if let Some(q) = &request.q
        && q.trim().is_empty()
    {
        return Err(SearchValidationError::BlankQuery);
    }

    if let Some(sort) = request.sort
        && sort.field.requires_query()
        && request.q.is_none()
    {
        return Err(SearchValidationError::RelevanceWithoutQuery);
    }

    if let Some(filter) = &request.filter {
        if let Some(types) = &filter.entity_type
            && types.is_empty()
        {
            return Err(SearchValidationError::EmptyEntityTypes);
        }
        if let Some(types) = &filter.task_type
            && types.is_empty()
        {
            return Err(SearchValidationError::EmptyTaskTypes);
        }
        if let Some(classes) = &filter.work_class
            && classes.is_empty()
        {
            return Err(SearchValidationError::EmptyWorkClasses);
        }
        if let Some(states) = &filter.state
            && states.is_empty()
        {
            return Err(SearchValidationError::EmptyStates);
        }
        if let Some(metadata) = &filter.metadata
            && metadata.keys().any(|k| k.trim().is_empty())
        {
            return Err(SearchValidationError::BlankMetadataKey);
        }
        if let (Some(after), Some(before)) = (filter.created_after, filter.created_before)
            && after >= before
        {
            return Err(SearchValidationError::InvertedDateRange { after, before });
        }
        if let (Some(after), Some(before)) = (filter.updated_after, filter.updated_before)
            && after >= before
        {
            return Err(SearchValidationError::InvertedUpdateRange { after, before });
        }
        if let Some(slugs) = &filter.metadata_missing
            && (slugs.is_empty() || slugs.iter().any(|s| s.trim().is_empty()))
        {
            return Err(SearchValidationError::BlankMetadataMissing);
        }
    }

    if let Some(traverse) = &request.traverse {
        match (&traverse.from.short_code, &traverse.from.id) {
            (None, None) => return Err(SearchValidationError::TraverseFromMissing),
            (Some(_), Some(_)) => return Err(SearchValidationError::TraverseFromAmbiguous),
            _ => {}
        }
        if traverse.relationships.is_empty() {
            return Err(SearchValidationError::NoRelationships);
        }
        match traverse.depth {
            None => return Err(SearchValidationError::TraverseDepthRequired),
            Some(depth) if depth == 0 || depth > MAX_TRAVERSE_DEPTH => {
                return Err(SearchValidationError::TraverseDepthOutOfRange {
                    depth,
                    cap: MAX_TRAVERSE_DEPTH,
                });
            }
            Some(_) => {}
        }
    }

    let has_q = request.q.is_some(); // blank q already rejected above
    let has_filter = request
        .filter
        .as_ref()
        .is_some_and(SearchFilter::is_constraining);
    let has_traverse = request.traverse.is_some();
    if !(has_q || has_filter || has_traverse) {
        return Err(SearchValidationError::NoCapability);
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Metadata glob translation (T-0011 semantics)
// ---------------------------------------------------------------------------

/// Translate a metadata filter value into a SQL LIKE pattern (module docs):
/// escape LIKE's metacharacters (`\`, `%`, `_`) so they match themselves,
/// then turn every `*` into `%`. PostgreSQL's default LIKE escape character
/// is `\`, so the result is used with a plain `LIKE`.
pub fn metadata_like_pattern(value: &str) -> String {
    let mut pattern = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => pattern.push_str("\\\\"),
            '%' => pattern.push_str("\\%"),
            '_' => pattern.push_str("\\_"),
            '*' => pattern.push('%'),
            other => pattern.push(other),
        }
    }
    pattern
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(text: &str) -> SearchRequest {
        SearchRequest {
            q: Some(text.to_string()),
            ..Default::default()
        }
    }

    fn traverse(depth: Option<u32>) -> Traverse {
        Traverse {
            from: TraverseFrom {
                short_code: Some("ACME-S-0001".into()),
                id: None,
            },
            relationships: vec![SearchRelationship::Parent],
            direction: Direction::Outbound,
            depth,
        }
    }

    // -- at-least-one capability ------------------------------------------------

    #[test]
    fn empty_request_is_no_capability() {
        assert_eq!(
            validate(&SearchRequest::default()),
            Err(SearchValidationError::NoCapability)
        );
    }

    #[test]
    fn empty_filter_is_no_capability() {
        // A bare `{}` filter, and one whose only field is an empty metadata
        // map, say nothing at all: they do not count as a capability.
        for filter in [
            SearchFilter::default(),
            SearchFilter {
                metadata: Some(BTreeMap::new()),
                ..Default::default()
            },
        ] {
            let request = SearchRequest {
                filter: Some(filter),
                ..Default::default()
            };
            assert_eq!(validate(&request), Err(SearchValidationError::NoCapability));
        }
    }

    /// KAIROS-T-0488: each filter by person is a whole question on its own.
    #[test]
    fn a_filter_by_person_alone_is_a_capability() {
        let user = Uuid::nil();
        for filter in [
            SearchFilter {
                claimed_by: Some(user),
                ..Default::default()
            },
            SearchFilter {
                owned_by: Some(user),
                ..Default::default()
            },
            SearchFilter {
                created_by: Some(user),
                ..Default::default()
            },
        ] {
            assert!(filter.is_constraining(), "{filter:?}");
        }
    }

    /// KAIROS-T-0157 / KAIROS-A-0020: `include_deleted` on its own is a
    /// whole question ("show me the archived work"), not an empty request.
    /// It used to be excluded from [`SearchFilter::is_constraining`] on the
    /// grounds that it widens rather than narrows, which made the only way
    /// to ask that question a 400.
    #[test]
    fn include_deleted_alone_is_a_capability() {
        let filter = SearchFilter {
            include_deleted: true,
            ..Default::default()
        };
        assert!(filter.is_constraining());
        let request = SearchRequest {
            filter: Some(filter),
            ..Default::default()
        };
        assert_eq!(validate(&request), Ok(()));
    }

    #[test]
    fn each_capability_alone_is_valid() {
        assert_eq!(validate(&q("authentication")), Ok(()));
        let filtered = SearchRequest {
            filter: Some(SearchFilter {
                entity_type: Some(vec![SearchEntityType::Task]),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(validate(&filtered), Ok(()));
        let traversed = SearchRequest {
            traverse: Some(traverse(Some(3))),
            ..Default::default()
        };
        assert_eq!(validate(&traversed), Ok(()));
    }

    #[test]
    fn blank_q_is_rejected_even_alongside_other_capabilities() {
        assert_eq!(validate(&q("")), Err(SearchValidationError::BlankQuery));
        assert_eq!(validate(&q("   ")), Err(SearchValidationError::BlankQuery));
        let mut request = q("  ");
        request.traverse = Some(traverse(Some(1)));
        assert_eq!(validate(&request), Err(SearchValidationError::BlankQuery));
    }

    // -- filter field validation ----------------------------------------------

    #[test]
    fn empty_or_lists_are_rejected() {
        let request = SearchRequest {
            filter: Some(SearchFilter {
                entity_type: Some(vec![]),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            validate(&request),
            Err(SearchValidationError::EmptyEntityTypes)
        );
        let request = SearchRequest {
            filter: Some(SearchFilter {
                task_type: Some(vec![]),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            validate(&request),
            Err(SearchValidationError::EmptyTaskTypes)
        );
        let request = SearchRequest {
            filter: Some(SearchFilter {
                work_class: Some(vec![]),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            validate(&request),
            Err(SearchValidationError::EmptyWorkClasses)
        );
        let request = SearchRequest {
            filter: Some(SearchFilter {
                state: Some(vec![]),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(validate(&request), Err(SearchValidationError::EmptyStates));
    }

    /// KAIROS-T-0894: a state alone is a filter, and only the three states are
    /// in the vocabulary.
    #[test]
    fn state_filter_alone_is_a_capability() {
        let request: SearchRequest =
            serde_json::from_str(r#"{"filter": {"state": ["draft", "decided"]}}"#).expect("states");
        assert_eq!(validate(&request), Ok(()));
        assert!(
            serde_json::from_str::<SearchRequest>(r#"{"filter": {"state": ["discussion"]}}"#)
                .is_err()
        );
    }

    /// KAIROS-T-0077: a work_class-only filter IS constraining — it must
    /// satisfy the at-least-one-capability rule on its own.
    #[test]
    fn work_class_filter_alone_is_a_capability() {
        let request = SearchRequest {
            filter: Some(SearchFilter {
                work_class: Some(vec![SearchWorkClass::Support]),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(validate(&request), Ok(()));
    }

    #[test]
    fn blank_metadata_keys_are_rejected() {
        let request = SearchRequest {
            filter: Some(SearchFilter {
                metadata: Some(BTreeMap::from([(" ".to_string(), "x".to_string())])),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            validate(&request),
            Err(SearchValidationError::BlankMetadataKey)
        );
    }

    #[test]
    fn update_filters_and_missing_metadata_constrain_and_are_checked() {
        let after: DateTime<Utc> = "2026-03-01T00:00:00Z".parse().unwrap();
        let before: DateTime<Utc> = "2026-01-01T00:00:00Z".parse().unwrap();
        let only = |filter: SearchFilter| SearchRequest {
            filter: Some(filter),
            ..Default::default()
        };
        // Each one alone is a complete request.
        assert_eq!(
            validate(&only(SearchFilter {
                updated_before: Some(before),
                ..Default::default()
            })),
            Ok(())
        );
        assert_eq!(
            validate(&only(SearchFilter {
                metadata_missing: Some(vec!["priority".into()]),
                ..Default::default()
            })),
            Ok(())
        );
        assert_eq!(
            validate(&only(SearchFilter {
                updated_after: Some(after),
                updated_before: Some(before),
                ..Default::default()
            })),
            Err(SearchValidationError::InvertedUpdateRange { after, before })
        );
        for slugs in [vec![], vec![" ".to_string()]] {
            assert_eq!(
                validate(&only(SearchFilter {
                    metadata_missing: Some(slugs),
                    ..Default::default()
                })),
                Err(SearchValidationError::BlankMetadataMissing)
            );
        }
    }

    #[test]
    fn date_ranges_must_be_sane() {
        let after: DateTime<Utc> = "2026-03-01T00:00:00Z".parse().unwrap();
        let before: DateTime<Utc> = "2026-01-01T00:00:00Z".parse().unwrap();
        let request = SearchRequest {
            filter: Some(SearchFilter {
                created_after: Some(after),
                created_before: Some(before),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            validate(&request),
            Err(SearchValidationError::InvertedDateRange { after, before })
        );
        // Equal endpoints are an empty (insane) range too.
        let request = SearchRequest {
            filter: Some(SearchFilter {
                created_after: Some(after),
                created_before: Some(after),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(matches!(
            validate(&request),
            Err(SearchValidationError::InvertedDateRange { .. })
        ));
        // Open-ended ranges are fine.
        let request = SearchRequest {
            filter: Some(SearchFilter {
                created_after: Some(after),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(validate(&request), Ok(()));
    }

    // -- traverse validation -----------------------------------------------------

    #[test]
    fn traverse_depth_is_required_and_capped() {
        let request = |depth| SearchRequest {
            traverse: Some(traverse(depth)),
            ..Default::default()
        };
        assert_eq!(
            validate(&request(None)),
            Err(SearchValidationError::TraverseDepthRequired)
        );
        assert_eq!(
            validate(&request(Some(0))),
            Err(SearchValidationError::TraverseDepthOutOfRange { depth: 0, cap: 10 })
        );
        assert_eq!(
            validate(&request(Some(MAX_TRAVERSE_DEPTH + 1))),
            Err(SearchValidationError::TraverseDepthOutOfRange { depth: 11, cap: 10 })
        );
        assert_eq!(validate(&request(Some(1))), Ok(()));
        assert_eq!(validate(&request(Some(MAX_TRAVERSE_DEPTH))), Ok(()));
    }

    #[test]
    fn traverse_from_names_exactly_one_reference() {
        let request = |from| SearchRequest {
            traverse: Some(Traverse {
                from,
                relationships: vec![SearchRelationship::Parent],
                direction: Direction::Outbound,
                depth: Some(1),
            }),
            ..Default::default()
        };
        assert_eq!(
            validate(&request(TraverseFrom::default())),
            Err(SearchValidationError::TraverseFromMissing)
        );
        assert_eq!(
            validate(&request(TraverseFrom {
                short_code: Some("ACME-S-0001".into()),
                id: Some(Uuid::new_v4()),
            })),
            Err(SearchValidationError::TraverseFromAmbiguous)
        );
        assert_eq!(
            validate(&request(TraverseFrom {
                short_code: None,
                id: Some(Uuid::new_v4()),
            })),
            Ok(())
        );
    }

    #[test]
    fn traverse_relationships_must_be_non_empty() {
        let request = SearchRequest {
            traverse: Some(Traverse {
                relationships: vec![],
                ..traverse(Some(1))
            }),
            ..Default::default()
        };
        assert_eq!(
            validate(&request),
            Err(SearchValidationError::NoRelationships)
        );
    }

    // -- limit / offset -----------------------------------------------------------

    /// COLLIERY-T-0264: a `limit` or an `offset` out of the range is not
    /// refused. It becomes the nearest limit of the range.
    #[test]
    fn limit_and_offset_out_of_the_range_go_to_the_range() {
        let request = |limit, offset| SearchRequest {
            limit,
            offset,
            ..q("x")
        };
        for (limit, used) in [
            (None, DEFAULT_LIMIT),
            (Some(0), 1),
            (Some(-5), 1),
            (Some(MAX_LIMIT), MAX_LIMIT),
            (Some(MAX_LIMIT + 1), MAX_LIMIT),
        ] {
            let request = request(limit, None);
            assert_eq!(validate(&request), Ok(()), "{limit:?}");
            assert_eq!(request.effective_limit(), used, "{limit:?}");
        }
        for (offset, used) in [(None, 0), (Some(-1), 0), (Some(40), 40)] {
            let request = request(None, offset);
            assert_eq!(validate(&request), Ok(()), "{offset:?}");
            assert_eq!(request.effective_offset(), used, "{offset:?}");
        }
    }

    #[test]
    fn effective_defaults() {
        let request = q("x");
        assert_eq!(request.effective_limit(), DEFAULT_LIMIT);
        assert_eq!(request.effective_offset(), 0);
    }

    /// KAIROS-T-0186: the default sort depends on whether there is a query to
    /// be relevant to.
    #[test]
    fn default_sort_is_relevance_only_when_there_is_a_query() {
        let with_query = q("x").effective_sort();
        assert_eq!(with_query.field, SortField::Relevance);
        assert_eq!(with_query.order, SortOrder::Desc);

        let filter_only = SearchRequest {
            filter: Some(SearchFilter {
                entity_type: Some(vec![SearchEntityType::Task]),
                ..Default::default()
            }),
            ..Default::default()
        };
        let without_query = filter_only.effective_sort();
        assert_eq!(without_query.field, SortField::CreatedAt);
        assert_eq!(without_query.order, SortOrder::Desc);
    }

    /// An explicit sort is always honoured, including where it differs from the
    /// new default — existing callers that named `created_at` keep it.
    #[test]
    fn explicit_sort_overrides_the_default() {
        let request = SearchRequest {
            sort: Some(Sort {
                field: SortField::CreatedAt,
                order: SortOrder::Asc,
            }),
            ..q("x")
        };
        let sort = request.effective_sort();
        assert_eq!(sort.field, SortField::CreatedAt);
        assert_eq!(sort.order, SortOrder::Asc);
    }

    /// Relevance to nothing is not a thing: it is a 400, not a quiet fallback
    /// to `created_at`, because a caller who asked for ranking and silently got
    /// chronology has been misled.
    #[test]
    fn relevance_without_a_query_is_rejected() {
        let sort = Some(Sort {
            field: SortField::Relevance,
            order: SortOrder::Desc,
        });
        let no_q = SearchRequest {
            sort,
            filter: Some(SearchFilter {
                entity_type: Some(vec![SearchEntityType::Task]),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            validate(&no_q),
            Err(SearchValidationError::RelevanceWithoutQuery)
        );
        assert_eq!(validate(&SearchRequest { sort, ..q("x") }), Ok(()));
    }

    #[test]
    fn relevance_round_trips_as_snake_case() {
        let json = r#"{"q":"x","sort":{"field":"relevance","order":"desc"}}"#;
        let request: SearchRequest = serde_json::from_str(json).unwrap();
        assert_eq!(request.effective_sort().field, SortField::Relevance);
        assert_eq!(serde_json::to_string(&request).unwrap(), json);
    }

    // -- serde shape (S-0005 field for field) -------------------------------------

    #[test]
    fn full_s0005_request_deserializes() {
        // The S-0005 "Unified Search" request example, verbatim (uuids made
        // concrete).
        let json = r#"{
            "q": "authentication",
            "filter": {
                "entity_type": ["task", "initiative"],
                "board_id": "0193a1c2-0000-7000-8000-000000000001",
                "column_id": "0193a1c2-0000-7000-8000-000000000002",
                "team_id": "0193a1c2-0000-7000-8000-000000000003",
                "task_type": ["bug", "tech_debt"],
                "is_bucket": false,
                "metadata": {"priority": "critical", "component": "auth*"},
                "created_after": "2026-01-01T00:00:00Z",
                "created_before": "2026-03-01T00:00:00Z",
                "include_deleted": false
            },
            "traverse": {
                "from": {"short_code": "S-0001"},
                "relationships": ["parent"],
                "direction": "outbound",
                "depth": 3
            },
            "sort": {"field": "created_at", "order": "desc"},
            "limit": 25,
            "offset": 0
        }"#;
        let request: SearchRequest = serde_json::from_str(json).expect("S-0005 example parses");
        assert_eq!(validate(&request), Ok(()));
        let filter = request.filter.as_ref().unwrap();
        assert_eq!(
            filter.entity_type,
            Some(vec![SearchEntityType::Task, SearchEntityType::Initiative])
        );
        assert_eq!(
            filter.task_type,
            Some(vec![SearchTaskType::Bug, SearchTaskType::TechDebt])
        );
        assert!(!filter.include_deleted);
        let traverse = request.traverse.as_ref().unwrap();
        assert_eq!(traverse.from.short_code.as_deref(), Some("S-0001"));
        assert_eq!(traverse.relationships, vec![SearchRelationship::Parent]);
        assert_eq!(traverse.direction, Direction::Outbound);
        assert_eq!(traverse.depth, Some(3));
        // Round-trips.
        let json = serde_json::to_string(&request).unwrap();
        let back: SearchRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(back, request);
    }

    #[test]
    fn unknown_vocabulary_is_rejected_by_serde() {
        assert!(
            serde_json::from_str::<SearchRequest>(r#"{"filter": {"entity_type": ["epic"]}}"#)
                .is_err()
        );
        assert!(
            serde_json::from_str::<SearchRequest>(r#"{"filter": {"task_type": ["story"]}}"#)
                .is_err()
        );
        assert!(
            serde_json::from_str::<SearchRequest>(
                r#"{"traverse": {"from": {"id": "0193a1c2-0000-7000-8000-000000000001"},
                "relationships": ["depends_on"], "direction": "outbound", "depth": 1}}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<SearchRequest>(
                r#"{"traverse": {"from": {"id": "0193a1c2-0000-7000-8000-000000000001"},
                "relationships": ["parent"], "direction": "sideways", "depth": 1}}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<SearchRequest>(r#"{"sort": {"field": "id", "order": "asc"}}"#)
                .is_err()
        );
        // Unknown top-level / nested fields are typos, not silently ignored.
        assert!(serde_json::from_str::<SearchRequest>(r#"{"query": "auth"}"#).is_err());
        assert!(serde_json::from_str::<SearchRequest>(r#"{"filter": {"boards": []}}"#).is_err());
    }

    // -- metadata glob translation (T-0011 semantics) ------------------------------

    #[test]
    fn metadata_like_pattern_translates_globs_and_escapes_metacharacters() {
        // Trailing glob — the sanctioned position.
        assert_eq!(metadata_like_pattern("auth*"), "auth%");
        // No glob: equivalent to equality under LIKE.
        assert_eq!(metadata_like_pattern("critical"), "critical");
        // LIKE metacharacters in the value match themselves literally.
        assert_eq!(metadata_like_pattern("100%"), "100\\%");
        assert_eq!(metadata_like_pattern("a_b"), "a\\_b");
        assert_eq!(metadata_like_pattern("a\\b"), "a\\\\b");
        // Every '*' translates (mirroring the T-0011 SQL translation), even
        // mid-string.
        assert_eq!(metadata_like_pattern("a*b*"), "a%b%");
        assert_eq!(metadata_like_pattern("*"), "%");
    }
}
