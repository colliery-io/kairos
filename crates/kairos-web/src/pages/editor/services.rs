//! What the page does for the editor of the Write mode (KAIROS-T-0905): the
//! requests of "@", the people that a text can mention, the template of the
//! item, and the upload of an image. The menus and the paste are in the
//! bundle of the editor (`crates/kairos-web/editor/src/insert`), so the
//! `.wasm` stays small.

use leptos::prelude::*;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::future_to_promise;

use super::Uploader;
use crate::api;
use crate::auth::Auth;
use crate::pages::item::api::error_text;
use crate::pages::mention::{self, MentionSource};

/// Where the template of an item is (KAIROS-T-0789): the one that a document
/// came from, or the one of the item type.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TemplateOf {
    /// The template of a document.
    pub id: Option<String>,
    /// `task`, `adr`, `initiative` or `strategy`.
    pub item_type: &'static str,
    pub task_type: Option<String>,
}

/// What the page knows of the uploads of the Write mode. They are not those
/// of the Markdown mode, which stand in the text.
#[derive(Clone, Copy)]
pub(super) struct Uploads {
    pub running: RwSignal<u32>,
    pub refusals: RwSignal<Vec<String>>,
}

/// The services, as `mount` takes them. The closures must live as long as the
/// editor.
pub(super) struct Services {
    pub object: JsValue,
    _closures: Vec<Box<dyn std::any::Any>>,
}

/// `name: value` pairs as an object of JavaScript.
pub(super) fn object_of<const N: usize>(pairs: [(&str, JsValue); N]) -> JsValue {
    let object = js_sys::Object::new();
    for (name, value) in pairs {
        // A set on a new plain object cannot fail.
        let _ = js_sys::Reflect::set(&object, &name.into(), &value);
    }
    object.into()
}

pub(super) fn services(
    auth: Auth,
    people: Option<MentionSource>,
    template: Option<TemplateOf>,
    uploader: Option<Uploader>,
    uploads: Uploads,
) -> Services {
    let request = Closure::<dyn Fn(String, JsValue, JsValue) -> js_sys::Promise>::new(
        move |path: String, body: JsValue, signal: JsValue| {
            future_to_promise(async move {
                api::request_value(auth, &path, body, signal.dyn_into().ok())
                    .await
                    .map_err(|e| JsValue::from_str(&error_text(&e)))
            })
        },
    );
    let find_people = Closure::<dyn Fn(String) -> JsValue>::new(move |query: String| {
        let Some(source) = people else {
            return js_sys::Array::new().into();
        };
        source.want.run(());
        source.people.with_untracked(|people| match people {
            None => JsValue::NULL,
            Some(people) => mention::matches(people, &query)
                .iter()
                .map(|person| {
                    object_of([
                        ("user_name", person.user_name.as_str().into()),
                        ("display_name", person.display_name.as_str().into()),
                    ])
                })
                .collect::<js_sys::Array>()
                .into(),
        })
    });
    let on_uploads = Closure::<dyn Fn(JsValue)>::new(move |state: JsValue| {
        let field = |name: &str| js_sys::Reflect::get(&state, &name.into()).unwrap_or_default();
        if field("started").is_truthy() {
            let _ = uploads.refusals.try_set(Vec::new());
        }
        let refused = js_sys::Array::from(&field("refused"));
        if refused.length() > 0 {
            let _ = uploads.refusals.try_update(|all| {
                all.extend(refused.iter().filter_map(|reason| reason.as_string()));
            });
        }
        let running = field("running").as_f64().unwrap_or(0.0) as u32;
        let _ = uploads.running.try_set(running);
    });
    let upload = uploader.map(|uploader| {
        Closure::<dyn Fn(web_sys::File) -> js_sys::Promise>::new(move |file: web_sys::File| {
            let upload = uploader(file);
            future_to_promise(async move { upload.await.map(Into::into).map_err(Into::into) })
        })
    });
    let template = template.map_or(JsValue::NULL, |template| {
        object_of([
            ("id", template.id.into()),
            ("itemType", template.item_type.into()),
            ("taskType", template.task_type.into()),
        ])
    });
    let object = object_of([
        ("request", request.as_ref().clone()),
        ("people", find_people.as_ref().clone()),
        ("template", template),
        ("onUploads", on_uploads.as_ref().clone()),
        (
            "upload",
            upload
                .as_ref()
                .map_or(JsValue::UNDEFINED, |upload| upload.as_ref().clone()),
        ),
    ]);
    Services {
        object,
        _closures: vec![
            Box::new(request),
            Box::new(find_people),
            Box::new(on_uploads),
            Box::new(upload),
        ],
    }
}
