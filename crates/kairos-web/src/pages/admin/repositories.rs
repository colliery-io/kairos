//! `/admin/repositories` — the repository directory (KAIROS-T-0109,
//! decision KAIROS-A-0019): register, edit and re-home repositories, and
//! wire their forge webhooks. Every repository has exactly one owning
//! team. The owner does not choose where tasks go: a task on any team's
//! board may link to any repository, and the open count of a row covers all
//! boards (COLLIERY-T-0219, COLLIERY-A-0023).
//!
//! The webhook secret is DERIVED server-side and shown exactly once at
//! connect time (KAIROS-T-0097) — this page renders it in a notice the
//! operator copies into the forge and never re-reads. Rotate (KAIROS-T-0587,
//! `POST /api/forge-connections/{id}/rotate`) makes a new connection in place
//! of the old one: a new URL and a new secret, shown once in the same way.
//!
//! KAIROS-T-0863: each repository is one line ([`super::row_list`]). A click
//! opens it in place, and its actions are in a menu. A closed repository
//! reads nothing. A form shows on request, and so do the rules of its fields.
//!
//! COLLIERY-T-0269: each row shows the documents and the ADRs that impact
//! the repository (its vision, its architecture, the decisions about it),
//! and makes a new document for the repository
//! ([`crate::pages::repositories::documents`]).
//!
//! COLLIERY-T-0267: the two forms give the rule of the full name, of the
//! URL and of the default branch before the user sends them. A refusal of
//! the server about one of these fields shows next to that field.
//! COLLIERY-T-0265: the slug has its rule and its refusal too.
//!
//! COLLIERY-T-3105: each row shows the status of the read token (who set it,
//! when, the last check). The editor sets, replaces, checks and removes the
//! token. The field is a password field; the page never fills it, and it
//! clears it at each send. No response has the token.

use aurora_dark::components::{
    Anchor, Button, Code, Empty, ErrorState, Group, Loading, MenuDivider, MenuItem, PageHeader,
    Panel, Select, Stack, Text, TextInput,
};
use aurora_dark::frame::ConfirmDialog;
use aurora_dark::tokens::ApiError;
use leptos::prelude::*;

use super::api;
use super::row_list::{About, AdminRow, NoMatch, RowFilter, RowList};
use super::{
    MutationNotice, MutationOutcome, REPOSITORY_SLUG_HINT, refusal_for, run_form_mutation,
    run_mutation,
};
use crate::auth::use_auth;

/// What the operator pastes into the forge — shown once, then gone.
#[derive(Clone, Debug, PartialEq)]
struct Secret {
    slug: String,
    webhook_url: String,
    webhook_secret: String,
}

/// The rule of the full name for `forge`. A mirror of
/// `kairos_core::repositories::full_name_rule`: this crate does not depend
/// on `kairos-core`.
fn full_name_hint(forge: &str) -> &'static str {
    match forge {
        "github" => {
            "Full name: 2 parts for the forge github, for example acme/payments-api. It \
             has no space, and it does not end with .git."
        }
        "gitlab" => {
            "Full name: 2 or more parts for the forge gitlab, for example \
             acme/portal/web. It has no space, and it does not end with .git."
        }
        _ => {
            "Full name: 1 or more parts for the forge other, for example acme/site. It has \
             no space, and it does not end with .git."
        }
    }
}

/// The rule of the URL.
const URL_HINT: &str = "URL: an absolute http or https URL, with no space. Do not put a user \
                        name or a password in it, because each member can read it.";

/// The setting `code_index_summaries` (KAIROS-T-0340).
const CODE_INDEX_SUMMARIES_HINT: &str = "Code index summaries: organization, embedded or hosted. \
                                         With organization (the default), the default of the \
                                         organization on the page Code index decides. With hosted, \
                                         the summaries come from the provider that the \
                                         organization set, and the code of each changed symbol \
                                         leaves the host. Kairos refuses hosted when the \
                                         organization has no hosted provider.";

/// The hint of the site switch (KAIROS-T-0408).
const SITE_HINT: &str = "Site: on lets CI publish the built site of the repository (kairos pages publish), and Kairos serves it to anyone. Off, Kairos does not serve it, and a publish is refused.";

/// The rule of the owner team.
const OWNER_HINT: &str = "Owner team: a new owner does not change the tasks. Each task stays on \
                          its board and keeps its link.";

/// The setting `code_index_build` (KAIROS-T-0318).
const CODE_INDEX_BUILD_HINT: &str = "Code index builder: on or off. With off, Kairos makes no \
                                     index of the repository. Use off for a template or a \
                                     static site.";

/// The rule of the default branch (KAIROS-T-0430).
const BRANCH_HINT: &str = "Default branch: forge or hand. With forge, Kairos reads the default \
                           branch of the forge at each fetch and indexes it. With hand, Kairos \
                           indexes the branch that you write, whatever the forge says. The \
                           branch is a name that git accepts, with no space.";

/// What the form sends for the branch (KAIROS-T-0430): the
/// `default_branch` and the `default_branch_source` of the PATCH. A branch
/// sets the branch by hand. `forge` clears a branch set by hand. A form
/// that does not change the branch sends nothing, so a save does not set
/// by hand a branch that follows the forge.
fn branch_edit<'a>(
    source: &str,
    branch: &'a str,
    current_source: &str,
    current_branch: &str,
) -> (Option<&'a str>, Option<&'static str>) {
    match source {
        "forge" if current_source == "hand" => (None, Some("forge")),
        "forge" => (None, None),
        _ if current_source == "hand" && branch == current_branch => (None, None),
        _ => (Some(branch), None),
    }
}

/// The fields that have a refusal next to them. The slug is one of them
/// since COLLIERY-T-0265.
const FORM_FIELDS: [&str; 4] = ["repo_full_name", "repo_url", "default_branch", "slug"];

