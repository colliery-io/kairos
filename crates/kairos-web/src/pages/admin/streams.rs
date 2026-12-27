//! `/admin/streams` — delivery streams CRUD + team membership
//! (KAIROS-T-0043).
//!
//! COLLIERY-T-0265: the two forms give the rule of the slug before the
//! user sends it. A refusal of the server about the slug shows below the
//! field `Slug`.
//!
//! KAIROS-T-0888: one line for each stream, which opens in place
//! ([`super::row_list`]). "Delete" is in its menu and asks first.

use aurora_dark::components::{
    Button, Code, ConfirmDialog, Empty, ErrorState, Group, Loading, MenuItem, PageHeader, Panel,
    Select, Stack, Text, TextInput,
};
use leptos::prelude::*;

use super::api;
use super::row_list::{About, AdminRow, Composer, FormToggle, NoMatch, RowFilter, RowList};
use super::{
    MutationNotice, MutationOutcome, SLUG_FIELD, SLUG_HINT, refusal_for, run_form_mutation,
    run_mutation,
};
use crate::auth::use_auth;

/// `/admin/streams`.
#[component]
pub fn AdminStreamsPage() -> impl IntoView {
    let auth = use_auth();
    let reload = RwSignal::new(0u32);
    let outcome: RwSignal<MutationOutcome> = RwSignal::new(None);
    let busy = RwSignal::new(false);
    let list = RowList::new();
    // The refusal of the create form that is about a field.
    let refused: RwSignal<Option<api::Refusal>> = RwSignal::new(None);

    let streams = LocalResource::new(move || {
        auth.track_session();
        reload.get();
        api::list_streams(auth)
    });

    let name = RwSignal::new(String::new());
    let slug = RwSignal::new(String::new());
    let description = RwSignal::new(String::new());

    let on_create = move |_| {
        let (n, s, d) = (
            name.get_untracked(),
            slug.get_untracked(),
            description.get_untracked(),
        );
        let d = (!d.is_empty()).then_some(d);
        run_form_mutation(
            busy,
            outcome,
            reload,
            refused,
            &SLUG_FIELD,
            format!("Kairos made the delivery stream \"{n}\"."),
            async move {
                api::create_stream(auth, &n, &s, d.as_deref())
                    .await
                    .map(|_| ())
            },
        );
    };

    let creating = RwSignal::new(false);
    // What "Delete" asks about: the id and the name.
    let deleting = RwSignal::new((String::new(), String::new()));
    let delete_open = RwSignal::new(false);
    let on_delete = move |()| {
        let (id, name) = deleting.get_untracked();
        delete_open.set(false);
        run_mutation(
            busy,
            outcome,
            reload,
            format!("Kairos deleted the stream \"{name}\"."),
            async move { api::delete_stream(auth, &id).await.map(|_| ()) },
        );
    };

    view! {
        <PageHeader title="Delivery streams" sub="The delivery streams, and the teams of each stream."
            right=Box::new(move || view! {
                <FormToggle open=creating new="New stream"/>
            }.into_any())/>
        <Stack gap="md">
            <MutationNotice outcome/>
            <Composer open=creating>
            <Panel title="Create delivery stream">
                <Stack gap="sm">
                    <Group gap="sm" wrap=true top=true>
                        <TextInput label="Name" value=name placeholder="e.g. Checkout"/>
                        <TextInput label="Slug" value=slug placeholder="e.g. checkout"
                                error=refusal_for(refused, "slug")/>
                        <TextInput label="Description (optional)" value=description/>
                    </Group>
                    <About>
                        <Text dimmed=true size="xs" attr:data-testid="slug-rule">{SLUG_HINT}</Text>
                    </About>
                    <Group>
                        <Button on_click=Callback::new(on_create)>"Create stream"</Button>
                    </Group>
                </Stack>
            </Panel>
            </Composer>
            <Panel title="All streams">
                <RowFilter list label="Find a stream by its name or its description"/>
                {move || match streams.get() {
                    None => view! { <Loading/> }.into_any(),
                    Some(Err(error)) => view! {
                        <ErrorState error on_retry=Callback::new(move |_| reload.update(|n| *n += 1))/>
                    }.into_any(),
                    Some(Ok(items)) if items.is_empty() => view! {
                        <Empty message="The organization has no delivery streams. Select New stream to make one."/>
                    }.into_any(),
                    Some(Ok(items)) => view! {
                        <NoMatch list texts=items.iter().map(filter_texts).collect()/>
                        {items.into_iter().map(|stream| {
                            view! { <StreamRow stream busy outcome reload list deleting delete_open/> }
                        }).collect_view()}
                    }.into_any(),
                }}
            </Panel>
        </Stack>
        <ConfirmDialog
            open=delete_open
            title=Signal::derive(move || format!("Delete the stream {}?", deleting.get().1))
            confirm_label="Delete"
            busy=busy
            on_confirm=Callback::new(on_delete)
        >
            <Text size="sm">
                "The teams of the stream stay. Only the stream goes."
            </Text>
        </ConfirmDialog>
    }
}

