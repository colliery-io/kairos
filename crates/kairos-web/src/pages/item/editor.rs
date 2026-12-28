//! Content editing for the item detail page (KAIROS-T-0041): a thin
//! wrapper over the generalized [`crate::pages::editor::MarkdownEditor`]
//! (extracted in KAIROS-T-0086) that binds the save to the item family's
//! versioned content PATCH. All edit/preview, toolbar, and 409 merge
//! behavior lives in the shared component.

use std::rc::Rc;

use leptos::prelude::*;

use super::api::{self, Family, ItemDetail};
use crate::auth::use_auth;
use crate::pages::editor::{MarkdownEditor, Saver, ServerCopy, TemplateOf, Uploader, draft_key};

/// The editable content panel. It stays mounted while the page shows the
/// item (KAIROS-T-0618): a save gives the item that the PATCH returns to
/// the page, and a new copy from the page comes in as `server`.
#[component]
pub fn ContentEditor(
    family: Family,
    #[prop(into)] code: String,
    #[prop(into)] initial_title: String,
    #[prop(into)] initial_content: String,
    initial_version: i32,
    /// The editor renders the content instead of offering an edit that
    /// the server refuses: the item is archived (KAIROS-T-0164, ADR-20),
    /// or the person may not edit it (KAIROS-T-0581, [`super::access`]).
    #[prop(into)]
    read_only: Signal<bool>,
    /// Why the content is read-only; empty while the page does not know.
    #[prop(into)]
    read_only_reason: Signal<String>,
    /// The content of the item as the page knows it (KAIROS-T-0618).
    #[prop(into)]
    server: Signal<ServerCopy>,
    /// Fired after a successful save with the item that the PATCH
    /// returned: the page shows it and posts the notice. No read follows.
    on_saved: Callback<ItemDetail>,
    /// The terms of the dictionary of the organization (KAIROS-T-0734).
    #[prop(into)]
    terms: Signal<Vec<kairos_markdown::TermLink>>,
    /// Whether the editor is open (KAIROS-T-0835): the header of the page
    /// has the Edit button.
    editing: RwSignal<bool>,
    /// The template of the item, for the "/" menu (KAIROS-T-0905).
    template: TemplateOf,
) -> impl IntoView {
    let auth = use_auth();
    // KAIROS-T-0581: the draft is kept outside this subtree, so a reload
    // of the tab does not lose it.
    let key = draft_key(&code);
    // The item of the last save, for `on_saved` (the editor only takes
    // the version).
    let saved: StoredValue<Option<ItemDetail>, LocalStorage> = StoredValue::new_local(None);
    let saver: Saver = Rc::new(move |title, content, version| {
        let code = code.clone();
        Box::pin(async move {
            api::update_content(auth, family, &code, &title, &content, version)
                .await
                .map(|updated| {
                    let version = updated.version;
                    saved.set_value(Some(updated));
                    version
                })
        })
    });
    // KAIROS-T-0826 (KAIROS-A-0091 rule 1): the content of a task, a
    // document and an ADR takes a pasted or dropped image. An initiative
    // and a strategy do not: Kairos does not keep the images of their
    // content.
    let uploader: Option<Uploader> = takes_images(family).then(|| {
        Rc::new(move |file: web_sys::File| {
            Box::pin(async move {
                api::upload_image(auth, file)
                    .await
                    .map(|image| image.markdown)
                    .map_err(|e| api::error_text(&e))
            }) as crate::pages::editor::UploadFuture
        }) as Uploader
    });
    let on_version = Callback::new(move |_version: i32| {
        if let Some(item) = saved.try_update_value(Option::take).flatten() {
            on_saved.run(item);
        }
    });
    view! {
        <MarkdownEditor
            initial_title
            initial_content
            initial_version
            read_only
            read_only_reason
            draft_key=key
            server
            terms
            on_saved=on_version
            saver
            uploader
            template=Some(template)
            // KAIROS-T-0323: a ticket is read more than it is changed.
            start_in_preview=true
            // KAIROS-T-0836: the content reads as a page until Edit.
            read_first=true
            editing_signal=editing
        />
    }
}

/// Where the template of the item is (KAIROS-T-0905): a document names its
/// own, and each other item has the one of its type.
pub(crate) fn template_of(family: Family, item: &ItemDetail) -> TemplateOf {
    TemplateOf {
        id: item.template_id.clone(),
        item_type: family.entity_type(),
        task_type: item.task_type.clone(),
    }
}

/// Whether the content of an item of `family` takes an uploaded image
/// (KAIROS-A-0091 rule 1): a task, a document and an ADR.
pub(crate) fn takes_images(family: Family) -> bool {
    matches!(family, Family::Task | Family::Document | Family::Adr)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// KAIROS-T-0826: the editor of an initiative and of a strategy has no
    /// upload.
    #[test]
    fn only_a_task_a_document_and_an_adr_take_images() {
        assert!(takes_images(Family::Task));
        assert!(takes_images(Family::Document));
        assert!(takes_images(Family::Adr));
        assert!(!takes_images(Family::Initiative));
        assert!(!takes_images(Family::Strategy));
    }
}