/// The fields of the forge filter form that have a refusal next to them
/// (KAIROS-T-0479).
const FILTER_FIELDS: [&str; 12] = [
    "forge_filters.branch_name.include",
    "forge_filters.branch_name.exclude",
    "forge_filters.pr_head_branch.include",
    "forge_filters.pr_head_branch.exclude",
    "forge_filters.pr_title.include",
    "forge_filters.pr_title.exclude",
    "forge_filters.pr_author.include",
    "forge_filters.pr_author.exclude",
    "forge_filters.issue_title.include",
    "forge_filters.issue_title.exclude",
    "forge_filters.issue_author.include",
    "forge_filters.issue_author.exclude",
];

/// What the forge filters do (KAIROS-T-0479).
const FILTER_HINT: &str = "Forge filters (org admin): Kairos picks up a branch, a pull request or \
                           an issue when each field matches the include pattern and does not \
                           match the exclude pattern. A pattern is a regular expression, 512 \
                           characters at most. The defaults are .* and empty. Example: exclude \
                           ^dependabot\\[bot\\]$ on pr_author and issue_author.";

/// The field of the read token form (COLLIERY-T-3105).
const TOKEN_FIELDS: [&str; 1] = ["token"];

/// What the write token is (KAIROS-T-0386).
const WRITE_TOKEN_HINT: &str = "With a write token, Kairos writes one comment and the commit \
                                status kairos on each GitHub pull request that links to an \
                                item. It also comments on an issue that became a task, and \
                                closes or opens the issue with the task. On GitHub, use a \
                                fine-grained token with Pull requests: write, Commit statuses: \
                                write and Issues: write on this repository only. On GitLab, use \
                                a project access token with the scope api.";

/// The rule of the read token (COLLIERY-T-3105).
const TOKEN_HINT: &str = "Read token: the builder of the code index gives it to git to fetch a \
                          private repository. Use a GitHub fine-grained token with only \
                          Contents: read on this repository. Kairos keeps it encrypted and \
                          never shows it again.";

/// What of a repository needs a person: a part that stopped or that fails.
/// Pure, host-tested.
fn attention(repo: &api::Repository) -> Vec<&'static str> {
    [
        (
            repo.code_index_build == "on" && repo.code_index_breaker.tripped,
            "index stopped",
        ),
        (
            repo.credential.set && repo.credential.last_check_ok == Some(false),
            "read token fails",
        ),
        (
            repo.write_back.enabled && repo.write_back.last_write_ok == Some(false),
            "write-back fails",
        ),
        (
            repo.issue_import_interval != "off" && repo.issue_sync.last_error.is_some(),
            "import fails",
        ),
        (
            repo.site.enabled && repo.site.needs_republish,
            "publish the site again",
        ),
    ]
    .into_iter()
    .filter_map(|(is_so, text)| is_so.then_some(text))
    .collect()
}

/// The texts that the filter reads: the names of the repository and of its
/// team, and the slug of each. Pure.
fn filter_texts(repo: &api::Repository) -> Vec<String> {
    vec![
        repo.slug.clone(),
        repo.repo_full_name.clone(),
        repo.team.slug.clone(),
        repo.team.name.clone(),
    ]
}

/// The owner team that the create form sends (KAIROS-T-0329): the value
/// of the select, or, with no value, the first team, which is the one that
/// the select shows.
fn form_team(value: &str, slugs: &[String]) -> String {
    if value.is_empty() {
        slugs.first().cloned().unwrap_or_default()
    } else {
        value.to_string()
    }
}

