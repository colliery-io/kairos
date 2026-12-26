//! Activity feed (KAIROS-T-0044).
//!
//! [`ActivityPage`] (`/activity`) is the tenant-wide `activity_log` feed
//! (KAIROS-A-0004): filterable by entity short code, actor, action, team and
//! `since` timestamp (all combinable, S-0005), paginated, entity cells
//! linking to the `/items/{short_code}` detail route.
//!
//! KAIROS-T-0861: each change is a sentence ([`sentence`]) under the title of
//! its item: who, what and when. The changes that follow each other on one
//! item are under one title.
//!
//! The content history of one item is in [`history`].
//!
//! # Data-layer notes (docs/gui-conventions.md § Data layer)
//!
//! - The activity API filters by `entity_id`/`actor_id` (UUIDs). The
//!   short-code entity filter resolves client-side: the code's type letter
//!   names the family, `GET /api/{family}/{code}` yields the id. The actor
//!   filter picks from `GET /api/members` (open tenant-wide).
//! - The SERVER applies each filter (COLLIERY-T-0265), so the pager and the
//!   count are those of the entries after the filters. The filter `team`
//!   was a filter of the page that the browser had: a page of 25 entries
//!   could show no entry of a team that had entries on the next page.
//! - Entity *links* come from the entry (COLLIERY-T-0262): the server
//!   gives the short code and the title of the item of each entry, so the
//!   page reads no list of items. [`entity_cell`] makes the title. An entry
//!   with no item names the type of its thing.
//! - The item filter has a picker (KAIROS-T-0584): after a short pause in
//!   the typing, the page sends the text to `POST /api/search` and shows
//!   the matches. A click on a match puts its code in the field. A typed
//!   code works as before. "Since" is a date field: the filter starts at
//!   00:00 UTC of the date.

mod history;
mod sentence;

use std::collections::HashMap;

use aurora_dark::components::{
    Anchor, Button, Combobox, Empty, ErrorState, Group, Loading, PageHeader, Pill, Select, Stack,
    Text, TextInput,
};
use aurora_dark::data::{Pagination, RelativeTime};
use aurora_dark::tokens::{ApiError, token};
use leptos::prelude::*;
use serde::Deserialize;

use crate::api;
use crate::auth::{Auth, use_auth};
use crate::pages::card::CardCode;
use crate::pages::item::api::Family;
use crate::pages::level_mark::LevelMark;
use crate::pages::search::data::{
    self as search_data, SearchFilter, SearchRequest, SearchResponse, search,
};
use crate::pages::teams::api as teams_api;

use sentence::{Names, action_words, sentence};

pub use history::ItemHistoryPage;
pub(crate) use history::{DiffLines, diff_lines};

/// Feed page size. Deliberately below the server default (50) so
/// pagination is exercised on modest datasets.
const PAGE_SIZE: i64 = 25;

/// The "no filter" option label shared by the actor/action selects.
const ALL: &str = "(all)";

/// The pause in the typing before the item picker searches, in ms.
const PICKER_PAUSE_MS: u64 = 250;

/// The most matches that the item picker shows.
const PICKER_MATCHES: i64 = 8;

// ---------------------------------------------------------------------------
// Mirror DTOs (partial on purpose; serde ignores the rest)
// ---------------------------------------------------------------------------

/// mirror of: `kairos_client::types::ListEnvelope<T>`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ListEnvelope<T> {
    pub items: Vec<T>,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
}

/// mirror of: `kairos_client::types_meta::ActivityRepository`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ActivityRepository {
    pub full_name: String,
    pub url: String,
    pub forge: String,
}

/// mirror of: `kairos_client::types_meta::ActivityEntry`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ActivityEntry {
    pub id: String,
    pub actor_id: String,
    pub action: String,
    pub entity_id: Option<String>,
    pub entity_type: Option<String>,
    pub details: String,
    pub occurred_at: String,
    /// The short code of the item of the entry (COLLIERY-T-0262). Absent
    /// when the entry is not about an item, and when Kairos does not have
    /// the item.
    #[serde(default)]
    pub entity_short_code: Option<String>,
    /// The title of the item, as it is now.
    #[serde(default)]
    pub entity_title: Option<String>,
    /// When the item was archived (RFC 3339), absent for a live item.
    #[serde(default)]
    pub entity_archived_at: Option<String>,
    /// The repository of a `forge_event` entry. Absent for any other
    /// entry, and from an older server.
    #[serde(default)]
    pub entity_repository: Option<ActivityRepository>,
    /// The agent key of the change, when an agent made it with the agent
    /// key of a person (KAIROS-T-0359). Absent from an older server.
    #[serde(default)]
    pub agent_key_id: Option<String>,
}

/// mirror of: `kairos_client::types_org::OrgMember` (partial).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Member {
    pub user_id: String,
    pub email: String,
    pub display_name: String,
}

/// mirror of: the shared head of `kairos_client::types::{Strategy,
/// Initiative, Task, Document, Adr}` (partial) — every entity family
/// carries these four fields with these names.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ItemHead {
    pub id: String,
    pub short_code: String,
    pub title: String,
    pub version: i32,
    /// When the item was PUT AWAY (RFC 3339), absent while it is live
    /// (KAIROS-T-0154, ADR-20). History is the audit answer, so this page
    /// serves an archived item exactly as it serves a live one — and says
    /// so, loudly, because the versions read identically either way.
    #[serde(default)]
    pub archived_at: Option<String>,
}

// ---------------------------------------------------------------------------
// Pure helpers (host-tested)
// ---------------------------------------------------------------------------

/// The `activity_log.action` vocabulary (KAIROS-A-0004; enforcement point
/// is `kairos_db::models::enums::ActivityAction`). COLLIERY-T-0265: the
/// list has each action of the server, in the order of the server, so the
/// filter can select each of them. `update` is the action of a change to a
/// team, a delivery stream, a membership or a user.
const ACTIONS: &[&str] = &[
    "transition",
    "create",
    "delete",
    "relationship_add",
    "relationship_remove",
    "capability_grant",
    "capability_revoke",
    "board_config",
    "work_class",
    "lifecycle",
    "repository",
    "complexity",
    "board_move",
    "restore",
    "update",
    "rename",
    "claim",
    "hand_off",
    "release",
    "cancel",
    "purge",
    "publish",
    "unpublish",
    "retention_sweep",
    "forge_event",
];

