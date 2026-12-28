//! Data layer for the T-0042 search + relationships views: mirror DTOs
//! and domain fetchers over [`crate::api`]'s `get_json`/`post_json`/
//! `delete_json` helpers.
//!
//! Kept inside the T-0042 page module (rather than appended to the shared
//! `api.rs`) so the concurrent GUI fan-out tasks don't contend over one
//! file; the mirror-DTO rules from docs/gui-conventions.md §4 apply
//! unchanged — every mirror is partial on purpose and carries a
//! `mirror of:` line, request mirrors serialize the exact S-0005 field
//! names (the server is `deny_unknown_fields`), and decode/encode tests
//! run on the host (`cargo test -p kairos-web`).

use std::collections::BTreeMap;

use aurora_dark::tokens::ApiError;
use serde::{Deserialize, Serialize};

use crate::api;
use crate::auth::Auth;

// ---------------------------------------------------------------------------
// Short-code → API family plumbing
// ---------------------------------------------------------------------------

/// The API family (plural path segment) for a short code's type letter
/// (`PREFIX-S-0001` → `strategies`, per `kairos_core::short_code`).
pub fn family_of(short_code: &str) -> Option<&'static str> {
    let mut parts = short_code.rsplit('-');
    let _number = parts.next()?;
    match parts.next()? {
        "S" => Some("strategies"),
        "I" => Some("initiatives"),
        "T" => Some("tasks"),
        "D" => Some("documents"),
        "A" => Some("adrs"),
        _ => None,
    }
}

/// [`family_of`] as an [`ApiError`] for fetchers that need a family.
fn family_or_err(short_code: &str) -> Result<&'static str, ApiError> {
    family_of(short_code).ok_or_else(|| {
        ApiError::Unknown(format!(
            "{short_code:?} is not a short code. A short code has the form PLATFORM-T-0001."
        ))
    })
}

// ---------------------------------------------------------------------------
// Unified search (POST /api/search, KAIROS-A-0007 / S-0005)
// ---------------------------------------------------------------------------

/// mirror of: `kairos_client::types_search::SearchRequest` (each field;
/// the server accepts any subset).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SearchRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub q: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter: Option<SearchFilter>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub traverse: Option<SearchTraverse>,
    /// `None` is the default of the server: `relevance desc` with `q`,
    /// `created_at desc` without (KAIROS-T-0186).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sort: Option<SearchSort>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<i64>,
}

/// mirror of: `kairos_client::types_search::SearchSort`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SearchSort {
    /// `created_at|updated_at|title|relevance`.
    pub field: String,
    /// `asc|desc`.
    pub order: String,
}

/// `skip_serializing_if` for a `bool` that is only interesting when set.
fn is_false(flag: &bool) -> bool {
    !*flag
}

/// mirror of: `kairos_client::types_search::SearchFilter` (partial: the
/// board, the column and the team go by slug or name, so `board_id`,
/// `column_id` and `team_id` are not here; KAIROS-T-0583).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SearchFilter {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entity_type: Option<Vec<String>>,
    /// A board slug (KAIROS-T-0368).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub board: Option<String>,
    /// A column name, with `board` (KAIROS-T-0552).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<String>,
    /// A team slug.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    /// A repository slug.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_type: Option<Vec<String>>,
    /// `planned|support`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_class: Option<Vec<String>>,
    /// The states of an ADR: `draft|decided|superseded`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_bucket: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_after: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_before: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_after: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_before: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata_missing: Option<Vec<String>>,
    /// A person: `me`, an email, a user name or a user id (KAIROS-T-0488).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claimed_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owned_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_by: Option<String>,
    /// Ask for archived — "put away" in this GUI's words (ADR-20,
    /// KAIROS-T-0163) — work as well as live work. **Nothing to do with
    /// a document's editorial `lifecycle: archived`** (KAIROS-T-0078),
    /// which is not a visibility state and is not expressible here;
    /// whoever eventually renames one of the two will trip over this
    /// field, hence the note.
    ///
    /// The server types it as a plain `bool` (`#[serde(default)]`), but
    /// the mirror omits it while false so an ordinary search sends the
    /// byte-identical body it sent before this field existed. Since
    /// KAIROS-T-0157 the flag is *constraining* on its own, so a filter
    /// carrying only this is a valid request rather than a 400.
    #[serde(skip_serializing_if = "is_false")]
    pub include_deleted: bool,
}