/// `/admin/repositories`.
#[component]
pub fn AdminRepositoriesPage() -> impl IntoView {
    let auth = use_auth();
    let reload = RwSignal::new(0u32);
    let outcome: RwSignal<MutationOutcome> = RwSignal::new(None);
    let busy = RwSignal::new(false);
    let secret: RwSignal<Option<Secret>> = RwSignal::new(None);
    let list = RowList::new();
    let registering = RwSignal::new(false);
    // The repository that "Delete" asks about.
    let deleting = RwSignal::new(String::new());
    let delete_open = RwSignal::new(false);
    let refused: RwSignal<Option<api::Refusal>> = RwSignal::new(None);

    let repos = LocalResource::new(move || {
        auth.track_session();
        reload.get();
        api::list_repositories(auth, None)
    });
    let teams = LocalResource::new(move || {
        auth.track_session();
        api::list_teams(auth)
    });

    let forge = RwSignal::new("github".to_string());
    let name = RwSignal::new(String::new());
    let url = RwSignal::new(String::new());
    let team = RwSignal::new(String::new());
    let slug = RwSignal::new(String::new());
    let branch = RwSignal::new(String::new());
    let description = RwSignal::new(String::new());
    // The owning-team picker's option list, and its default: the first
    // team once the directory has loaded, set from an Effect — never a
    // signal write inside a tracked render (KAIROS-T-0114).
    let team_slugs = Memo::new(move |_| {
        teams
            .get()
            .and_then(|t| t.ok())
            .unwrap_or_default()
            .into_iter()
            .map(|t| t.slug)
            .collect::<Vec<String>>()
    });
    Effect::new(move |_| {
        if let Some(first) = team_slugs.with(|slugs| slugs.first().cloned())
            && team.get_untracked().is_empty()
        {
            team.set(first);
        }
    });

    let on_delete = move |()| {
        let reference = deleting.get_untracked();
        delete_open.set(false);
        run_mutation(
            busy,
            outcome,
            reload,
            format!("Kairos deleted the repository \"{reference}\"."),
            async move { api::delete_repository(auth, &reference).await.map(|_| ()) },
        );
    };

    let on_create = move |_| {
        let (f, n, u, t, s, b, d) = (
            forge.get_untracked(),
            name.get_untracked(),
            url.get_untracked(),
            team.get_untracked(),
            slug.get_untracked(),
            branch.get_untracked(),
            description.get_untracked(),
        );
        // KAIROS-T-0329: the team that the select shows. Before the Effect
        // above sets the default, the value is empty while Aurora's Select
        // shows the first team; send that team, not "".
        let t = form_team(&t, &team_slugs.get_untracked());
        let s = (!s.is_empty()).then_some(s);
        let b = (!b.is_empty()).then_some(b);
        let d = (!d.is_empty()).then_some(d);
        run_form_mutation(
            busy,
            outcome,
            reload,
            refused,
            &FORM_FIELDS,
            format!("Kairos added the repository \"{n}\"."),
            async move {
                api::create_repository(
                    auth,
                    s.as_deref(),
                    &f,
                    &n,
                    &u,
                    &t,
                    b.as_deref(),
                    d.as_deref(),
                )
                .await
                .map(|_| ())
            },
        );
    };

    view! {
        <PageHeader title="Repositories" right=Box::new(move || view! {
            <Button variant="default" size="xs"
                on_click=Callback::new(move |()| registering.update(|open| *open = !*open))>
                {move || if registering.get() { "Close the form" } else { "New repository" }}
            </Button>
        }.into_any())/>
        <Stack gap="md">
            <MutationNotice outcome/>
            {move || secret.get().map(|s| view! {
                <Panel title="Copy these values now. Kairos shows the secret one time only.">
                    <Stack gap="xs" attr:data-testid="webhook-secret">
                        <Text size="sm">{format!("Repository {}: put these values in the \
                                                  webhook settings of the forge.", s.slug)}</Text>
                        <Group gap="sm" wrap=true>
                            <Text dimmed=true size="xs">"Payload URL"</Text>
                            <Code>{s.webhook_url.clone()}</Code>
                        </Group>
                        <Group gap="sm" wrap=true>
                            <Text dimmed=true size="xs">"Secret"</Text>
                            <Code>{s.webhook_secret.clone()}</Code>
                        </Group>
                        <Group>
                            <Button variant="default" size="xs"
                                on_click=Callback::new(move |_| secret.set(None))>
                                "I have copied them"
                            </Button>
                        </Group>
                    </Stack>
                </Panel>
            })}
            <div style:display=move || if registering.get() { "" } else { "none" }>
                <Panel title="Register repository">
                <Stack gap="sm">
                    <Group gap="sm" wrap=true top=true>
                        <Select label="Forge" value=forge
                            options=vec!["github".to_string(), "gitlab".to_string(), "other".to_string()]/>
                        <TextInput label="Full name" value=name
                                placeholder="e.g. acme/payments-api"
                                error=refusal_for(refused, "repo_full_name")/>
                        <TextInput label="URL" value=url
                                placeholder="https://github.com/acme/payments-api"
                                error=refusal_for(refused, "repo_url")/>
                        {move || view! {
                            <Select label="Owner team" value=team options=team_slugs.get()/>
                        }}
                    </Group>
                    <Group gap="sm" wrap=true top=true>
                        <TextInput label="Slug (optional)" value=slug
                                placeholder="Kairos makes it from the full name"
                                error=refusal_for(refused, "slug")/>
                        <TextInput label="Default branch (optional)" value=branch
                                placeholder="main"
                                error=refusal_for(refused, "default_branch")/>
                        <TextInput label="How to work here (optional)" value=description
                            placeholder="What an agent must know before it works in this \
                                         repository"/>
                    </Group>
                    <About>
                    <Stack gap="xs" attr:data-testid="repository-rules">
                        <Text dimmed=true size="xs">{move || full_name_hint(&forge.get())}</Text>
                        <Text dimmed=true size="xs">{URL_HINT}</Text>
                        <Text dimmed=true size="xs">
                            {format!("{BRANCH_HINT} The default is main.")}
                        </Text>
                        <Text dimmed=true size="xs">{REPOSITORY_SLUG_HINT}</Text>
                    </Stack>
                    </About>
                    <Group>
                        // KAIROS-T-0329: no team to send until the list of
                        // teams has loaded, so the button waits for it.
                        <Button
                            disabled=move || form_team(&team.get(), &team_slugs.get()).is_empty()
                            on_click=Callback::new(on_create)
                        >
                            "Register repository"
                        </Button>
                    </Group>
                </Stack>
                </Panel>
            </div>
            <Panel title="All repositories">
                <RowFilter list label="Find a repository by its name or its team"/>
                {move || match repos.get() {
                    None => view! { <Loading/> }.into_any(),
                    Some(Err(error)) => view! {
                        <ErrorState error on_retry=Callback::new(move |_| reload.update(|n| *n += 1))/>
                    }.into_any(),
                    Some(Ok(items)) if items.is_empty() => view! {
                        <Empty message="The organization has no repositories. Select New repository to add one."/>
                    }.into_any(),
                    Some(Ok(items)) => {
                        let team_options = teams.get().and_then(|t| t.ok()).unwrap_or_default();
                        view! {
                            <NoMatch list texts=items.iter().map(filter_texts).collect()/>
                            {items.into_iter().map(|repo| {
                                let team_options = team_options.clone();
                                view! {
                                    <RepositoryRow repo team_options busy outcome reload secret list
                                        deleting delete_open/>
                                }
                            }).collect_view()}
                        }.into_any()
                    }
                }}
            </Panel>
        </Stack>
        <ConfirmDialog
            open=delete_open
            title=Signal::derive(move || format!("Delete the repository {}?", deleting.get()))
            confirm_label="Delete"
            busy=busy
            on_confirm=Callback::new(on_delete)
        >
            <Text size="sm">
                "The delete also removes the read token of the repository. Kairos refuses \
                 it while the webhook is connected, or while a task that is not archived \
                 links to the repository."
            </Text>
        </ConfirmDialog>
    }
}

