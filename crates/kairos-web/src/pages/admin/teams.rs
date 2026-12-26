//! `/admin/teams` — teams CRUD + membership (KAIROS-T-0043). Creating a
//! team also creates its delivery board (`{slug}-delivery`, KAIROS-A-0002);
//! the success notice surfaces it with a link into board configuration.
//!
//! COLLIERY-T-0265: the two forms give the rule of the slug before the
//! user sends it. A refusal of the server about the slug shows below the
//! field `Slug`.
//!
//! KAIROS-T-0864: one line for each team, which opens in place
//! ([`super::row_list`]). "Delete" is in its menu and asks first.

use aurora_dark::components::{
    Alert, Anchor, Button, ConfirmDialog, Empty, ErrorState, Group, Loading, MenuItem, PageHeader,
    Panel, Select, Stack, Text, TextInput,
};
use aurora_dark::tokens::token;
use leptos::prelude::*;

use super::api;
use super::row_list::{About, AdminRow, NoMatch, RowFilter, RowList};
use super::{
    BOARD_FORM_FIELDS, MutationNotice, MutationOutcome, PREFIX_HINT, SLUG_FIELD, SLUG_HINT,
    is_form_refusal, refusal_for, run_form_mutation, run_mutation,
};
use crate::auth::use_auth;

const TEAM_TYPES: [&str; 4] = [
    "stream_aligned",
    "platform",
    "enabling",
    "complicated_subsystem",
];

