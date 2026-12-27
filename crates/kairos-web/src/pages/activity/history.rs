//! The content history of one item (KAIROS-T-0044), at
//! `/activity/history/{short_code}`: the item page links to it.
//!
//! The version list is beside the shown version (KAIROS-T-0866,
//! KAIROS-D-0024). The page opens with the newest version against the one
//! before it. A click on a version shows it, "Compare with" chooses a
//! different base, and "Full text" shows the snapshot. The line diff is made
//! here (the `similar` crate: pure Rust, wasm-clean). "Roll back" is in the
//! menu of the shown version. It is the rollback of KAIROS-A-0004: fetch
//! the old snapshot, and save it as a NEW version through the standard
//! optimistic-concurrency PATCH, based on the version that the page loaded
//! (KAIROS-T-0578; a 409 is shown and the list refreshed, per the conflict
//! handling of docs/gui-conventions.md).

use std::collections::HashMap;

use aurora_dark::components::{
    Alert, Anchor, Empty, ErrorState, Group, Loading, Menu, MenuItem, PageHeader, Panel, Pill,
    SegmentedControl, Select, Stack, Text,
};
use aurora_dark::data::{CodeBlock, Pagination, RelativeTime};
use aurora_dark::frame::{ConfirmDialog, use_toaster};
use aurora_dark::tokens::{ApiError, token};
use aurora_dark::widgets::Banner;
use leptos::prelude::*;
use leptos_router::hooks::use_params_map;
use serde::Deserialize;

use super::{
    ItemHead, ListEnvelope, actor_label, family_of_short_code, fetch_item_head, fetch_members,
    with_agent_mark,
};
use crate::api;
use crate::auth::{Auth, use_auth};

/// mirror of: `kairos_client::types_meta::HistoryVersion`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct HistoryVersion {
    pub version: i32,
    pub edited_by: String,
    pub edited_at: String,
    /// The agent key of the change, when an agent made it with the agent
    /// key of a person (KAIROS-T-0359). Absent from an older server.
    #[serde(default)]
    pub agent_key_id: Option<String>,
}

/// mirror of: `kairos_client::types_meta::HistorySnapshot`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct HistorySnapshot {
    pub version: i32,
    pub title: String,
    pub content: String,
    pub edited_by: String,
    pub edited_at: String,
    /// The agent key of the change, when an agent made it with the agent
    /// key of a person (KAIROS-T-0359). Absent from an older server.
    #[serde(default)]
    pub agent_key_id: Option<String>,
}

/// `2026-07-14T23:10:11.123456Z` → `2026-07-14 23:10:11` (display only;
/// unparseable input passes through untouched).
fn format_when(rfc3339: &str) -> String {
    match rfc3339.split_once('T') {
        Some((date, time)) => {
            let clock = time.get(..8).unwrap_or(time);
            format!("{date} {clock}")
        }
        None => rfc3339.to_string(),
    }
}

/// One rendered diff line: `+` inserted, `-` deleted, ` ` unchanged.
#[derive(Clone, Debug, PartialEq)]
pub struct DiffLine {
    pub sign: char,
    pub text: String,
}

/// Client-side line diff (KAIROS-T-0044 AC). `similar`'s `TextDiff` —
/// pure-Rust Myers/LCS, compiles to wasm32 — over full snapshots
/// (A-0004 stores full snapshots precisely so diffing is a comparison,
/// not a replay).
pub fn diff_lines(old: &str, new: &str) -> Vec<DiffLine> {
    similar::TextDiff::from_lines(old, new)
        .iter_all_changes()
        .map(|change| DiffLine {
            sign: match change.tag() {
                similar::ChangeTag::Delete => '-',
                similar::ChangeTag::Insert => '+',
                similar::ChangeTag::Equal => ' ',
            },
            text: change.value().trim_end_matches('\n').to_string(),
        })
        .collect()
}

