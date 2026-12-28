//! The owner of a document or an ADR (KAIROS-T-0893), and the repositories
//! that a document or an ADR impacts (COLLIERY-T-0269).
//!
//! An item has two links, and they say two different things:
//!
//! - the OWNER, a team or the organization, gives the right to write the item
//!   ([`DocOwnerPanel`], KAIROS-A-0094);
//! - an IMPACTS link says which repository the item is about
//!   ([`ImpactsPanel`]). It gives no right.
//!
//! The two panels have different gates, as the server has:
//!
//! - the change of the owner is a MOVE. The person needs the right to write
//!   the documents of the owner now and of the new owner, and the creator
//!   gets no right to it. As in the move of a task, a switch can give the
//!   item a code of the new owner (COLLIERY-T-3101, COLLIERY-T-3104);
//! - an impacts link is an EDIT. The edit rule applies ([`may_edit`]).
//!
//! The server remains the authority. A refusal shows in the panel.

use aurora_dark::components::{
    Alert, Anchor, Button, Group, Panel, Pill, Select, Stack, Switch, Text,
};
use aurora_dark::frame::use_toaster;
use aurora_dark::tokens::{ApiError, token};
use leptos::prelude::*;

use super::access::may_edit;
use super::api::{self, Family, Impact};
use super::picker::{Picker, load_on_open, picker_state};
use crate::auth::use_auth;
use crate::pages::doc_owner::{
    ORGANIZATION, ORGANIZATION_LABEL, OwnerFields, OwnerSelect, may_write_docs,
};
use crate::pages::repositories;

/// The option of a picker that selects nothing.
const NO_CHOICE: &str = "";

/// The owner of a document or an ADR as the page reads it: `Ok(None)` is the
/// organization.
pub(crate) type OwnerRead = LocalResource<Result<Option<api::OwnerTeam>, ApiError>>;

/// The text after a change of the owner. Pure, host-tested.
fn moved_text(family: Family, value: &str, new_code: Option<(&str, &str)>) -> String {
    let what = if family == Family::Adr {
        "ADR"
    } else {
        "document"
    };
    let owner = if value == ORGANIZATION {
        format!("The organization owns the {what}.")
    } else {
        format!("The team {value} owns the {what}.")
    };
    match new_code {
        Some((old, new)) => {
            format!("{owner} The new code is {new}. The code {old} is retired.")
        }
        None => owner,
    }
}

/// The repositories that a picker offers for a new impacts link: each
/// live repository that the item does not impact now, as `(slug, label)`
/// in slug order. Pure, host-tested.
pub(crate) fn impact_options(
    directory: &[repositories::api::Repository],
    impacts: &[Impact],
) -> Vec<(String, String)> {
    repositories::picker_options(directory, None)
        .into_iter()
        .filter(|(slug, _)| {
            !impacts.iter().any(|impact| {
                impact.repository.archived_at.is_none() && impact.repository.slug == *slug
            })
        })
        .collect()
}