/// Map a `{PREFIX}-{LETTER}-{NNNN}` short code (S-0004) onto its API
/// family path segment. `None` for anything that doesn't parse.
fn family_of_short_code(code: &str) -> Option<&'static str> {
    let mut parts = code.rsplitn(3, '-');
    let number = parts.next()?;
    let letter = parts.next()?;
    let prefix = parts.next()?;
    if prefix.is_empty() || number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    match letter {
        "S" => Some("strategies"),
        "I" => Some("initiatives"),
        "T" => Some("tasks"),
        "D" => Some("documents"),
        "A" => Some("adrs"),
        _ => None,
    }
}

/// Percent-encode one query-string value (conservative: everything but
/// unreserved). RFC 3339 timestamps carry `:`/`+` which serde_urlencoded
/// on the server would otherwise mis-decode (`+` → space).
fn encode_query(value: &str) -> String {
    api::encode_component(value)
}

/// The entity types of the activity log that are item types
/// (`kairos_core::items::ItemType::entity_type`).
const ITEM_TYPES: &[&str] = &["strategy", "initiative", "task", "document", "adr"];

/// What the title of one entry shows (COLLIERY-T-0262).
#[derive(Clone, Debug, PartialEq)]
pub enum EntityCell {
    /// The entry is about an item that a person can open, live or
    /// archived: a link to `href`.
    Link {
        href: String,
        short_code: String,
        title: String,
        archived: bool,
    },
    /// The entry is about a repository (a forge event): a link to the
    /// repository on the forge, and a link to the pull request, the branch
    /// or the issue that `details` names, when it names one.
    Repository {
        name: String,
        href: String,
        forge_ref: Option<ForgeRefLink>,
    },
    /// The entry has no item that a person can open. `label` is the type
    /// of the entity, and `reason` says why the cell has no link.
    NoLink { label: String, reason: &'static str },
    /// The entry names no entity (a relationship: `details` has the short
    /// codes).
    Empty,
}

/// The link to the pull request, the branch or the issue of a forge event.
#[derive(Clone, Debug, PartialEq)]
pub struct ForgeRefLink {
    pub label: String,
    pub href: String,
}

/// The pull request, the branch or the issue that the `details` of a
/// forge event name, with its address on the forge. `details` start with
/// the kind and the external id (`pull_request 12 open by robin`,
/// `branch chore/uv open`, `issue 7 open -> DEMO-T-0001 (webhook)`). A
/// branch name has no space, so the second word is the whole id. Pure,
/// host-tested.
fn forge_ref_link(repository: &ActivityRepository, details: &str) -> Option<ForgeRefLink> {
    let mut words = details.split_whitespace();
    let kind = words.next()?;
    let id = words.next()?;
    let base = repository.url.trim_end_matches('/');
    let gitlab = repository.forge == "gitlab";
    let dash = if gitlab { "/-" } else { "" };
    let (label, path) = match kind {
        "pull_request" if gitlab => (format!("MR !{id}"), format!("/-/merge_requests/{id}")),
        "pull_request" => (format!("PR #{id}"), format!("/pull/{id}")),
        "issue" => (format!("issue #{id}"), format!("{dash}/issues/{id}")),
        "branch" => (format!("branch {id}"), format!("{dash}/tree/{id}")),
        _ => return None,
    };
    Some(ForgeRefLink {
        label,
        href: format!("{base}{path}"),
    })
}

/// Why an entry about an item has no link: Kairos does not have the item.
const REASON_NO_ITEM: &str = "Kairos does not have this item.";
/// Why an entry about a board, a team or a member has no link.
const REASON_NOT_AN_ITEM: &str = "This entry is not about an item.";

/// The title of one entry, from the entry only (COLLIERY-T-0262).
/// The page reads no list of items, so an item after the first 200 of its
/// type gets its link. Pure, host-tested.
pub fn entity_cell(entry: &ActivityEntry) -> EntityCell {
    if let Some(code) = entry.entity_short_code.as_deref().filter(|c| !c.is_empty()) {
        return EntityCell::Link {
            href: format!("/items/{code}"),
            short_code: code.to_string(),
            title: entry.entity_title.clone().unwrap_or_default(),
            archived: entry.entity_archived_at.is_some(),
        };
    }
    if let Some(repository) = &entry.entity_repository {
        return EntityCell::Repository {
            name: repository.full_name.clone(),
            href: repository.url.clone(),
            forge_ref: forge_ref_link(repository, &entry.details),
        };
    }
    if entry.entity_id.is_none() {
        return EntityCell::Empty;
    }
    let label = entry
        .entity_type
        .clone()
        .unwrap_or_else(|| "entity".to_string());
    let reason = if ITEM_TYPES.contains(&label.as_str()) {
        REASON_NO_ITEM
    } else {
        REASON_NOT_AN_ITEM
    };
    EntityCell::NoLink { label, reason }
}

/// The entries that follow each other about the same thing are one group.
/// The order of the feed stays: a later change of the same item, after a
/// change of another one, starts a new group. Pure, host-tested.
fn feed_groups(items: Vec<ActivityEntry>) -> Vec<Vec<ActivityEntry>> {
    let mut out: Vec<Vec<ActivityEntry>> = Vec::new();
    for entry in items {
        match out.last_mut() {
            Some(group) if entry.entity_id.is_some() && group[0].entity_id == entry.entity_id => {
                group.push(entry);
            }
            _ => out.push(vec![entry]),
        }
    }
    out
}

/// The entry has the id of a board: in its details, or as its thing. Pure,
/// host-tested.
fn names_a_board(entry: &ActivityEntry) -> bool {
    entry.entity_type.as_deref() == Some("board")
        || entry.action == "board_move"
        || entry.details.starts_with("agent_triage:board:")
}

/// The entry has the id of a repository in its details. Pure, host-tested.
fn names_a_repository(entry: &ActivityEntry) -> bool {
    entry.action == "repository" && entry.details.starts_with("repository:")
}

/// The title of a thing that is not an item: `team` with the name gives
/// "Team Platform", `delivery_stream` with no name gives "Delivery stream".
/// Pure, host-tested.
fn thing_title(entity_type: &str, name: Option<&str>) -> String {
    let words = entity_type.replace('_', " ");
    let mut letters = words.chars();
    let title = match letters.next() {
        Some(first) => first.to_uppercase().collect::<String>() + letters.as_str(),
        None => String::new(),
    };
    match name {
        Some(name) => format!("{title} {name}"),
        None => title,
    }
}

/// Resolve an actor id to a display name via the members map, falling
/// back to a shortened UUID.
fn actor_label(members: &HashMap<String, String>, actor_id: &str) -> String {
    members.get(actor_id).cloned().unwrap_or_else(|| {
        let head = actor_id.get(..8).unwrap_or(actor_id);
        format!("{head}…")
    })
}

/// The label of an actor with the agent mark (KAIROS-T-0359): "alice
/// (agent)" when an agent made the change with the agent key of the
/// person, else the label as it is.
pub fn with_agent_mark(label: String, agent_key_id: Option<&str>) -> String {
    match agent_key_id {
        Some(_) => format!("{label} (agent)"),
        None => label,
    }
}

// ---------------------------------------------------------------------------
// Fetch layer (thin wrappers over api::get_json + a local PATCH sibling)
// ---------------------------------------------------------------------------

/// `GET /api/{family}/{code}` — current id/title/version head.
async fn fetch_item_head(auth: Auth, code: String) -> Result<(ItemHead, &'static str), ApiError> {
    let family = family_of_short_code(&code).ok_or_else(|| ApiError::Http {
        status: 404,
        message: format!(
            "{code:?} is not a short code. A short code has the form PLATFORM-T-0001."
        ),
        code: Some("NOT_FOUND".to_string()),
    })?;
    let head = api::get_json::<ItemHead>(auth, &format!("/api/{family}/{code}")).await?;
    Ok((head, family))
}

/// `GET /api/members` → actor_id → display name map (+ the raw list for
/// the actor filter options). Each member, page after page
/// (COLLIERY-T-0258).
async fn fetch_members(auth: Auth) -> Result<Vec<Member>, ApiError> {
    api::get_all(auth, "/api/members").await
}

/// The text that the item picker searches for, or `None`: a text of
/// fewer than 2 characters, or a full short code. Pure, host-tested.
fn picker_query(text: &str) -> Option<String> {
    let text = text.trim();
    if text.chars().count() < 2 || family_of_short_code(text).is_some() {
        return None;
    }
    Some(text.to_string())
}

/// The search of the item picker: live and archived items, as the feed has
/// both. Pure, host-tested.
fn picker_request(query: String) -> SearchRequest {
    SearchRequest {
        q: Some(query),
        filter: Some(SearchFilter {
            include_deleted: true,
            ..SearchFilter::default()
        }),
        limit: Some(PICKER_MATCHES),
        ..SearchRequest::default()
    }
}

/// The matches of the item picker: `(code, label)`, each type of item,
/// [`PICKER_MATCHES`] at most. Pure, host-tested.
fn picker_matches(response: &SearchResponse) -> Vec<(String, String)> {
    let groups = &response.results;
    groups
        .strategies
        .iter()
        .chain(&groups.initiatives)
        .chain(&groups.tasks)
        .chain(&groups.documents)
        .chain(&groups.adrs)
        .take(usize::try_from(PICKER_MATCHES).unwrap_or(8))
        .map(|hit| {
            (
                hit.short_code.clone(),
                format!("{} · {}", hit.short_code, hit.title),
            )
        })
        .collect()
}

/// The value of `since` for a date of the date field (`2026-07-14`): 00:00
/// UTC of that date. A value that is not a date goes as it is, and the
/// server refuses it with a reason. Pure, host-tested.
fn since_param(date: &str) -> String {
    let date = date.trim();
    let is_date = date.len() == 10
        && date.char_indices().all(|(i, c)| match i {
            4 | 7 => c == '-',
            _ => c.is_ascii_digit(),
        });
    if is_date {
        format!("{date}T00:00:00Z")
    } else {
        date.to_string()
    }
}

/// The applied activity-feed filters (what the resource fetches for).
#[derive(Clone, Debug, PartialEq, Default)]
struct FeedFilters {
    entity_code: String,
    actor_id: String,
    action: String,
    since: String,
    /// The slug of the team of the filter `team` (COLLIERY-T-0265), or an
    /// empty text.
    team_slug: String,
    /// The name of that team, for the note above the table.
    team_name: String,
    offset: i64,
}

impl FeedFilters {
    /// The person set no filter.
    fn is_clear(&self) -> bool {
        self.entity_code.is_empty()
            && self.actor_id.is_empty()
            && self.action.is_empty()
            && self.since.is_empty()
            && self.team_slug.is_empty()
    }
}

/// What the page says when the feed has no entry. Pure, host-tested.
fn empty_feed_message(filters: &FeedFilters) -> &'static str {
    if filters.is_clear() {
        "The organization has no activity. Make a change, then open this page again."
    } else {
        "No entry agrees with the filters. Change a filter, or select Clear."
    }
}