/// Style + color for one diff line (inline `var(--…)` per the token rule).
fn diff_line_style(sign: char) -> String {
    let color = match sign {
        '+' => "--ok",
        '-' => "--bad",
        _ => "--muted",
    };
    format!(
        "margin:0;white-space:pre-wrap;overflow-wrap:anywhere;font-family:var(--font-mono);\
         font-size:var(--fs-xs);line-height:1.5;color:var({color});"
    )
}

/// The versions of a page of the history (KAIROS-T-0584).
const HISTORY_PAGE: usize = 50;

/// The query of a page of the history. Pure, host-tested.
fn history_query(offset: usize) -> String {
    format!("limit={HISTORY_PAGE}&offset={offset}")
}

/// A page of the version list, with the item that it is for: a late answer
/// must not choose a version of a different item.
#[derive(Clone, Debug, PartialEq)]
struct VersionPage {
    code: String,
    offset: usize,
    list: ListEnvelope<HistoryVersion>,
}

impl VersionPage {
    /// Show `version` of this page against the one before it.
    fn pick(&self, version: i32) -> Shown {
        let listed: Vec<i32> = self.list.items.iter().map(|row| row.version).collect();
        let total = usize::try_from(self.list.total).unwrap_or(0);
        Shown {
            code: self.code.clone(),
            version,
            base: version_before(&listed, self.offset + listed.len() < total, version),
        }
    }
}

/// The version that the page shows, and the one that it is compared with.
#[derive(Clone, Debug, PartialEq)]
struct Shown {
    code: String,
    version: i32,
    base: Option<i32>,
}

/// The version before `version`. `listed` is the page of the list that has
/// `version`, and `more` says that older versions are on the next page. An
/// item from an old data set can have gaps, so the list decides first. Pure,
/// host-tested.
fn version_before(listed: &[i32], more: bool, version: i32) -> Option<i32> {
    listed
        .iter()
        .copied()
        .filter(|other| *other < version)
        .max()
        .or_else(|| (more && version > 1).then_some(version - 1))
}

/// `GET /api/{family}/{code}/history` — a page of the version list, newest
/// first (KAIROS-T-0584).
async fn fetch_versions(auth: Auth, code: String, offset: usize) -> Result<VersionPage, ApiError> {
    let (_, family) = fetch_item_head(auth, code.clone()).await?;
    let list = api::get_json(
        auth,
        &format!("/api/{family}/{code}/history?{}", history_query(offset)),
    )
    .await?;
    Ok(VersionPage { code, offset, list })
}

/// `GET /api/{family}/{code}/history?version=N` — one full snapshot.
async fn fetch_snapshot(
    auth: Auth,
    code: String,
    version: i32,
) -> Result<HistorySnapshot, ApiError> {
    let family = family_of_short_code(&code).ok_or(ApiError::Network)?;
    api::get_json(
        auth,
        &format!("/api/{family}/{code}/history?version={version}"),
    )
    .await
}

/// The shown version, ready to render.
#[derive(Clone, Debug, PartialEq)]
struct VersionView {
    snapshot: HistorySnapshot,
    base: Option<Base>,
    /// The version that the page wanted as the base, and the history does
    /// not have.
    missing: Option<i32>,
}

/// The base of the comparison, and what is different.
#[derive(Clone, Debug, PartialEq)]
struct Base {
    version: i32,
    title_lines: Vec<DiffLine>,
    content_lines: Vec<DiffLine>,
}

impl Base {
    fn new(old: &HistorySnapshot, new: &HistorySnapshot) -> Self {
        Self {
            version: old.version,
            title_lines: if old.title == new.title {
                Vec::new()
            } else {
                diff_lines(&old.title, &new.title)
            },
            content_lines: diff_lines(&old.content, &new.content),
        }
    }

    fn has_changes(&self) -> bool {
        self.title_lines
            .iter()
            .chain(&self.content_lines)
            .any(|line| line.sign != ' ')
    }
}

