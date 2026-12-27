//! `/admin/templates` — document template CRUD (KAIROS-T-0043, A-0003):
//! starter markdown content plus the metadata fields a template stamps at
//! create-from-template time (associations reference metadata-definition
//! slugs; the association list is replaced wholesale on save).
//!
//! KAIROS-T-0864: one line for each template, which opens its form in place
//! ([`super::row_list`]). "Delete" is in its menu and asks first.

use aurora_dark::components::{
    Button, ConfirmDialog, Empty, ErrorState, Group, Loading, MenuItem, PageHeader, Panel, Select,
    Stack, Switch, Text, TextInput, Textarea,
};
use aurora_dark::frame::{Toaster, use_toaster};
use aurora_dark::tokens::ApiError;
use leptos::prelude::*;

use super::api;
use super::row_list::{About, AdminRow, Composer, FormToggle, NoMatch, RowFilter, RowList};
use super::{MutationNotice, MutationOutcome, SLUG_HINT, run_mutation};
use crate::auth::use_auth;

/// One editable metadata-association row (definition slug + default +
/// required). Signals per field so rows edit independently.
#[derive(Clone, Copy)]
struct EntryRow {
    slug: RwSignal<String>,
    default_value: RwSignal<String>,
    required: RwSignal<bool>,
}

impl EntryRow {
    fn new(slug: &str, default_value: &str, required: bool) -> Self {
        Self {
            slug: RwSignal::new(slug.to_string()),
            default_value: RwSignal::new(default_value.to_string()),
            required: RwSignal::new(required),
        }
    }

    fn to_entry(self) -> api::TemplateMetadataEntry {
        let default_value = self.default_value.get_untracked();
        api::TemplateMetadataEntry {
            definition_slug: self.slug.get_untracked(),
            default_value: (!default_value.is_empty()).then_some(default_value),
            required: self.required.get_untracked(),
        }
    }
}

/// The metadata-association editor: rows of definition-slug pickers.
#[component]
fn AssociationsEditor(
    rows: RwSignal<Vec<EntryRow>>,
    definition_slugs: Memo<Vec<String>>,
) -> impl IntoView {
    view! {
        <Stack gap="xs">
            <Text dimmed=true size="sm">
                "A new document from this template gets these metadata fields:"
            </Text>
            {move || rows.get().into_iter().enumerate().map(|(index, row)| {
                let mut options = definition_slugs.get();
                options.insert(0, String::new());
                view! {
                    <Group align="end" gap="sm" wrap=true>
                        <Select label="Definition" options value=row.slug/>
                        <TextInput label="Default (optional)" value=row.default_value/>
                        <Switch checked=row.required label="required"/>
                        <Button variant="subtle" size="xs"
                            on_click=Callback::new(move |_| {
                                rows.update(|list| { list.remove(index); });
                            })>
                            "Remove field"
                        </Button>
                    </Group>
                }
            }).collect_view()}
            <Group>
                <Button variant="default" size="xs"
                    on_click=Callback::new(move |_| {
                        rows.update(|list| list.push(EntryRow::new("", "", false)));
                    })>
                    "Add metadata field"
                </Button>
            </Group>
        </Stack>
    }
}

