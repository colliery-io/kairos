//! The AdHoc stand-up (KAIROS-T-0764, COLLIERY-I-0674, KAIROS-A-0084): a
//! saved, named group of people, and its round.
//!
//! - [`StandupsPage`] at `/standups` (KAIROS-T-0839) starts a stand-up:
//!   the teams of the person, the delivery streams that have one of these
//!   teams (KAIROS-T-0914), each group (`GET /api/standup-groups`), and a
//!   dialog that makes a group.
//! - [`StandupGroupPage`] at `/standup-groups/:id` is the same view as the
//!   stand-up of a team (`standup.rs`), with no Unclaimed stop. Each stop
//!   shows the work of one person by ownership on each board
//!   (`GET /api/standup-groups/{id}/people/{user_id}`). The URL holds the
//!   stop: `?person=<user name>`. "Edit group" (or `?edit=1`) shows the
//!   edit of the group: its name and its people. Only the creator gets
//!   the Delete button.

use aurora_dark::components::{
    Alert, Button, Combobox, Empty, ErrorState, Group, Loading, Menu, MenuItem, PageHeader, Panel,
    Pill, Stack, Text, TextInput,
};
use aurora_dark::frame::{ConfirmDialog, Modal};
use aurora_dark::tokens::token;
use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map, use_query_map};
use serde::{Deserialize, Serialize};

use super::admin::{MutationNotice, MutationOutcome};
use super::for_me::{DEBOUNCE_MS, Debounce, MyWork, StopWork};
use super::standup::{StepButton, new_seed, shuffled};
use crate::api::encode_component;
use crate::auth::use_auth;

/// The longest name of a group, as the server checks it.
const NAME_MAX: usize = 100;

const GROUPS: &str = "/api/standup-groups";

/// mirror of: `kairos_client::types_work::StandupGroupPerson`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct GroupPerson {
    pub user_id: String,
    pub user_name: String,
    pub display_name: String,
}

/// mirror of: `kairos_client::types_work::StandupGroup` (partial).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct StandupGroup {
    pub id: String,
    pub name: String,
    pub created_by: GroupPerson,
    pub can_delete: bool,
    pub people: Vec<GroupPerson>,
}

/// mirror of: `kairos_client::types_work::StandupGroupList`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct StandupGroupList {
    pub items: Vec<StandupGroup>,
}

/// mirror of: `kairos_client::types_org::OrgMember` (partial).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Member {
    pub user_id: String,
    pub display_name: String,
}

/// mirror of: `kairos_client::types_work::CreateStandupGroupRequest`.
#[derive(Clone, Debug, PartialEq, Serialize)]
struct CreateGroup {
    name: String,
    people: Vec<String>,
}

/// mirror of: `kairos_client::types_work::UpdateStandupGroupRequest`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
struct UpdateGroup {
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    people: Option<Vec<String>>,
}

/// The page of a group. Pure, host-tested.
pub(crate) fn group_href(id: &str) -> String {
    format!("/standup-groups/{}", encode_component(id))
}

/// The URL of the stop of a person, or of the page when there is no
/// person. Pure, host-tested.
fn stop_href(id: &str, person: Option<&GroupPerson>) -> String {
    match person {
        Some(p) => format!(
            "{}?person={}",
            group_href(id),
            encode_component(&p.user_name)
        ),
        None => group_href(id),
    }
}

/// The position in `order` of the person that the query names, and
/// whether it names a person who is not in the group. An absent or unknown
/// person is the first stop. Pure, host-tested.
fn position(order: &[usize], people: &[GroupPerson], person: Option<&str>) -> (usize, bool) {
    let Some(name) = person else {
        return (0, false);
    };
    match order
        .iter()
        .position(|&i| people.get(i).is_some_and(|p| p.user_name == name))
    {
        Some(at) => (at, false),
        None => (0, true),
    }
}