/// Read the shown version and its base.
async fn fetch_view(auth: Auth, shown: Shown) -> Result<VersionView, ApiError> {
    let snapshot = fetch_snapshot(auth, shown.code.clone(), shown.version).await?;
    let (mut base, mut missing) = (None, None);
    if let Some(version) = shown.base {
        match fetch_snapshot(auth, shown.code, version).await {
            Ok(old) => base = Some(Base::new(&old, &snapshot)),
            Err(ApiError::Http { status: 404, .. }) => missing = Some(version),
            Err(error) => return Err(error),
        }
    }
    Ok(VersionView {
        snapshot,
        base,
        missing,
    })
}

/// The two ways to read a version.
const CHANGES: &str = "Changes";
const FULL_TEXT: &str = "Full text";

/// The names of the members, by the id of the user.
type Names = HashMap<String, String>;

fn editor_of(names: &Names, user_id: &str, agent_key_id: Option<&str>) -> String {
    with_agent_mark(actor_label(names, user_id), agent_key_id)
}

/// The outcome banner state after a rollback attempt that did not work.
/// A rollback that works is a toast (COLLIERY-T-1836).
#[derive(Clone, Debug, PartialEq)]
enum RollbackNotice {
    Conflict(String),
    Failed(String),
}

/// `/activity/history/:code` — the version list beside the shown version,
/// and the A-0004 copy-forward rollback. KAIROS-T-0041's item detail links
/// here.
#[component]
pub fn ItemHistoryPage() -> impl IntoView {
    let auth = use_auth();
    let params = use_params_map();
    let code = Memo::new(move |_| params.read().get("code").unwrap_or_default());

    let notice = RwSignal::new(None::<RollbackNotice>);
    // Bumped after a successful rollback so the head + version list refetch.
    let refresh = RwSignal::new(0u32);

    let head = LocalResource::new(move || {
        auth.track_session();
        let _ = refresh.get();
        fetch_item_head(auth, code.get())
    });
    // KAIROS-T-0584: the page of the versions. A new item starts at the
    // first page.
    let history_offset = RwSignal::new(0usize);
    let history_limit = RwSignal::new(HISTORY_PAGE);
    let versions = LocalResource::new(move || {
        auth.track_session();
        let _ = refresh.get();
        fetch_versions(auth, code.get(), history_offset.get())
    });
    let members = LocalResource::new(move || {
        auth.track_session();
        fetch_members(auth)
    });

    let names = Memo::new(move |_| {
        members
            .get()
            .and_then(|result| result.ok())
            .unwrap_or_default()
            .into_iter()
            .map(|member| (member.user_id, member.display_name))
            .collect::<Names>()
    });

    // The newest version. A later page of the list does not have it, so the
    // answer of the first page stays.
    let newest = Memo::new(move |before: Option<&Option<Shown>>| match versions.get() {
        Some(Ok(page)) if page.offset == 0 => {
            page.list.items.first().map(|row| page.pick(row.version))
        }
        _ => before.cloned().flatten(),
    });
    // What the person chose. `None`: the newest version.
    let chosen = RwSignal::new(None::<Shown>);
    let shown = Memo::new(move |_| {
        let code = code.get();
        let of_this_item = |shown: &Shown| shown.code == code;
        chosen
            .get()
            .filter(of_this_item)
            .or_else(|| newest.get().filter(of_this_item))
    });
    let mode = RwSignal::new(CHANGES.to_string());
    let view_model = LocalResource::new(move || {
        auth.track_session();
        // "Retry" reads the version again, not the list only.
        let _ = refresh.get();
        let shown = shown.get();
        async move {
            match shown {
                Some(shown) => fetch_view(auth, shown).await.map(Some),
                None => Ok(None),
            }
        }
    });

    // Rollback confirm + outcome.
    let confirm_open = RwSignal::new(false);
    let rollback_target = RwSignal::new(None::<i32>);
    let rollback_busy = RwSignal::new(false);
    // A new item in the URL: nothing of the old one stays.
    Effect::new(move |previous: Option<String>| {
        let now = code.get();
        if previous.is_some_and(|previous| previous != now) {
            history_offset.set(0);
            notice.set(None);
            chosen.set(None);
            mode.set(CHANGES.to_string());
            confirm_open.set(false);
        }
        now
    });
    let toaster = use_toaster();
    let run_rollback = move || {
        if rollback_busy.get_untracked() {
            return; // re-entrancy guard (the confirm button stays visible)
        }
        let Some(version) = rollback_target.get_untracked() else {
            return;
        };
        let code = code.get_untracked();
        // KAIROS-T-0578: the version of the item that the page shows.
        let Some(loaded) = head.with_untracked(|head| match head {
            Some(Ok((item, _))) if item.short_code == code => Some(item.version),
            _ => None,
        }) else {
            return;
        };
        rollback_busy.set(true);
        notice.set(None);
        leptos::task::spawn_local(async move {
            let outcome = rollback(auth, code, version, loaded).await;
            rollback_busy.set(false);
            confirm_open.set(false);
            match outcome {
                Ok(new_version) => {
                    toaster.success(format!(
                        "Kairos copied version v{version} to the new version v{new_version}."
                    ));
                    // Server state is the source of truth: refetch, and
                    // show the new version.
                    chosen.set(None);
                    history_offset.set(0);
                    refresh.update(|n| *n += 1);
                }
                Err(ApiError::Http {
                    status: 409,
                    message,
                    ..
                }) => {
                    notice.set(Some(RollbackNotice::Conflict(message)));
                    refresh.update(|n| *n += 1);
                }
                Err(error) => {
                    let message = match error {
                        ApiError::Http { message, .. } => message,
                        ApiError::Network => "The page cannot connect to the server.".to_string(),
                        ApiError::Unknown(message) => message,
                    };
                    notice.set(Some(RollbackNotice::Failed(message)));
                }
            }
        });
    };

    let retry = Callback::new(move |()| refresh.update(|n| *n += 1));

    let on_rollback = Callback::new(move |version: i32| {
        rollback_target.set(Some(version));
        confirm_open.set(true);
    });
    // The item, when the answer is for the item of the URL.
    let item = Memo::new(move |_| {
        let code = code.get();
        head.get()
            .and_then(|result| result.ok())
            .map(|(item, _)| item)
            .filter(|item| item.short_code == code)
    });

    view! {
        <Stack gap="md">
        {move || {
            let code = code.get();
            let title = item.get().map_or_else(|| code.clone(), |item| item.title);
            view! {
                <PageHeader title sub=format!("{code} · history") right=Box::new(move || view! {
                    <Anchor href=format!("/items/{code}")>"Open the item"</Anchor>
                }.into_any())/>
            }
        }}
            {move || match head.get() {
                Some(Err(error)) => Some(view! { <ErrorState error on_retry=retry/> }),
                _ => None,
            }}
            // KAIROS-T-0164 / ADR-20: an archived item's history is the audit
            // answer this initiative exists for, and it reads exactly like a
            // live item's — so it carries the same unmistakable marker the
            // item page does. (Note for whoever renames things: a DOCUMENT's
            // editorial "lifecycle: archived" is a different state entirely —
            // KAIROS-T-0078 — and never appears on this page.)
            {move || item.get().and_then(|item| item.archived_at).map(|when| view! {
                <div class="kairos-item__archived" data-testid="archived-banner">
                    <Banner color=token::GOLD icon="⧉">
                        <Stack gap="xs">
                            <Text bright=true bold=true>
                                {format!("Put away on {}", format_when(&when))}
                            </Text>
                            <Text size="sm">
                                "This item is archived. You can read and compare its versions. \
                                 To edit the item or to roll back, restore it from the item \
                                 page."
                            </Text>
                        </Stack>
                    </Banner>
                </div>
            })}
            {move || notice.get().map(|state| match state {
                RollbackNotice::Conflict(message) => view! {
                    <Alert title="Version conflict (409)" color=token::GOLD>
                        <Text size="sm">
                            {format!(
                                "Someone saved a newer version after this page loaded. {message} \
                                 Kairos did not roll back. The list below has the new versions. \
                                 Read them, then roll back again if necessary."
                            )}
                        </Text>
                    </Alert>
                }.into_any(),
                RollbackNotice::Failed(message) => view! {
                    <Alert title="Rollback failed" color=token::BAD>
                        <Text size="sm">{message}</Text>
                    </Alert>
                }.into_any(),
            })}
            <div class="kairos-history">
                {move || match versions.get() {
                    None => view! { <Loading label="Loading history…"/> }.into_any(),
                    // The error of the item is above.
                    Some(Err(_)) if matches!(head.get(), Some(Err(_))) => ().into_any(),
                    Some(Err(error)) => view! { <ErrorState error on_retry=retry/> }.into_any(),
                    Some(Ok(page)) if page.list.items.is_empty() => view! {
                        <Empty message="This item has no version in its history. An item from an old data set can have no version."/>
                    }.into_any(),
                    Some(Ok(page)) => {
                        // KAIROS-T-0584: the versions have pages. The count
                        // of the history is exact.
                        let total = usize::try_from(page.list.total).unwrap_or(0);
                        view! {
                            <Panel title="Versions">
                                <VersionList page names item shown chosen mode/>
                                {(total > HISTORY_PAGE).then(|| view! {
                                    <div data-testid="history-pager">
                                        <Pagination offset=history_offset limit=history_limit
                                            total=total
                                            range_label=Callback::new(|range| api::page_range_text(&range))/>
                                    </div>
                                })}
                            </Panel>
                        }.into_any()
                    }
                }}
                {move || match view_model.get() {
                    None => view! { <Loading label="Loading version…"/> }.into_any(),
                    Some(Ok(None)) => ().into_any(),
                    Some(Err(error)) => view! { <ErrorState error on_retry=retry/> }.into_any(),
                    Some(Ok(Some(model))) => {
                        let bases = versions
                            .get()
                            .and_then(|result| result.ok())
                            .map(|page| page.list.items.iter().map(|row| row.version).collect())
                            .unwrap_or_default();
                        view! {
                            <VersionPanel model bases names item shown chosen mode on_rollback/>
                        }.into_any()
                    }
                }}
            </div>
        </Stack>
        // COLLIERY-T-1836: an Aurora `ConfirmDialog` (not a danger: a
        // rollback deletes nothing).
        <ConfirmDialog
            open=confirm_open
            title="Roll back?"
            confirm_label="Roll back"
            danger=false
            busy=rollback_busy
            on_confirm=Callback::new(move |()| run_rollback())
        >
            <Text size="sm">
                {move || format!(
                    "A rollback copies the snapshot v{} to a new version. The history \
                     keeps each version, and Kairos deletes nothing.",
                    rollback_target.get().unwrap_or_default()
                )}
            </Text>
        </ConfirmDialog>
    }
}