impl SearchFilter {
    /// Does this filter constrain anything? (An all-`None` filter is
    /// omitted from the request — the server requires at least one
    /// constraining capability.)
    pub fn is_empty(&self) -> bool {
        self == &SearchFilter::default()
    }
}

/// mirror of: `kairos_client::types_search::SearchTraverse`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SearchTraverse {
    pub from: SearchTraverseFrom,
    pub relationships: Vec<String>,
    pub direction: String,
    pub depth: u32,
}

/// mirror of: `kairos_client::types_search::SearchTraverseFrom` (partial —
/// the view always starts from a short code, never a raw id).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SearchTraverseFrom {
    pub short_code: String,
}

/// mirror of: `kairos_client::types_search::SearchResponse`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct SearchResponse {
    pub results: SearchResultGroups,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
}

/// mirror of: `kairos_client::types_search::SearchResultGroups` (partial —
/// every group decodes into the one [`Hit`] row shape the list renders;
/// empty groups are omitted from the wire, hence the defaults).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct SearchResultGroups {
    #[serde(default)]
    pub strategies: Vec<Hit>,
    #[serde(default)]
    pub initiatives: Vec<Hit>,
    #[serde(default)]
    pub tasks: Vec<Hit>,
    #[serde(default)]
    pub documents: Vec<Hit>,
    #[serde(default)]
    pub adrs: Vec<Hit>,
}

/// One result row. mirror of: `kairos_client::types_cards::{StrategyCard,
/// InitiativeCard, TaskCard, DocumentCard, AdrCard}` (partial — the common
/// fields every row renders, plus the per-type badges; serde ignores each
/// type's other fields). A hit has no content (KAIROS-T-0602).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Hit {
    pub short_code: String,
    pub title: String,
    /// Tasks only (`task|bug|tech_debt|support|spike`).
    #[serde(default)]
    pub task_type: Option<String>,
    /// Initiatives only (standing buckets, KAIROS-A-0001).
    #[serde(default)]
    pub is_bucket: Option<bool>,
    /// ADRs only: `draft|decided|superseded` (KAIROS-A-0095).
    #[serde(default)]
    pub state: Option<String>,
    /// RFC 3339.
    pub created_at: String,
    /// When this hit was put away, RFC 3339; **absent while it is live**,
    /// so presence is the marker (KAIROS-T-0157 / ADR-20). A hit can only
    /// be here at all when `filter.include_deleted` asked for it, but the
    /// row still has to say so — an unmarked archived hit is worse than a
    /// missing one, because the reader acts on it.
    #[serde(default)]
    pub archived_at: Option<String>,
    /// About 200 characters of the content, near the first match of the
    /// query (KAIROS-T-0602). `None` for an empty content, and from an
    /// older server.
    #[serde(default)]
    pub snippet: Option<String>,
    /// The board (UUID). A document and an ADR have none.
    #[serde(default)]
    pub board_id: Option<String>,
    /// The column (UUID). A document and an ADR have none.
    #[serde(default)]
    pub column_id: Option<String>,
    /// The team (UUID): for a document or an ADR, its owner, and
    /// `None` is the organization.
    #[serde(default)]
    pub team_id: Option<String>,
    /// Tasks only: the claim, while the task is in Active.
    #[serde(default)]
    pub claim: Option<HitPerson>,
    /// Strategies and initiatives only: the owner.
    #[serde(default)]
    pub owner: Option<HitPerson>,
}

