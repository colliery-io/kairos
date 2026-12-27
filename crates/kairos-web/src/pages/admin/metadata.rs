//! `/admin/metadata` — metadata definition CRUD (KAIROS-T-0043, A-0003):
//! typed fields (`string` / `enum` / `date`) items can carry; enum
//! definitions get an option-list editor (the server requires non-empty
//! options for enums and forbids them otherwise — 422 `VALIDATION`).
//!
//! KAIROS-T-0888: one line for each definition, which opens its form in
//! place ([`super::row_list`]). "Delete" is in its menu and asks first.

use aurora_dark::components::{
    Button, ConfirmDialog, Empty, ErrorState, Group, Loading, MenuItem, PageHeader, Panel, Pill,
    Select, Stack, Text, TextInput,
};
use aurora_dark::frame::use_toaster;
use aurora_dark::tokens::token;
use leptos::prelude::*;

use super::api;
use super::row_list::{About, AdminRow, Composer, FormToggle, NoMatch, RowFilter, RowList};
use super::{MutationNotice, MutationOutcome, SLUG_HINT, run_mutation, show_warnings};
use crate::auth::use_auth;

const FIELD_TYPES: [&str; 3] = ["string", "enum", "date"];

/// A reusable enum-option list editor over one `RwSignal<Vec<String>>`.
#[component]
fn EnumOptionsEditor(options: RwSignal<Vec<String>>) -> impl IntoView {
    let draft = RwSignal::new(String::new());
    let on_add = move |_| {
        let option = draft.get_untracked().trim().to_string();
        if option.is_empty() {
            return;
        }
        options.update(|list| {
            if !list.contains(&option) {
                list.push(option);
            }
        });
        draft.set(String::new());
    };
    view! {
        <Stack gap="xs">
            <Text dimmed=true size="sm">"Values, one or more, in display order:"</Text>
            <Group gap="xs" wrap=true>
                {move || options.get().into_iter().enumerate().map(|(index, option)| {
                    view! {
                        <Group gap="xs">
                            <Pill color=token::TEAL>{option}</Pill>
                            <Button variant="subtle" size="xs"
                                on_click=Callback::new(move |_| {
                                    options.update(|list| { list.remove(index); });
                                })>
                                "×"
                            </Button>
                        </Group>
                    }
                }).collect_view()}
            </Group>
            <Group align="end" gap="sm">
                <TextInput value=draft placeholder="New option"/>
                <Button variant="default" size="xs" on_click=Callback::new(on_add)>
                    "Add option"
                </Button>
            </Group>
        </Stack>
    }
}

/// `/admin/metadata`.
#[component]
pub fn AdminMetadataPage() -> impl IntoView {
    let auth = use_auth();
    let toaster = use_toaster();
    let reload = RwSignal::new(0u32);
    let outcome: RwSignal<MutationOutcome> = RwSignal::new(None);
    let busy = RwSignal::new(false);

    let definitions = LocalResource::new(move || {
        auth.track_session();
        reload.get();
        api::list_definitions(auth)
    });

    // Create form.
    let name = RwSignal::new(String::new());
    let slug = RwSignal::new(String::new());
    let field_type = RwSignal::new("string".to_string());
    let enum_options = RwSignal::new(Vec::<String>::new());

    let on_create = move |_| {
        let (n, s, t) = (
            name.get_untracked(),
            slug.get_untracked(),
            field_type.get_untracked(),
        );
        let options = if t == "enum" {
            enum_options.get_untracked()
        } else {
            Vec::new()
        };
        run_mutation(
            busy,
            outcome,
            reload,
            format!("Kairos made the definition \"{n}\" ({t})."),
            async move {
                api::create_definition(auth, &n, &s, &t, &options).await?;
                show_warnings(toaster);
                Ok(())
            },
        );
    };

    let creating = RwSignal::new(false);
    let rows = RowList::new();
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
            format!("Kairos deleted the definition \"{name}\"."),
            async move { api::delete_definition(auth, &id).await.map(|_| ()) },
        );
    };

    view! {
        <PageHeader title="Metadata definitions" sub="The typed fields that an item can have."
            right=Box::new(move || view! {
                <FormToggle open=creating new="New definition"/>
            }.into_any())/>
        <Stack gap="md">
            <MutationNotice outcome/>
            <Composer open=creating>
            <Panel title="Create definition">
                <Stack gap="sm">
                    <Group gap="sm" wrap=true top=true>
                        <TextInput label="Name" value=name placeholder="e.g. Priority"/>
                        <TextInput label="Slug" value=slug placeholder="e.g. priority"/>
                        <Select label="Type"
                            options={FIELD_TYPES.iter().map(|t| t.to_string()).collect::<Vec<_>>()}
                            value=field_type/>
                    </Group>
                    <About>
                        <Text dimmed=true size="xs" attr:data-testid="slug-rule">{SLUG_HINT}</Text>
                    </About>
                    <Show when=move || field_type.get() == "enum">
                        <EnumOptionsEditor options=enum_options/>
                    </Show>
                    <Group>
                        <Button on_click=Callback::new(on_create)>"Create definition"</Button>
                    </Group>
                </Stack>
            </Panel>
            </Composer>
            <Panel title="Definitions">
                <RowFilter list=rows label="Find a definition by its name, its type or a value"/>
                {move || match definitions.get() {
                    None => view! { <Loading/> }.into_any(),
                    Some(Err(error)) => view! {
                        <ErrorState error on_retry=Callback::new(move |_| reload.update(|n| *n += 1))/>
                    }.into_any(),
                    Some(Ok(list)) if list.is_empty() => view! {
                        <Empty message="The organization has no metadata definitions. Select New definition to make one."/>
                    }.into_any(),
                    Some(Ok(list)) => view! {
                        <NoMatch list=rows texts=list.iter().map(filter_texts).collect()/>
                        {list.into_iter().map(|definition| {
                            view! {
                                <DefinitionRow definition busy outcome reload list=rows deleting
                                    delete_open/>
                            }
                        }).collect_view()}
                    }.into_any(),
                }}
            </Panel>
        </Stack>
        <ConfirmDialog
            open=delete_open
            title=Signal::derive(move || format!("Delete the definition {}?", deleting.get().1))
            confirm_label="Delete"
            busy=busy
            on_confirm=Callback::new(on_delete)
        >
            <Text size="sm">
                "You cannot undo the delete. Kairos refuses it while an item or a template uses \
                 the field."
            </Text>
        </ConfirmDialog>
    }
}