/// `/admin/teams`.
#[component]
pub fn AdminTeamsPage() -> impl IntoView {
    let auth = use_auth();
    let reload = RwSignal::new(0u32);
    let outcome: RwSignal<MutationOutcome> = RwSignal::new(None);
    let busy = RwSignal::new(false);
    // The team created by the last successful create (its delivery board
    // gets surfaced prominently, per the AC).
    let created = RwSignal::new(None::<api::Team>);
    let list = RowList::new();
    let creating = RwSignal::new(false);
    // The team that "Delete" asks about: its id and its name.
    let deleting = RwSignal::new((String::new(), String::new()));
    let delete_open = RwSignal::new(false);
    // The refusal of the create form that is about a field.
    let refused: RwSignal<Option<api::Refusal>> = RwSignal::new(None);

    let teams = LocalResource::new(move || {
        auth.track_session();
        reload.get();
        api::list_teams(auth)
    });

    let name = RwSignal::new(String::new());
    let slug = RwSignal::new(String::new());
    let code_prefix = RwSignal::new(String::new());
    let team_type = RwSignal::new("stream_aligned".to_string());

    let on_create = move |_| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        let (n, s, t, p) = (
            name.get_untracked(),
            slug.get_untracked(),
            team_type.get_untracked(),
            code_prefix.get_untracked(),
        );
        leptos::task::spawn_local(async move {
            let result = api::create_team(auth, &n, &s, &t, &p).await;
            busy.set(false);
            match result {
                Ok(team) => {
                    created.set(Some(team));
                    refused.set(None);
                    outcome.set(None);
                    reload.update(|count| *count += 1);
                }
                // COLLIERY-T-0265: a refusal about the slug (or, since
                // COLLIERY-T-3099, the prefix) shows below the field, and
                // the form keeps its values.
                Err(refusal) if is_form_refusal(&refusal, &BOARD_FORM_FIELDS) => {
                    outcome.set(None);
                    refused.set(Some(refusal));
                }
                Err(refusal) => {
                    refused.set(None);
                    outcome.set(Some(Err(refusal.error)));
                }
            }
        });
    };

    let on_delete = move |()| {
        let (id, name) = deleting.get_untracked();
        delete_open.set(false);
        run_mutation(
            busy,
            outcome,
            reload,
            format!("Kairos deleted the team \"{name}\"."),
            async move { api::delete_team(auth, &id).await.map(|_| ()) },
        );
    };

    view! {
        <PageHeader title="Teams" sub="Each team has a delivery board." right=Box::new(move || view! {
            <Button variant="default" size="xs"
                on_click=Callback::new(move |()| creating.update(|open| *open = !*open))>
                {move || if creating.get() { "Close the form" } else { "New team" }}
            </Button>
        }.into_any())/>
        <Stack gap="md">
            <MutationNotice outcome/>
            {move || created.get().map(|team| view! {
                <Alert title="New team" color=token::OK>
                    <Stack gap="xs">
                        <Text size="sm">
                            {format!(
                                "The team \"{}\" is ready. Kairos made its delivery board \
                                 \"{}-delivery\" with it.",
                                team.name, team.slug
                            )}
                        </Text>
                        {team.delivery_board_id.clone().map(|board_id| view! {
                            <Anchor href=format!("/admin/boards/{board_id}")>
                                "Configure the new delivery board"
                            </Anchor>
                        })}
                        <Group>
                            <Button variant="subtle" size="xs"
                                on_click=Callback::new(move |_| created.set(None))>
                                "Dismiss"
                            </Button>
                        </Group>
                    </Stack>
                </Alert>
            })}
            <div style:display=move || if creating.get() { "" } else { "none" }>
            <Panel title="Create team"
                caption="Kairos also makes the delivery board of the team, from the \
                         system defaults.">
                <Stack gap="sm">
                    <Group gap="sm" wrap=true top=true>
                        <TextInput label="Name" value=name placeholder="e.g. Payments"/>
                        <TextInput label="Slug" value=slug placeholder="e.g. payments"
                                error=refusal_for(refused, "slug")/>
                        // COLLIERY-T-3099: the prefix of the delivery board.
                        <TextInput label="Prefix" value=code_prefix placeholder="e.g. PAY"
                                error=refusal_for(refused, "code_prefix")/>
                        <Select label="Type"
                            options={TEAM_TYPES.iter().map(|t| t.to_string()).collect::<Vec<_>>()}
                            value=team_type/>
                    </Group>
                    <About>
                        <Text dimmed=true size="xs" attr:data-testid="slug-rule">{SLUG_HINT}</Text>
                        <Text dimmed=true size="xs" attr:data-testid="prefix-rule">{PREFIX_HINT}</Text>
                    </About>
                    <Group>
                        <Button on_click=Callback::new(on_create)>"Create team"</Button>
                    </Group>
                </Stack>
            </Panel>
            </div>
            <Panel title="All teams">
                <RowFilter list label="Find a team by its name or its type"/>
                {move || match teams.get() {
                    None => view! { <Loading/> }.into_any(),
                    Some(Err(error)) => view! {
                        <ErrorState error on_retry=Callback::new(move |_| reload.update(|n| *n += 1))/>
                    }.into_any(),
                    Some(Ok(items)) if items.is_empty() => view! {
                        <Empty message="The organization has no teams. Select New team to make one."/>
                    }.into_any(),
                    Some(Ok(items)) => view! {
                        <NoMatch list texts=items.iter().map(filter_texts).collect()/>
                        {items.into_iter().map(|team| {
                            view! { <TeamRow team busy outcome reload list deleting delete_open/> }
                        }).collect_view()}
                    }.into_any(),
                }}
            </Panel>
        </Stack>
        <ConfirmDialog
            open=delete_open
            title=Signal::derive(move || format!("Delete the team {}?", deleting.get().1))
            confirm_label="Delete"
            busy=busy
            on_confirm=Callback::new(on_delete)
        >
            <Text size="sm">
                "The delete also removes the delivery board and the ADR board of the team. \
                 Kairos refuses it while the team owns a repository, or while one of the \
                 boards has a live item or a document."
            </Text>
        </ConfirmDialog>
    }
}

/// The texts that the filter reads. Pure.
fn filter_texts(team: &api::Team) -> Vec<String> {
    vec![team.name.clone(), team.slug.clone(), team.team_type.clone()]
}

