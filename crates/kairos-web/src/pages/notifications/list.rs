//! The list of notifications of the page and of the drawer of the bell
//! (KAIROS-T-0860, KAIROS-D-0024). A kind that repeats is one row that opens
//! to its notifications. A row is the title of its item, a short reason, the
//! time and its actions.
//!
//! "Release" on a stale claim ends the claim of the task, and "Release all"
//! ends each one of the group after a confirmation. Each release reads the
//! task first: a claim that changed after the notification stays.

use std::collections::{BTreeMap, BTreeSet};

use aurora_dark::components::{Button, Empty, Group, Pill, Stack, Text};
use aurora_dark::data::RelativeTime;
use aurora_dark::frame::{ConfirmDialog, use_toaster};
use aurora_dark::tokens::{ApiError, token};
use leptos::prelude::*;

use super::groups::{self, KindGroup, ReleaseStep};
use super::{MarkWhat, Notification, kind_label, mark, set_mute};
use crate::auth::{Auth, use_auth};
use crate::pages::item::api::{self as item_api, Family};

/// One claim to release: the notification, its task and its time.
#[derive(Clone, Debug, PartialEq)]
struct StaleClaim {
    id: String,
    code: String,
    notified_at: String,
}

fn stale_claims(items: &[Notification]) -> Vec<StaleClaim> {
    items
        .iter()
        .filter_map(|n| {
            groups::releasable(n).map(|code| StaleClaim {
                id: n.id.clone(),
                code,
                notified_at: n.created_at.clone(),
            })
        })
        .collect()
}

/// Release one claim. `Ok(true)`: Kairos ended it. `Ok(false)`: it ended
/// before. `Err`: it stays, and the text says why.
async fn release(auth: Auth, claim: &StaleClaim) -> Result<bool, String> {
    let text = |error: ApiError| item_api::error_text(&error);
    let task = item_api::fetch_item(auth, Family::Task, claim.code.clone())
        .await
        .map_err(text)?;
    let state = task.task_state();
    match groups::release_step(
        task.claim.as_ref().map(|claim| claim.claimed_at.as_str()),
        &task.updated_at,
        state.as_ref().map(|state| state.updated_at.as_str()),
        &claim.notified_at,
    ) {
        ReleaseStep::Ended => Ok(false),
        ReleaseStep::Changed => Err(
            "The claim or the task changed after this notification. Kairos did not release it."
                .to_string(),
        ),
        ReleaseStep::Release => item_api::release_task(auth, &claim.code)
            .await
            .map(|_| true)
            .map_err(text),
    }
}

/// "1 claim" or "14 claims". Pure.
fn claims_text(count: usize) -> String {
    if count == 1 {
        "1 claim".to_string()
    } else {
        format!("{count} claims")
    }
}

/// What the rows share. It is outside the rows, so a new read of the list
/// (each live event makes one) keeps the open groups and the refusals.
#[derive(Clone, Copy)]
struct Shared {
    open: RwSignal<BTreeSet<String>>,
    /// The reason of a release that did not work, by notification id.
    refused: RwSignal<BTreeMap<String, String>>,
    busy: RwSignal<bool>,
    on_marked: Callback<Result<(), ApiError>>,
    release: Callback<Vec<StaleClaim>>,
    /// The claims that "Release all" asks about.
    ask: RwSignal<Vec<StaleClaim>>,
    asking: RwSignal<bool>,
}