/// The texts that the filter reads. Pure.
fn filter_texts(definition: &api::MetadataDefinition) -> Vec<String> {
    let mut texts = vec![
        definition.name.clone(),
        definition.slug.clone(),
        definition.field_type.clone(),
    ];
    texts.extend(definition.enum_options.iter().cloned());
    texts
}

/// One definition: its line, its menu, and its form while it is open.
#[component]
fn DefinitionRow(
    definition: api::MetadataDefinition,
    busy: RwSignal<bool>,
    outcome: RwSignal<MutationOutcome>,
    reload: RwSignal<u32>,
    list: RowList,
    deleting: RwSignal<(String, String)>,
    delete_open: RwSignal<bool>,
) -> impl IntoView {
    let texts = filter_texts(&definition);
    let definition = StoredValue::new(definition);
    let menu: ChildrenFn = std::sync::Arc::new(move || {
        view! {
            <MenuItem danger=true on_click=Callback::new(move |()| {
                deleting.set(definition.with_value(|one| (one.id.clone(), one.name.clone())));
                delete_open.set(true);
            })>
                "Delete"
            </MenuItem>
        }
        .into_any()
    });
    let (key, title, quiet, facts) = definition.with_value(|one| {
        // The values of an enum in their order: the scale.
        let quiet = if one.enum_options.is_empty() {
            one.slug.clone()
        } else {
            format!("{} · {}", one.slug, one.enum_options.join(", "))
        };
        let mut facts = vec![one.field_type.clone()];
        if one.is_system_default {
            facts.push("system default".to_string());
        }
        (one.id.clone(), one.name.clone(), quiet, facts)
    });
    view! {
        <AdminRow list key title quiet texts facts menu>
            <DefinitionForm definition=definition.get_value() busy outcome reload/>
        </AdminRow>
    }
}

/// The form of an open definition: its name, its slug, and the values of an
/// enum.
#[component]
fn DefinitionForm(
    definition: api::MetadataDefinition,
    busy: RwSignal<bool>,
    outcome: RwSignal<MutationOutcome>,
    reload: RwSignal<u32>,
) -> impl IntoView {
    let auth = use_auth();
    let toaster = use_toaster();
    let definition_id = StoredValue::new(definition.id.clone());
    let is_enum = definition.field_type == "enum";
    let edit_name = RwSignal::new(definition.name.clone());
    let edit_slug = RwSignal::new(definition.slug.clone());
    let edit_options = RwSignal::new(definition.enum_options.clone());

    let on_save = move |_| {
        let id = definition_id.get_value();
        let (n, s) = (edit_name.get_untracked(), edit_slug.get_untracked());
        let options = is_enum.then(|| edit_options.get_untracked());
        // A refusal keeps the text. A success reads the list again, and the
        // entry stays open with the saved values.
        run_mutation(
            busy,
            outcome,
            reload,
            format!("Kairos changed the definition \"{n}\"."),
            async move {
                api::update_definition(auth, &id, &n, &s, options.as_deref()).await?;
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
            {is_enum.then(|| view! {
                <EnumOptionsEditor options=edit_options/>
            })}
            <Group>
                <Button size="xs" on_click=Callback::new(on_save)>"Save"</Button>
            </Group>
        </Stack>
    }
}