/// What is wrong with a name, or `None`. Pure, host-tested.
fn name_problem(name: &str) -> Option<String> {
    let count = name.trim().chars().count();
    if count == 0 {
        Some("Type a name for the group.".to_string())
    } else if count > NAME_MAX {
        Some(format!("The name has more than {NAME_MAX} characters."))
    } else {
        None
    }
}

/// The members who are not in the group, by display name, as
/// `(user id, display name)`. Pure, host-tested.
fn addable(members: &[Member], people: &[GroupPerson]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = members
        .iter()
        .filter(|m| !people.iter().any(|p| p.user_id == m.user_id))
        .map(|m| (m.user_id.clone(), m.display_name.clone()))
        .collect();
    out.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
    out
}

/// The user ids of the people after a person is added (`add`) or removed
/// (`remove`). Pure, host-tested.
fn people_after(people: &[GroupPerson], add: Option<&str>, remove: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = people
        .iter()
        .map(|p| p.user_id.clone())
        .filter(|id| Some(id.as_str()) != remove)
        .collect();
    if let Some(add) = add.filter(|a| !a.is_empty() && !out.iter().any(|id| id == a)) {
        out.push(add.to_string());
    }
    out
}

/// The line under a group in the list. Pure, host-tested.
fn group_caption(group: &StandupGroup) -> String {
    match group.people.len() {
        1 => "1 person".to_string(),
        n => format!("{n} people"),
    }
}

/// The path of the Stand-ups page.
pub(crate) const STANDUPS: &str = "/standups";

/// The edit of a group, on its page. Pure, host-tested.
fn edit_href(id: &str) -> String {
    format!("{}?edit=1", group_href(id))
}

/// The initials of the people of a group, at most `max`, and the count of
/// the others. Pure, host-tested.
fn people_initials(people: &[GroupPerson], max: usize) -> (Vec<String>, usize) {
    let shown = people
        .iter()
        .take(max)
        .map(|person| super::card::initials(&person.display_name))
        .collect();
    (shown, people.len().saturating_sub(max))
}