/// The A-0004 copy-forward rollback: old snapshot → standard versioned
/// PATCH. KAIROS-T-0578: the PATCH carries `loaded`, the version of the
/// item that the page loaded, and not a version read just before. An edit
/// after the page loaded thus gives a 409, which the page shows; before,
/// the rollback overwrote it.
async fn rollback(auth: Auth, code: String, version: i32, loaded: i32) -> Result<i32, ApiError> {
    let family = family_of_short_code(&code).ok_or(ApiError::Network)?;
    let snapshot = fetch_snapshot(auth, code.clone(), version).await?;
    let body = rollback_body(&snapshot, loaded);
    let updated: ItemHead = api::patch_json(auth, &format!("/api/{family}/{code}"), &body).await?;
    Ok(updated.version)
}

/// The body of the rollback PATCH: the old snapshot, based on the version
/// that the page loaded (KAIROS-T-0578). Pure, host-tested.
fn rollback_body(snapshot: &HistorySnapshot, loaded: i32) -> serde_json::Value {
    serde_json::json!({
        "title": snapshot.title,
        "content": snapshot.content,
        "version": loaded,
    })
}

/// The versions of a page of the history, newest first. A click shows one.
#[component]
fn VersionList(
    page: VersionPage,
    names: Memo<Names>,
    item: Memo<Option<ItemHead>>,
    shown: Memo<Option<Shown>>,
    chosen: RwSignal<Option<Shown>>,
    mode: RwSignal<String>,
) -> impl IntoView {
    let rows = page
        .list
        .items
        .iter()
        .map(|row| {
            let version = row.version;
            let pick = page.pick(version);
            let (user_id, agent_key_id) = (row.edited_by.clone(), row.agent_key_id.clone());
            let is_shown = move || shown.with(|s| s.as_ref().is_some_and(|s| s.version == version));
            let is_current =
                move || item.with(|i| i.as_ref().is_some_and(|i| i.version == version));
            view! {
                <li>
                    <button
                        type="button"
                        class="kairos-history__version"
                        data-version=version
                        aria-current=move || is_shown().then_some("true")
                        on:click=move |_| {
                            chosen.set(Some(pick.clone()));
                            mode.set(CHANGES.to_string());
                        }
                    >
                        <span class="kairos-history__number">
                            <span>{format!("v{version}")}</span>
                            {move || is_current().then(|| view! {
                                <Pill color=token::ICE>"current"</Pill>
                            })}
                        </span>
                        <span class="kairos-history__who">
                            {move || names.with(|names| {
                                editor_of(names, &user_id, agent_key_id.as_deref())
                            })}
                            " · "
                            <RelativeTime iso=row.edited_at.clone()/>
                        </span>
                    </button>
                </li>
            }
        })
        .collect_view();
    view! { <ol class="kairos-history__list" data-testid="version-list" aria-label="Versions">{rows}</ol> }
}