/// The list. `items` is `None` until the first read. `on_marked` runs after
/// each change, with the error when it failed.
#[component]
pub(super) fn NotificationList(
    #[prop(into)] items: Signal<Option<Vec<Notification>>>,
    busy: RwSignal<bool>,
    on_marked: Callback<Result<(), ApiError>>,
) -> impl IntoView {
    let auth = use_auth();
    let toaster = use_toaster();
    let refused = RwSignal::new(BTreeMap::new());
    let ask = RwSignal::new(Vec::<StaleClaim>::new());
    let asking = RwSignal::new(false);
    let open = RwSignal::new(BTreeSet::<String>::new());
    let release_claims = Callback::new(move |claims: Vec<StaleClaim>| {
        if busy.get_untracked() || claims.is_empty() {
            return;
        }
        busy.set(true);
        leptos::task::spawn_local(async move {
            // One after the other: a refusal does not stop the others. The
            // person can close the page or the drawer before the end, so
            // each write after a wait is a `try_`.
            let mut ended = 0;
            let mut kept = 0;
            let mut read = Vec::new();
            for claim in claims {
                match release(auth, &claim).await {
                    Ok(now) => {
                        ended += usize::from(now);
                        refused.try_update(|refused: &mut BTreeMap<String, String>| {
                            refused.remove(&claim.id);
                        });
                        read.push(claim.id);
                    }
                    Err(why) => {
                        kept += 1;
                        refused.try_update(|refused| refused.insert(claim.id, why));
                    }
                }
            }
            let done = read.len();
            let result = if read.is_empty() {
                Ok(())
            } else {
                mark(auth, MarkWhat::Ids(read)).await.map(|_| ())
            };
            busy.try_set(false);
            asking.try_set(false);
            if kept > 0 {
                // The reasons are on the rows: open the group.
                open.try_update(|open| open.insert(groups::group_key("claim_stale", true)));
                toaster.warning(format!(
                    "Kairos did not release {}. The row shows the reason.",
                    claims_text(kept)
                ));
            }
            if ended > 0 {
                toaster.success(format!("Kairos released {}.", claims_text(ended)));
            } else if done > 0 {
                toaster.info("The claim ended before. Kairos marked the notification read.");
            }
            on_marked.try_run(result);
        });
    });
    let shared = Shared {
        open,
        refused,
        busy,
        on_marked,
        release: release_claims,
        ask,
        asking,
    };
    view! {
        {move || items.get().map(|items| {
            if items.is_empty() {
                return view! { <Empty message="You have no notifications."/> }.into_any();
            }
            let (unread, read): (Vec<_>, Vec<_>) =
                groups::groups(&items).into_iter().partition(|group| group.unread);
            let earlier = !read.is_empty();
            view! {
                <div class="kairos-notes">
                    {unread.into_iter().map(|group| view! { <KindRows group shared/> }).collect_view()}
                    {earlier.then(|| view! {
                        <div class="kairos-notes__head"><Text size="xs" dimmed=true>"Read"</Text></div>
                    })}
                    {read.into_iter().map(|group| view! { <KindRows group shared/> }).collect_view()}
                </div>
            }.into_any()
        })}
        <ConfirmDialog
            open=asking
            title=Signal::derive(move || format!("Release {}?", claims_text(ask.with(Vec::len))))
            confirm_label="Release all"
            danger=false
            busy=busy
            on_confirm=Callback::new(move |()| release_claims.run(ask.get_untracked()))
        >
            <Stack gap="xs">
                <Text size="sm">
                    "Each task stays in its column with no claim, so any person can take it. \
                     Kairos keeps a claim that changed after its notification."
                </Text>
                <Text size="xs" mono=true dimmed=true>
                    {move || ask.with(|claims| {
                        claims.iter().map(|claim| claim.code.as_str()).collect::<Vec<_>>().join(", ")
                    })}
                </Text>
            </Stack>
        </ConfirmDialog>
    }
}

/// One kind: a row, or a line that opens to its rows.
#[component]
fn KindRows(group: KindGroup, shared: Shared) -> impl IntoView {
    if group.items.len() == 1 {
        return group
            .items
            .into_iter()
            .map(|n| view! { <Row n shared tag=true/> })
            .collect_view()
            .into_any();
    }
    let key = StoredValue::new(group.key());
    let open =
        Memo::new(move |_| key.with_value(|key| shared.open.with(|open| open.contains(key))));
    let toggle = move |_| {
        shared.open.update(|open| {
            let key = key.get_value();
            if !open.remove(&key) {
                open.insert(key);
            }
        });
    };
    let claims = stale_claims(&group.items);
    let release_all = (claims.len() > 1).then(|| {
        let claims = StoredValue::new(claims);
        view! {
            <Button variant="default" size="xs" disabled=shared.busy
                on_click=Callback::new(move |()| {
                    shared.ask.set(claims.get_value());
                    shared.asking.set(true);
                })>
                "Release all"
            </Button>
        }
    });
    let expanded = move || open.get().to_string();
    let color = if group.unread {
        token::GOLD
    } else {
        token::MUTED
    };
    let text = groups::group_text(&group.kind, group.items.len());
    let label = kind_label(&group.kind);
    view! {
        <section
            class="kairos-notes__group"
            data-testid="notification-group"
            data-kind=group.kind.clone()
            data-unread=group.unread.to_string()
        >
            <div class="kairos-notes__row">
                <button type="button" class="kairos-notes__toggle"
                    aria-expanded=expanded on:click=toggle>
                    <span aria-hidden="true">{move || if open.get() { "▾" } else { "▸" }}</span>
                    <span class="kairos-card__title">{text}</span>
                    <Pill color=color>{label}</Pill>
                </button>
                <Group gap="xs">{release_all}</Group>
            </div>
            <div class="kairos-notes__items"
                style:display=move || if open.get() { "" } else { "none" }>
                {group.items.into_iter().map(|n| view! { <Row n shared tag=false/> }).collect_view()}
            </div>
        </section>
    }
    .into_any()
}