/// The note above the table when the filter `team` applies
/// (COLLIERY-T-0265). It gives the meaning of the filter. Pure,
/// host-tested.
fn team_filter_note(filters: &FeedFilters) -> Option<String> {
    (!filters.team_slug.is_empty()).then(|| {
        format!(
            "The list shows the entries by the members that {} has now.",
            filters.team_name
        )
    })
}

/// The query of `GET /api/activity` for `filters` (COLLIERY-T-0265).
/// `entity_id` is the id of the item of the filter by short code. Each
/// filter of the page is a parameter of the route: the server applies
/// it, and the page applies none. Pure, host-tested.
fn feed_query(filters: &FeedFilters, entity_id: Option<&str>) -> String {
    let mut query = format!("limit={PAGE_SIZE}&offset={}", filters.offset);
    if let Some(entity_id) = entity_id {
        query.push_str(&format!("&entity_id={}", encode_query(entity_id)));
    }
    if !filters.actor_id.is_empty() {
        query.push_str(&format!("&actor_id={}", encode_query(&filters.actor_id)));
    }
    if !filters.action.is_empty() {
        query.push_str(&format!("&action={}", encode_query(&filters.action)));
    }
    if !filters.since.is_empty() {
        query.push_str(&format!("&since={}", encode_query(filters.since.trim())));
    }
    if !filters.team_slug.is_empty() {
        query.push_str(&format!("&team={}", encode_query(&filters.team_slug)));
    }
    query
}

/// `GET /api/activity` with the S-0005 filters. The entity short code is
/// resolved to its UUID here (letter → family → GET the item).
async fn fetch_feed(
    auth: Auth,
    filters: FeedFilters,
) -> Result<ListEnvelope<ActivityEntry>, ApiError> {
    let entity_id = if filters.entity_code.is_empty() {
        None
    } else {
        let (head, _) = fetch_item_head(auth, filters.entity_code.trim().to_string()).await?;
        Some(head.id)
    };
    let query = feed_query(&filters, entity_id.as_deref());
    api::get_json(auth, &format!("/api/activity?{query}")).await
}

