//! The content history of one item (KAIROS-T-0044), at
//! `/activity/history/{short_code}`: the item page links to it.
//!
//! The version list (version / editor / edited-at), the full snapshot of a
//! version, a client-side line diff between two versions (the `similar`
//! crate: pure Rust, wasm-clean), and the rollback of KAIROS-A-0004: fetch
//! the old snapshot, and save it as a NEW version through the standard
//! optimistic-concurrency PATCH, based on the version that the page loaded
//! (KAIROS-T-0578; a 409 is shown and the list refreshed, per the conflict
//! handling of docs/gui-conventions.md).

use std::collections::HashMap;

use aurora_dark::components::{
    Alert, Anchor, Button, Empty, ErrorState, Group, Loading, PageHeader, Panel, Pill, Stack,
    Table, Text,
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
        "margin:0;white-space:pre-wrap;font-family:var(--font-mono);\
         font-size:var(--fs-xs);line-height:1.5;color:var({color});"
    )
}

/// The versions of a page of the history (KAIROS-T-0584).
const HISTORY_PAGE: usize = 50;

/// The query of a page of the history. Pure, host-tested.
fn history_query(offset: usize) -> String {
    format!("limit={HISTORY_PAGE}&offset={offset}")
}

/// `GET /api/{family}/{code}/history` — a page of the version list, newest
/// first (KAIROS-T-0584).
async fn fetch_versions(
    auth: Auth,
    code: String,
    offset: usize,
) -> Result<ListEnvelope<HistoryVersion>, ApiError> {
    let (_, family) = fetch_item_head(auth, code.clone()).await?;
    api::get_json(
        auth,
        &format!("/api/{family}/{code}/history?{}", history_query(offset)),
    )
    .await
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

/// A computed two-version diff, ready to render.
#[derive(Clone, Debug, PartialEq)]
struct DiffView {
    from: i32,
    to: i32,
    title_lines: Vec<DiffLine>,
    content_lines: Vec<DiffLine>,
}

/// The outcome banner state after a rollback attempt that did not work.
/// A rollback that works is a toast (COLLIERY-T-1836).
#[derive(Clone, Debug, PartialEq)]
enum RollbackNotice {
    Conflict(String),
    Failed(String),
}

/// `/activity/history/:code` — version list, snapshot viewer, two-version
/// diff, and A-0004 copy-forward rollback. KAIROS-T-0041's item detail
/// links here.
#[component]
pub fn ItemHistoryPage() -> impl IntoView {
    let auth = use_auth();
    let params = use_params_map();
    let code = Memo::new(move |_| params.read().get("code").unwrap_or_default());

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
    Effect::new(move |previous: Option<String>| {
        let now = code.get();
        if previous.is_some_and(|previous| previous != now) {
            history_offset.set(0);
        }
        now
    });
    let versions = LocalResource::new(move || {
        auth.track_session();
        let _ = refresh.get();
        fetch_versions(auth, code.get(), history_offset.get())
    });
    let members = LocalResource::new(move || {
        auth.track_session();
        fetch_members(auth)
    });

    // Snapshot viewer ("View" on a row).
    let viewing = RwSignal::new(None::<i32>);
    let snapshot = LocalResource::new(move || {
        auth.track_session();
        let code = code.get();
        let wanted = viewing.get();
        async move {
            match wanted {
                Some(version) => fetch_snapshot(auth, code, version).await.map(Some),
                None => Ok(None),
            }
        }
    });

    // Diff selection: "from" (A) and "to" (B) radio columns.
    let diff_from = RwSignal::new(None::<i32>);
    let diff_to = RwSignal::new(None::<i32>);
    let diff = LocalResource::new(move || {
        auth.track_session();
        let code = code.get();
        let pair = (diff_from.get(), diff_to.get());
        async move {
            match pair {
                (Some(from), Some(to)) if from != to => {
                    let old = fetch_snapshot(auth, code.clone(), from).await?;
                    let new = fetch_snapshot(auth, code, to).await?;
                    Ok(Some(DiffView {
                        from,
                        to,
                        title_lines: if old.title == new.title {
                            Vec::new()
                        } else {
                            diff_lines(&old.title, &new.title)
                        },
                        content_lines: diff_lines(&old.content, &new.content),
                    }))
                }
                _ => Ok(None),
            }
        }
    });

    // Rollback confirm + outcome.
    let confirm_open = RwSignal::new(false);
    let rollback_target = RwSignal::new(None::<i32>);
    let rollback_busy = RwSignal::new(false);
    let notice = RwSignal::new(None::<RollbackNotice>);
    let toaster = use_toaster();
    let run_rollback = move || {
        if rollback_busy.get_untracked() {
            return; // re-entrancy guard (the confirm button stays visible)
        }
        let Some(version) = rollback_target.get_untracked() else {
            return;
        };
        // KAIROS-T-0578: the version of the item that the page shows.
        let Some(loaded) = head.with_untracked(|head| match head {
            Some(Ok((item, _))) => Some(item.version),
            _ => None,
        }) else {
            return;
        };
        let code = code.get_untracked();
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
                    // Server state is the source of truth: refetch.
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

    view! {
        {move || view! {
            <PageHeader
                title=code.get()
                sub="The history of the content: each version, its editor and its time."
            />
        }}
        <Stack gap="md">
            {move || match head.get() {
                None => view! { <Loading label="Loading item…"/> }.into_any(),
                Some(Err(error)) => view! { <ErrorState error on_retry=retry/> }.into_any(),
                Some(Ok((item, _))) => {
                    let archived_at = item.archived_at.clone();
                    let is_archived = archived_at.is_some();
                    view! {
                        <Group justify="between">
                            <Group gap="sm">
                                <Text bright=true bold=true>{item.title.clone()}</Text>
                                <Pill color=token::ICE>{format!("v{} current", item.version)}</Pill>
                                {is_archived.then(|| view! {
                                    <span class="kairos-archived-badge">
                                        <Pill color=token::GOLD>"put away"</Pill>
                                    </span>
                                })}
                            </Group>
                            <Anchor href=format!("/items/{}", item.short_code)>"Open the item"</Anchor>
                        </Group>
                        // KAIROS-T-0164 / ADR-20: an archived item's history
                        // is the audit answer this initiative exists for, and
                        // it reads exactly like a live item's — so it carries
                        // the same unmistakable marker the item page does.
                        // (Note for whoever renames things: a DOCUMENT's
                        // editorial "lifecycle: archived" is a different
                        // state entirely — KAIROS-T-0078 — and never appears
                        // on this page.)
                        {archived_at.map(|when| view! {
                            <div class="kairos-item__archived" data-testid="archived-banner">
                                <Banner color=token::GOLD icon="⧉">
                                    <Stack gap="xs">
                                        <Text bright=true bold=true>
                                            {format!("Put away on {}", format_when(&when))}
                                        </Text>
                                        <Text size="sm">
                                            "This item is archived. The boards, the queues and \
                                             the default searches do not show it, and you \
                                             cannot change it. The history is complete: each \
                                             version below shows the content at that time. To \
                                             edit the item or to roll back, restore it from \
                                             the item page."
                                        </Text>
                                    </Stack>
                                </Banner>
                            </div>
                        })}
                    }.into_any()
                }
            }}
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
            {move || match versions.get() {
                None => view! { <Loading label="Loading history…"/> }.into_any(),
                Some(Err(error)) => view! { <ErrorState error on_retry=retry/> }.into_any(),
                Some(Ok(page)) if page.items.is_empty() => view! {
                    <Empty message="This item has no version in its history. An item from an old data set can have no version."/>
                }.into_any(),
                Some(Ok(page)) => {
                    let names = members
                        .get()
                        .and_then(|r| r.ok())
                        .unwrap_or_default()
                        .into_iter()
                        .map(|m| (m.user_id, m.display_name))
                        .collect::<HashMap<_, _>>();
                    let head_now = head.get().and_then(|r| r.ok());
                    let current = head_now.as_ref().map(|(item, _)| item.version);
                    // Rollback is a versioned WRITE (copy-forward, A-0004)
                    // and every write path resolves live-only, so it is
                    // disabled — with the reason — rather than left to 404.
                    let archived = head_now
                        .as_ref()
                        .is_some_and(|(item, _)| item.archived_at.is_some());
                    // KAIROS-T-0584: the versions have pages. The count of
                    // the history is exact.
                    let total = usize::try_from(page.total).unwrap_or(0);
                    view! {
                        <Panel title="Versions" caption="The newest version is first. Select A and B to compare 2 versions.">
                            {archived.then(|| view! {
                                <Text size="xs" dimmed=true>
                                    "You can read and compare the versions. You cannot roll back \
                                     an archived item. Restore the item first."
                                </Text>
                            })}
                            <VersionsTable
                                page=page
                                names=names
                                current=current
                                archived=archived
                                viewing=viewing
                                diff_from=diff_from
                                diff_to=diff_to
                                on_rollback=Callback::new(move |version: i32| {
                                    rollback_target.set(Some(version));
                                    confirm_open.set(true);
                                })
                            />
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
            {move || match diff.get() {
                None => ().into_any(),
                Some(Err(error)) => view! { <ErrorState error/> }.into_any(),
                Some(Ok(None)) => ().into_any(),
                Some(Ok(Some(view_model))) => view! { <DiffPanel view_model/> }.into_any(),
            }}
            {move || match snapshot.get() {
                None => ().into_any(),
                Some(Err(error)) => view! { <ErrorState error/> }.into_any(),
                Some(Ok(None)) => ().into_any(),
                Some(Ok(Some(snap))) => {
                    let names = members
                        .get()
                        .and_then(|r| r.ok())
                        .unwrap_or_default()
                        .into_iter()
                        .map(|m| (m.user_id, m.display_name))
                        .collect::<HashMap<_, _>>();
                    let caption = format!(
                        "The version of {} by {}.",
                        format_when(&snap.edited_at),
                        with_agent_mark(
                            actor_label(&names, &snap.edited_by),
                            snap.agent_key_id.as_deref(),
                        )
                    );
                    view! {
                        <Panel title=format!("Snapshot v{}: {}", snap.version, snap.title) caption=caption>
                            <CodeBlock
                                code=snap.content.clone()
                                wrap=true
                                max_height="480px"
                                label=format!("Snapshot v{}", snap.version)
                            />
                        </Panel>
                    }.into_any()
                }
            }}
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

/// The version-list table: view / diff-select / rollback per row.
#[component]
fn VersionsTable(
    page: ListEnvelope<HistoryVersion>,
    names: HashMap<String, String>,
    current: Option<i32>,
    /// The item is archived (ADR-20): rollback is disabled per row.
    archived: bool,
    viewing: RwSignal<Option<i32>>,
    diff_from: RwSignal<Option<i32>>,
    diff_to: RwSignal<Option<i32>>,
    on_rollback: Callback<i32>,
) -> impl IntoView {
    let rows = page
        .items
        .into_iter()
        .map(|row| {
            let version = row.version;
            let is_current = current == Some(version);
            let editor = with_agent_mark(
                actor_label(&names, &row.edited_by),
                row.agent_key_id.as_deref(),
            );
            let when = row.edited_at.clone();
            view! {
                <tr>
                    <td>
                        <Group gap="xs">
                            <Text mono=true bright=true size="sm">{format!("v{version}")}</Text>
                            {is_current.then(|| view! { <Pill color=token::ICE>"current"</Pill> })}
                        </Group>
                    </td>
                    <td><Text size="sm">{editor}</Text></td>
                    <td><Text size="xs"><RelativeTime iso=when/></Text></td>
                    <td>
                        <input
                            type="radio"
                            name="kairos-diff-from"
                            aria-label=format!("diff from v{version}")
                            prop:checked=move || diff_from.get() == Some(version)
                            on:change=move |_| diff_from.set(Some(version))
                        />
                    </td>
                    <td>
                        <input
                            type="radio"
                            name="kairos-diff-to"
                            aria-label=format!("diff to v{version}")
                            prop:checked=move || diff_to.get() == Some(version)
                            on:change=move |_| diff_to.set(Some(version))
                        />
                    </td>
                    <td>
                        <Group gap="xs">
                            <Button
                                variant="default"
                                size="xs"
                                on_click=Callback::new(move |()| viewing.set(Some(version)))
                            >
                                "View"
                            </Button>
                            <Button
                                variant="default"
                                size="xs"
                                disabled=is_current || archived
                                on_click=Callback::new(move |()| on_rollback.run(version))
                            >
                                "Roll back"
                            </Button>
                        </Group>
                    </td>
                </tr>
            }
        })
        .collect_view();
    view! {
        <Table label="Versions">
            <thead>
                <tr>
                    <th>"Version"</th>
                    <th>"Editor"</th>
                    <th>"Edited at"</th>
                    <th>"A"</th>
                    <th>"B"</th>
                    <th>"Actions"</th>
                </tr>
            </thead>
            <tbody>{rows}</tbody>
        </Table>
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

/// Rendered diff between the two selected versions.
#[component]
fn DiffPanel(view_model: DiffView) -> impl IntoView {
    let DiffView {
        from,
        to,
        title_lines,
        content_lines,
    } = view_model;
    let render = |lines: Vec<DiffLine>| view! { <DiffLines lines/> };
    let changed = title_lines
        .iter()
        .chain(content_lines.iter())
        .any(|line| line.sign != ' ');
    view! {
        <Panel
            title=format!("Diff v{from} → v{to}")
            caption="The differences between the 2 versions, line by line."
        >
            <Stack gap="sm">
                {(!changed).then(|| view! {
                    <Text dimmed=true size="sm">"The 2 versions have the same title and the same content."</Text>
                })}
                {(!title_lines.is_empty()).then(|| view! {
                    <Stack gap="xs">
                        <Text dimmed=true size="xs" bold=true>"Title"</Text>
                        {render(title_lines.clone())}
                    </Stack>
                })}
                <Stack gap="xs">
                    <Text dimmed=true size="xs" bold=true>"Content"</Text>
                    {render(content_lines.clone())}
                </Stack>
            </Stack>
        </Panel>
    }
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