/// mirror of: `kairos_client::types::{TaskClaim, ItemOwner}` (partial).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct HitPerson {
    pub display_name: String,
    /// True when an agent key of the person made the claim.
    #[serde(default)]
    pub agent: bool,
}

/// `POST /api/search`.
pub async fn search(auth: Auth, request: &SearchRequest) -> Result<SearchResponse, ApiError> {
    api::post_json(auth, "/api/search", request).await
}

// ---------------------------------------------------------------------------
// Boards (filter-builder options)
// ---------------------------------------------------------------------------

/// mirror of: `kairos_client::types_org::Board` (partial).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Board {
    pub id: String,
    pub slug: String,
    pub board_level: String,
}

/// mirror of: `kairos_client::types_org::BoardDetail` (partial — only the
/// column list; the flattened board fields are ignored).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct BoardColumns {
    pub columns: Vec<BoardColumn>,
}

/// mirror of: `kairos_client::types_org::BoardColumn` (partial).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct BoardColumn {
    pub id: String,
    pub name: String,
}

/// `GET /api/boards`: each live board, page after page (COLLIERY-T-0258),
/// so that the board filter offers each board.
pub async fn boards(auth: Auth) -> Result<Vec<Board>, ApiError> {
    api::get_all(auth, "/api/boards").await
}

/// `GET /api/boards/{id}` → its columns, in position order.
pub async fn board_columns(auth: Auth, board_id: &str) -> Result<Vec<BoardColumn>, ApiError> {
    api::get_json::<BoardColumns>(auth, &format!("/api/boards/{board_id}"))
        .await
        .map(|detail| detail.columns)
}

/// mirror of: `kairos_client::types_org::Team` (partial).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Team {
    #[serde(default)]
    pub id: String,
    pub slug: String,
    pub name: String,
}

/// `GET /api/teams`: each team, for the team filter.
pub async fn teams(auth: Auth) -> Result<Vec<Team>, ApiError> {
    api::get_all(auth, "/api/teams").await
}

/// mirror of: `kairos_client::types_org::OrgMember` (partial).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Member {
    pub email: String,
    pub display_name: String,
}

/// `GET /api/members`: each member, for the person filters.
pub async fn members(auth: Auth) -> Result<Vec<Member>, ApiError> {
    api::get_all(auth, "/api/members").await
}

/// mirror of: `kairos_client::types_repositories::Repository` (partial).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Repository {
    #[serde(default)]
    pub id: String,
    pub slug: String,
}

/// `GET /api/repositories`: each repository, for the repository filter.
pub async fn repositories(auth: Auth) -> Result<Vec<Repository>, ApiError> {
    api::get_all(auth, "/api/repositories").await
}

// ---------------------------------------------------------------------------
// Relationships (T-0020 endpoints, graph semantics per A-0001)
// ---------------------------------------------------------------------------

/// mirror of: `kairos_client::types_meta::ItemRelationshipsResponse`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ItemRelationships {
    /// Edges where the item is the SOURCE (children via `parent`, items it
    /// blocks via `blocks`, …).
    #[serde(default)]
    pub outgoing: Vec<RelationshipGroup>,
    /// Edges where the item is the TARGET (its parent via `parent`, items
    /// blocking it via `blocks`, …).
    #[serde(default)]
    pub incoming: Vec<RelationshipGroup>,
}

impl ItemRelationships {
    /// The neighbors of one relationship type in one direction. The views
    /// walk the groups directly; this accessor backs the decode test.
    #[cfg(test)]
    pub fn group(&self, relationship: &str, outgoing: bool) -> Vec<RelatedItem> {
        let groups = if outgoing {
            &self.outgoing
        } else {
            &self.incoming
        };
        groups
            .iter()
            .filter(|g| g.relationship == relationship)
            .flat_map(|g| g.items.iter().cloned())
            .collect()
    }
}