/// `/admin/templates`.
#[component]
pub fn AdminTemplatesPage() -> impl IntoView {
    let auth = use_auth();
    let toaster = use_toaster();
    let reload = RwSignal::new(0u32);
    let outcome: RwSignal<MutationOutcome> = RwSignal::new(None);
    let busy = RwSignal::new(false);

    let templates = LocalResource::new(move || {
        auth.track_session();
        reload.get();
        api::list_templates(auth)
    });
    let definitions = LocalResource::new(move || {
        auth.track_session();
        reload.get();
        api::list_definitions(auth)
    });
    let definition_slugs = Memo::new(move |_| {
        definitions
            .get()
            .and_then(|result| result.ok())
            .map(|list| {
                list.into_iter()
                    .map(|definition| definition.slug)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    });
    let list = RowList::new();
    let creating = RwSignal::new(false);
    // The template that "Delete" asks about: its id and its name.
    let deleting = RwSignal::new((String::new(), String::new()));
    let delete_open = RwSignal::new(false);
    let on_delete = move |()| {
        let (id, name) = deleting.get_untracked();
        delete_open.set(false);
        run_mutation(
            busy,
            outcome,
            reload,
            format!("Kairos deleted the template \"{name}\"."),
            async move { api::delete_template(auth, &id).await.map(|_| ()) },
        );
    };

    // Create form.
    let name = RwSignal::new(String::new());
    let slug = RwSignal::new(String::new());
    let content = RwSignal::new(String::new());
    let entries = RwSignal::new(Vec::<EntryRow>::new());

    let on_create = move |_| {
        let (n, s, c) = (
            name.get_untracked(),
            slug.get_untracked(),
            content.get_untracked(),
        );
        let metadata: Vec<api::TemplateMetadataEntry> = entries
            .get_untracked()
            .into_iter()
            .map(EntryRow::to_entry)
            .filter(|entry| !entry.definition_slug.is_empty())
            .collect();
        run_mutation(
            busy,
            outcome,
            reload,
            format!("Kairos made the template \"{n}\"."),
            async move {
                api::create_template(auth, &n, &s, &c, &metadata).await?;
                show_warnings(toaster);
                Ok(())
            },
        );
    };

    view! {
        <PageHeader title="Templates" sub="The first content and the metadata fields of a \
                                           new document." right=Box::new(move || view! {
            <FormToggle open=creating new="New template"/>
        }.into_any())/>
        <Stack gap="md">
            <MutationNotice outcome/>
            <Composer open=creating>
            <Panel title="Create template">
                <Stack gap="sm">
                    <Group gap="sm" wrap=true top=true>
                        <TextInput label="Name" value=name placeholder="e.g. PRD"/>
                        <TextInput label="Slug" value=slug placeholder="e.g. prd"/>
                    </Group>
                    <About>
                        <Text dimmed=true size="xs" attr:data-testid="slug-rule">{SLUG_HINT}</Text>
                    </About>
                    <Textarea label="Starter content (markdown)" value=content rows=6/>
                    <AssociationsEditor rows=entries definition_slugs/>
                    <Group>
                        <Button on_click=Callback::new(on_create)>"Create template"</Button>
                    </Group>
                </Stack>
            </Panel>
            </Composer>
            <Panel title="All templates">
                <RowFilter list label="Find a template by its name"/>
                {move || match templates.get() {
                    None => view! { <Loading/> }.into_any(),
                    Some(Err(error)) => view! {
                        <ErrorState error on_retry=Callback::new(move |_| reload.update(|n| *n += 1))/>
                    }.into_any(),
                    Some(Ok(items)) if items.is_empty() => view! {
                        <Empty message="The organization has no templates. Select New template to make one."/>
                    }.into_any(),
                    Some(Ok(items)) => view! {
                        <NoMatch list texts=items.iter().map(filter_texts).collect()/>
                        {items.into_iter().map(|template| {
                            view! {
                                <TemplateRow template busy outcome reload list deleting delete_open
                                    definition_slugs/>
                            }
                        }).collect_view()}
                    }.into_any(),
                }}
            </Panel>
        </Stack>
        <ConfirmDialog
            open=delete_open
            title=Signal::derive(move || format!("Delete the template {}?", deleting.get().1))
            confirm_label="Delete"
            busy=busy
            on_confirm=Callback::new(on_delete)
        >
            <Text size="sm">
                "You cannot get the template back. The documents that came from it keep their text."
            </Text>
        </ConfirmDialog>
    }
}

/// Show the warnings of the write: a slug that breaks the rule gives one
/// until 0.30.0 refuses it (KAIROS-T-0884).
fn show_warnings(toaster: Toaster) {
    for warning in crate::api::take_warnings() {
        toaster.warning(warning);
    }
}

/// The texts that the filter reads. Pure.
fn filter_texts(template: &api::Template) -> Vec<String> {
    vec![template.name.clone(), template.slug.clone()]
}

/// One template: its line, its menu, and its form while it is open.
#[component]
fn TemplateRow(
    template: api::Template,
    busy: RwSignal<bool>,
    outcome: RwSignal<MutationOutcome>,
    reload: RwSignal<u32>,
    list: RowList,
    deleting: RwSignal<(String, String)>,
    delete_open: RwSignal<bool>,
    definition_slugs: Memo<Vec<String>>,
) -> impl IntoView {
    let texts = filter_texts(&template);
    let api::Template {
        id,
        name,
        slug,
        is_system_default,
    } = template;
    let facts = if is_system_default {
        vec!["system default".to_string()]
    } else {
        Vec::new()
    };
    let (key, title) = (id.clone(), name.clone());
    let entry = StoredValue::new((id, name));
    let menu: ChildrenFn = std::sync::Arc::new(move || {
        view! {
            <MenuItem danger=true on_click=Callback::new(move |()| {
                deleting.set(entry.get_value());
                delete_open.set(true);
            })>
                "Delete"
            </MenuItem>
        }
        .into_any()
    });
    view! {
        <AdminRow list key title quiet=slug texts facts menu>
            <TemplateDetail id=entry.get_value().0 busy outcome reload definition_slugs/>
        </AdminRow>
    }
}

/// An open template: it reads the content and the fields, which the list
/// does not have, then shows the form. A change of any template reads the
/// list again, and then each open form starts from the server again.
#[component]
fn TemplateDetail(
    id: String,
    busy: RwSignal<bool>,
    outcome: RwSignal<MutationOutcome>,
    reload: RwSignal<u32>,
    definition_slugs: Memo<Vec<String>>,
) -> impl IntoView {
    let auth = use_auth();
    let detail: RwSignal<Option<Result<api::TemplateDetail, ApiError>>> = RwSignal::new(None);
    let id = StoredValue::new(id);
    let load = move || {
        let id = id.get_value();
        detail.set(None);
        leptos::task::spawn_local(async move {
            // The row can close before the answer.
            detail.try_set(Some(api::template_detail(auth, &id).await));
        });
    };
    load();
    move || match detail.get() {
        None => view! { <Loading/> }.into_any(),
        Some(Err(error)) => view! {
            <ErrorState error on_retry=Callback::new(move |_| load())/>
        }
        .into_any(),
        Some(Ok(detail)) => view! {
            <TemplateForm detail busy outcome reload definition_slugs/>
        }
        .into_any(),
    }
}

/// The form of a template. A refusal of the server keeps it, with its text.
#[component]
fn TemplateForm(
    detail: api::TemplateDetail,
    busy: RwSignal<bool>,
    outcome: RwSignal<MutationOutcome>,
    reload: RwSignal<u32>,
    definition_slugs: Memo<Vec<String>>,
) -> impl IntoView {
    let auth = use_auth();
    let toaster = use_toaster();
    let template_id = StoredValue::new(detail.id);
    let edit_name = RwSignal::new(detail.name);
    let edit_slug = RwSignal::new(detail.slug);
    let edit_content = RwSignal::new(detail.content);
    let edit_entries = RwSignal::new(
        detail
            .metadata
            .iter()
            .map(|field| {
                EntryRow::new(
                    &field.slug,
                    field.default_value.as_deref().unwrap_or(""),
                    field.required,
                )
            })
            .collect::<Vec<_>>(),
    );

    let on_save = move |_| {
        let id = template_id.get_value();
        let (n, s, c) = (
            edit_name.get_untracked(),
            edit_slug.get_untracked(),
            edit_content.get_untracked(),
        );
        let metadata: Vec<api::TemplateMetadataEntry> = edit_entries
            .get_untracked()
            .into_iter()
            .map(EntryRow::to_entry)
            .filter(|entry| !entry.definition_slug.is_empty())
            .collect();
        run_mutation(
            busy,
            outcome,
            reload,
            format!("Kairos changed the template \"{n}\"."),
            async move {
                api::update_template(auth, &id, &n, &s, &c, &metadata).await?;
                show_warnings(toaster);
                Ok(())
            },
        );
    };
    view! {
        <Stack gap="sm">
            <Group gap="sm" wrap=true top=true>
                <TextInput label="Name" value=edit_name/>
                <TextInput label="Slug" value=edit_slug/>
            </Group>
            <About>
                <Text dimmed=true size="xs" attr:data-testid="slug-rule">{SLUG_HINT}</Text>
            </About>
            <Textarea label="Content (markdown)" value=edit_content rows=8/>
            <AssociationsEditor rows=edit_entries definition_slugs/>
            <Group>
                <Button size="xs" on_click=Callback::new(on_save)>"Save template"</Button>
            </Group>
        </Stack>
    }
}