// ---------------------------------------------------------------------------
// Activity feed page
// ---------------------------------------------------------------------------

/// `/activity` — the filterable, paginated audit-trail feed.
#[component]
pub fn ActivityPage() -> impl IntoView {
    let auth = use_auth();

    // Filter inputs (bound signals) vs the *applied* filter set the
    // resource fetches for — Apply copies one into the other.
    let entity_input = RwSignal::new(String::new());
    let actor_input = RwSignal::new(ALL.to_string());
    let action_input = RwSignal::new(ALL.to_string());
    let since_input = RwSignal::new(String::new());
    let team_input = RwSignal::new(ALL.to_string());
    let applied = RwSignal::new(FeedFilters::default());

    let members = LocalResource::new(move || {
        auth.track_session();
        fetch_members(auth)
    });
    let teams = LocalResource::new(move || {
        auth.track_session();
        teams_api::list_teams(auth)
    });
    // KAIROS-T-0584: the item picker searches after a pause in the typing.
    let picker_text = RwSignal::new(String::new());
    let picker_turn = StoredValue::new(0u32);
    Effect::new(move |_| {
        let text = entity_input.get();
        let turn = picker_turn.get_value().wrapping_add(1);
        picker_turn.set_value(turn);
        set_timeout(
            move || {
                if picker_turn.try_get_value() == Some(turn) {
                    picker_text.set(text);
                }
            },
            std::time::Duration::from_millis(PICKER_PAUSE_MS),
        );
    });
    let picks = LocalResource::new(move || {
        auth.track_session();
        let query = picker_query(&picker_text.get());
        async move {
            match query {
                Some(query) => search(auth, &picker_request(query))
                    .await
                    .map(|response| picker_matches(&response)),
                None => Ok(Vec::new()),
            }
        }
    });
    // COLLIERY-T-0265: the team is a filter of the route, as each other
    // filter. The page reads the entries after the filters, and it removes
    // none.
    let feed = LocalResource::new(move || {
        auth.track_session();
        let filters = applied.get();
        fetch_feed(auth, filters)
    });

    // The names of the boards and the repositories, only when an entry of
    // the page has the id of one.
    let any_entry = move |test: fn(&ActivityEntry) -> bool| {
        feed.get()
            .and_then(Result::ok)
            .is_some_and(|page| page.items.iter().any(test))
    };
    let needs_boards = Memo::new(move |_| any_entry(names_a_board));
    let needs_repositories = Memo::new(move |_| any_entry(names_a_repository));
    let boards = LocalResource::new(move || {
        auth.track_session();
        let needed = needs_boards.get();
        async move {
            match needed {
                true => search_data::boards(auth).await.unwrap_or_default(),
                false => Vec::new(),
            }
        }
    });
    let repositories = LocalResource::new(move || {
        auth.track_session();
        let needed = needs_repositories.get();
        async move {
            match needed {
                true => search_data::repositories(auth).await.unwrap_or_default(),
                false => Vec::new(),
            }
        }
    });
    let names = Memo::new(move |_| Names {
        people: sentence::people(&members.get().and_then(Result::ok).unwrap_or_default()),
        teams: teams
            .get()
            .and_then(Result::ok)
            .unwrap_or_default()
            .into_iter()
            .map(|team| (team.id, team.name))
            .collect(),
        boards: boards
            .get()
            .unwrap_or_default()
            .into_iter()
            .map(|board| (board.id, board.slug))
            .collect(),
        repositories: repositories
            .get()
            .unwrap_or_default()
            .into_iter()
            .map(|repository| (repository.id, repository.slug))
            .collect(),
    });

    // actor option label → user_id, resolved from the loaded members at
    // Apply time (the option list only exists once members have loaded).
    let actor_id_of = move |label: &str| -> String {
        if label == ALL {
            return String::new();
        }
        members
            .get()
            .and_then(|r| r.ok())
            .and_then(|items| {
                items
                    .iter()
                    .find(|m| member_option(m) == label)
                    .map(|m| m.user_id.clone())
            })
            .unwrap_or_default()
    };
    let apply = move || {
        // Team option labels are team names; resolve to the slug from the
        // loaded list (the option only exists once teams have loaded).
        let team = match team_input.get() {
            label if label == ALL => None,
            label => teams
                .get()
                .and_then(|r| r.ok())
                .and_then(|list| list.into_iter().find(|team| team.name == label)),
        };
        let (team_slug, team_name) = team.map(|team| (team.slug, team.name)).unwrap_or_default();
        applied.set(FeedFilters {
            entity_code: entity_input.get().trim().to_string(),
            actor_id: actor_id_of(&actor_input.get()),
            action: match action_input.get() {
                a if a == ALL => String::new(),
                a => a,
            },
            since: since_param(&since_input.get()),
            team_slug,
            team_name,
            offset: 0,
        });
    };
    let clear = move || {
        entity_input.set(String::new());
        actor_input.set(ALL.to_string());
        action_input.set(ALL.to_string());
        since_input.set(String::new());
        team_input.set(ALL.to_string());
        applied.set(FeedFilters::default());
    };

    let retry = Callback::new(move |()| applied.set(applied.get_untracked()));

    let mut action_options = vec![(ALL.to_string(), ALL.to_string())];
    action_options.extend(ACTIONS.iter().map(|action| {
        let words = action_words(action).map_or(*action, |(words, _)| words);
        (action.to_string(), words.to_string())
    }));

    view! {
        <PageHeader title="Activity"/>
        <Stack gap="md">
            <div class="kairos-activity__filters" role="group" aria-label="Filters">
                <TextInput
                    label="Item (code or words)"
                    placeholder="PLATFORM-T-0001"
                    value=entity_input
                />
                {move || {
                    let loaded = members.get().and_then(|r| r.ok()).unwrap_or_default();
                    let mut options = vec![ALL.to_string()];
                    options.extend(loaded.iter().map(member_option));
                    // KAIROS-T-0808: the list filters as the user types.
                    let options: Vec<(String, String)> =
                        options.into_iter().map(|o| (o.clone(), o)).collect();
                    view! { <Combobox label="Actor" options=options value=actor_input/> }
                }}
                <Select label="Action" option_pairs=action_options value=action_input/>
                {move || {
                    let loaded = teams.get().and_then(|r| r.ok()).unwrap_or_default();
                    let mut options = vec![ALL.to_string()];
                    options.extend(loaded.into_iter().map(|team| team.name));
                    view! { <Select label="Team (by members)" options=options value=team_input/> }
                }}
                <TextInput label="Since (UTC)" input_type="date" value=since_input/>
                <Group gap="sm">
                    <Button on_click=Callback::new(move |()| apply())>"Apply"</Button>
                    <Button variant="default" on_click=Callback::new(move |()| clear())>
                        "Clear"
                    </Button>
                </Group>
            </div>
            {move || match picks.get() {
                Some(Ok(matches)) if !matches.is_empty() => view! {
                    <div data-testid="activity-item-picks">
                        <Group gap="xs" wrap=true>
                            <Text dimmed=true size="xs">"Select an item:"</Text>
                            {matches.into_iter().map(|(code, label)| {
                                let picked = code.clone();
                                view! {
                                    <Button variant="subtle" size="xs"
                                        attr:data-code=code
                                        on_click=Callback::new(move |_| {
                                            entity_input.set(picked.clone());
                                        })>
                                        {label}
                                    </Button>
                                }
                            }).collect_view()}
                        </Group>
                    </div>
                }.into_any(),
                _ => ().into_any(),
            }}
            {move || match feed.get() {
                None => view! { <Loading label="Loading activity…"/> }.into_any(),
                Some(Err(error)) => view! { <ErrorState error on_retry=retry/> }.into_any(),
                Some(Ok(page)) if page.items.is_empty() => {
                    let message = empty_feed_message(&applied.get());
                    view! { <Empty message=message/> }.into_any()
                }
                Some(Ok(page)) => {
                    let team_note = team_filter_note(&applied.get());
                    view! {
                        {team_note.map(|note| view! {
                            <Text dimmed=true size="xs" attr:data-testid="activity-team-note">
                                {note}
                            </Text>
                        })}
                        <Feed items=page.items.clone() names/>
                        <FeedPager page=page applied=applied/>
                    }.into_any()
                }
            }}
        </Stack>
    }
}