/// mirror of: `kairos_client::types_meta::RelationshipGroup`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct RelationshipGroup {
    pub relationship: String,
    pub items: Vec<RelatedItem>,
}

/// mirror of: `kairos_client::types_meta::RelatedItem` (partial — `id` is
/// not needed, edges are deleted by `relationship_id`).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct RelatedItem {
    pub relationship_id: String,
    pub short_code: String,
    pub entity_type: String,
    pub title: String,
    /// When this neighbour was put away, RFC 3339; absent while live
    /// (KAIROS-T-0158). Relationship lists are archived-INCLUSIVE, so
    /// without this the manage panel would offer to unlink an edge whose
    /// far end is archived while showing it as ordinary live work.
    #[serde(default)]
    pub archived_at: Option<String>,
}

/// mirror of: `kairos_client::types_meta::CreateRelationshipRequest`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CreateRelationship {
    pub source_short_code: String,
    pub target_short_code: String,
    pub relationship: String,
}

/// mirror of: `kairos_client::types_meta::Relationship` (partial).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct CreatedRelationship {
    pub id: String,
}

/// mirror of: `kairos_client::types_meta::ProposedRelationship` (partial).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ProposedRelationship {
    pub message: String,
}

/// The two answers of `POST /api/relationships` (KAIROS-T-0569): a
/// proposal of a `blocks` edge (202, it has `message`), or the edge (201).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum LinkOutcome {
    Proposed(ProposedRelationship),
    Linked(CreatedRelationship),
}

/// mirror of: `kairos_client::types_meta::DeletedResponse` (partial).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct DeletedRelationship {
    pub id: String,
}

/// `GET /api/{family}/{short_code}/relationships`.
pub async fn relationships(auth: Auth, short_code: &str) -> Result<ItemRelationships, ApiError> {
    let family = family_or_err(short_code)?;
    api::get_json(auth, &format!("/api/{family}/{short_code}/relationships")).await
}

/// `POST /api/relationships` (the link rule, COLLIERY-T-0228: the caller may
/// edit one end; the typed 422s — `RELATIONSHIP_RULE`,
/// `CYCLE_DETECTED`, `ALREADY_LINKED` — arrive as `ApiError::Http{code}`).
/// A `blocks` edge needs the target; the source alone gives a proposal
/// (KAIROS-T-0569).
pub async fn create_relationship(
    auth: Auth,
    request: &CreateRelationship,
) -> Result<LinkOutcome, ApiError> {
    api::post_json(auth, "/api/relationships", request).await
}

/// `DELETE /api/relationships/{id}` (the link rule, as for the create).
/// A refusal arrives as `ApiError::Http`, and the panel shows the message
/// of the server. The client makes no check of its own.
pub async fn delete_relationship(
    auth: Auth,
    relationship_id: &str,
) -> Result<DeletedRelationship, ApiError> {
    api::delete_json(auth, &format!("/api/relationships/{relationship_id}")).await
}

// The old item-summary + sequential parent-chain walk (up to 10 upward
// GETs per page view) died with the five-panel explorer (KAIROS-T-0089):
// the graph canvas renders lineage from ONE subgraph fetch.

#[cfg(test)]
mod tests {
    use super::*;

    /// Type letters map to the S-0004 families; junk maps to none.
    #[test]
    fn family_of_maps_type_letters() {
        assert_eq!(family_of("DEMO-S-0001"), Some("strategies"));
        assert_eq!(family_of("DEMO-I-0002"), Some("initiatives"));
        assert_eq!(family_of("ACME-T-0042"), Some("tasks"));
        assert_eq!(family_of("K-D-9999"), Some("documents"));
        assert_eq!(family_of("DEMO-A-0001"), Some("adrs"));
        assert_eq!(family_of("DEMO-X-0001"), None);
        assert_eq!(family_of("not a code"), None);
        assert_eq!(family_of(""), None);
    }