/// One team: its line, its menu, and its detail while it is open.
#[component]
fn TeamRow(
    team: api::Team,
    busy: RwSignal<bool>,
    outcome: RwSignal<MutationOutcome>,
    reload: RwSignal<u32>,
    list: RowList,
    deleting: RwSignal<(String, String)>,
    delete_open: RwSignal<bool>,
) -> impl IntoView {
    let texts = filter_texts(&team);
    let team = StoredValue::new(team);
    let menu: ChildrenFn = std::sync::Arc::new(move || {
        view! {
            <MenuItem danger=true on_click=Callback::new(move |()| {
                deleting.set(team.with_value(|team| (team.id.clone(), team.name.clone())));
                delete_open.set(true);
            })>
                "Delete"
            </MenuItem>
        }
        .into_any()
    });
    let (key, title, quiet, facts) = team.with_value(|team| {
        (
            team.id.clone(),
            team.name.clone(),
            team.slug.clone(),
            vec![team.team_type.clone()],
        )
    });
    view! {
        <AdminRow list key title quiet texts facts menu>
            <TeamDetail team=team.get_value() busy outcome reload/>
        </AdminRow>
    }
}

/// An open team: its links, the form on "Edit", and its members.
#[component]
fn TeamDetail(
    team: api::Team,
    busy: RwSignal<bool>,
    outcome: RwSignal<MutationOutcome>,
    reload: RwSignal<u32>,
) -> impl IntoView {
    let auth = use_auth();
    let team_id = StoredValue::new(team.id.clone());
    let editing = RwSignal::new(false);
    let edit_name = RwSignal::new(team.name.clone());
    let edit_slug = RwSignal::new(team.slug.clone());
    let edit_type = RwSignal::new(team.team_type.clone());
    let edit_site = RwSignal::new(if team.site_enabled { "on" } else { "off" }.to_string());
    let site_path = crate::app::docs_sites_path().map(|org| format!("{org}{}/", team.slug));
    let site_on = team.site_enabled;
    let refused: RwSignal<Option<api::Refusal>> = RwSignal::new(None);

    let on_save = move |_| {
        let id = team_id.get_value();
        let (n, s, t) = (
            edit_name.get_untracked(),
            edit_slug.get_untracked(),
            edit_type.get_untracked(),
        );
        let site = edit_site.get_untracked() == "on";
        // The editor stays open: a refusal about the slug shows below the
        // field (COLLIERY-T-0265). A success reads the list again, and the
        // new row has a closed editor.
        run_form_mutation(
            busy,
            outcome,
            reload,
            refused,
            &SLUG_FIELD,
            format!("Kairos changed the team \"{n}\"."),
            async move {
                api::update_team(auth, &id, &n, &s, &t, site)
                    .await
                    .map(|_| ())
            },
        );
    };
    view! {
        <Stack gap="sm">
            <Group gap="md" wrap=true>
                {team.delivery_board_id.clone().map(|board_id| view! {
                    <Anchor href=format!("/admin/boards/{board_id}")>"Delivery board settings"</Anchor>
                })}
                // KAIROS-T-0408: the docs site of the team, rendered by the
                // server (a full page load).
                {site_path.filter(|_| site_on).map(|href| view! {
                    <Anchor href=href attr:rel="external" attr:data-testid="team-site">
                        "Team site"
                    </Anchor>
                })}
                <Button variant="default" size="xs"
                    on_click=Callback::new(move |_| editing.update(|open| *open = !*open))>
                    {move || if editing.get() { "Close" } else { "Edit" }}
                </Button>
            </Group>
            <Show when=move || editing.get()>
                <Stack gap="xs">
                    <Group align="end" gap="sm" wrap=true>
                        <TextInput label="Name" value=edit_name/>
                        <TextInput label="Slug" value=edit_slug
                                error=refusal_for(refused, "slug")/>
                        <Select label="Type"
                            options={TEAM_TYPES.iter().map(|t| t.to_string()).collect::<Vec<_>>()}
                            value=edit_type/>
                        <Select label="Team site"
                            options=vec!["on".to_string(), "off".to_string()]
                            value=edit_site/>
                        <Button size="xs" on_click=Callback::new(on_save)>"Save"</Button>
                    </Group>
                    <About>
                        <Text dimmed=true size="xs" attr:data-testid="slug-rule">{SLUG_HINT}</Text>
                    </About>
                </Stack>
            </Show>
            <Text dimmed=true size="xs">"Members"</Text>
            <TeamMembersPanel team_id=team_id.get_value() busy outcome/>
        </Stack>
    }
}