/// The owner of a document or an ADR, and the control that changes it.
#[component]
pub fn DocOwnerPanel(
    family: Family,
    #[prop(into)] code: String,
    /// The owner team of now (UUID); `None` is the organization.
    #[prop(into)]
    team_id: Signal<Option<String>>,
    /// The page's shared read of the owner team.
    owner: OwnerRead,
    /// The item is archived: each write resolves live items only.
    #[prop(into)]
    archived: Signal<bool>,
    on_moved: Callback<String>,
) -> impl IntoView {
    let auth = use_auth();
    let code = StoredValue::new(code);
    let value = RwSignal::new(NO_CHOICE.to_string());
    // COLLIERY-T-3104: the move can also give the item a code of the
    // new owner. Off by default: a move keeps the code.
    let rename = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let error: RwSignal<Option<ApiError>> = RwSignal::new(None);
    let toaster = use_toaster();
    let navigate = leptos_router::hooks::use_navigate();
    let whoami = use_context::<LocalResource<Result<crate::api::Whoami, ApiError>>>();
    // KAIROS-T-0618: the teams load when the control opens.
    let open = RwSignal::new(false);
    // The half of the rule about the owner of now. The control offers only
    // the owners that the person can write for. The server decides.
    let can_move = Memo::new(move |_| {
        whoami
            .and_then(|resource| resource.get())
            .and_then(Result::ok)
            .is_some_and(|me| team_id.with(|team| may_write_docs(&me, team.as_deref())))
    });
    // The option of the owner of now, which the control leaves out.
    let here = Signal::derive(move || match owner.get() {
        Some(Ok(Some(team))) => Some(team.slug),
        Some(Ok(None)) => Some(ORGANIZATION.to_string()),
        _ => None,
    });
    let submit: Callback<()> = Callback::new(move |()| {
        let target = value.get_untracked();
        if target == NO_CHOICE {
            return;
        }
        busy.set(true);
        error.set(None);
        let rename = rename.get_untracked();
        let navigate = navigate.clone();
        leptos::task::spawn_local(async move {
            let old = code.get_value();
            let fields = OwnerFields::of(&target);
            match api::set_doc_owner(auth, family, &old, fields, rename).await {
                // A rename: the page of the old code is not the page of
                // the item now. Go to the page of the new code.
                Ok(moved) if moved.short_code != old => {
                    toaster.success(moved_text(family, &target, Some((&old, &moved.short_code))));
                    navigate(&format!("/items/{}", moved.short_code), Default::default());
                }
                // Success reads the item again, and the panel shows the
                // new owner. The panel stays mounted (KAIROS-T-0618).
                Ok(_) => {
                    busy.set(false);
                    value.set(NO_CHOICE.to_string());
                    open.set(false);
                    on_moved.run(moved_text(family, &target, None));
                }
                Err(e) => {
                    error.set(Some(e));
                    busy.set(false);
                }
            }
        });
    });

    view! {
        <Panel title="Owner">
            <Stack gap="sm" attr:data-testid="doc-owner">
                {move || match owner.get() {
                    None => view! { <Text size="xs" dimmed=true>"Loading owner…"</Text> }.into_any(),
                    Some(Err(error)) => view! {
                        <Text size="sm" dimmed=true>{api::error_text(&error)}</Text>
                    }.into_any(),
                    Some(Ok(None)) => view! {
                        <Stack gap="xs">
                            <Text size="sm">{ORGANIZATION_LABEL}</Text>
                            <Text size="xs" dimmed=true>
                                "Only an organization admin can write it."
                            </Text>
                        </Stack>
                    }.into_any(),
                    Some(Ok(Some(team))) => view! {
                        <Stack gap="xs">
                            <Anchor href=format!("/teams/{}", team.slug)>{team.name}</Anchor>
                            <Text size="xs" dimmed=true>"Each member of the team can write it."</Text>
                        </Stack>
                    }.into_any(),
                }}
                {move || (!archived.get() && can_move.get()).then(|| {
                    view! {
                        <Group align="end" gap="sm" attr:data-testid="doc-owner-control">
                            {move || if !open.get() {
                                view! {
                                    <Button variant="default" size="xs"
                                        on_click=Callback::new(move |_| open.set(true))>
                                        "Change owner"
                                    </Button>
                                }.into_any()
                            } else {
                                view! {
                                    <OwnerSelect value label="New owner" testid="doc-owner-select"
                                        except=here/>
                                    <Switch checked=rename label="Give it a code of the new owner"/>
                                    <Button
                                        size="xs"
                                        disabled=move || busy.get() || value.get() == NO_CHOICE
                                        on_click=submit
                                    >
                                        "Set owner"
                                    </Button>
                                }.into_any()
                            }}
                        </Group>
                    }
                })}
                {move || error.get().map(|e| view! {
                    <Alert title="Kairos did not change the owner" color=token::BAD>
                        <Text size="sm">{api::error_text(&e)}</Text>
                    </Alert>
                })}
            </Stack>
        </Panel>
    }
}