/// The option label shown for one member in the actor filter.
fn member_option(member: &Member) -> String {
    format!("{} <{}>", member.display_name, member.email)
}

/// The feed: a title for each thing, and the sentence of each of its changes
/// (KAIROS-T-0861). The names can come after the entries.
#[component]
fn Feed(items: Vec<ActivityEntry>, #[prop(into)] names: Signal<Names>) -> impl IntoView {
    view! {
        <ol class="kairos-feed" aria-label="Activity feed">
            {feed_groups(items).into_iter().map(|group| view! {
                <li class="kairos-feed__group">
                    <FeedTitle entry=group[0].clone() names/>
                    <ul class="kairos-feed__entries">
                        {group.into_iter().map(|entry| view! { <FeedEntry entry names/> }).collect_view()}
                    </ul>
                </li>
            }).collect_view()}
        </ol>
    }
}

/// The title of a group: the item with its quiet line, the repository, or
/// the type of a thing that has no page here.
#[component]
fn FeedTitle(entry: ActivityEntry, names: Signal<Names>) -> impl IntoView {
    // COLLIERY-T-0262: the link comes from the entry.
    match entity_cell(&entry) {
        EntityCell::Link {
            href,
            short_code,
            title,
            archived,
        } => {
            let title = if title.is_empty() {
                short_code.clone()
            } else {
                title
            };
            view! {
                <div class="kairos-feed__title">
                    <a class="kairos-card__title" href=href>{title}</a>
                    <span class="kairos-card__line">
                        {Family::of_short_code(&short_code).map(|family| view! { <LevelMark family/> })}
                        <CardCode code=short_code/>
                    </span>
                    {archived.then(|| view! {
                        <span class="kairos-archived-badge">
                            <Pill color=token::GOLD>"put away"</Pill>
                        </span>
                    })}
                </div>
            }
            .into_any()
        }
        EntityCell::Repository { name, href, .. } => view! {
            <div class="kairos-feed__title">
                <Anchor href=href attr:target="_blank" attr:rel="noopener noreferrer">{name}</Anchor>
            </div>
        }
        .into_any(),
        EntityCell::NoLink { label, reason } => {
            let id = entry.entity_id.clone().unwrap_or_default();
            let title = move || {
                names.with(|names| {
                    let name = match label.as_str() {
                        "team" => names.teams.get(&id),
                        "board" => names.boards.get(&id),
                        _ => None,
                    };
                    thing_title(&label, name.map(String::as_str))
                })
            };
            view! {
                <div class="kairos-feed__title" data-testid="activity-no-link" title=reason>
                    <Text dimmed=true size="sm">{title}</Text>
                </div>
            }
            .into_any()
        }
        EntityCell::Empty => ().into_any(),
    }
}

/// One change: who, what and when. The hover text has the details of the
/// log as they are, so that the page hides nothing from an auditor.
#[component]
fn FeedEntry(entry: ActivityEntry, names: Signal<Names>) -> impl IntoView {
    let who = {
        let (id, key) = (entry.actor_id.clone(), entry.agent_key_id.clone());
        move || with_agent_mark(names.with(|names| names.person(&id)), key.as_deref())
    };
    let forge_ref = match entity_cell(&entry) {
        EntityCell::Repository { forge_ref, .. } => forge_ref,
        _ => None,
    };
    let when = entry.occurred_at.clone();
    let action = entry.action.clone();
    let code = entry.entity_short_code.clone().unwrap_or_default();
    let details = entry.details.clone();
    view! {
        <li data-testid="activity-entry" data-action=action data-code=code title=details>
            <span class="kairos-feed__who">{who}</span>
            " "
            {move || names.with(|names| sentence(&entry, names))}
            {forge_ref.map(|link| view! {
                " "
                <Anchor href=link.href attr:target="_blank" attr:rel="noopener noreferrer">
                    {link.label}
                </Anchor>
            })}
            <span class="kairos-feed__when">" · "<RelativeTime iso=when/></span>
        </li>
    }
}

/// Offset pagination under the feed: the Aurora `Pagination`
/// (COLLIERY-T-1836), and the sentence of COLLIERY-T-0258 that says which
/// part of the feed the page shows.
#[component]
fn FeedPager(page: ListEnvelope<ActivityEntry>, applied: RwSignal<FeedFilters>) -> impl IntoView {
    // COLLIERY-T-0258: the feed has no bound, so the page shows a part of
    // it and says which part.
    let offset = RwSignal::new(usize::try_from(page.offset).unwrap_or(0));
    let limit = RwSignal::new(usize::try_from(PAGE_SIZE).unwrap_or(25));
    let total = usize::try_from(page.total).unwrap_or(0);
    // KAIROS-T-0627: past 1000 entries the server stops the count.
    let capped = api::feed_count_bound(page.offset, page.limit, page.total);
    let go = Callback::new(move |(to, _): (usize, usize)| {
        applied.update(|filters| filters.offset = i64::try_from(to).unwrap_or(0));
    });
    view! {
        // KAIROS-T-0326: Aurora 0.4.1 takes the range text, so the pager
        // says the sentence of COLLIERY-T-0258 in place of "1–25 of 212".
        <Pagination offset limit total=total on_change=go
            range_label=Callback::new(move |range| match capped {
                Some(bound) => api::capped_range_text(&range, bound),
                None => api::page_range_text(&range),
            })/>
    }
}

