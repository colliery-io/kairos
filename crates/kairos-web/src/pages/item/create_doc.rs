//! Create-from-template (KAIROS-T-0041, per KAIROS-A-0003): from a
//! workflow item, create a supporting document stamped from a template.
//! The picker previews the selected template's starter content (rendered
//! markdown) and lists its declared metadata fields (type, defaults,
//! required) — exactly what `POST /api/documents` will stamp. The new
//! document attaches to this item via the `supports` edge (the T-0018
//! parent contract) and the page navigates to its detail route.
//!
//! KAIROS-A-0094: each document names its OWNER, a team or the organization,
//! and its code gets the prefix of that owner. The form has an owner picker
//! ([`OwnerSelect`]). It starts with no owner: the person must select one.
//! Until then, the create button is disabled. The server has no default.

use aurora_dark::components::{
    Alert, Button, Empty, ErrorState, Group, Loading, Panel, Pill, Select, Text, TextInput,
};
use aurora_dark::frame::Modal;
use aurora_dark::tokens::token;
use leptos::prelude::*;
use leptos_router::hooks::use_navigate;

use super::api::{self, CreateDocumentBody, TemplateSummary};
use super::markdown;
use crate::auth::use_auth;
use crate::pages::doc_owner::{OwnerFields, OwnerSelect};

/// The "New document" dialog. `open` is owned by the page header button.
/// COLLIERY-T-1836: an Aurora `Modal` (xl: the picker and the preview side
/// by side). It renders its body only while it is open.
#[component]
pub fn CreateDocumentDialog(
    /// Short code of the workflow item that will parent the document.
    #[prop(into)]
    parent_code: String,
    open: RwSignal<bool>,
) -> impl IntoView {
    let parent_code = StoredValue::new(parent_code);

    view! {
        <Modal
            open
            title=format!("New document supporting {}", parent_code.get_value())
            size="xl"
        >
            <TemplatePicker parent_code=parent_code.get_value()/>
        </Modal>
    }
}

/// Template list + preview + create form (own component so its resources
/// only exist while the dialog is open).
#[component]
fn TemplatePicker(#[prop(into)] parent_code: String) -> impl IntoView {
    let auth = use_auth();
    let reload = RwSignal::new(0u32);
    let templates = LocalResource::new(move || {
        auth.track_session();
        let _ = reload.get();
        api::fetch_templates(auth)
    });
    let retry = Callback::new(move |_| reload.update(|n| *n += 1));
    let parent_code = StoredValue::new(parent_code);

    view! {
        {move || match templates.get() {
            None => view! { <Loading label="Loading templates…"/> }.into_any(),
            Some(Err(error)) => view! { <ErrorState error on_retry=retry/> }.into_any(),
            Some(Ok(templates)) if templates.is_empty() => view! {
                <Empty message="No templates yet — create them from Admin."/>
            }.into_any(),
            Some(Ok(templates)) => view! {
                <TemplateForm templates parent_code=parent_code.get_value()/>
            }.into_any(),
        }}
    }
}

/// The picker itself: select a template, preview it, name the document,
/// create.
#[component]
fn TemplateForm(
    templates: Vec<TemplateSummary>,
    #[prop(into)] parent_code: String,
) -> impl IntoView {
    let auth = use_auth();
    let parent_code = StoredValue::new(parent_code);
    let owner = RwSignal::new(String::new());
    let title = RwSignal::new(String::new());
    let selected_id = RwSignal::new(templates[0].id.clone());
    let creating = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);

    // The declared-fields + content preview for the selected template.
    let detail = LocalResource::new(move || {
        auth.track_session();
        api::fetch_template_detail(auth, selected_id.get())
    });

    let template_options: Vec<(String, String)> = templates
        .iter()
        .map(|template| (template.id.clone(), template.name.clone()))
        .collect();

    let navigate = use_navigate();
    let create = move |_: ()| {
        if creating.get_untracked() {
            return;
        }
        let document_title = title.get_untracked().trim().to_string();
        if document_title.is_empty() {
            error.set(Some("Give the document a title.".to_string()));
            return;
        }
        let owner = owner.get_untracked();
        if owner.is_empty() {
            error.set(Some(
                "The document has no owner. Select an owner.".to_string(),
            ));
            return;
        }
        creating.set(true);
        error.set(None);
        let navigate = navigate.clone();
        leptos::task::spawn_local(async move {
            let body = CreateDocumentBody {
                title: document_title,
                template_id: selected_id.get_untracked(),
                owner: OwnerFields::of(&owner),
                parent_short_code: Some(parent_code.get_value()),
            };
            match api::create_document(auth, &body).await {
                Ok(created) => navigate(
                    &format!("/items/{}", created.short_code),
                    Default::default(),
                ),
                Err(e) => {
                    creating.set(false);
                    error.set(Some(api::error_text(&e)));
                }
            }
        });
    };

    view! {
        <div class="kairos-template-form">
            {move || error.get().map(|message| view! {
                <Alert title="Could not create the document" color=token::BAD>
                    <Text size="sm" dimmed=true>{message}</Text>
                </Alert>
            })}
            <Group gap="sm" top=true>
                <div class="kairos-template-form__controls">
                    <Select label="Template" option_pairs=template_options value=selected_id/>
                    <TextInput label="Document title" placeholder="e.g. PRD: Portal sign-up flow" value=title/>
                    <OwnerSelect value=owner label="Owner" testid="create-document-owner"/>
                    <Text size="xs" dimmed=true>
                        "The members of the owner team can write the document. The code of the \
                         document gets the prefix of the owner."
                    </Text>
                    <Button
                        loading=creating
                        loading_label="Creating…"
                        disabled=Signal::derive(move || owner.get().is_empty())
                        on_click=Callback::new(create)
                    >
                        "Create document"
                    </Button>
                    <Text size="xs" dimmed=true>
                        "The document starts with the content of the template, and with the default of each declared field."
                    </Text>
                </div>
                <div class="kairos-template-form__preview">
                    {move || match detail.get() {
                        None => view! { <Loading label="Loading template…"/> }.into_any(),
                        Some(Err(error)) => view! { <ErrorState error/> }.into_any(),
                        Some(Ok(template)) => {
                            let content_html = markdown::to_html(&template.content);
                            let fields = template.metadata;
                            view! {
                                {(!fields.is_empty()).then(|| view! {
                                    <Panel title="Declared fields">
                                        {fields.into_iter().map(|field| view! {
                                            <Group gap="sm" justify="between">
                                                <Text size="sm">{field.name}</Text>
                                                <Group gap="sm">
                                                    {field.default_value.map(|default| view! {
                                                        <Text size="xs" dimmed=true>{format!("default: {default}")}</Text>
                                                    })}
                                                    {field.required.then(|| view! {
                                                        <Pill color=token::GOLD>"required"</Pill>
                                                    })}
                                                    <Pill color=token::VIOLET>{field.field_type}</Pill>
                                                </Group>
                                            </Group>
                                        }).collect_view()}
                                    </Panel>
                                })}
                                <Panel title="Content preview">
                                    <div
                                        class="kairos-markdown kairos-markdown--preview"
                                        inner_html=content_html
                                    ></div>
                                </Panel>
                            }.into_any()
                        }
                    }}
                </div>
            </Group>
        </div>
    }
}