/// `/standups` (KAIROS-T-0839, KAIROS-A-0093): the one place that starts a
/// stand-up. The stand-up of each team of the person, then each saved
/// group. "New group" asks for a name; the page of the group adds its
/// people. Edit and Delete of a group are in the menu of its row; only its
/// creator gets Delete, and the page asks first.
#[component]
pub fn StandupsPage() -> impl IntoView {
    let auth = use_auth();
    let navigate = StoredValue::new(use_navigate());
    let whoami = crate::app::use_whoami();
    let reload = RwSignal::new(0u32);
    let groups = LocalResource::new(move || {
        auth.track_session();
        reload.get();
        async move { crate::api::get_json::<StandupGroupList>(auth, GROUPS).await }
    });
    let reload_streams = RwSignal::new(0u32);
    let streams = LocalResource::new(move || {
        auth.track_session();
        reload_streams.get();
        let me = whoami.get();
        async move {
            let teams: Vec<String> = match me? {
                Ok(me) => me.teams.into_iter().map(|team| team.id).collect(),
                Err(error) => return Some(Err(error)),
            };
            if teams.is_empty() {
                return Some(Ok(Vec::new()));
            }
            Some(super::teams::load_streams(auth, &teams).await)
        }
    });

    // New group: a dialog with the name.
    let create_open = RwSignal::new(false);
    let name = RwSignal::new(String::new());
    let problem = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let outcome: RwSignal<MutationOutcome> = RwSignal::new(None);
    let on_create = Callback::new(move |_| {
        if busy.get_untracked() {
            return;
        }
        let typed = name.get_untracked();
        if let Some(text) = name_problem(&typed) {
            problem.set(text);
            return;
        }
        problem.set(String::new());
        busy.set(true);
        let body = CreateGroup {
            name: typed.trim().to_string(),
            people: Vec::new(),
        };
        leptos::task::spawn_local(async move {
            let result = crate::api::post_json::<_, StandupGroup>(auth, GROUPS, &body).await;
            busy.set(false);
            match result {
                Ok(group) => {
                    name.set(String::new());
                    outcome.set(None);
                    create_open.set(false);
                    // The page of the group opens on its edit: add the people.
                    let href = edit_href(&group.id);
                    navigate.with_value(|go| go(&href, Default::default()));
                }
                Err(error) => outcome.set(Some(Err(error))),
            }
        });
    });

    // Delete: the page asks first.
    let deleting: RwSignal<Option<(String, String)>> = RwSignal::new(None);
    let delete_open = RwSignal::new(false);
    let delete_busy = RwSignal::new(false);
    let on_delete = Callback::new(move |_| {
        let Some((id, _)) = deleting.get_untracked() else {
            return;
        };
        if delete_busy.get_untracked() {
            return;
        }
        delete_busy.set(true);
        let path = format!("{GROUPS}/{}", encode_component(&id));
        leptos::task::spawn_local(async move {
            let result = crate::api::delete_json::<StandupGroup>(auth, &path).await;
            delete_busy.set(false);
            delete_open.set(false);
            match result {
                Ok(_) => {
                    outcome.set(Some(Ok("Kairos deleted the group.".to_string())));
                    reload.update(|n| *n += 1);
                }
                Err(error) => outcome.set(Some(Err(error))),
            }
        });
    });

    let header_right: Children = Box::new(move || {
        view! {
            <span data-testid="standup-new-group">
                <Button size="xs" on_click=Callback::new(move |_| create_open.set(true))>
                    "New group"
                </Button>
            </span>
        }
        .into_any()
    });

    view! {
            <PageHeader title="Stand-ups" sub="Start the stand-up of a team, of a delivery stream or of a saved group."
                right=header_right/>
            <div data-testid="standups">
                <Stack gap="md">
                    <MutationNotice outcome/>
                    <section data-testid="standups-teams">
                        <Stack gap="xs">
                            <Text bright=true bold=true size="sm">"My teams"</Text>
                            {move || {
                                let teams = whoami
                                    .get()
                                    .and_then(Result::ok)
                                    .map(|me| me.teams)
                                    .unwrap_or_default();
                                if teams.is_empty() {
                                    view! {
                                        <Text dimmed=true size="sm">"You are in no team."</Text>
                                    }.into_any()
                                } else {
                                    teams.into_iter().map(|team| view! {
                                        <div class="kairos-standups__row" data-testid="standups-team"
                                            data-team=team.slug.clone()>
                                            <Text bright=true size="sm">{team.name.clone()}</Text>
                                            <Button variant="default" size="xs"
                                                href=super::standup::standup_href(&team.slug)>
                                                "Start"
                                            </Button>
                                        </div>
                                    }).collect_view().into_any()
                                }
                            }}
                        </Stack>
                    </section>
                    <section data-testid="standups-streams">
                        <Stack gap="xs">
                            <Text bright=true bold=true size="sm">"My streams"</Text>
                            {move || match streams.get().flatten() {
                                None => view! { <Loading/> }.into_any(),
                                Some(Err(error)) => view! {
                                    <ErrorState error
                                        on_retry=Callback::new(move |_| reload_streams.update(|n| *n += 1))/>
                                }.into_any(),
                                Some(Ok(list)) if list.is_empty() => view! {
                                    <Text dimmed=true size="sm">
                                        "None of your teams is in a delivery stream."
                                    </Text>
                                }.into_any(),
                                Some(Ok(list)) => list.into_iter().map(|stream| view! {
                                    <div class="kairos-standups__row" data-testid="standups-stream"
                                        data-stream=stream.slug.clone()>
                                        <Text bright=true size="sm">{stream.name.clone()}</Text>
                                        <Button variant="default" size="xs"
                                            href=super::stream_standup::standup_href(&stream.slug)>
                                            "Start"
                                        </Button>
                                    </div>
                                }).collect_view().into_any(),
                            }}
                        </Stack>
                    </section>
                    <section data-testid="standup-groups">
                        <Stack gap="xs">
                            <Text bright=true bold=true size="sm">"Groups"</Text>
                            {move || match groups.get() {
                                None => view! { <Loading/> }.into_any(),
                                Some(Err(error)) => view! {
                                    <ErrorState error
                                        on_retry=Callback::new(move |_| reload.update(|n| *n += 1))/>
                                }.into_any(),
                                Some(Ok(list)) if list.items.is_empty() => view! {
                                    <span data-testid="standup-groups-empty">
                                        <Text dimmed=true size="sm">
                                            "There are no groups. A group is a saved set of people from any team."
                                        </Text>
                                    </span>
                                }.into_any(),
                                Some(Ok(list)) => list.items.into_iter().map(|group| {
                                    let caption = group_caption(&group);
                                    let (shown, more) = people_initials(&group.people, 6);
                                    let start = group_href(&group.id);
                                    let edit = edit_href(&group.id);
                                    let can_delete = group.can_delete;
                                    let id = StoredValue::new(group.id.clone());
                                    let group_name = StoredValue::new(group.name.clone());
                                    view! {
                                        <div class="kairos-standups__row" data-testid="standup-group-row"
                                            data-group=group_name.get_value()>
                                            <Group gap="sm" wrap=true>
                                                <Text bright=true size="sm">{group_name.get_value()}</Text>
                                                <Text dimmed=true size="xs">{caption}</Text>
                                                <span class="kairos-standups__people">
                                                    {shown.into_iter().map(|initials| view! {
                                                        <span class="kairos-card__who">{initials}</span>
                                                    }).collect_view()}
                                                    {(more > 0).then(|| view! {
                                                        <Text dimmed=true size="xs">{format!("+{more}")}</Text>
                                                    })}
                                                </span>
                                            </Group>
                                            <Group gap="xs">
                                                <span data-testid="standup-group-link">
                                                    <Button variant="default" size="xs" href=start.clone()>"Start"</Button>
                                                </span>
                                                <span data-testid="standup-group-menu">
                                                    <Menu label="More" align="end">
                                                        <MenuItem href=edit.clone()>"Edit"</MenuItem>
                                                        {can_delete.then(|| {
    view! {
                                                                <MenuItem danger=true on_click=Callback::new(move |_| {
                                                                    deleting.set(Some((id.get_value(), group_name.get_value())));
                                                                    delete_open.set(true);
                                                                })>
                                                                    "Delete"
                                                                </MenuItem>
                                                            }
                                                        })}
                                                    </Menu>
                                                </span>
                                            </Group>
                                        </div>
                                    }
                                }).collect_view().into_any(),
                            }}
                        </Stack>
                    </section>
                </Stack>
            </div>
            <Modal
                open=create_open
                title="New group"
                locked=busy
                on_close=Callback::new(move |_| create_open.set(false))
                footer=std::sync::Arc::new(move || view! {
                    <Button variant="default" on_click=Callback::new(move |_| create_open.set(false))>
                        "Cancel"
                    </Button>
                    <Button on_click=on_create loading=busy loading_label="Making…">"Make group"</Button>
                }.into_any())
            >
                <Stack gap="sm">
                    <TextInput label="Name of the group" value=name placeholder="Release crew"
                        error=problem/>
                    <Text dimmed=true size="xs">
                        "The page of the group opens next. Add its people there."
                    </Text>
                </Stack>
            </Modal>
            <ConfirmDialog
                open=delete_open
                title=Signal::derive(move || {
                    deleting
                        .get()
                        .map(|(_, name)| format!("Delete the group {name}?"))
                        .unwrap_or_default()
                })
                message="The people and their work do not change. Kairos cannot restore the group."
                confirm_label="Delete"
                busy=delete_busy
                on_confirm=on_delete
            />
        }
}

