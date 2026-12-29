//! The stand-up of a delivery stream at `/streams/:slug/standup`
//! (KAIROS-T-0914, KAIROS-A-0098): go around the Active initiatives of the
//! stream, one at a time.
//!
//! - One read gives the full round (`GET
//!   /api/delivery-streams/{id}/standup`): the stops with their tasks, and
//!   the initiatives in preparation, which show in a column of their own.
//! - The server puts the stops with a Blocked task first, then the oldest
//!   change. A change during the stand-up moves an initiative in that
//!   order, so the page keeps the order of its first read
//!   ([`keep_order`]). A reload takes the new order.
//! - The URL holds the stop: `?initiative=<short code>`.
//! - The page reads the stand-up again on each item event, as the stand-up
//!   of a team does. It writes nothing.

use aurora_dark::components::{Alert, ErrorState, Group, Loading, PageHeader, Pill, Stack, Text};
use aurora_dark::tokens::token;
use leptos::prelude::*;
use leptos_router::hooks::{use_params_map, use_query_map};
use serde::Deserialize;

use super::for_me::{DEBOUNCE_MS, Debounce, WorkCard, WorkItem};
use super::standup::{StandupTeam, StepButton};
use crate::api::encode_component;
use crate::auth::use_auth;

/// mirror of: `kairos_client::types_work::StandupStream` (partial).
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Stream {
    slug: String,
    name: String,
}

/// mirror of: `kairos_client::types_work::StreamStandupTask`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct StopTask {
    task: WorkItem,
    #[serde(default)]
    team: Option<StandupTeam>,
}

/// mirror of: `kairos_client::types_work::StreamStandupStop`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Stop {
    initiative: WorkItem,
    teams: Vec<StandupTeam>,
    tasks_completed: i64,
    tasks_total: i64,
    tasks: Vec<StopTask>,
}

/// mirror of: `kairos_client::types_work::StreamStandupInitiative`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Preparing {
    initiative: WorkItem,
    teams: Vec<StandupTeam>,
}

/// mirror of: `kairos_client::types_work::StreamStandup`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct StreamStandup {
    stream: Stream,
    stops: Vec<Stop>,
    preparing: Vec<Preparing>,
}

/// The stand-up page of a stream. Pure, host-tested.
pub(super) fn standup_href(stream: &str) -> String {
    format!("/streams/{}/standup", encode_component(stream))
}

/// The URL of a stop. Pure, host-tested.
fn stop_href(stream: &str, stop: &Stop) -> String {
    format!(
        "{}?initiative={}",
        standup_href(stream),
        encode_component(&stop.initiative.short_code)
    )
}

/// The stops in the order of `kept` (the short codes of the read before),
/// then the new ones in the order of the server. Pure, host-tested.
fn keep_order(kept: &[String], mut stops: Vec<Stop>) -> Vec<Stop> {
    // The sort is stable: the new stops keep the order of the server.
    stops.sort_by_key(|stop| {
        kept.iter()
            .position(|code| *code == stop.initiative.short_code)
            .unwrap_or(usize::MAX)
    });
    stops
}

/// The position of the stop that the URL names, and whether it names an
/// initiative that is not in the round. Pure, host-tested.
fn position(stops: &[Stop], code: Option<&str>) -> (usize, bool) {
    let Some(code) = code else {
        return (0, false);
    };
    match stops
        .iter()
        .position(|stop| stop.initiative.short_code == code)
    {
        Some(at) => (at, false),
        None => (0, true),
    }
}

/// Who owns the initiative, in words. Pure, host-tested.
fn owner_line(initiative: &WorkItem) -> String {
    match &initiative.owner {
        Some(owner) => format!("Owner: {}", owner.display_name),
        None => "This initiative has no owner.".to_string(),
    }
}

/// The Active tasks, then the Blocked tasks, each in the order of the
/// answer (as a stop of the stand-up of a team). Pure, host-tested.
fn active_then_blocked(mut tasks: Vec<StopTask>) -> Vec<StopTask> {
    tasks.sort_by_key(|t| t.task.state == "blocked");
    tasks
}

fn slugs(teams: Vec<StandupTeam>) -> Vec<String> {
    teams.into_iter().map(|team| team.slug).collect()
}

/// One stop: the initiative, its owner, its teams and its completed tasks,
/// then its Active and Blocked tasks.
#[component]
fn InitiativeStop(stop: Stop) -> impl IntoView {
    let Stop {
        initiative,
        teams,
        tasks_completed,
        tasks_total,
        tasks,
    } = stop;
    let owner = owner_line(&initiative);
    let code = initiative.short_code.clone();
    let tasks = active_then_blocked(tasks);
    view! {
        <div class="kairos-stop" data-testid="stream-stop" data-code=code>
            <Stack gap="md">
                <WorkCard item=initiative teams=slugs(teams) mark_blocked=true/>
                <Group gap="md" wrap=true>
                    <span data-testid="stream-stop-owner"><Text size="sm">{owner}</Text></span>
                    <span data-testid="stream-stop-completed">
                        <Text dimmed=true size="sm">
                            {format!("Completed tasks: {tasks_completed} of {tasks_total}")}
                        </Text>
                    </span>
                </Group>
                {tasks.is_empty().then(|| view! {
                    <span data-testid="stream-stop-no-tasks">
                        <Text dimmed=true size="sm">"This initiative has no Active or Blocked task."</Text>
                    </span>
                })}
                <section data-testid="stream-stop-tasks">
                    <Stack gap="xs">
                        {tasks.into_iter().map(|StopTask { task, team }| {
                            let teams = team.map(|team| team.slug).into_iter().collect::<Vec<_>>();
                            view! { <WorkCard item=task teams mark_blocked=true/> }
                        }).collect_view()}
                    </Stack>
                </section>
            </Stack>
        </div>
    }
}