/// The repositories that a document or an ADR impacts, with the add and
/// the remove of a link for a user who can edit the item.
#[component]
pub fn ImpactsPanel(
    family: Family,
    #[prop(into)] code: String,
    /// The links of the item. A signal (KAIROS-T-0618): the page stays
    /// mounted when a link changes.
    #[prop(into)]
    impacts: Signal<Vec<Impact>>,
    /// The owner team of the item: the owner of the edit rule.
    #[prop(into)]
    team_id: Signal<Option<String>>,
    /// The user id of the creator of the item.
    #[prop(into)]
    created_by: String,
    /// The item is archived: each write resolves live items only.
    #[prop(into)]
    archived: Signal<bool>,
    on_moved: Callback<String>,
) -> impl IntoView {
    let auth = use_auth();
    let code = StoredValue::new(code);
    let created_by = StoredValue::new(created_by);
    let links = impacts;
    let value = RwSignal::new(NO_CHOICE.to_string());
    let busy = RwSignal::new(false);
    let error: RwSignal<Option<ApiError>> = RwSignal::new(None);
    let whoami = use_context::<LocalResource<Result<crate::api::Whoami, ApiError>>>();
    // The edit rule (COLLIERY-T-0228). No right on a repository is part of
    // it: the link gives no right, and it takes none.
    let can_edit = Memo::new(move |_| {
        let me = whoami
            .and_then(|resource| resource.get())
            .and_then(Result::ok);
        let Some(me) = me else {
            return false;
        };
        created_by.with_value(|created_by| {
            team_id.with(|team_id| may_edit(&me, family, created_by, None, team_id.as_deref()))
        })
    });
    // KAIROS-T-0618: the repositories load when the control opens.
    let open = RwSignal::new(false);
    let directory = load_on_open(open, move || {
        auth.track_session();
        async move { repositories::api::list_repositories(auth, None).await }
    });
    let options: Memo<Vec<(String, String)>> = Memo::new(move |_| {
        let Some(Ok(directory)) = directory.get().flatten() else {
            return Vec::new();
        };
        links.with(|links| impact_options(&directory, links))
    });
    let picker = Memo::new(move |_| {
        let read = directory.get().flatten();
        picker_state(open.get(), read.as_ref(), options.with(Vec::len))
    });

    let add: Callback<()> = Callback::new(move |()| {
        let chosen = value.get_untracked();
        if chosen == NO_CHOICE {
            return;
        }
        busy.set(true);
        error.set(None);
        leptos::task::spawn_local(async move {
            match api::add_impact(auth, family, &code.get_value(), &chosen).await {
                // The panel stays mounted (KAIROS-T-0618): free it for the
                // next link.
                Ok(_) => {
                    busy.set(false);
                    value.set(NO_CHOICE.to_string());
                    on_moved.run(format!("This item impacts the repository {chosen}."));
                }
                Err(e) => {
                    error.set(Some(e));
                    busy.set(false);
                }
            }
        });
    });
    let remove: Callback<String> = Callback::new(move |slug: String| {
        busy.set(true);
        error.set(None);
        leptos::task::spawn_local(async move {
            match api::remove_impact(auth, family, &code.get_value(), &slug).await {
                Ok(()) => {
                    busy.set(false);
                    on_moved.run(format!("This item does not impact the repository {slug}."));
                }
                Err(e) => {
                    error.set(Some(e));
                    busy.set(false);
                }
            }
        });
    });

    view! {
        <Panel title="Impacts">
            <Stack gap="sm" attr:data-testid="impacts">
                {move || links.with(Vec::is_empty).then(|| view! {
                    <Text size="sm" dimmed=true>"This item impacts no repository."</Text>
                })}
                {move || links.get().into_iter().map(|impact| {
                    let slug = impact.repository.slug.clone();
                    let row = slug.clone();
                    let label = if impact.repository.repo_full_name.is_empty() {
                        slug.clone()
                    } else {
                        format!("{slug} · {}", impact.repository.repo_full_name)
                    };
                    let retired = impact.repository.archived_at.is_some();
                    view! {
                        <Group gap="sm" justify="between" attr:data-impact=row>
                            <Group gap="sm">
                                <Text size="sm">{label}</Text>
                                {retired.then(|| view! {
                                    <Pill color=token::GOLD>"repository deleted"</Pill>
                                })}
                            </Group>
                            {move || (!archived.get() && can_edit.get()).then(|| {
                                let slug = slug.clone();
                                let disabled = busy.get();
                                view! {
                                    <Button variant="default" size="xs" disabled=disabled
                                        on_click=Callback::new(move |_| remove.run(slug.clone()))>
                                        "Remove"
                                    </Button>
                                }
                            })}
                        </Group>
                    }
                }).collect_view()}
                {move || (!archived.get() && can_edit.get()).then(|| view! {
                    <Group align="end" gap="sm" attr:data-testid="impacts-add">
                        {move || match picker.get() {
                            Picker::Closed => view! {
                                <Button variant="default" size="xs"
                                    on_click=Callback::new(move |_| open.set(true))>
                                    "Add a repository"
                                </Button>
                            }.into_any(),
                            Picker::Loading => view! {
                                <Text size="xs" dimmed=true>"Loading repositories…"</Text>
                            }.into_any(),
                            Picker::Failed => view! {
                                <Text size="xs" dimmed=true>"The repositories are not available."</Text>
                            }.into_any(),
                            Picker::Empty => view! {
                                <Text size="xs" dimmed=true>"No other repository is available."</Text>
                            }.into_any(),
                            Picker::Ready => view! {
                                <Select
                                    label="Repository"
                                    option_pairs={std::iter::once((
                                        NO_CHOICE.to_string(),
                                        "(select a repository)".to_string(),
                                    ))
                                    .chain(options.get())
                                    .collect::<Vec<_>>()}
                                    value=value
                                />
                                <Button
                                    size="xs"
                                    disabled=move || busy.get() || value.get() == NO_CHOICE
                                    on_click=add
                                >
                                    "Add impacts link"
                                </Button>
                            }.into_any(),
                        }}
                    </Group>
                })}
                <Text size="xs" dimmed=true>
                    "A link says what the item is about. It gives no right on the item, and no \
                     right on the repository."
                </Text>
                {move || error.get().map(|e| view! {
                    <Alert title="Kairos did not change the link" color=token::BAD>
                        <Text size="sm">{api::error_text(&e)}</Text>
                    </Alert>
                })}
            </Stack>
        </Panel>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::repositories::api::{Repository, RepositoryTeam};

    fn slugs(targets: Vec<(String, String)>) -> Vec<String> {
        targets.into_iter().map(|(slug, _)| slug).collect()
    }

    #[test]
    fn the_text_after_a_change_names_the_owner_and_a_new_code() {
        assert_eq!(
            moved_text(Family::Document, "web", None),
            "The team web owns the document."
        );
        assert_eq!(
            moved_text(
                Family::Document,
                ORGANIZATION,
                Some(("WEB-D-0001", "ACME-D-0007"))
            ),
            "The organization owns the document. The new code is ACME-D-0007. The code \
             WEB-D-0001 is retired."
        );
    }

    fn repository(slug: &str) -> Repository {
        Repository {
            id: format!("r-{slug}"),
            slug: slug.to_string(),
            forge: "github".to_string(),
            repo_full_name: format!("acme/{slug}"),
            repo_url: format!("https://github.com/acme/{slug}"),
            default_branch: "main".to_string(),
            default_branch_source: "forge".to_string(),
            forge_branch: None,
            forge_filters: Default::default(),
            description: String::new(),
            team: RepositoryTeam {
                id: "t-platform".to_string(),
                slug: "platform".to_string(),
                name: "Platform".to_string(),
            },
            delivery_board_id: None,
            open_tasks: 0,
            has_webhook: false,
            credential: Default::default(),
            write_back: Default::default(),
            code_index_build: "on".to_string(),
            code_index_summaries: "embedded".to_string(),
            code_index_summaries_resolved: "embedded".to_string(),
            code_index_breaker: Default::default(),
            site: Default::default(),
            issue_import_interval: "off".to_string(),
            issue_sync: Default::default(),
        }
    }

    fn impact(slug: &str, archived_at: Option<&str>) -> Impact {
        Impact {
            repository: api::ImpactedRepository {
                slug: slug.into(),
                repo_full_name: format!("acme/{slug}"),
                archived_at: archived_at.map(str::to_string),
            },
        }
    }

    /// The picker offers each live repository that the item does not
    /// impact. A link to a deleted repository does not hide the live
    /// repository that has its slug now.
    #[test]
    fn the_picker_offers_the_repositories_that_the_item_does_not_impact() {
        let directory = vec![repository("fidius"), repository("hlin"), repository("weir")];
        assert_eq!(
            slugs(impact_options(&directory, &[])),
            ["fidius", "hlin", "weir"]
        );
        assert_eq!(
            slugs(impact_options(
                &directory,
                &[
                    impact("hlin", None),
                    impact("weir", Some("2026-09-01T00:00:00Z"))
                ]
            )),
            ["fidius", "weir"]
        );
        assert!(impact_options(&[], &[impact("hlin", None)]).is_empty());
    }

    /// The mirrors decode the body of the server.
    #[test]
    fn the_document_mirror_decodes_the_owner_and_the_impacts() {
        let document: api::ItemDetail = serde_json::from_value(serde_json::json!({
            "id": "d-1", "short_code": "ACME-D-0004", "title": "The vision of fidius",
            "content": "", "version": 1, "team_id": "t-1", "template_id": null,
            "lifecycle": "draft", "created_by": "u-1", "updated_by": "u-1",
            "created_at": "2026-09-29T00:00:00Z", "updated_at": "2026-09-29T00:00:00Z",
            "impacts": [{
                "relationship": "impacts", "target_kind": "repository",
                "repository": {"id": "r-1", "slug": "fidius", "forge": "github",
                               "repo_full_name": "acme/fidius"},
                "created_at": "2026-09-29T00:00:00Z"
            }]
        }))
        .expect("the mirror decodes");
        assert_eq!(document.team_id.as_deref(), Some("t-1"));
        assert_eq!(document.board_id, None);
        assert_eq!(document.column_id, None);
        assert_eq!(document.impacts, [impact("fidius", None)]);
        // A body of a task has no impacts.
        let task: api::ItemDetail = serde_json::from_value(serde_json::json!({
            "id": "t-1", "short_code": "ACME-T-0001", "title": "x", "content": "",
            "version": 1, "board_id": "b-1", "column_id": "c-1",
            "updated_at": "2026-09-29T00:00:00Z"
        }))
        .expect("the mirror decodes");
        assert!(task.impacts.is_empty());
    }
}