/// Members of one team: list, add (org-member picker), remove.
#[component]
fn TeamMembersPanel(
    team_id: String,
    busy: RwSignal<bool>,
    outcome: RwSignal<MutationOutcome>,
) -> impl IntoView {
    let auth = use_auth();
    // A change of the members reads only the members again. A new read of
    // the teams would close the form above, with what a person typed in it.
    let reload = RwSignal::new(0u32);
    let team = StoredValue::new(team_id);
    let members = LocalResource::new(move || {
        auth.track_session();
        reload.get();
        let id = team.get_value();
        async move { api::team_members(auth, &id).await }
    });
    let org_members = LocalResource::new(move || {
        auth.track_session();
        api::list_org_members(auth)
    });
    let add_email = RwSignal::new(String::new());

    let on_add = move |_| {
        let email = add_email.get_untracked();
        let user_id = org_members
            .get()
            .and_then(|result| result.ok())
            .and_then(|list| {
                list.iter()
                    .find(|member| member.email == email)
                    .map(|member| member.user_id.clone())
            });
        let Some(user_id) = user_id else {
            outcome.set(Some(Err(aurora_dark::tokens::ApiError::Unknown(
                "Select a member of the organization.".to_string(),
            ))));
            return;
        };
        let id = team.get_value();
        run_mutation(
            busy,
            outcome,
            reload,
            format!("Kairos added {email} to the team."),
            async move {
                api::add_team_member(auth, &id, &user_id).await?;
                add_email.try_set(String::new());
                Ok(())
            },
        );
    };

    view! {
        <Stack gap="sm">
            {move || match members.get() {
                None => view! { <Loading/> }.into_any(),
                Some(Err(error)) => view! {
                    <ErrorState error on_retry=Callback::new(move |_| reload.update(|n| *n += 1))/>
                }.into_any(),
                Some(Ok(list)) if list.is_empty() => view! {
                    <Text size="sm">"This team has no members. Add one below."</Text>
                }.into_any(),
                Some(Ok(list)) => list.into_iter().map(|member| {
                    let user_id = StoredValue::new(member.user_id);
                    let email = member.email.clone();
                    let on_remove = move |_| {
                        let id = team.get_value();
                        let user_id = user_id.get_value();
                        let email = email.clone();
                        run_mutation(
                            busy, outcome, reload,
                            format!("Kairos removed {email} from the team."),
                            async move {
                                api::remove_team_member(auth, &id, &user_id).await.map(|_| ())
                            },
                        );
                    };
                    view! {
                        <Group justify="between" wrap=true>
                            <Group gap="sm">
                                <Text>
                                    {crate::pages::mention::with_handle(&member.display_name, &member.user_name)}
                                </Text>
                                <Text dimmed=true size="sm">{member.email.clone()}</Text>
                            </Group>
                            <Button variant="default" size="xs" bad=true
                                on_click=Callback::new(on_remove)>
                                "Remove"
                            </Button>
                        </Group>
                    }
                }).collect_view().into_any(),
            }}
            {move || {
                let taken: Vec<String> = members
                    .get()
                    .and_then(|result| result.ok())
                    .map(|list| list.into_iter().map(|member| member.email).collect())
                    .unwrap_or_default();
                let mut options: Vec<String> = org_members
                    .get()
                    .and_then(|result| result.ok())
                    .map(|list| {
                        list.into_iter()
                            .map(|member| member.email)
                            .filter(|email| !taken.contains(email))
                            .collect()
                    })
                    .unwrap_or_default();
                options.insert(0, String::new());
                view! {
                    <Group align="end" gap="sm">
                        <Select label="Add member" options value=add_email/>
                        <Button size="xs" on_click=Callback::new(on_add)>"Add"</Button>
                    </Group>
                }
            }}
        </Stack>
    }
}