/// The shown version: its changes against the base, or its full text.
#[component]
fn VersionPanel(
    model: VersionView,
    /// The versions of the page of the list, for "Compare with".
    bases: Vec<i32>,
    names: Memo<Names>,
    item: Memo<Option<ItemHead>>,
    shown: Memo<Option<Shown>>,
    chosen: RwSignal<Option<Shown>>,
    mode: RwSignal<String>,
    on_rollback: Callback<i32>,
) -> impl IntoView {
    let VersionView {
        snapshot,
        base,
        missing,
    } = model;
    let version = snapshot.version;
    let title = match &base {
        Some(base) => format!("v{version} against v{}", base.version),
        None => format!("v{version}"),
    };
    let when = format_when(&snapshot.edited_at);
    let (user_id, agent_key_id) = (snapshot.edited_by.clone(), snapshot.agent_key_id.clone());
    let byline = move || {
        let editor = names.with(|names| editor_of(names, &user_id, agent_key_id.as_deref()));
        format!("{editor} · {when}")
    };
    let base_version = base.as_ref().map(|base| base.version);
    // The page shows this version until the answer for the next one is there.
    let is_late = move || {
        shown.with(|shown| {
            shown.as_ref().is_some_and(|shown| {
                shown.version != version || shown.base != base_version.or(missing)
            })
        })
    };
    let compare = {
        let mut options = bases;
        options.extend(base_version);
        options.retain(|other| *other != version);
        options.sort_unstable_by(|a, b| b.cmp(a));
        options.dedup();
        let pairs: Vec<(String, String)> = options
            .into_iter()
            .map(|other| (other.to_string(), format!("v{other}")))
            .collect();
        let value = RwSignal::new(base_version.map(|v| v.to_string()).unwrap_or_default());
        let on_change = Callback::new(move |base: String| {
            if let (Some(now), Ok(base)) = (shown.get_untracked(), base.parse()) {
                chosen.set(Some(Shown {
                    version,
                    base: Some(base),
                    ..now
                }));
                mode.set(CHANGES.to_string());
            }
        });
        view! {
            {(!pairs.is_empty()).then(|| view! {
                <Select label="Compare with…" option_pairs=pairs value on_change
                    placeholder=if base_version.is_none() { "no version" } else { "" }/>
            })}
            {base_version.map(|_| view! {
                <SegmentedControl options=vec![CHANGES.to_string(), FULL_TEXT.to_string()]
                    value=mode/>
            })}
        }
    };
    // Rollback is a versioned WRITE (copy-forward, A-0004), and every write
    // path resolves live-only: an archived item has none. The current version
    // has nothing to roll back to.
    let can_roll_back = move || {
        item.with(|item| {
            item.as_ref()
                .is_some_and(|item| item.archived_at.is_none() && item.version != version)
        })
    };
    let menu: ChildrenFn = std::sync::Arc::new(move || {
        view! {
            <MenuItem on_click=Callback::new(move |()| on_rollback.run(version))>
                "Roll back"
            </MenuItem>
        }
        .into_any()
    });
    let menu = StoredValue::new(menu);
    let base = StoredValue::new(base);
    let snapshot = StoredValue::new(snapshot);
    view! {
        <div
            class="kairos-history__panel"
            data-testid="version-panel"
            data-version=version
            aria-busy=move || is_late().to_string()
        >
            <Panel title>
                <Stack gap="sm">
                    <Group justify="between" wrap=true>
                        <Text dimmed=true size="sm">{byline}</Text>
                        <Group align="end" gap="sm" wrap=true>
                            {compare}
                            <Show when=can_roll_back>
                                <span class="kairos-history__more">
                                <Menu label="More" align="end"
                                    aria_label=format!("More for v{version}")
                                    children=menu.get_value()/>
                                </span>
                            </Show>
                        </Group>
                    </Group>
                    {missing.map(|missing| view! {
                        <Text dimmed=true size="sm">
                            {format!("The history has no version v{missing} to compare with.")}
                        </Text>
                    })}
                    {move || match base.get_value() {
                        Some(base) if mode.get() == CHANGES => {
                            view! { <Changes base/> }.into_any()
                        }
                        _ => {
                            let snapshot = snapshot.get_value();
                            view! {
                                <Text bright=true>{snapshot.title}</Text>
                                <CodeBlock code=snapshot.content wrap=true max_height="70vh"
                                    label=format!("Full text of v{version}")/>
                            }.into_any()
                        }
                    }}
                </Stack>
            </Panel>
        </div>
    }
}