/// The stop of one person of the group (KAIROS-T-0838): their Active and
/// Blocked work on every board.
#[component]
fn PersonStop(group: String, person: GroupPerson, reload: RwSignal<u32>) -> impl IntoView {
    let auth = use_auth();
    let name = StoredValue::new(person.display_name.clone());
    let path = format!(
        "{GROUPS}/{}/people/{}",
        encode_component(&group),
        encode_component(&person.user_id)
    );
    let work = LocalResource::new(move || {
        auth.track_session();
        reload.get();
        let path = path.clone();
        async move { crate::api::get_json::<MyWork>(auth, &path).await }
    });
    view! {
        <div data-testid="standup-person" data-person=person.user_name>
            {move || match work.get() {
                None => view! { <Loading/> }.into_any(),
                Some(Err(error)) => view! {
                    <ErrorState error on_retry=Callback::new(move |_| reload.update(|n| *n += 1))/>
                }.into_any(),
                Some(Ok(work)) => view! {
                    <StopWork initiatives=work.initiatives tasks=work.tasks
                        about=Some(name.get_value())/>
                }.into_any(),
            }}
        </div>
    }
}

/// The edit of a group: its name, its people, and the delete for the
/// creator.
#[component]
fn EditGroup(group: StandupGroup, reload_group: RwSignal<u32>) -> impl IntoView {
    let auth = use_auth();
    let navigate = StoredValue::new(use_navigate());
    let id = StoredValue::new(group.id.clone());
    let people = StoredValue::new(group.people.clone());
    let name = RwSignal::new(group.name.clone());
    let problem = RwSignal::new(String::new());
    let picked = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let outcome: RwSignal<MutationOutcome> = RwSignal::new(None);
    let members = LocalResource::new(move || {
        auth.track_session();
        async move { crate::api::get_all::<Member>(auth, "/api/members").await }
    });
    let options = Signal::derive(move || match members.get() {
        Some(Ok(all)) => people.with_value(|p| addable(&all, p)),
        _ => Vec::new(),
    });
    let save = move |body: UpdateGroup, done: &'static str| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        let path = format!("{GROUPS}/{}", encode_component(&id.get_value()));
        leptos::task::spawn_local(async move {
            let result = crate::api::patch_json::<_, StandupGroup>(auth, &path, &body).await;
            busy.set(false);
            match result {
                Ok(_) => {
                    outcome.set(Some(Ok(done.to_string())));
                    picked.set(String::new());
                    reload_group.update(|n| *n += 1);
                }
                Err(error) => outcome.set(Some(Err(error))),
            }
        });
    };
    let on_rename = move |_| {
        let typed = name.get_untracked();
        if let Some(text) = name_problem(&typed) {
            problem.set(text);
            return;
        }
        problem.set(String::new());
        save(
            UpdateGroup {
                name: Some(typed.trim().to_string()),
                people: None,
            },
            "The name is changed.",
        );
    };
    let on_add = move |_| {
        let add = picked.get_untracked();
        if add.is_empty() {
            return;
        }
        let after = people.with_value(|p| people_after(p, Some(&add), None));
        save(
            UpdateGroup {
                name: None,
                people: Some(after),
            },
            "The person is in the group.",
        );
    };
    let on_delete = move |_| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        let path = format!("{GROUPS}/{}", encode_component(&id.get_value()));
        leptos::task::spawn_local(async move {
            let result = crate::api::delete_json::<StandupGroup>(auth, &path).await;
            busy.set(false);
            match result {
                Ok(_) => navigate.with_value(|go| go(STANDUPS, Default::default())),
                Err(error) => outcome.set(Some(Err(error))),
            }
        });
    };
    let can_delete = group.can_delete;
    let creator = group.created_by.display_name.clone();
    view! {
        <div data-testid="standup-group-edit">
            <Panel title="Edit the group">
                <Stack gap="sm">
                    <Text size="sm" dimmed=true>
                        {format!("Each member can change the name and the people. Only \
                                  {creator} can delete the group.")}
                    </Text>
                    <MutationNotice outcome/>
                    <Group align="end" gap="sm" wrap=true>
                        <TextInput label="Name" value=name error=problem/>
                        <Button variant="default" on_click=Callback::new(on_rename)
                            loading=busy>"Rename"</Button>
                    </Group>
                    <Group gap="xs" wrap=true>
                        {people.get_value().into_iter().map(|person| {
                            let remove = person.user_id.clone();
                            let on_remove = move |_| {
                                let after = people
                                    .with_value(|p| people_after(p, None, Some(&remove)));
                                save(
                                    UpdateGroup { name: None, people: Some(after) },
                                    "The person left the group.",
                                );
                            };
                            view! {
                                <span data-testid="standup-group-person">
                                    <Group gap="xs">
                                        <Pill color=token::MUTED>{person.display_name}</Pill>
                                        <Button variant="subtle" size="xs"
                                            on_click=Callback::new(on_remove)>"Remove"</Button>
                                    </Group>
                                </span>
                            }
                        }).collect_view()}
                    </Group>
                    <Group align="end" gap="sm" wrap=true>
                        <Combobox label="Add a person" options=options value=picked
                            placeholder="Type a name"/>
                        <Button variant="default" on_click=Callback::new(on_add)
                            loading=busy>"Add"</Button>
                    </Group>
                    {can_delete.then(|| view! {
                        <Group justify="end">
                            <Button variant="default" size="xs" bad=true
                                on_click=Callback::new(on_delete) loading=busy>
                                "Delete the group"
                            </Button>
                        </Group>
                    })}
                </Stack>
            </Panel>
        </div>
    }
}