// ---------------------------------------------------------------------------
// Host unit tests (pure logic + mirror decode locks, per conventions § 8)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// KAIROS-T-0584: the picker searches for words, not for a full code.
    #[test]
    fn the_item_picker_searches_for_words() {
        assert_eq!(picker_query(" a "), None, "too short");
        assert_eq!(picker_query("DEMO-T-0001"), None, "a full code");
        assert_eq!(picker_query(" login page ").as_deref(), Some("login page"));
        assert_eq!(picker_query("DEMO-T").as_deref(), Some("DEMO-T"));
        let request = serde_json::to_value(picker_request("login".into())).expect("json");
        assert_eq!(
            request,
            serde_json::json!({
                "q": "login", "filter": { "include_deleted": true }, "limit": 8
            })
        );
    }

    #[test]
    fn the_item_picker_shows_the_code_and_the_title() {
        let response: SearchResponse = serde_json::from_value(serde_json::json!({
            "results": {
                "initiatives": [{"short_code": "DEMO-I-0001", "title": "Sign-up",
                                 "created_at": "2026-10-01T00:00:00Z"}],
                "tasks": [{"short_code": "DEMO-T-0002", "title": "Fix login",
                           "created_at": "2026-10-02T00:00:00Z"}]
            },
            "total": 2, "limit": 8, "offset": 0
        }))
        .expect("a search response");
        assert_eq!(
            picker_matches(&response),
            vec![
                (
                    "DEMO-I-0001".to_string(),
                    "DEMO-I-0001 · Sign-up".to_string()
                ),
                (
                    "DEMO-T-0002".to_string(),
                    "DEMO-T-0002 · Fix login".to_string()
                ),
            ]
        );
    }

    /// KAIROS-T-0584: the date field gives 00:00 UTC of the date.
    #[test]
    fn the_date_of_since_is_midnight_utc() {
        assert_eq!(since_param("2026-07-14"), "2026-07-14T00:00:00Z");
        assert_eq!(since_param(""), "");
        assert_eq!(
            since_param("14/07/2026"),
            "14/07/2026",
            "the server refuses it"
        );
    }

    /// Letter → family mapping covers all five S-0004 types and rejects
    /// non-codes (drives both the entity filter and the history routes).
    #[test]
    fn short_code_family_mapping() {
        assert_eq!(family_of_short_code("DEMO-S-0001"), Some("strategies"));
        assert_eq!(family_of_short_code("DEMO-I-0002"), Some("initiatives"));
        assert_eq!(family_of_short_code("KAIROS-T-0044"), Some("tasks"));
        assert_eq!(family_of_short_code("DEMO-D-0003"), Some("documents"));
        assert_eq!(family_of_short_code("A-A-9999"), Some("adrs"));
        assert_eq!(family_of_short_code("DEMO-T-10000"), Some("tasks"));
        for bogus in [
            "",
            "DEMO",
            "DEMO-X-0001",
            "demo-t-0001",
            "-T-0001",
            "DEMO-T-",
            "DEMO-T-12a4",
            "plain text",
        ] {
            assert_eq!(
                family_of_short_code(bogus),
                None,
                "{bogus:?} must not resolve"
            );
        }
    }

    /// Query values are percent-encoded so RFC 3339 `+00:00` offsets and
    /// UUIDs survive serde_urlencoded on the server.
    #[test]
    fn query_encoding_escapes_reserved() {
        assert_eq!(
            encode_query("2026-07-14T00:00:00Z"),
            "2026-07-14T00%3A00%3A00Z"
        );
        assert_eq!(
            encode_query("2026-07-14T00:00:00+02:00"),
            "2026-07-14T00%3A00%3A00%2B02%3A00"
        );
        assert_eq!(encode_query("abc-._~XYZ09"), "abc-._~XYZ09");
    }

    /// COLLIERY-T-0265: each filter of the page is a parameter of the
    /// route, the team too. The page has no filter of its own.
    #[test]
    fn each_filter_is_a_parameter_of_the_route() {
        assert_eq!(
            feed_query(&FeedFilters::default(), None),
            "limit=25&offset=0"
        );
        let filters = FeedFilters {
            entity_code: "DEMO-T-0001".to_string(),
            actor_id: "6e4ff04d-1c92-4c66-9e46-94e0d9e0f70f".to_string(),
            action: "update".to_string(),
            since: "2026-07-14T00:00:00Z".to_string(),
            team_slug: "platform".to_string(),
            team_name: "Platform".to_string(),
            offset: 50,
        };
        assert_eq!(
            feed_query(&filters, Some("b7a7f5b6-83fb-46f6-a3ed-9a0d1a11e001")),
            "limit=25&offset=50&entity_id=b7a7f5b6-83fb-46f6-a3ed-9a0d1a11e001\
             &actor_id=6e4ff04d-1c92-4c66-9e46-94e0d9e0f70f&action=update\
             &since=2026-07-14T00%3A00%3A00Z&team=platform"
        );
        // A slug from before the rule of a slug.
        let old = FeedFilters {
            team_slug: "Road Map".to_string(),
            ..FeedFilters::default()
        };
        assert_eq!(feed_query(&old, None), "limit=25&offset=0&team=Road%20Map");
    }

    /// COLLIERY-T-0265: the texts of the page about the filters.
    #[test]
    fn the_page_says_what_the_filters_do() {
        let clear = FeedFilters::default();
        assert_eq!(
            empty_feed_message(&clear),
            "The organization has no activity. Make a change, then open this page again."
        );
        assert_eq!(team_filter_note(&clear), None);
        // The offset is not a filter.
        let next_page = FeedFilters {
            offset: 25,
            ..FeedFilters::default()
        };
        assert!(next_page.is_clear());
        let team = FeedFilters {
            team_slug: "platform".to_string(),
            team_name: "Platform".to_string(),
            ..FeedFilters::default()
        };
        assert_eq!(
            empty_feed_message(&team),
            "No entry agrees with the filters. Change a filter, or select Clear."
        );
        assert_eq!(
            team_filter_note(&team).as_deref(),
            Some("The list shows the entries by the members that Platform has now.")
        );
    }

    /// mirror decode lock: activity entries (nullable entity fields) and
    /// the member + item-head partial mirrors.
    #[test]
    fn activity_and_head_mirrors_decode_server_shape() {
        let body = serde_json::json!({
            "items": [
                {"id": "0a8e9f7d-58f7-4f6e-9f0f-4dbb1a8f3e21",
                 "actor_id": "6e4ff04d-1c92-4c66-9e46-94e0d9e0f70f",
                 "action": "transition",
                 "entity_id": "b7a7f5b6-83fb-46f6-a3ed-9a0d1a11e001",
                 "entity_type": "task",
                 "details": "column:Ready->Doing",
                 "occurred_at": "2026-07-14T10:00:00.000000Z"},
                {"id": "1b9eaf8e-69f8-4f7f-a010-5ecc2b9f4f32",
                 "actor_id": "6e4ff04d-1c92-4c66-9e46-94e0d9e0f70f",
                 "action": "relationship_add",
                 "entity_id": null,
                 "entity_type": null,
                 "details": "parent:DEMO-T-0001->DEMO-I-0001",
                 "occurred_at": "2026-07-14T09:00:00.000000Z"}
            ],
            "total": 2, "limit": 25, "offset": 0
        });
        let envelope: ListEnvelope<ActivityEntry> =
            serde_json::from_value(body).unwrap_or_else(|e| panic!("mirror decodes: {e}"));
        assert_eq!(envelope.items[0].entity_type.as_deref(), Some("task"));
        assert_eq!(envelope.items[1].entity_id, None);

        let member = serde_json::json!({
            "user_id": "6e4ff04d-1c92-4c66-9e46-94e0d9e0f70f",
            "external_id": "sub-123", "email": "alice@kairos.test",
            "display_name": "alice", "role": "admin",
            "joined_at": "2026-07-01T00:00:00Z"
        });
        let member: Member =
            serde_json::from_value(member).unwrap_or_else(|e| panic!("mirror decodes: {e}"));
        assert_eq!(member.display_name, "alice");

        // The head mirror decodes a full Task body (extra fields ignored).
        let task = serde_json::json!({
            "id": "b7a7f5b6-83fb-46f6-a3ed-9a0d1a11e001",
            "short_code": "DEMO-T-0001", "title": "Fix login", "content": "…",
            "board_id": "x", "column_id": "y", "task_type": "task",
            "team_id": null, "version": 3,
            "created_by": "u", "updated_by": "u",
            "created_at": "2026-07-01T00:00:00Z", "updated_at": "2026-07-14T00:00:00Z"
        });
        let head: ItemHead =
            serde_json::from_value(task).unwrap_or_else(|e| panic!("mirror decodes: {e}"));
        assert_eq!((head.short_code.as_str(), head.version), ("DEMO-T-0001", 3));
    }

    /// One entry of the feed, as the server gives it.
    fn entry(value: serde_json::Value) -> ActivityEntry {
        serde_json::from_value(value).unwrap_or_else(|e| panic!("mirror decodes: {e}"))
    }

    /// COLLIERY-T-0262: the link of an entry comes from the entry. The
    /// function has no list of items, so the position of the item in a
    /// list (item 1 or item 5000 of its type) cannot change the result.
    #[test]
    fn an_entry_for_an_item_gets_a_link_from_the_entry() {
        let live = entry(serde_json::json!({
            "id": "0a8e9f7d-58f7-4f6e-9f0f-4dbb1a8f3e21",
            "actor_id": "6e4ff04d-1c92-4c66-9e46-94e0d9e0f70f",
            "action": "create",
            "entity_id": "b7a7f5b6-83fb-46f6-a3ed-9a0d1a11e001",
            "entity_type": "task",
            "details": "task:DEMO-T-5000",
            "occurred_at": "2026-07-14T10:00:00.000000Z",
            "entity_short_code": "DEMO-T-5000",
            "entity_title": "Task 5000",
            "entity_archived_at": null
        }));
        assert_eq!(
            entity_cell(&live),
            EntityCell::Link {
                href: "/items/DEMO-T-5000".to_string(),
                short_code: "DEMO-T-5000".to_string(),
                title: "Task 5000".to_string(),
                archived: false,
            }
        );
        // A person can open an archived item, so it has a link.
        let archived = ActivityEntry {
            entity_archived_at: Some("2026-07-15T10:00:00.000000Z".to_string()),
            ..live.clone()
        };
        assert_eq!(
            entity_cell(&archived),
            EntityCell::Link {
                href: "/items/DEMO-T-5000".to_string(),
                short_code: "DEMO-T-5000".to_string(),
                title: "Task 5000".to_string(),
                archived: true,
            }
        );
    }

    /// COLLIERY-T-0262: an entry with no item that a person can open says
    /// why it has no link.
    #[test]
    fn an_entry_with_no_item_says_why_it_has_no_link() {
        let base = entry(serde_json::json!({
            "id": "0a8e9f7d-58f7-4f6e-9f0f-4dbb1a8f3e21",
            "actor_id": "6e4ff04d-1c92-4c66-9e46-94e0d9e0f70f",
            "action": "create",
            "entity_id": "b7a7f5b6-83fb-46f6-a3ed-9a0d1a11e001",
            "entity_type": "team",
            "details": "team:payments",
            "occurred_at": "2026-07-14T10:00:00.000000Z"
        }));
        assert_eq!(
            entity_cell(&base),
            EntityCell::NoLink {
                label: "team".to_string(),
                reason: "This entry is not about an item.",
            }
        );
        // An item type with no short code: Kairos does not have the item.
        for item_type in ITEM_TYPES {
            let gone = ActivityEntry {
                entity_type: Some(item_type.to_string()),
                ..base.clone()
            };
            assert_eq!(
                entity_cell(&gone),
                EntityCell::NoLink {
                    label: item_type.to_string(),
                    reason: "Kairos does not have this item.",
                }
            );
        }
        // No entity: a relationship entry. The details have the short codes.
        let relationship = ActivityEntry {
            entity_id: None,
            entity_type: None,
            ..base
        };
        assert_eq!(entity_cell(&relationship), EntityCell::Empty);
    }

    /// A forge event links its repository, and its pull request, branch or
    /// issue.
    #[test]
    fn a_forge_event_links_the_repository_and_the_pull_request_or_branch() {
        let event = |forge: &str, details: &str| {
            entry(serde_json::json!({
                "id": "0a8e9f7d-58f7-4f6e-9f0f-4dbb1a8f3e21",
                "actor_id": "6e4ff04d-1c92-4c66-9e46-94e0d9e0f70f",
                "action": "forge_event",
                "entity_id": "b7a7f5b6-83fb-46f6-a3ed-9a0d1a11e001",
                "entity_type": "repository",
                "details": details,
                "occurred_at": "2026-07-14T10:00:00.000000Z",
                "entity_repository": {
                    "slug": "app",
                    "full_name": "acme/app",
                    "url": format!("https://{forge}.example/acme/app/"),
                    "forge": forge
                }
            }))
        };
        let link = |label: &str, href: &str| {
            Some(ForgeRefLink {
                label: label.to_string(),
                href: href.to_string(),
            })
        };
        let cell = |forge: &str, details: &str| match entity_cell(&event(forge, details)) {
            EntityCell::Repository {
                name,
                href,
                forge_ref,
            } => {
                assert_eq!(name, "acme/app");
                assert_eq!(href, format!("https://{forge}.example/acme/app/"));
                forge_ref
            }
            other => panic!("a repository cell: {other:?}"),
        };
        assert_eq!(
            cell("github", "branch chore/uv-0.13.3 open by sam"),
            link(
                "branch chore/uv-0.13.3",
                "https://github.example/acme/app/tree/chore/uv-0.13.3"
            )
        );
        assert_eq!(
            cell("github", "pull_request 12 merged by robin"),
            link("PR #12", "https://github.example/acme/app/pull/12")
        );
        assert_eq!(
            cell("gitlab", "pull_request 12 open"),
            link(
                "MR !12",
                "https://gitlab.example/acme/app/-/merge_requests/12"
            )
        );
        assert_eq!(
            cell("gitlab", "branch main open"),
            link("branch main", "https://gitlab.example/acme/app/-/tree/main")
        );
        assert_eq!(
            cell("github", "issue 7 open by sam -> DEMO-T-0001 (webhook)"),
            link("issue #7", "https://github.example/acme/app/issues/7")
        );
        assert_eq!(cell("github", "something else"), None);
    }

    /// KAIROS-T-0861: the changes that follow each other on one item are one
    /// group, and the order of the feed stays.
    #[test]
    fn the_changes_of_one_item_in_a_row_are_one_group() {
        let on = |id: &str, entity: Option<&str>| {
            entry(serde_json::json!({
                "id": id, "actor_id": "u", "action": "update", "entity_id": entity,
                "entity_type": entity.map(|_| "task"), "details": "",
                "occurred_at": "2026-07-14T10:00:00Z"
            }))
        };
        let groups: Vec<Vec<String>> = feed_groups(vec![
            on("1", Some("a")),
            on("2", Some("a")),
            on("3", Some("b")),
            on("4", Some("a")),
            on("5", None),
            on("6", None),
        ])
        .into_iter()
        .map(|group| group.into_iter().map(|entry| entry.id).collect())
        .collect();
        assert_eq!(
            groups,
            vec![vec!["1", "2"], vec!["3"], vec!["4"], vec!["5"], vec!["6"]]
        );
    }

    /// The page reads the boards and the repositories only for an entry
    /// that names one by its id.
    #[test]
    fn the_names_are_read_only_when_an_entry_needs_them() {
        let of = |action: &str, entity_type: &str, details: &str| {
            entry(serde_json::json!({
                "id": "1", "actor_id": "u", "action": action, "entity_id": "x",
                "entity_type": entity_type, "details": details,
                "occurred_at": "2026-07-14T10:00:00Z"
            }))
        };
        assert!(names_a_board(&of(
            "board_move",
            "task",
            "board:a->b column:c->d"
        )));
        assert!(names_a_board(&of("update", "task", "agent_triage:board:a")));
        assert!(names_a_board(&of(
            "board_config",
            "board",
            "column_add:X@1"
        )));
        assert!(!names_a_board(&of("transition", "task", "column:A->B")));
        assert!(names_a_repository(&of(
            "repository",
            "task",
            "repository:none->a"
        )));
        assert!(!names_a_repository(&of(
            "repository",
            "repository",
            "repository_created:web"
        )));
    }

    #[test]
    fn a_thing_with_no_page_has_a_title_in_words() {
        assert_eq!(thing_title("team", Some("Platform")), "Team Platform");
        assert_eq!(thing_title("delivery_stream", None), "Delivery stream");
    }

    /// KAIROS-T-0359: a change made by an agent has the mark, and an entry
    /// of an older server (no field) has none.
    #[test]
    fn a_change_by_an_agent_has_the_agent_mark() {
        assert_eq!(
            with_agent_mark("alice".to_string(), Some("5f0c")),
            "alice (agent)"
        );
        assert_eq!(with_agent_mark("alice".to_string(), None), "alice");
        let old = entry(serde_json::json!({
            "id": "0a8e9f7d-58f7-4f6e-9f0f-4dbb1a8f3e21",
            "actor_id": "6e4ff04d-1c92-4c66-9e46-94e0d9e0f70f",
            "action": "update",
            "entity_id": null,
            "entity_type": null,
            "details": "",
            "occurred_at": "2026-07-14T10:00:00.000000Z"
        }));
        assert_eq!(old.agent_key_id, None);
    }

    /// Actor labels prefer the members map and degrade to a shortened id.
    #[test]
    fn actor_labels_resolve_or_shorten() {
        let mut members = HashMap::new();
        members.insert("6e4ff04d-1c92".to_string(), "alice".to_string());
        assert_eq!(actor_label(&members, "6e4ff04d-1c92"), "alice");
        assert_eq!(
            actor_label(&members, "b7a7f5b6-83fb-46f6-a3ed-9a0d1a11e001"),
            "b7a7f5b6…"
        );
    }

    /// COLLIERY-T-0265: the filter by action has each action of the
    /// server (`kairos_db::models::enums::ActivityAction`).
    #[test]
    fn the_filter_has_each_action() {
        assert_eq!(ACTIONS.len(), 25);
        for action in [
            "update",
            "restore",
            "board_move",
            "repository",
            "complexity",
            "rename",
            "claim",
            "hand_off",
            "release",
            "cancel",
            "purge",
            "publish",
            "forge_event",
        ] {
            assert!(ACTIONS.contains(&action), "{action}");
        }
    }
}