/// The column of the initiatives that are not Active yet. The card names
/// the state (the column of the board), the owner and the teams.
#[component]
fn PreparingColumn(items: Vec<Preparing>) -> impl IntoView {
    let count = items.len().to_string();
    view! {
        <section data-testid="stream-preparing">
            <Stack gap="xs">
                <Group gap="xs">
                    <Text bright=true bold=true size="sm">"In preparation"</Text>
                    <Text dimmed=true size="xs">{count}</Text>
                </Group>
                {items.is_empty().then(|| view! {
                    <Text dimmed=true size="sm">"No initiative is in preparation."</Text>
                })}
                {items.into_iter().map(|Preparing { initiative, teams }| {
                    let state = initiative.column_name.clone();
                    let attr = state.clone();
                    let owner = owner_line(&initiative);
                    view! {
                        <div data-testid="stream-preparing-item" data-column=attr>
                            <Stack gap="xs">
                                <Group gap="xs" wrap=true>
                                    <Pill color=token::ICE>{state}</Pill>
                                    <Text dimmed=true size="xs">{owner}</Text>
                                </Group>
                                <WorkCard item=initiative teams=slugs(teams)/>
                            </Stack>
                        </div>
                    }
                }).collect_view()}
            </Stack>
        </section>
    }
}