    /// The request mirror serializes the exact S-0005 field names (the
    /// server rejects unknown fields) and omits everything unset.
    #[test]
    fn search_request_serializes_s0005_field_names() {
        let request = SearchRequest {
            q: Some("authentication".into()),
            filter: Some(SearchFilter {
                entity_type: Some(vec!["task".into()]),
                board: Some("kairos".into()),
                column: Some("Todo".into()),
                task_type: Some(vec!["bug".into(), "tech_debt".into()]),
                metadata: Some(BTreeMap::from([("priority".into(), "critical".into())])),
                created_after: Some("2026-01-01T00:00:00Z".into()),
                created_before: Some("2026-03-01T00:00:00Z".into()),
                include_deleted: true,
                ..SearchFilter::default()
            }),
            traverse: Some(SearchTraverse {
                from: SearchTraverseFrom {
                    short_code: "DEMO-S-0001".into(),
                },
                relationships: vec!["parent".into()],
                direction: "outbound".into(),
                depth: 3,
            }),
            sort: Some(SearchSort {
                field: "title".into(),
                order: "asc".into(),
            }),
            limit: Some(25),
            offset: Some(0),
        };
        let value = serde_json::to_value(&request).expect("serializes");
        assert_eq!(
            value,
            serde_json::json!({
                "q": "authentication",
                "filter": {
                    "entity_type": ["task"],
                    "board": "kairos",
                    "column": "Todo",
                    "task_type": ["bug", "tech_debt"],
                    "metadata": {"priority": "critical"},
                    "created_after": "2026-01-01T00:00:00Z",
                    "created_before": "2026-03-01T00:00:00Z",
                    "include_deleted": true
                },
                "traverse": {
                    "from": {"short_code": "DEMO-S-0001"},
                    "relationships": ["parent"],
                    "direction": "outbound",
                    "depth": 3
                },
                "sort": {"field": "title", "order": "asc"},
                "limit": 25,
                "offset": 0
            })
        );

        // Unset fields vanish (a bare `{}` would be a server-side 400,
        // which the page never sends — see `SearchPage::build_request`).
        let empty = serde_json::to_value(SearchRequest::default()).expect("serializes");
        assert_eq!(empty, serde_json::json!({}));
    }

    /// KAIROS-T-0163: the put-away toggle is expressible on its own —
    /// `include_deleted` alone makes the filter constraining (so it is
    /// sent, not dropped), and while OFF it does not appear on the wire
    /// at all, which is what keeps a default search byte-identical to
    /// the one this page sent before the toggle existed.
    #[test]
    fn include_deleted_is_expressible_and_silent_when_off() {
        let asked = SearchFilter {
            include_deleted: true,
            ..SearchFilter::default()
        };
        assert!(!asked.is_empty(), "the flag alone constrains the search");
        assert_eq!(
            serde_json::to_value(&asked).expect("serializes"),
            serde_json::json!({"include_deleted": true})
        );

        let off = SearchFilter {
            entity_type: Some(vec!["task".into()]),
            ..SearchFilter::default()
        };
        assert_eq!(
            serde_json::to_value(&off).expect("serializes"),
            serde_json::json!({"entity_type": ["task"]}),
            "an unasked search says nothing about archived work"
        );
        assert!(SearchFilter::default().is_empty());
    }