/// The lines of one diff, each with its sign and its color. The history
/// page and the merge dialog of the editor (KAIROS-T-0578) show a diff
/// the same way.
#[component]
pub(crate) fn DiffLines(lines: Vec<DiffLine>) -> impl IntoView {
    lines
        .into_iter()
        .map(|line| {
            let style = diff_line_style(line.sign);
            view! { <pre style=style>{format!("{} {}", line.sign, line.text)}</pre> }
        })
        .collect_view()
}

/// What is different from the base, line by line.
#[component]
fn Changes(base: Base) -> impl IntoView {
    if !base.has_changes() {
        return view! {
            <Text dimmed=true size="sm">
                "The 2 versions have the same title and the same content."
            </Text>
        }
        .into_any();
    }
    view! {
        <Stack gap="sm">
            {(!base.title_lines.is_empty()).then(|| view! {
                <Stack gap="xs">
                    <Text dimmed=true size="xs" bold=true>"Title"</Text>
                    <DiffLines lines=base.title_lines/>
                </Stack>
            })}
            <Stack gap="xs">
                <Text dimmed=true size="xs" bold=true>"Content"</Text>
                <DiffLines lines=base.content_lines/>
            </Stack>
        </Stack>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// KAIROS-T-0584: a page of the history sends its offset.
    #[test]
    fn a_page_of_the_history_sends_its_offset() {
        assert_eq!(history_query(0), "limit=50&offset=0");
        assert_eq!(history_query(100), "limit=50&offset=100");
        assert_eq!(
            api::page_range_text(&aurora_dark::data::page_range(50, 50, 120)),
            "The list shows items 51 to 100 of 120."
        );
    }

    /// KAIROS-T-0866: the base comes from the version, not from the row.
    #[test]
    fn the_base_is_the_version_before() {
        assert_eq!(version_before(&[3, 2, 1], false, 3), Some(2));
        assert_eq!(version_before(&[3, 2, 1], false, 1), None);
        // The last line of a page: the one before it is on the next page.
        assert_eq!(version_before(&[56, 7], true, 7), Some(6));
        // A gap in an old data set.
        assert_eq!(version_before(&[9, 4], false, 9), Some(4));
        assert_eq!(version_before(&[4], false, 4), None);
    }

    /// Timestamps render as date + clock; non-timestamps pass through.
    #[test]
    fn when_formatting() {
        assert_eq!(
            format_when("2026-07-14T23:10:11.123456Z"),
            "2026-07-14 23:10:11"
        );
        assert_eq!(format_when("2026-07-14T23:10:11Z"), "2026-07-14 23:10:11");
        assert_eq!(format_when("not a timestamp"), "not a timestamp");
    }

    /// The `similar` line diff marks inserts/deletes/context the way the
    /// panel renders them.
    #[test]
    fn diff_lines_marks_changes() {
        let old = "alpha\nbravo\ncharlie\n";
        let new = "alpha\nBRAVO\ncharlie\ndelta\n";
        let lines = diff_lines(old, new);
        let rendered: Vec<(char, &str)> = lines.iter().map(|l| (l.sign, l.text.as_str())).collect();
        assert_eq!(
            rendered,
            vec![
                (' ', "alpha"),
                ('-', "bravo"),
                ('+', "BRAVO"),
                (' ', "charlie"),
                ('+', "delta"),
            ]
        );
        assert!(diff_lines("same\n", "same\n").iter().all(|l| l.sign == ' '));
    }

    /// mirror decode lock: history version list envelope (server shape from
    /// `GET /api/{family}/{code}/history`).
    #[test]
    fn history_mirrors_decode_server_shape() {
        let body = serde_json::json!({
            "items": [
                {"version": 2, "edited_by": "6e4ff04d-1c92-4c66-9e46-94e0d9e0f70f",
                 "edited_at": "2026-07-14T10:00:00.000000Z"},
                {"version": 1, "edited_by": "6e4ff04d-1c92-4c66-9e46-94e0d9e0f70f",
                 "edited_at": "2026-07-13T09:00:00.000000Z"}
            ],
            "total": 2, "limit": 200, "offset": 0
        });
        let envelope: ListEnvelope<HistoryVersion> =
            serde_json::from_value(body).unwrap_or_else(|e| panic!("mirror decodes: {e}"));
        assert_eq!(envelope.items[0].version, 2);
        assert_eq!(envelope.total, 2);

        let snapshot = serde_json::json!({
            "version": 1, "title": "T", "content": "C",
            "edited_by": "6e4ff04d-1c92-4c66-9e46-94e0d9e0f70f",
            "edited_at": "2026-07-13T09:00:00.000000Z"
        });
        let snapshot: HistorySnapshot =
            serde_json::from_value(snapshot).unwrap_or_else(|e| panic!("mirror decodes: {e}"));
        assert_eq!((snapshot.version, snapshot.title.as_str()), (1, "T"));
    }

    /// KAIROS-T-0578: the rollback sends the version that the page loaded,
    /// so an edit after the load gives a 409 and overwrites nothing.
    #[test]
    fn the_rollback_sends_the_loaded_version() {
        let snapshot = HistorySnapshot {
            version: 2,
            title: "Old title".to_string(),
            content: "Old content".to_string(),
            edited_by: "u".to_string(),
            edited_at: "2026-10-17T00:00:00Z".to_string(),
            agent_key_id: None,
        };
        assert_eq!(
            rollback_body(&snapshot, 5),
            serde_json::json!({
                "title": "Old title",
                "content": "Old content",
                "version": 5,
            })
        );
    }
}