/// `/streams/:slug/standup`: the stand-up of a delivery stream.
#[component]
pub fn StreamStandupPage() -> impl IntoView {
    let auth = use_auth();
    let params = use_params_map();
    let query = use_query_map();
    let slug = Memo::new(move |_| params.read().get("slug").unwrap_or_default());
    let reload = RwSignal::new(0u32);
    // The order of the round: the stream it is for, and the short codes.
    let order: StoredValue<(String, Vec<String>)> = StoredValue::new(Default::default());

    let standup = LocalResource::new(move || {
        auth.track_session();
        reload.get();
        let slug = slug.get();
        async move {
            crate::api::get_json::<StreamStandup>(
                auth,
                &format!("/api/delivery-streams/{}/standup", encode_component(&slug)),
            )
            .await
            .map(|mut read| {
                // The person can leave the page during the read: the order
                // is then gone, and a plain `with_value` panics.
                let kept = order
                    .try_with_value(|(of, codes)| {
                        if *of == read.stream.slug {
                            codes.clone()
                        } else {
                            Vec::new()
                        }
                    })
                    .unwrap_or_default();
                read.stops = keep_order(&kept, read.stops);
                let codes = read
                    .stops
                    .iter()
                    .map(|stop| stop.initiative.short_code.clone())
                    .collect();
                order.try_set_value((read.stream.slug.clone(), codes));
                read
            })
        }
    });

    // Live: each item event of the organization, and each reconnect, reads
    // the round again, through a debounce (as the stand-up of a team).
    let debounce = StoredValue::new(Debounce::default());
    let guard = super::boards::live::subscribe_all_events(auth, move |_| {
        if debounce.try_update_value(Debounce::arm).unwrap_or(false) {
            set_timeout(
                move || {
                    debounce.try_update_value(Debounce::fire);
                    reload.try_update(|n| *n += 1);
                },
                std::time::Duration::from_millis(DEBOUNCE_MS),
            );
        }
    });
    let live_guard: StoredValue<Option<super::boards::live::LiveBoardGuard>, LocalStorage> =
        StoredValue::new_local(Some(guard));
    on_cleanup(move || live_guard.set_value(None));

    view! {
        {move || match standup.get() {
            None => view! { <Loading/> }.into_any(),
            Some(Err(error)) => view! {
                <ErrorState error on_retry=Callback::new(move |_| reload.update(|n| *n += 1))/>
            }.into_any(),
            Some(Ok(StreamStandup { stream, stops, preparing })) => {
                let title = format!("Stand-up: {}", stream.name);
                let header = view! {
                    <PageHeader title=title
                        sub="One Active initiative at a time, with its Active and Blocked tasks."/>
                };
                if stops.is_empty() && preparing.is_empty() {
                    return view! {
                        {header}
                        <span data-testid="stream-standup-empty">
                            <Text dimmed=true size="sm">
                                "This stream has no initiative in preparation or Active."
                            </Text>
                        </span>
                    }.into_any();
                }
                let asked = query.read().get("initiative");
                let (at, unknown) = position(&stops, asked.as_deref());
                let unknown = unknown.then_some(asked).flatten();
                let href = |index: usize| stops.get(index).map(|s| stop_href(&stream.slug, s));
                let previous = at.checked_sub(1).and_then(&href);
                let next = href(at + 1);
                let place = format!("{} of {}", at + 1, stops.len());
                let round = stops.clone().into_iter().enumerate().map(|(index, stop)| {
                    let current = index == at;
                    let color = if current { token::OK } else { token::MUTED };
                    let link = stop_href(&stream.slug, &stop);
                    view! {
                        <a href=link data-testid="standup-stop"
                            data-current=current.to_string() title=stop.initiative.title
                            aria-current=current.then_some("step")>
                            <Pill color=color>{stop.initiative.short_code}</Pill>
                        </a>
                    }
                }).collect_view();
                let stop = stops.get(at).cloned();
                view! {
                    {header}
                    <div class="kairos-stream-standup" data-testid="stream-standup">
                        <Stack gap="md">
                            {unknown.map(|code| view! {
                                <div data-testid="standup-unknown-initiative">
                                    <Alert title="No such initiative in this stand-up" color=token::GOLD>
                                        {format!("The link names {code:?}, which is not an Active \
                                                  initiative of this stream. The stand-up starts at \
                                                  the first initiative.")}
                                    </Alert>
                                </div>
                            })}
                            {match stop {
                                Some(stop) => view! {
                                    <nav data-testid="standup-round">
                                        <Group gap="xs" wrap=true>{round}</Group>
                                    </nav>
                                    <Group justify="between" wrap=true>
                                        <Text dimmed=true size="xs">{place}</Text>
                                        <Group gap="xs">
                                            <StepButton href=previous variant="default" label="Previous"/>
                                            <StepButton href=next variant="filled" label="Next"/>
                                        </Group>
                                    </Group>
                                    <InitiativeStop stop/>
                                }.into_any(),
                                None => view! {
                                    <Text dimmed=true size="sm">"This stream has no Active initiative."</Text>
                                }.into_any(),
                            }}
                        </Stack>
                        <PreparingColumn items=preparing/>
                    </div>
                }.into_any()
            }
        }}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(code: &str, state: &str, owner: Option<&str>) -> serde_json::Value {
        serde_json::json!({
            "id": "i", "short_code": code, "title": code, "entity_type": "initiative",
            "state": state, "reasons": [],
            "board": {"id": "b", "slug": "initiatives", "name": "Initiatives"},
            "column_id": "c", "column_name": "Active", "blockers": [],
            "owner": owner.map(|name| serde_json::json!({
                "user_id": "u", "display_name": name, "since": "2026-12-29T00:00:00Z"
            })),
        })
    }

    fn stop(code: &str) -> Stop {
        serde_json::from_value(serde_json::json!({
            "initiative": item(code, "active", None),
            "teams": [{"id": "t", "slug": "web", "name": "Web"}],
            "tasks_completed": 1, "tasks_total": 3,
            "tasks": [
                {"task": item("T-1", "blocked", None)},
                {"task": item("T-2", "active", None),
                 "team": {"id": "t", "slug": "web", "name": "Web"}},
            ],
        }))
        .expect("a stop")
    }

    fn codes(stops: &[Stop]) -> Vec<&str> {
        stops
            .iter()
            .map(|s| s.initiative.short_code.as_str())
            .collect()
    }

    #[test]
    fn a_change_during_the_stand_up_does_not_move_a_stop() {
        let fresh = vec![stop("I-4"), stop("I-3"), stop("I-1"), stop("I-5")];
        assert_eq!(
            codes(&keep_order(&[], fresh.clone())),
            vec!["I-4", "I-3", "I-1", "I-5"],
            "the first read: the order of the server"
        );
        // I-2 left the round; I-4 and I-5 are new.
        let kept = ["I-1", "I-2", "I-3"].map(String::from);
        assert_eq!(
            codes(&keep_order(&kept, fresh)),
            vec!["I-1", "I-3", "I-4", "I-5"]
        );
    }

    #[test]
    fn the_link_names_the_stop() {
        let stops = [stop("I-1"), stop("I-2")];
        assert_eq!(standup_href("portal"), "/streams/portal/standup");
        assert_eq!(
            stop_href("portal", &stops[1]),
            "/streams/portal/standup?initiative=I-2"
        );
        assert_eq!(position(&stops, None), (0, false));
        assert_eq!(position(&stops, Some("I-2")), (1, false));
        assert_eq!(position(&stops, Some("I-9")), (0, true));
    }

    #[test]
    fn a_stop_says_who_owns_it_and_puts_the_active_tasks_first() {
        let owned: WorkItem =
            serde_json::from_value(item("I-1", "active", Some("Robin"))).expect("an item");
        assert_eq!(owner_line(&owned), "Owner: Robin");
        let stop = stop("I-1");
        assert_eq!(
            owner_line(&stop.initiative),
            "This initiative has no owner."
        );
        let tasks = active_then_blocked(stop.tasks);
        let order: Vec<&str> = tasks.iter().map(|t| t.task.short_code.as_str()).collect();
        assert_eq!(order, vec!["T-2", "T-1"]);
    }
}