    /// The response mirror decodes a realistic grouped body — typed extra
    /// fields are ignored, omitted groups default to empty.
    #[test]
    fn search_response_mirror_decodes_server_shape() {
        let body = serde_json::json!({
            "results": {
                "tasks": [{
                    "id": "0193a1c2-0000-7000-8000-000000000009",
                    "short_code": "DEMO-T-0007",
                    "title": "Sign-up form drops UTF-8 names",
                    "content": "Names with combining characters…",
                    "board_id": "0193a1c2-0000-7000-8000-000000000001",
                    "column_id": "0193a1c2-0000-7000-8000-000000000002",
                    "task_type": "bug",
                    "team_id": null,
                    "version": 1,
                    "created_by": "u", "updated_by": "u",
                    "created_at": "2026-07-01T10:00:00Z",
                    "updated_at": "2026-07-01T10:00:00Z"
                }],
                "initiatives": [{
                    "id": "i", "short_code": "DEMO-I-0003", "title": "Bugs",
                    "content": "", "board_id": "b", "column_id": "c",
                    "complexity": null, "is_bucket": true, "bucket_type": "bug",
                    "version": 1, "created_by": "u", "updated_by": "u",
                    "created_at": "2026-07-01T09:00:00Z",
                    "updated_at": "2026-07-01T09:00:00Z"
                }]
            },
            "total": 2,
            "limit": 25,
            "offset": 0
        });
        let response: SearchResponse = serde_json::from_value(body).expect("mirror decodes");
        assert_eq!(response.total, 2);
        assert_eq!(response.results.tasks[0].short_code, "DEMO-T-0007");
        assert_eq!(response.results.tasks[0].task_type.as_deref(), Some("bug"));
        assert_eq!(response.results.initiatives[0].is_bucket, Some(true));
        assert!(response.results.strategies.is_empty());
        assert!(response.results.documents.is_empty());
        assert!(response.results.adrs.is_empty());
        // Live hits carry no marker — the field is absent, not null.
        assert_eq!(response.results.tasks[0].archived_at, None);
    }

    /// KAIROS-T-0157 marks archived hits on the wire; the mirror has to
    /// carry the field or the result list silently renders them as live
    /// (the partial-struct trap — nothing fails to build).
    #[test]
    fn an_archived_hit_arrives_marked() {
        let body = serde_json::json!({
            "results": {"tasks": [{
                "id": "t", "short_code": "DEMO-T-0009",
                "title": "Finished work, put away",
                "content": "", "board_id": "b", "column_id": "c",
                "task_type": "task", "team_id": null, "version": 1,
                "created_by": "u", "updated_by": "u",
                "created_at": "2026-07-01T10:00:00Z",
                "updated_at": "2026-07-01T10:00:00Z",
                "archived_at": "2026-09-23T11:30:07.479107Z"
            }]},
            "total": 1, "limit": 25, "offset": 0
        });
        let response: SearchResponse = serde_json::from_value(body).expect("mirror decodes");
        assert_eq!(
            response.results.tasks[0].archived_at.as_deref(),
            Some("2026-09-23T11:30:07.479107Z")
        );
    }

    /// KAIROS-T-0602: a hit is a card. It has a snippet and no content,
    /// and the mirror decodes it.
    #[test]
    fn a_card_hit_has_a_snippet() {
        let body = serde_json::json!({
            "results": {"documents": [{
                "id": "d", "short_code": "DEMO-D-0001", "title": "Login design",
                "team_id": "t", "impacts": [], "template_id": null,
                "lifecycle": "draft", "version": 1,
                "created_at": "2026-07-01T10:00:00Z",
                "updated_at": "2026-07-01T10:00:00Z",
                "snippet": "…the login form posts to the token route…"
            }]},
            "total": 1, "limit": 25, "offset": 0
        });
        let response: SearchResponse = serde_json::from_value(body).expect("mirror decodes");
        assert_eq!(
            response.results.documents[0].snippet.as_deref(),
            Some("…the login form posts to the token route…")
        );
    }