/// One repository: its line, its menu, and its detail while it is open.
#[component]
fn RepositoryRow(
    repo: api::Repository,
    team_options: Vec<api::Team>,
    busy: RwSignal<bool>,
    outcome: RwSignal<MutationOutcome>,
    reload: RwSignal<u32>,
    secret: RwSignal<Option<Secret>>,
    list: RowList,
    deleting: RwSignal<String>,
    delete_open: RwSignal<bool>,
) -> impl IntoView {
    let auth = use_auth();
    let slug = StoredValue::new(repo.slug.clone());
    let id = StoredValue::new(repo.id.clone());
    let has_webhook = repo.has_webhook;
    let connectable = repo.forge != "other";
    // KAIROS-T-0483, KAIROS-T-0487: start the import of the open issues,
    // a job of the server. The line under the row shows the job until it
    // ends, then its counts.
    let import_reload = RwSignal::new(0u32);
    let on_import_issues = move |_| {
        let (reference, key) = (slug.get_value(), id.get_value());
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        leptos::task::spawn_local(async move {
            let result = api::import_issues(auth, &reference).await;
            busy.set(false);
            match result {
                Ok(import) => {
                    outcome.set(Some(Ok(format!(
                        "Kairos started the import of the open issues of \"{reference}\". {}",
                        import.summary()
                    ))));
                    import_reload.update(|n| *n += 1);
                    // The open repository shows the import.
                    list.show(key);
                }
                Err(error) => outcome.set(Some(Err(error))),
            }
        });
    };
    let on_connect = move |_| {
        let reference = slug.get_value();
        run_mutation(
            busy,
            outcome,
            reload,
            format!("Kairos connected the webhook of \"{reference}\"."),
            async move {
                let created = api::connect_webhook(auth, &reference).await?;
                secret.set(Some(Secret {
                    slug: reference,
                    webhook_url: created.webhook_url,
                    webhook_secret: created.webhook_secret,
                }));
                Ok(())
            },
        );
    };
    // KAIROS-T-0587: a new URL and secret in place of the old ones.
    let on_rotate = move |_| {
        let reference = slug.get_value();
        run_mutation(
            busy,
            outcome,
            reload,
            format!(
                "Kairos rotated the webhook of \"{reference}\". The old URL and secret stop now."
            ),
            async move {
                let detail = api::repository_detail(auth, &reference).await?;
                let Some(id) = detail.connection_id else {
                    return Err(ApiError::Unknown(format!(
                        "\"{reference}\" has no forge connection, so it has no webhook to \
                         rotate."
                    )));
                };
                let rotated = api::rotate_webhook(auth, &id).await?;
                secret.set(Some(Secret {
                    slug: reference,
                    webhook_url: rotated.webhook_url,
                    webhook_secret: rotated.webhook_secret,
                }));
                Ok(())
            },
        );
    };
    let on_disconnect = move |_| {
        let reference = slug.get_value();
        run_mutation(
            busy,
            outcome,
            reload,
            format!("Kairos disconnected the webhook of \"{reference}\"."),
            async move {
                let detail = api::repository_detail(auth, &reference).await?;
                // The row's `has_webhook` may be stale (another operator
                // disconnected first): say so rather than reporting a
                // disconnect that never happened.
                let Some(id) = detail.connection_id else {
                    return Err(ApiError::Unknown(format!(
                        "\"{reference}\" has no forge connection, so it has no webhook to \
                         disconnect."
                    )));
                };
                api::disconnect_webhook(auth, &id).await?;
                Ok(())
            },
        );
    };

    let menu: ChildrenFn = std::sync::Arc::new(move || {
        view! {
            {(connectable && !has_webhook).then(|| view! {
                <MenuItem on_click=Callback::new(on_connect)>"Connect webhook"</MenuItem>
            })}
            {has_webhook.then(|| view! {
                <MenuItem on_click=Callback::new(on_rotate)>"Rotate webhook"</MenuItem>
                <MenuItem on_click=Callback::new(on_disconnect)>"Disconnect webhook"</MenuItem>
            })}
            {connectable.then(|| view! {
                <MenuItem on_click=Callback::new(on_import_issues)>"Import open issues"</MenuItem>
                <MenuDivider/>
            })}
            <MenuItem danger=true on_click=Callback::new(move |()| {
                deleting.set(slug.get_value());
                delete_open.set(true);
            })>
                "Delete"
            </MenuItem>
        }
        .into_any()
    });
    let row_attr = repo.slug.clone();
    let quiet = format!(
        "{} · {} · owner: {}",
        repo.forge, repo.repo_full_name, repo.team.slug
    );
    let webhook = if has_webhook {
        "webhooks"
    } else {
        "no webhooks"
    };
    let facts = vec![
        format!("{} open", repo.open_tasks),
        webhook.to_string(),
        format!("index {}", repo.code_index_build),
    ];
    let texts = filter_texts(&repo);
    let marks = attention(&repo);
    let title = repo.slug.clone();
    let repo = StoredValue::new(repo);
    let team_options = StoredValue::new(team_options);
    view! {
        <AdminRow list key=id.get_value() title quiet texts facts attention=marks menu
            attr:data-repo=row_attr>
            <RepositoryDetail repo=repo.get_value() team_options=team_options.get_value()
                busy outcome reload import_reload/>
        </AdminRow>
    }
}