/// One notification. `tag`: show its kind; a group shows it one time.
#[component]
fn Row(n: Notification, shared: Shared, tag: bool) -> impl IntoView {
    let auth = use_auth();
    let Shared {
        busy, on_marked, ..
    } = shared;
    let unread = n.read_at.is_none();
    let id = StoredValue::new(n.id.clone());
    let run = move |change: std::pin::Pin<Box<dyn Future<Output = Result<(), ApiError>>>>| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        leptos::task::spawn_local(async move {
            let result = change.await;
            busy.try_set(false);
            on_marked.try_run(result);
        });
    };
    let on_mark = move |()| {
        let id = id.get_value();
        run(Box::pin(async move {
            mark(auth, MarkWhat::Ids(vec![id])).await.map(|_| ())
        }));
    };
    let reason = groups::reason(&n);
    // An item that is gone has no title: the reason is the main text.
    let (title, reason) = match &n.short_code {
        Some(code) => {
            let title = n.title.clone().unwrap_or_else(|| code.clone());
            let href = format!("/items/{code}");
            (
                view! { <a class="kairos-card__title" href=href>{title}</a> }.into_any(),
                Some(reason),
            )
        }
        None => (
            view! { <span class="kairos-card__title">{reason}</span> }.into_any(),
            None,
        ),
    };
    let key_pill = n.agent_key_id.clone().map(|key_id| {
        let name = n.agent_key_name.clone().unwrap_or(key_id);
        view! {
            <span data-testid="notice-agent-key">
                <Pill color=token::MUTED>{format!("Agent key {name}")}</Pill>
            </span>
        }
    });
    let mute_button = n
        .agent_key_id
        .clone()
        .filter(|_| n.kind == "notice")
        .map(|key_id| {
            let key_id = StoredValue::new(key_id);
            view! {
                <Button variant="subtle" size="xs"
                    title="A notice from this agent key makes no notification for you"
                    attr:data-testid="notice-mute"
                    on_click=Callback::new(move |()| {
                        let key_id = key_id.get_value();
                        run(Box::pin(async move { set_mute(auth, key_id, true).await }));
                    })>
                    "Mute this key"
                </Button>
            }
        });
    let claims = stale_claims(std::slice::from_ref(&n));
    let release_button = (!claims.is_empty()).then(|| {
        let claims = StoredValue::new(claims);
        view! {
            <Button variant="default" size="xs" disabled=busy
                on_click=Callback::new(move |()| shared.release.run(claims.get_value()))>
                "Release"
            </Button>
        }
    });
    let color = if unread { token::GOLD } else { token::MUTED };
    let label = kind_label(&n.kind);
    view! {
        <div class="kairos-notes__row" data-testid="notification"
            data-unread=unread.to_string() data-kind=n.kind.clone()>
            <div class="kairos-notes__text">
                <Group gap="sm" wrap=true>
                    {title}
                    {tag.then(|| view! { <Pill color=color>{label}</Pill> })}
                    {key_pill}
                </Group>
                <Text size="xs" dimmed=true>
                    {reason.map(|reason| format!("{reason} · "))}
                    <RelativeTime iso=n.created_at.clone()/>
                </Text>
                {move || shared.refused.with(|refused| refused.get(&id.get_value()).cloned())
                    .map(|why| view! {
                        <span role="alert" class="kairos-notes__refused">{why}</span>
                    })}
            </div>
            <Group gap="xs">
                {release_button}
                {mute_button}
                {unread.then(|| view! {
                    <Button variant="subtle" size="xs" disabled=busy
                        on_click=Callback::new(on_mark)>
                        "Mark read"
                    </Button>
                })}
            </Group>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::claims_text;

    #[test]
    fn the_count_of_claims_reads_as_words() {
        assert_eq!(claims_text(1), "1 claim");
        assert_eq!(claims_text(14), "14 claims");
    }
}