    /// KAIROS-T-0583: a hit says where it is and who has it: the board,
    /// the column, the claim of a task and the owner of an initiative.
    #[test]
    fn a_hit_has_its_place_and_its_person() {
        let body = serde_json::json!({
            "results": {
                "tasks": [{
                    "id": "t", "short_code": "DEMO-T-0001", "title": "Fix it",
                    "board_id": "b1", "column_id": "c1", "task_type": "bug",
                    "work_class": "planned", "version": 1,
                    "created_at": "2026-07-01T10:00:00Z",
                    "updated_at": "2026-07-01T10:00:00Z",
                    "claim": {"user_id": "u", "display_name": "Robin", "agent": true,
                              "claimed_at": "2026-07-02T10:00:00Z"}
                }],
                "initiatives": [{
                    "id": "i", "short_code": "DEMO-I-0001", "title": "Plan",
                    "board_id": "b2", "column_id": "c2", "is_bucket": false,
                    "version": 1,
                    "created_at": "2026-07-01T10:00:00Z",
                    "updated_at": "2026-07-01T10:00:00Z",
                    "owner": {"user_id": "u", "display_name": "Sam",
                              "claimed_at": "2026-07-02T10:00:00Z"}
                }],
                "documents": [{
                    "id": "d", "short_code": "DEMO-D-0001", "title": "Doc",
                    "team_id": "t3", "impacts": [], "lifecycle": "draft",
                    "version": 1,
                    "created_at": "2026-07-01T10:00:00Z",
                    "updated_at": "2026-07-01T10:00:00Z"
                }]
            },
            "total": 3, "limit": 25, "offset": 0
        });
        let response: SearchResponse = serde_json::from_value(body).expect("mirror decodes");
        let task = &response.results.tasks[0];
        assert_eq!(task.board_id.as_deref(), Some("b1"));
        assert_eq!(task.column_id.as_deref(), Some("c1"));
        let claim = task.claim.as_ref().expect("claim");
        assert_eq!(claim.display_name, "Robin");
        assert!(claim.agent);
        let owner = response.results.initiatives[0]
            .owner
            .as_ref()
            .expect("owner");
        assert_eq!(owner.display_name, "Sam");
        assert!(!owner.agent);
        let doc = &response.results.documents[0];
        assert_eq!(doc.team_id.as_deref(), Some("t3"));
        assert_eq!(doc.board_id, None);
        assert_eq!(doc.column_id, None);
        assert_eq!(doc.claim, None);
    }

    /// The relationships mirror decodes the T-0020 grouped shape, and
    /// `group()` picks one relationship in one direction.
    #[test]
    fn relationships_mirror_decodes_server_shape() {
        let body = serde_json::json!({
            "short_code": "DEMO-I-0002",
            "outgoing": [
                {"relationship": "parent", "items": [
                    {"relationship_id": "e1", "id": "x", "short_code": "DEMO-T-0001",
                     "entity_type": "task", "title": "Sign-up form UI skeleton"}
                ]},
                {"relationship": "supports", "items": [
                    {"relationship_id": "e2", "id": "y", "short_code": "DEMO-D-0001",
                     "entity_type": "document", "title": "PRD: Portal sign-up flow"}
                ]}
            ],
            "incoming": [
                {"relationship": "parent", "items": [
                    {"relationship_id": "e3", "id": "z", "short_code": "DEMO-S-0001",
                     "entity_type": "strategy", "title": "Self-serve customer onboarding"}
                ]},
                {"relationship": "blocks", "items": [
                    {"relationship_id": "e4", "id": "w", "short_code": "DEMO-T-0099",
                     "entity_type": "task", "title": "The blocker that finished",
                     "archived_at": "2026-09-23T11:30:07.479107Z"}
                ]}
            ]
        });
        let rels: ItemRelationships = serde_json::from_value(body).expect("mirror decodes");
        assert_eq!(rels.group("parent", true).len(), 1);
        assert_eq!(rels.group("parent", false)[0].short_code, "DEMO-S-0001");
        assert_eq!(rels.group("supports", true)[0].entity_type, "document");
        assert!(rels.group("blocks", true).is_empty());
        // KAIROS-T-0158: archived neighbours ride along, marked — a live
        // one carries no `archived_at` at all.
        assert_eq!(rels.group("parent", false)[0].archived_at, None);
        assert_eq!(
            rels.group("blocks", false)[0].archived_at.as_deref(),
            Some("2026-09-23T11:30:07.479107Z")
        );
    }
}