/// `/standup-groups/:id`: the round of a group.
#[component]
pub fn StandupGroupPage() -> impl IntoView {
    let auth = use_auth();
    let params = use_params_map();
    let query = use_query_map();
    let navigate = StoredValue::new(use_navigate());
    let id = Memo::new(move |_| params.read().get("id").unwrap_or_default());
    let reload = RwSignal::new(0u32);
    let reload_group = RwSignal::new(0u32);
    let seed = RwSignal::new(new_seed());
    // KAIROS-T-0839: the edit of the group shows after "Edit group", or
    // with `?edit=1` (a new group, and Edit of the Stand-ups page).
    let editing = RwSignal::new(query.read_untracked().get("edit").as_deref() == Some("1"));

    let group = LocalResource::new(move || {
        auth.track_session();
        reload_group.get();
        let id = id.get();
        async move {
            crate::api::get_json::<StandupGroup>(
                auth,
                &format!("{GROUPS}/{}", encode_component(&id)),
            )
            .await
        }
    });

    // Live: each item event of the organization reads the stop again,
    // through a debounce (as the stand-up of a team).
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
        {move || match group.get() {
            None => view! { <Loading/> }.into_any(),
            Some(Err(error)) => view! {
                <ErrorState error on_retry=Callback::new(move |_| reload_group.update(|n| *n += 1))/>
            }.into_any(),
            Some(Ok(group)) => {
                let people = group.people.clone();
                let order = shuffled(people.len(), seed.get());
                let (at, unknown) = {
                    let q = query.read();
                    let asked = q.get("person");
                    let (at, unknown) = position(&order, &people, asked.as_deref());
                    (at, unknown.then_some(asked).flatten())
                };
                let gid = group.id.clone();
                let person_at = |i: usize| order.get(i).and_then(|&p| people.get(p));
                let current = person_at(at).cloned();
                let previous = at
                    .checked_sub(1)
                    .and_then(person_at)
                    .map(|p| stop_href(&gid, Some(p)));
                let next = person_at(at + 1).map(|p| stop_href(&gid, Some(p)));
                let title = format!("Stand-up: {}", group.name);
                let place = if order.is_empty() {
                    String::new()
                } else {
                    format!("{} of {}", at + 1, order.len())
                };
                let reshuffle = {
                    let people = people.clone();
                    let gid = gid.clone();
                    Callback::new(move |_| {
                        let fresh = new_seed();
                        seed.set(fresh);
                        let first = shuffled(people.len(), fresh)
                            .first()
                            .and_then(|&i| people.get(i).cloned());
                        let href = stop_href(&gid, first.as_ref());
                        navigate.with_value(|go| go(&href, Default::default()));
                    })
                };
                let round = order.iter().enumerate().map(|(index, &i)| {
                    let person = people.get(i).cloned();
                    let href = stop_href(&gid, person.as_ref());
                    let label = person.map(|p| p.display_name).unwrap_or_default();
                    let is_current = index == at;
                    let color = if is_current { token::OK } else { token::MUTED };
                    view! {
                        <a href=href data-testid="standup-stop"
                            data-current=is_current.to_string()
                            aria-current=is_current.then_some("step")>
                            <Pill color=color>{label}</Pill>
                        </a>
                    }
                }).collect_view();
                let heading = current.as_ref().map(|p| p.display_name.clone()).unwrap_or_default();
                let stop_view = match current {
                    Some(person) => view! {
                        <PersonStop group=gid.clone() person reload/>
                    }.into_any(),
                    None => view! {
                        <div data-testid="standup-group-no-people">
                            <Empty message="No people in this group"
                                hint="Choose Edit group, then add a person. Each person gets a turn."/>
                        </div>
                    }.into_any(),
                };
                view! {
                    <PageHeader title=title sub="One person at a time: what each one has in Active."/>
                    <div data-testid="standup-group">
                        <Stack gap="md">
                            {unknown.map(|name| view! {
                                <div data-testid="standup-unknown-person">
                                    <Alert title="No such person in this group" color=token::GOLD>
                                        {format!("The link names {name:?}, who is not in this \
                                                  group. The stand-up starts at the first person.")}
                                    </Alert>
                                </div>
                            })}
                            <nav data-testid="standup-round">
                                <Group gap="xs" wrap=true>{round}</Group>
                            </nav>
                            <Group justify="between" wrap=true>
                                <Group gap="xs">
                                    <span data-testid="standup-current">
                                        <Text bright=true bold=true>{heading}</Text>
                                    </span>
                                    <Text dimmed=true size="xs">{place}</Text>
                                </Group>
                                <Group gap="xs">
                                    <StepButton href=previous variant="default" label="Previous"/>
                                    <StepButton href=next variant="filled" label="Next"/>
                                    <Button variant="subtle" size="xs" on_click=reshuffle>
                                        "Reshuffle"
                                    </Button>
                                    <span data-testid="standup-group-edit-open">
                                        <Button variant="subtle" size="xs"
                                            on_click=Callback::new(move |_| editing.update(|on| *on = !*on))>
                                            {move || if editing.get() { "Close edit" } else { "Edit group" }}
                                        </Button>
                                    </span>
                                </Group>
                            </Group>
                            {stop_view}
                            {move || {
                                let group = group.clone();
                                editing.get().then(|| view! { <EditGroup group reload_group/> })
                            }}
                        </Stack>
                    </div>
                }.into_any()
            }
        }}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(name: &str) -> GroupPerson {
        GroupPerson {
            user_id: format!("id-{name}"),
            user_name: name.to_string(),
            display_name: name.to_uppercase(),
        }
    }

    #[test]
    fn the_edit_of_a_group_is_its_page_with_the_edit_open() {
        assert_eq!(edit_href("g-1"), "/standup-groups/g-1?edit=1");
    }

    #[test]
    fn a_row_shows_some_initials_and_counts_the_others() {
        let people = [person("robin lee"), person("sam"), person("jamie fox")];
        let (shown, more) = people_initials(&people, 2);
        assert_eq!(shown, vec!["RL".to_string(), "SA".to_string()]);
        assert_eq!(more, 1);
        let (shown, more) = people_initials(&people, 6);
        assert_eq!(shown.len(), 3);
        assert_eq!(more, 0);
    }

    #[test]
    fn the_mirrors_decode_the_answers_of_the_server() {
        let list: StandupGroupList = serde_json::from_str(
            r#"{"items": [{"id": "g-1", "name": "Release crew",
                           "created_by": {"user_id": "u-1", "user_name": "robin",
                                          "display_name": "Robin"},
                           "can_delete": true,
                           "people": [{"user_id": "u-2", "user_name": "sam",
                                       "display_name": "Sam"}],
                           "created_at": "2026-11-12T00:00:00Z",
                           "updated_at": "2026-11-12T00:00:00Z"}]}"#,
        )
        .expect("the groups");
        assert_eq!(list.items[0].name, "Release crew");
        assert!(list.items[0].can_delete);
        assert_eq!(list.items[0].people[0].user_name, "sam");
        assert_eq!(group_caption(&list.items[0]), "1 person");
        let member: Member = serde_json::from_str(
            r#"{"user_id": "u-3", "external_id": "x", "email": "jamie@example.test",
                "display_name": "Jamie", "role": "member", "joined_at": "2026-01-01T00:00:00Z"}"#,
        )
        .expect("a member");
        assert_eq!(member.display_name, "Jamie");
    }

    #[test]
    fn the_bodies_send_the_known_fields_only() {
        let body = serde_json::to_value(UpdateGroup {
            name: Some("Launch".into()),
            people: None,
        })
        .expect("a body");
        assert_eq!(body, serde_json::json!({"name": "Launch"}));
        let body = serde_json::to_value(CreateGroup {
            name: "Launch".into(),
            people: vec![],
        })
        .expect("a body");
        assert_eq!(body, serde_json::json!({"name": "Launch", "people": []}));
    }

    #[test]
    fn a_stop_has_a_link() {
        assert_eq!(group_href("g-1"), "/standup-groups/g-1");
        assert_eq!(stop_href("g-1", None), "/standup-groups/g-1");
        assert_eq!(
            stop_href("g-1", Some(&person("sam jo"))),
            "/standup-groups/g-1?person=sam%20jo"
        );
    }

    #[test]
    fn the_round_has_the_people_only_with_no_unclaimed_stop() {
        let people = vec![person("robin"), person("sam")];
        let order = vec![1, 0];
        assert_eq!(position(&order, &people, None), (0, false));
        assert_eq!(position(&order, &people, Some("robin")), (1, false));
        assert_eq!(position(&order, &people, Some("sam")), (0, false));
        assert_eq!(
            position(&order, &people, Some("unclaimed")),
            (0, true),
            "no Unclaimed stop: the name is an unknown person"
        );
        assert_eq!(position(&[], &[], Some("robin")), (0, true));
    }

    #[test]
    fn a_name_has_1_to_100_characters() {
        assert!(name_problem("   ").is_some());
        assert!(name_problem(" Launch ").is_none());
        assert!(name_problem(&"x".repeat(100)).is_none());
        assert!(name_problem(&"x".repeat(101)).is_some());
    }

    #[test]
    fn the_edit_adds_and_removes_people() {
        let people = vec![person("robin"), person("sam")];
        let members = vec![
            Member {
                user_id: "id-sam".into(),
                display_name: "SAM".into(),
            },
            Member {
                user_id: "id-jamie".into(),
                display_name: "Jamie".into(),
            },
            Member {
                user_id: "id-casey".into(),
                display_name: "Casey".into(),
            },
        ];
        assert_eq!(
            addable(&members, &people),
            vec![
                ("id-casey".to_string(), "Casey".to_string()),
                ("id-jamie".to_string(), "Jamie".to_string())
            ],
            "the members who are not in the group, by name"
        );
        assert_eq!(
            people_after(&people, Some("id-jamie"), None),
            vec!["id-robin", "id-sam", "id-jamie"]
        );
        assert_eq!(
            people_after(&people, Some("id-sam"), None),
            vec!["id-robin", "id-sam"],
            "a person who is in the group is not added again"
        );
        assert_eq!(
            people_after(&people, None, Some("id-robin")),
            vec!["id-sam"]
        );
    }
}