/// The texts that the filter reads. Pure.
fn filter_texts(stream: &api::DeliveryStream) -> Vec<String> {
    vec![
        stream.name.clone(),
        stream.slug.clone(),
        stream.description.clone().unwrap_or_default(),
    ]
}

/// One stream: its line, its menu, and its detail while it is open.
#[component]
fn StreamRow(
    stream: api::DeliveryStream,
    busy: RwSignal<bool>,
    outcome: RwSignal<MutationOutcome>,
    reload: RwSignal<u32>,
    list: RowList,
    deleting: RwSignal<(String, String)>,
    delete_open: RwSignal<bool>,
) -> impl IntoView {
    let texts = filter_texts(&stream);
    let stream = StoredValue::new(stream);
    let menu: ChildrenFn = std::sync::Arc::new(move || {
        view! {
            <MenuItem danger=true on_click=Callback::new(move |()| {
                deleting.set(stream.with_value(|stream| (stream.id.clone(), stream.name.clone())));
                delete_open.set(true);
            })>
                "Delete"
            </MenuItem>
        }
        .into_any()
    });
    let (key, title, quiet) = stream.with_value(|stream| {
        let quiet = match stream.description.as_deref() {
            Some(description) if !description.is_empty() => {
                format!("{} · {description}", stream.slug)
            }
            _ => stream.slug.clone(),
        };
        (stream.id.clone(), stream.name.clone(), quiet)
    });
    view! {
        <AdminRow list key title quiet texts menu>
            <StreamDetail stream=stream.get_value() busy outcome reload/>
        </AdminRow>
    }
}

/// An open stream: the form on "Edit", and its teams.
#[component]
fn StreamDetail(
    stream: api::DeliveryStream,
    busy: RwSignal<bool>,
    outcome: RwSignal<MutationOutcome>,
    reload: RwSignal<u32>,
) -> impl IntoView {
    let auth = use_auth();
    let stream_id = StoredValue::new(stream.id.clone());
    let editing = RwSignal::new(false);
    let edit_name = RwSignal::new(stream.name.clone());
    let edit_slug = RwSignal::new(stream.slug.clone());
    let edit_description = RwSignal::new(stream.description.clone().unwrap_or_default());
    let refused: RwSignal<Option<api::Refusal>> = RwSignal::new(None);

    let on_save = move |_| {
        let id = stream_id.get_value();
        let (n, s, d) = (
            edit_name.get_untracked(),
            edit_slug.get_untracked(),
            edit_description.get_untracked(),
        );
        let d = (!d.is_empty()).then_some(d);
        // The editor stays open: a refusal about the slug shows below the
        // field (COLLIERY-T-0265). A success reads the list again, and the
        // new row has a closed editor.
        run_form_mutation(
            busy,
            outcome,
            reload,
            refused,
            &SLUG_FIELD,
            format!("Kairos changed the stream \"{n}\"."),
            async move {
                api::update_stream(auth, &id, &n, &s, d.as_deref())
                    .await
                    .map(|_| ())
            },
        );
    };

    view! {
        <Stack gap="sm">
            <Group>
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
                        <TextInput label="Description" value=edit_description/>
                        <Button size="xs" on_click=Callback::new(on_save)>"Save"</Button>
                    </Group>
                    <About>
                        <Text dimmed=true size="xs" attr:data-testid="slug-rule">{SLUG_HINT}</Text>
                    </About>
                </Stack>
            </Show>
            <Text dimmed=true size="xs">"Teams"</Text>
            <StreamTeamsPanel stream_id=stream_id.get_value() busy outcome/>
        </Stack>
    }
}