// ---------------------------------------------------------------------------
// Focal subgraph (KAIROS-T-0089, contract from KAIROS-T-0088)
// ---------------------------------------------------------------------------

/// mirror of: `kairos_client::types_graph::GraphNode`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct GraphNode {
    pub id: String,
    pub short_code: String,
    /// `strategy|initiative|task|document|adr`.
    pub entity_type: String,
    pub title: String,
    /// Board column name for workflow items; lifecycle for documents.
    pub status: String,
    /// Hop distance from the focus (0 = the focus).
    pub depth: i32,
    /// Total edge count; `+N` = degree − edges shown. Archived
    /// neighbours count, because they are drawn (KAIROS-T-0158) — the
    /// arithmetic already balances, so do not "fix" it.
    pub degree: i64,
    /// When this node was put away, RFC 3339; absent while live
    /// (KAIROS-T-0158). The subgraph is archived-INCLUSIVE so the paths
    /// THROUGH an archived node survive; drawing such a node as live is
    /// the one wrong answer.
    #[serde(default)]
    pub archived_at: Option<String>,
    /// `true` while the node is in a terminal column (COLLIERY-T-0233).
    /// A `blocks` arrow with a done node at one end is history, and the
    /// canvas draws it with the resolved style.
    #[serde(default)]
    pub done: bool,
}

/// mirror of: `kairos_client::types_graph::GraphEdge`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct GraphEdge {
    pub source_id: String,
    pub target_id: String,
    /// `parent|supports|informs|supersedes|amends|blocks`.
    pub relationship: String,
    pub depth: i32,
}

/// mirror of: `kairos_client::types_graph::GraphResponse`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct GraphResponse {
    pub focus: String,
    pub depth: u32,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
}

/// `GET /api/{family}/{code}/graph?depth=N` — the focal subgraph.
pub async fn item_graph(
    auth: Auth,
    short_code: &str,
    depth: Option<u32>,
) -> Result<GraphResponse, ApiError> {
    let family = family_or_err(short_code)?;
    let path = match depth {
        Some(depth) => format!("/api/{family}/{short_code}/graph?depth={depth}"),
        None => format!("/api/{family}/{short_code}/graph"),
    };
    api::get_json(auth, &path).await
}

#[cfg(test)]
mod graph_tests {
    use super::*;

    /// `GraphResponse` decodes the KAIROS-T-0088 wire shape.
    #[test]
    fn graph_response_mirror_decodes_server_shape() {
        let body = serde_json::json!({
            "focus": "DEMO-T-0002",
            "depth": 2,
            "nodes": [{
                "id": "n1", "short_code": "DEMO-T-0002", "entity_type": "task",
                "title": "Password-less email auth", "status": "Todo",
                "depth": 0, "degree": 3
            }, {
                "id": "n2", "short_code": "DEMO-I-0001", "entity_type": "initiative",
                "title": "Sign-up overhaul", "status": "Done",
                "depth": 1, "degree": 4,
                "archived_at": "2026-09-23T11:30:07.479107Z",
                "done": true
            }],
            "edges": [{
                "source_id": "n2", "target_id": "n1",
                "relationship": "parent", "depth": 1
            }]
        });
        let decoded: GraphResponse = serde_json::from_value(body).expect("mirror decodes");
        assert_eq!(decoded.focus, "DEMO-T-0002");
        assert_eq!(decoded.nodes[0].degree, 3);
        assert_eq!(decoded.edges[0].relationship, "parent");
        // KAIROS-T-0158: an archived node is drawn, so it must be marked.
        assert_eq!(decoded.nodes[0].archived_at, None);
        assert_eq!(
            decoded.nodes[1].archived_at.as_deref(),
            Some("2026-09-23T11:30:07.479107Z")
        );
        // COLLIERY-T-0233: a node in a terminal column carries `done`. A
        // payload without the field decodes as not done.
        assert!(!decoded.nodes[0].done);
        assert!(decoded.nodes[1].done);
    }
}