/// An open repository: its state, its panels, and its forms on "Edit".
#[component]
fn RepositoryDetail(
    repo: api::Repository,
    team_options: Vec<api::Team>,
    busy: RwSignal<bool>,
    outcome: RwSignal<MutationOutcome>,
    reload: RwSignal<u32>,
    import_reload: RwSignal<u32>,
) -> impl IntoView {
    let auth = use_auth();
    let slug = StoredValue::new(repo.slug.clone());
    let editing = RwSignal::new(false);
    let edit_slug = RwSignal::new(repo.slug.clone());
    let edit_url = RwSignal::new(repo.repo_url.clone());
    let edit_branch = RwSignal::new(repo.default_branch.clone());
    // KAIROS-T-0430: forge or hand, and the values that the row has now.
    let edit_branch_source = RwSignal::new(repo.default_branch_source.clone());
    let current_branch = StoredValue::new((
        repo.default_branch_source.clone(),
        repo.default_branch.clone(),
    ));
    let default_branch_summary = repo.default_branch_summary();
    let edit_team = RwSignal::new(repo.team.slug.clone());
    let edit_description = RwSignal::new(repo.description.clone());
    let edit_code_index_build = RwSignal::new(repo.code_index_build.clone());
    let code_index_build_summary = repo.code_index_build_summary();
    let code_index_breaker_summary = repo.code_index_breaker.summary();
    let edit_code_index_summaries = RwSignal::new(repo.code_index_summaries.clone());
    let code_index_summaries_summary = repo.code_index_summaries_summary();
    let edit_site = RwSignal::new(if repo.site.enabled { "on" } else { "off" }.to_string());
    // KAIROS-T-0479: the two patterns of each forge filter field.
    let forge_filters_summary = repo.forge_filters_summary();
    let filter_inputs: Vec<(&'static str, RwSignal<String>, RwSignal<String>)> =
        crate::pages::repositories::api::FORGE_FILTER_FIELDS
            .iter()
            .map(|field| {
                let (include, exclude) = repo.forge_filter(field);
                (*field, RwSignal::new(include), RwSignal::new(exclude))
            })
            .collect();
    let filter_inputs = StoredValue::new(filter_inputs);
    let filter_refused: RwSignal<Option<api::Refusal>> = RwSignal::new(None);
    let team_slugs = StoredValue::new(
        team_options
            .into_iter()
            .map(|t| t.slug)
            .collect::<Vec<String>>(),
    );
    let refused: RwSignal<Option<api::Refusal>> = RwSignal::new(None);
    let cadence_repo = repo.clone();
    let connectable = repo.forge != "other";
    let name = format!("{} · {}", repo.forge, repo.repo_full_name);
    let repo_url = repo.repo_url.clone();
    let description = repo.description.clone();
    let documents_slug = repo.slug.clone();
    let refs_slug = repo.slug.clone();
    let code_index_slug = repo.slug.clone();
    let owner_team_slug = repo.team.slug.clone();
    // COLLIERY-T-3105: the status of the read token, never the token. The
    // field of the token starts empty and is cleared at each send.
    let credential_summary = repo.credential.summary();
    let has_token = repo.credential.set;
    let token_input = RwSignal::new(String::new());
    let token_refused: RwSignal<Option<api::Refusal>> = RwSignal::new(None);
    // KAIROS-T-0386: the write-back, never the write token. KAIROS-T-0575:
    // a GitLab repository writes its issues back.
    let write_back_summary = repo.write_back.summary();
    let has_write_token = repo.write_back.enabled;
    let has_write_back = matches!(repo.forge.as_str(), "github" | "gitlab");
    let write_token_input = RwSignal::new(String::new());
    let write_token_refused: RwSignal<Option<api::Refusal>> = RwSignal::new(None);

    let on_save = move |_| {
        let reference = slug.get_value();
        let (s, u, b, t, d, c, cs) = (
            edit_slug.get_untracked(),
            edit_url.get_untracked(),
            edit_branch.get_untracked(),
            edit_team.get_untracked(),
            edit_description.get_untracked(),
            edit_code_index_build.get_untracked(),
            edit_code_index_summaries.get_untracked(),
        );
        let site_on = edit_site.get_untracked() == "on";
        let source = edit_branch_source.get_untracked();
        let (current_source, current_branch) = current_branch.get_value();
        // The editor stays open: a refusal shows next to its field
        // (COLLIERY-T-0267). A success reads the list again, and the new
        // row has a closed editor.
        run_form_mutation(
            busy,
            outcome,
            reload,
            refused,
            &FORM_FIELDS,
            format!("Kairos changed the repository \"{s}\"."),
            async move {
                let (default_branch, default_branch_source) =
                    branch_edit(&source, &b, &current_source, &current_branch);
                api::update_repository(
                    auth,
                    &reference,
                    api::RepositoryEdit {
                        slug: Some(&s),
                        repo_url: Some(&u),
                        default_branch,
                        default_branch_source,
                        team: Some(&t),
                        description: Some(&d),
                        code_index_build: Some(&c),
                        code_index_summaries: Some(&cs),
                        site_enabled: Some(site_on),
                        forge_filters: None,
                        issue_import_interval: None,
                    },
                )
                .await
                .map(|_| ())
            },
        );
    };
    let on_save_filters = move |_| {
        let reference = slug.get_value();
        let filters: Vec<(&'static str, String, String)> = filter_inputs
            .get_value()
            .iter()
            .map(|(field, include, exclude)| {
                (*field, include.get_untracked(), exclude.get_untracked())
            })
            .collect();
        run_form_mutation(
            busy,
            outcome,
            reload,
            filter_refused,
            &FILTER_FIELDS,
            format!("Kairos changed the forge filters of \"{reference}\"."),
            async move {
                api::update_repository(
                    auth,
                    &reference,
                    api::RepositoryEdit {
                        forge_filters: Some(&filters),
                        ..Default::default()
                    },
                )
                .await
                .map(|_| ())
            },
        );
    };
    let on_set_token = move |_| {
        let reference = slug.get_value();
        let token = token_input.get_untracked();
        token_input.set(String::new());
        run_form_mutation(
            busy,
            outcome,
            reload,
            token_refused,
            &TOKEN_FIELDS,
            format!("Kairos keeps the read token of \"{reference}\"."),
            async move {
                api::set_repository_credential(auth, &reference, &token)
                    .await
                    .map(|_| ())
            },
        );
    };
    let on_set_write_token = move |_| {
        let reference = slug.get_value();
        let token = write_token_input.get_untracked();
        write_token_input.set(String::new());
        run_form_mutation(
            busy,
            outcome,
            reload,
            write_token_refused,
            &TOKEN_FIELDS,
            format!("Kairos keeps the write token of \"{reference}\". The write-back is on."),
            async move {
                api::set_repository_write_token(auth, &reference, &token)
                    .await
                    .map(|_| ())
            },
        );
    };
    let on_remove_write_token = move |_| {
        let reference = slug.get_value();
        run_mutation(
            busy,
            outcome,
            reload,
            format!("Kairos removed the write token of \"{reference}\". The write-back is off."),
            async move {
                api::remove_repository_write_token(auth, &reference)
                    .await
                    .map(|_| ())
            },
        );
    };
    let on_remove_token = move |_| {
        let reference = slug.get_value();
        run_mutation(
            busy,
            outcome,
            reload,
            format!("Kairos removed the read token of \"{reference}\"."),
            async move {
                api::remove_repository_credential(auth, &reference)
                    .await
                    .map(|_| ())
            },
        );
    };
    let on_check_token = move |_| {
        let reference = slug.get_value();
        run_mutation(
            busy,
            outcome,
            reload,
            format!("git can read \"{reference}\" with the read token."),
            async move {
                let status = api::check_repository_credential(auth, &reference).await?;
                if status.last_check_ok == Some(true) {
                    return Ok(());
                }
                // The row shows the failed check too.
                reload.update(|n| *n += 1);
                Err(ApiError::Unknown(format!(
                    "git cannot read \"{reference}\" with the read token: {}",
                    status.last_check_error.unwrap_or_default()
                )))
            },
        );
    };
    view! {
        <Stack gap="xs">
            <Group justify="between" wrap=true>
                <Anchor href=repo_url attr:target="_blank" attr:rel="noopener noreferrer">
                    {name}
                </Anchor>
                <Button variant="default" size="xs"
                    on_click=Callback::new(move |_| editing.update(|open| *open = !*open))>
                    {move || if editing.get() { "Close" } else { "Edit" }}
                </Button>
            </Group>
            {(!description.is_empty()).then(|| view! {
                <Text dimmed=true size="sm">{description}</Text>
            })}
            <Text dimmed=true size="xs" attr:data-testid="credential-status">
                {credential_summary}
            </Text>
            {has_write_back.then(|| view! {
                <Text dimmed=true size="xs" attr:data-testid="write-back-status">
                    {write_back_summary}
                </Text>
            })}
            <Text dimmed=true size="xs" attr:data-testid="default-branch-status">
                {default_branch_summary}
            </Text>
            <Text dimmed=true size="xs" attr:data-testid="code-index-build-status">
                {code_index_build_summary}
            </Text>
            <Text dimmed=true size="xs" attr:data-testid="code-index-breaker-status">
                {code_index_breaker_summary}
            </Text>
            <Text dimmed=true size="xs" attr:data-testid="code-index-summaries-status">
                {code_index_summaries_summary}
            </Text>
            <Text dimmed=true size="xs" attr:data-testid="forge-filters-status">
                {forge_filters_summary}
            </Text>
            <IssueCadence repo=cadence_repo busy outcome reload/>
            {connectable.then(|| view! {
                <IssueImportStatus slug=slug.get_value() reload=import_reload list_reload=reload/>
            })}
            <crate::pages::repositories::documents::RepositoryDocuments
                slug=documents_slug/>
            <crate::pages::repositories::refs::UnlinkedRefs slug=refs_slug/>
            <crate::pages::repositories::code_index::CodeIndexPanel
                slug=code_index_slug owner_team=owner_team_slug/>
            <Show when=move || editing.get()>
                <Stack gap="xs">
                    <Group gap="sm" wrap=true top=true>
                        <TextInput label="Slug" value=edit_slug
                                error=refusal_for(refused, "slug")/>
                        <TextInput label="URL" value=edit_url
                                error=refusal_for(refused, "repo_url")/>
                        <Select label="Default branch from" value=edit_branch_source
                            options=vec!["forge".to_string(), "hand".to_string()]/>
                        <Show when=move || edit_branch_source.get() == "hand">
                            <TextInput label="Default branch" value=edit_branch
                                    error=refusal_for(refused, "default_branch")/>
                        </Show>
                        <Select label="Owner team" value=edit_team options=team_slugs.get_value()/>
                    </Group>
                    <Group align="end" gap="sm" wrap=true>
                        <TextInput label="How to work here" value=edit_description/>
                        <Select label="Code index builder" value=edit_code_index_build
                            options=vec!["on".to_string(), "off".to_string()]/>
                        <Select label="Code index summaries" value=edit_code_index_summaries
                            options=vec!["organization".to_string(), "embedded".to_string(), "hosted".to_string()]/>
                        <Select label="Site" value=edit_site
                            options=vec!["on".to_string(), "off".to_string()]/>
                        <Button size="xs" on_click=Callback::new(on_save)>"Save"</Button>
                    </Group>
                    <About>
                        <Text dimmed=true size="xs">{URL_HINT}</Text>
                        <Text dimmed=true size="xs">{BRANCH_HINT}</Text>
                        <Text dimmed=true size="xs">{REPOSITORY_SLUG_HINT}</Text>
                        <Text dimmed=true size="xs">{CODE_INDEX_BUILD_HINT}</Text>
                        <Text dimmed=true size="xs">{CODE_INDEX_SUMMARIES_HINT}</Text>
                        <Text dimmed=true size="xs">{SITE_HINT}</Text>
                        <Text dimmed=true size="xs">{OWNER_HINT}</Text>
                        <Text dimmed=true size="xs">{TOKEN_HINT}</Text>
                        <Text dimmed=true size="xs">{FILTER_HINT}</Text>
                        {has_write_back.then(|| view! {
                            <Text dimmed=true size="xs">{WRITE_TOKEN_HINT}</Text>
                        })}
                    </About>
                    <Group align="end" gap="sm" wrap=true attr:data-testid="credential-form">
                        <TextInput
                                label=if has_token { "Replace the read token" } else { "Read token" }
                                value=token_input
                                input_type="password"
                                autocomplete="new-password"
                                spellcheck=false
                                name="read-token"
                                error=refusal_for(token_refused, "token")/>
                        <Button size="xs" on_click=Callback::new(on_set_token)>
                            {if has_token { "Replace token" } else { "Set token" }}
                        </Button>
                        {has_token.then(|| view! {
                            <Button variant="default" size="xs" on_click=Callback::new(on_check_token)>
                                "Check token"
                            </Button>
                            <Button variant="default" size="xs" bad=true
                                on_click=Callback::new(on_remove_token)>
                                "Remove token"
                            </Button>
                        })}
                    </Group>
                    <Stack gap="xs" attr:data-testid="forge-filters-form">
                        {filter_inputs.get_value().into_iter().map(|(field, include, exclude)| {
                            let include_error = refusal_for(filter_refused, filter_field(field, true));
                            let exclude_error = refusal_for(filter_refused, filter_field(field, false));
                            view! {
                                <Group align="end" gap="sm" wrap=true attr:data-filter=field>
                                    <TextInput label=format!("{field}: include") value=include
                                        spellcheck=false error=include_error/>
                                    <TextInput label=format!("{field}: exclude") value=exclude
                                        spellcheck=false error=exclude_error/>
                                </Group>
                            }
                        }).collect_view()}
                        <Group gap="sm">
                            <Button size="xs" on_click=Callback::new(on_save_filters)>
                                "Update forge filters"
                            </Button>
                        </Group>
                    </Stack>
                    {has_write_back.then(|| view! {
                        <Group align="end" gap="sm" wrap=true attr:data-testid="write-token-form">
                            <TextInput
                                    label=if has_write_token { "Replace the write token" } else { "Write token" }
                                    value=write_token_input
                                    input_type="password"
                                    autocomplete="new-password"
                                    spellcheck=false
                                    name="write-token"
                                    error=refusal_for(write_token_refused, "token")/>
                            <Button size="xs" on_click=Callback::new(on_set_write_token)>
                                {if has_write_token { "Replace write token" } else { "Set write token" }}
                            </Button>
                            {has_write_token.then(|| view! {
                                <Button variant="default" size="xs" bad=true
                                    on_click=Callback::new(on_remove_write_token)>
                                    "Remove write token"
                                </Button>
                            })}
                        </Group>
                    })}
                </Stack>
            </Show>
        </Stack>
    }
}

/// The refusal name of one pattern of a forge filter field
/// (KAIROS-T-0479): `forge_filters.<field>.<include|exclude>`.
fn filter_field(field: &str, include: bool) -> &'static str {
    let part = if include { "include" } else { "exclude" };
    FILTER_FIELDS
        .iter()
        .find(|name| {
            name.strip_prefix("forge_filters.")
                .and_then(|rest| rest.strip_suffix(part))
                .and_then(|rest| rest.strip_suffix('.'))
                == Some(field)
        })
        .copied()
        .unwrap_or("forge_filters")
}

/// What the interval of the issue import does (KAIROS-T-0670).
const CADENCE_HINT: &str = "Import open issues: Kairos takes the open issues of the repository on this interval. \
                            It needs a read token, and no webhook. Each run compares the open \
                            issues with the issues that Kairos took. An issue that is new \
                            becomes a support task.";

/// The interval of the issue import of a repository, and its sync state
/// (KAIROS-T-0670). An org admin sets it, changes it, and turns it off.
/// Another person sees it, and cannot change it. A refusal of the server
/// shows next to the select.
#[component]
fn IssueCadence(
    repo: api::Repository,
    busy: RwSignal<bool>,
    outcome: RwSignal<MutationOutcome>,
    reload: RwSignal<u32>,
) -> impl IntoView {
    let auth = use_auth();
    let whoami = crate::app::use_whoami();
    let slug = StoredValue::new(repo.slug.clone());
    let edit = RwSignal::new(repo.issue_import_interval.clone());
    let refused: RwSignal<Option<api::Refusal>> = RwSignal::new(None);
    let admin = move || matches!(whoami.get(), Some(Ok(me)) if super::gating::is_org_admin(&me));
    let locked = Signal::derive(move || !admin() || busy.get());
    let on_save = move |_| {
        let reference = slug.get_value();
        let value = edit.get_untracked();
        run_form_mutation(
            busy,
            outcome,
            reload,
            refused,
            &["issue_import_interval"],
            format!("Kairos set the import interval of \"{reference}\" to {value}."),
            async move {
                api::update_repository(
                    auth,
                    &reference,
                    api::RepositoryEdit {
                        issue_import_interval: Some(&value),
                        ..Default::default()
                    },
                )
                .await
                .map(|_| ())
            },
        );
    };
    let lines = repo.issue_sync_lines();
    view! {
        <Stack gap="xs" attr:data-testid="issue-cadence">
            <Group align="end" gap="sm" wrap=true>
                <Select label="Import open issues every" value=edit
                    options=repo.issue_import_choices()
                    disabled=locked
                    error=refusal_for(refused, "issue_import_interval")/>
                <Button size="xs" disabled=locked on_click=Callback::new(on_save)>
                    "Apply interval"
                </Button>
            </Group>
            <Stack gap="xs" attr:data-testid="issue-cadence-state">
                {lines.into_iter().map(|line| view! {
                    <Text dimmed=true size="xs">{line}</Text>
                }).collect_view()}
            </Stack>
            <About label="About the import">
                <Text dimmed=true size="xs">{CADENCE_HINT}</Text>
            </About>
            {move || (!admin()).then(|| view! {
                <Text dimmed=true size="xs" attr:data-testid="issue-cadence-readonly">
                    "Only an organization admin can change the interval."
                </Text>
            })}
        </Stack>
    }
}

/// The last import of the open issues of a repository (KAIROS-T-0487).
/// While the job waits or runs, the line reads it again every 2 seconds.
#[component]
fn IssueImportStatus(
    /// The slug of the repository.
    #[prop(into)]
    slug: String,
    /// Read the import again when this changes.
    reload: RwSignal<u32>,
    /// Read the list again when the import ends.
    list_reload: RwSignal<u32>,
) -> impl IntoView {
    let auth = use_auth();
    let slug = StoredValue::new(slug);
    let import = LocalResource::new(move || {
        auth.track_session();
        let _ = reload.get();
        async move { api::issue_import(auth, &slug.get_value()).await }
    });
    // The list reads the sync state again when the import ends
    // (KAIROS-T-0670).
    let was_open = StoredValue::new(false);
    Effect::new(move |_| {
        if let Some(Ok(Some(found))) = import.get() {
            if found.open() {
                was_open.set_value(true);
                // The row can close before the timer: then no poll goes on.
                let timer = set_timeout_with_handle(
                    move || reload.update(|n| *n += 1),
                    std::time::Duration::from_secs(2),
                );
                on_cleanup(move || {
                    if let Ok(timer) = timer {
                        timer.clear();
                    }
                });
            } else if was_open.get_value() {
                was_open.set_value(false);
                list_reload.update(|n| *n += 1);
            }
        }
    });
    view! {
        {move || match import.get() {
            Some(Ok(Some(found))) => view! {
                <Text dimmed=true size="xs" attr:data-testid="issue-import-status">
                    {found.summary()}
                </Text>
            }.into_any(),
            _ => ().into_any(),
        }}
    }
}

#[cfg(test)]
mod tests {
    /// KAIROS-T-0479: each pattern has the refusal name that the server
    /// gives.
    #[test]
    fn each_filter_pattern_has_its_refusal_name() {
        assert_eq!(
            super::filter_field("pr_author", false),
            "forge_filters.pr_author.exclude"
        );
        assert_eq!(
            super::filter_field("branch_name", true),
            "forge_filters.branch_name.include"
        );
        for field in crate::pages::repositories::api::FORGE_FILTER_FIELDS {
            assert_ne!(super::filter_field(field, true), "forge_filters");
            assert_ne!(super::filter_field(field, false), "forge_filters");
        }
    }

    /// KAIROS-T-0863: the line of a repository marks what stopped or fails,
    /// and nothing else.
    #[test]
    fn a_repository_marks_only_what_needs_a_person() {
        let with = |more: &str| super::attention(&repository(more));
        assert!(with("").is_empty());
        assert_eq!(
            with(r#","code_index_breaker":{"tripped":true}"#),
            vec!["index stopped"]
        );
        assert_eq!(
            with(r#","credential":{"set":true,"last_check_ok":false}"#),
            vec!["read token fails"]
        );
        // The builder is off: a stopped builder is no news.
        assert!(
            with(r#","code_index_build":"off","code_index_breaker":{"tripped":true}"#).is_empty()
        );
        // A token that nobody checked, and a token that is gone.
        assert!(with(r#","credential":{"set":true}"#).is_empty());
        assert!(with(r#","credential":{"set":false,"last_check_ok":false}"#).is_empty());
        // The import is off: its last error is old.
        assert!(with(r#","issue_sync":{"last_error":"x"}"#).is_empty());
        assert_eq!(
            with(r#","issue_import_interval":"1h","issue_sync":{"last_error":"x"}"#),
            vec!["import fails"]
        );
    }

    fn repository(json: &str) -> super::api::Repository {
        serde_json::from_str(&format!(
            r#"{{"id":"r1","slug":"app","forge":"github","repo_full_name":"o/app",
                "repo_url":"https://example.com/o/app","default_branch":"main",
                "team":{{"id":"t1","slug":"platform","name":"Platform"}}{json}}}"#
        ))
        .expect("decodes")
    }

    /// KAIROS-T-0670: an older server sends no sync state; the page says
    /// that the import is off.
    #[test]
    fn a_repository_with_no_sync_state_shows_the_import_off() {
        let repo = repository("");
        assert_eq!(repo.issue_import_interval, "off");
        assert_eq!(
            repo.issue_sync_lines(),
            [
                "Last complete run: none yet.",
                "Next run: none. The import is off.",
                "Issues in the record: 0. Last run: 0 listed, 0 new tasks, no run yet.",
            ]
        );
        assert_eq!(repo.issue_import_choices()[0], "off");
        assert_eq!(repo.issue_import_choices().len(), 6);
    }

    /// KAIROS-T-0670: the page shows the last complete run, the next run,
    /// the counts and the last error. An interval that the CLI set stays in
    /// the choices.
    #[test]
    fn the_sync_state_shows_the_runs_the_counts_and_the_error() {
        let repo = repository(
            r#","issue_import_interval":"90s","issue_sync":{"next_run_at":"2026-10-20T10:01:30+00:00",
                "last_run_at":"2026-10-20T10:00:00+00:00","last_run_complete":false,
                "last_complete_at":"2026-10-20T09:00:00+00:00","record_count":12,
                "last_run_listed":100,"last_run_imported":7,
                "last_error":"GitHub refused the read token (401 Unauthorized)."}"#,
        );
        assert_eq!(
            repo.issue_sync_lines(),
            [
                "Last complete run: 2026-10-20T09:00:00+00:00.",
                "Next run: 2026-10-20T10:01:30+00:00.",
                "Issues in the record: 12. Last run: 100 listed, 7 new tasks, not complete.",
                "Last error: GitHub refused the read token (401 Unauthorized).",
            ]
        );
        assert_eq!(
            repo.issue_import_choices().last().map(String::as_str),
            Some("90s")
        );
        assert_eq!(repo.issue_import_choices().len(), 7);
    }

    /// KAIROS-T-0329: the form sends the team that the select shows.
    #[test]
    fn the_form_sends_the_team_that_the_select_shows() {
        let slugs = vec!["kairos".to_string(), "skadi".to_string()];
        assert_eq!(super::form_team("", &slugs), "kairos");
        assert_eq!(super::form_team("skadi", &slugs), "skadi");
        assert_eq!(super::form_team("", &[]), "");
    }

    /// KAIROS-T-0430: a save sends a branch only when the branch is set by
    /// hand and changes; forge clears a branch set by hand.
    #[test]
    fn the_form_sends_the_branch_only_when_it_changes() {
        use super::branch_edit;
        // A repository that follows the forge, saved as it is.
        assert_eq!(branch_edit("forge", "main", "forge", "main"), (None, None));
        // Set by hand: the branch goes, also with the value of the row.
        assert_eq!(
            branch_edit("hand", "main", "forge", "main"),
            (Some("main"), None)
        );
        assert_eq!(
            branch_edit("hand", "release", "hand", "main"),
            (Some("release"), None)
        );
        // A branch set by hand, saved as it is.
        assert_eq!(branch_edit("hand", "main", "hand", "main"), (None, None));
        // Back to the forge.
        assert_eq!(
            branch_edit("forge", "main", "hand", "main"),
            (None, Some("forge"))
        );
    }
}