/// Teams feeding one stream: list, add (team picker), remove.
#[component]
fn StreamTeamsPanel(
    stream_id: String,
    busy: RwSignal<bool>,
    outcome: RwSignal<MutationOutcome>,
) -> impl IntoView {
    let auth = use_auth();
    // A change of the teams reads only the teams again. A new read of the
    // streams would close the form above, with what a person typed in it.
    let reload = RwSignal::new(0u32);
    let stream = StoredValue::new(stream_id);
    let member_teams = LocalResource::new(move || {
        auth.track_session();
        reload.get();
        let id = stream.get_value();
        async move { api::stream_teams(auth, &id).await }
    });
    let all_teams = LocalResource::new(move || {
        auth.track_session();
        api::list_teams(auth)
    });
    let add_slug = RwSignal::new(String::new());

    let on_add = move |_| {
        let slug = add_slug.get_untracked();
        let team_id = all_teams
            .get()
            .and_then(|result| result.ok())
            .and_then(|teams| {
                teams
                    .iter()
                    .find(|team| team.slug == slug)
                    .map(|team| team.id.clone())
            });
        let Some(team_id) = team_id else {
            outcome.set(Some(Err(aurora_dark::tokens::ApiError::Unknown(
                "Select a team.".to_string(),
            ))));
            return;
        };
        let id = stream.get_value();
        run_mutation(
            busy,
            outcome,
            reload,
            format!("Kairos added the team \"{slug}\" to the stream."),
            async move {
                api::add_stream_team(auth, &id, &team_id).await?;
                add_slug.try_set(String::new());
                Ok(())
            },
        );
    };

    view! {
        <Stack gap="sm">
            {move || match member_teams.get() {
                None => view! { <Loading/> }.into_any(),
                Some(Err(error)) => view! {
                    <ErrorState error on_retry=Callback::new(move |_| reload.update(|n| *n += 1))/>
                }.into_any(),
                Some(Ok(list)) if list.is_empty() => view! {
                    <Text size="sm">"This stream has no teams. Add one below."</Text>
                }.into_any(),
                Some(Ok(list)) => list.into_iter().map(|team| {
                    let team_id = StoredValue::new(team.id);
                    let team_name = team.name.clone();
                    let on_remove = move |_| {
                        let id = stream.get_value();
                        let team_id = team_id.get_value();
                        let team_name = team_name.clone();
                        run_mutation(
                            busy, outcome, reload,
                            format!("Kairos removed the team \"{team_name}\" from the stream."),
                            async move {
                                api::remove_stream_team(auth, &id, &team_id).await.map(|_| ())
                            },
                        );
                    };
                    view! {
                        <Group justify="between" wrap=true>
                            <Group gap="sm">
                                <Text>{team.name.clone()}</Text>
                                <Code>{team.slug.clone()}</Code>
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
                let taken: Vec<String> = member_teams
                    .get()
                    .and_then(|result| result.ok())
                    .map(|list| list.into_iter().map(|team| team.slug).collect())
                    .unwrap_or_default();
                let mut options: Vec<String> = all_teams
                    .get()
                    .and_then(|result| result.ok())
                    .map(|teams| {
                        teams
                            .into_iter()
                            .map(|team| team.slug)
                            .filter(|slug| !taken.contains(slug))
                            .collect()
                    })
                    .unwrap_or_default();
                options.insert(0, String::new());
                view! {
                    <Group align="end" gap="sm">
                        <Select label="Add team" options value=add_slug/>
                        <Button size="xs" on_click=Callback::new(on_add)>"Add"</Button>
                    </Group>
                }
            }}
        </Stack>
    }
}
