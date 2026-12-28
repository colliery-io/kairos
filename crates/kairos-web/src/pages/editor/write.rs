//! The Write mode of the content editor (KAIROS-T-0904): the vendored
//! editor (`vendor/editor`) in an element that Leptos does not render into.
//!
//! The page holds the text in the signal `content`, and [`Writer`] keeps the
//! two in step:
//!
//! - The editor tells of an edit a short time after it (a read costs about
//!   0.3 s on 50 KB, so no key reads the text). [`Writer::pull`] reads the
//!   text now: before a save, before the page replaces the text, and before
//!   the editor goes away.
//!   A read can fail. Then `content` is older than what the person sees:
//!   `unread` is true, and the page saves and replaces nothing.
//! - When the page puts another text in `content`, the editor shows it.
//!
//! `unsure` says that `content` can have a change that the person did not
//! make. It goes with the text to the Markdown mode and to the stored draft,
//! so no way round the question before a save exists.

use std::cell::Cell;
use std::rc::Rc;

use aurora_dark::components::Text;
use leptos::prelude::*;
use wasm_bindgen::prelude::*;

use super::services::{Services, Uploads, object_of};

#[wasm_bindgen]
extern "C" {
    /// `index.html` has this function, and the names of the files.
    #[wasm_bindgen(catch, js_name = kairosLoadEditor)]
    async fn load_editor() -> Result<JsValue, JsValue>;

    #[wasm_bindgen(catch, js_namespace = KairosEditor, js_name = mount)]
    async fn mount_editor(
        element: &web_sys::Element,
        options: &JsValue,
    ) -> Result<JsValue, JsValue>;

    /// What `mount` gives (`editor/src/index.js`).
    type EditorHandle;
    #[wasm_bindgen(method, catch)]
    fn get(this: &EditorHandle) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(method, catch)]
    fn set(this: &EditorHandle, markdown: &str) -> Result<(), JsValue>;
    #[wasm_bindgen(method, catch)]
    async fn destroy(this: &EditorHandle) -> Result<JsValue, JsValue>;
}

/// What the page says when the files of the editor do not load, or when the
/// editor cannot show the text.
const CANNOT_OPEN: &str =
    "Kairos could not open the Write mode. You can edit the text as Markdown.";

/// The text of the editor, and whether only the edit of the person changed.
struct Reading {
    text: String,
    sure: bool,
}

/// `{ text, sure }` of the editor. A missing `sure` is not sure.
fn reading_of(result: &JsValue) -> Option<Reading> {
    let field = |name: &str| js_sys::Reflect::get(result, &name.into()).ok();
    Some(Reading {
        text: field("text")?.as_string()?,
        sure: field("sure").and_then(|sure| sure.as_bool()) == Some(true),
    })
}

/// An editor on the page.
struct Mounted {
    handle: EditorHandle,
    /// The editor calls it, so it must live as long as the editor.
    on_change: Closure<dyn FnMut(JsValue)>,
    services: Services,
}

/// Take an editor away. Its last calls can come until `destroy` ends.
fn destroy(mounted: Mounted) {
    leptos::task::spawn_local(async move {
        let _ = mounted.handle.destroy().await;
        drop((mounted.on_change, mounted.services));
    });
}

/// The text of the page and the editor that shows it. The page makes one,
/// and it outlives the editor: each switch to the Write mode mounts a new
/// editor.
#[derive(Clone, Copy)]
pub(super) struct Writer {
    content: RwSignal<String>,
    unsure: RwSignal<bool>,
    /// Why the Write mode did not open.
    failed: RwSignal<Option<String>>,
    /// The editor has a text that the page could not read.
    unread: RwSignal<bool>,
    mounted: StoredValue<Option<Mounted>, LocalStorage>,
    /// The text that the editor and the page agreed on last. When `content`
    /// is another text, the page replaced it. `None`: the person gave the
    /// text of the editor up.
    agreed: StoredValue<Option<String>>,
    /// Whether the text that the editor got was unsure.
    base_unsure: StoredValue<bool>,
}

impl Writer {
    pub(super) fn new(
        content: RwSignal<String>,
        unsure: RwSignal<bool>,
        failed: RwSignal<Option<String>>,
        unread: RwSignal<bool>,
    ) -> Self {
        Self {
            content,
            unsure,
            failed,
            unread,
            mounted: StoredValue::new_local(None),
            agreed: StoredValue::new(None),
            base_unsure: StoredValue::new(false),
        }
    }

    /// Whether `content` is the last text that the editor gave or got.
    fn agrees(self) -> bool {
        let agrees = self.content.try_with_untracked(|content| {
            self.agreed
                .try_with_value(|agreed| agreed.as_ref() == Some(content))
        });
        agrees.flatten() == Some(true)
    }

    /// Read the text of the editor into `content` now, and say whether
    /// `content` is the text of the person. It is with no editor, and when
    /// the page replaced the text a moment ago. After a failed read it is
    /// not: do not save it, and do not put it in the editor.
    #[must_use]
    pub(super) fn pull(self) -> bool {
        if !self.agrees() {
            return true;
        }
        let result = self
            .mounted
            .try_with_value(|mounted| mounted.as_ref().map(|m| m.handle.get()));
        match result.flatten() {
            None => true,
            Some(result) => self.take(result.ok().as_ref().and_then(reading_of)),
        }
    }

    /// The person gives the text of the editor up: the page puts another
    /// text in `content` next, and the editor shows it.
    pub(super) fn give_up(self) {
        let _ = self.agreed.try_set_value(None);
        let _ = self.unread.try_set(false);
    }

    /// Take what the editor gave. `None`: it gave no text.
    fn take(self, reading: Option<Reading>) -> bool {
        if self.unread.try_get_untracked() != Some(reading.is_none()) {
            let _ = self.unread.try_set(reading.is_none());
        }
        let Some(reading) = reading else {
            return false;
        };
        let unsure = !reading.sure || self.base_unsure.try_get_value() == Some(true);
        if self.unsure.try_get_untracked() != Some(unsure) {
            let _ = self.unsure.try_set(unsure);
        }
        let same = self
            .agreed
            .try_with_value(|agreed| agreed.as_ref() == Some(&reading.text));
        if same == Some(false) {
            let _ = self.agreed.try_set_value(Some(reading.text.clone()));
            let _ = self.content.try_set(reading.text);
        }
        true
    }

    /// Kairos stored `text`: the next edit is compared with it. The cursor
    /// and the undo steps stay. When the person typed during the save, or the
    /// read fails, the editor keeps its base, and its text stays. When the
    /// editor cannot take the text, `content` has it for the Markdown mode.
    pub(super) fn saved(self, text: &str) {
        if !self.pull() {
            return;
        }
        if self.content.try_with_untracked(|content| content == text) != Some(true) {
            return;
        }
        let _ = self.unsure.try_set(false);
        self.show(text);
    }

    /// Give the editor a text.
    fn show(self, text: &str) {
        let shown = self
            .mounted
            .try_with_value(|mounted| mounted.as_ref().map(|m| m.handle.set(text).is_ok()));
        match shown.flatten() {
            Some(true) => {
                let _ = self.agreed.try_set_value(Some(text.to_string()));
                let unsure = self.unsure.try_get_untracked().unwrap_or(false);
                let _ = self.base_unsure.try_set_value(unsure);
            }
            Some(false) => {
                let _ = self.failed.try_set(Some(CANNOT_OPEN.to_string()));
            }
            None => {}
        }
    }
}

/// The options of `mount`.
fn options_of(
    markdown: &str,
    on_change: &Closure<dyn FnMut(JsValue)>,
    services: &Services,
) -> JsValue {
    object_of([
        ("markdown", markdown.into()),
        ("label", "Content".into()),
        ("onChange", on_change.as_ref().clone()),
        ("services", services.object.clone()),
    ])
}

/// The editor in place of the content. `leaving` runs after the last read of
/// the text, when the editor goes away: the page stores the draft.
#[component]
pub(super) fn WriteArea(
    writer: Writer,
    leaving: Callback<()>,
    /// Makes what the editor asks from the page (KAIROS-T-0905).
    services: Rc<dyn Fn() -> Services>,
    uploads: Uploads,
) -> impl IntoView {
    // Each switch to the Write mode is one more try.
    writer.failed.set(None);
    writer.unread.set(false);
    let host = NodeRef::<leptos::html::Div>::new();
    let ready = RwSignal::new(false);
    let alive = Rc::new(Cell::new(true));

    let open = {
        let alive = alive.clone();
        move |element: web_sys::Element| {
            let (alive, services) = (alive.clone(), services.clone());
            leptos::task::spawn_local(async move {
                let loaded = load_editor().await;
                // The person can leave while the files load.
                if !alive.get() {
                    return;
                }
                if loaded.is_err() {
                    let _ = writer.failed.try_set(Some(CANNOT_OPEN.to_string()));
                    return;
                }
                let Some(text) = writer.content.try_get_untracked() else {
                    return;
                };
                let base_unsure = writer.unsure.try_get_untracked().unwrap_or(false);
                let on_change = {
                    let alive = alive.clone();
                    Closure::<dyn FnMut(JsValue)>::new(move |result: JsValue| {
                        // A text that the page replaced a moment ago wins.
                        if alive.get() && writer.agrees() {
                            writer.take(reading_of(&result));
                        }
                    })
                };
                let services = services();
                let options = options_of(&text, &on_change, &services);
                let handle = match mount_editor(&element, &options).await {
                    Ok(handle) => handle.unchecked_into::<EditorHandle>(),
                    Err(_) => {
                        if alive.get() {
                            let _ = writer.failed.try_set(Some(CANNOT_OPEN.to_string()));
                        }
                        return;
                    }
                };
                let mounted = Mounted {
                    handle,
                    on_change,
                    services,
                };
                if !alive.get() {
                    destroy(mounted);
                    return;
                }
                let _ = writer.agreed.try_set_value(Some(text));
                let _ = writer.base_unsure.try_set_value(base_unsure);
                let _ = writer.mounted.try_set_value(Some(mounted));
                let _ = ready.try_set(true);
            });
        }
    };
    let opened = StoredValue::new(false);
    Effect::new(move |_| {
        if let Some(element) = host.get()
            && !opened.get_value()
        {
            opened.set_value(true);
            open.clone()(element.unchecked_into());
        }
    });
    // The page put another text in `content`: Discard, a new version of the
    // server, a way out of the conflict.
    Effect::new(move |_| {
        writer.content.track();
        if ready.get() && !writer.agrees() {
            writer.show(&writer.content.get_untracked());
        }
    });
    // `on_cleanup` asks for `Send`; the page has one thread.
    let alive = StoredValue::new_local(alive);
    on_cleanup(move || {
        // A failed read has no way back here: the draft of the last good read
        // stays, and the ways out that the page controls asked before.
        let _ = writer.pull();
        let _ = writer.unread.try_set(false);
        let _ = uploads.running.try_set(0);
        alive.with_value(|alive| alive.set(false));
        if let Some(mounted) = writer.mounted.try_update_value(Option::take).flatten() {
            destroy(mounted);
        }
        let _ = leaving.try_run(());
    });

    view! {
        {move || (!ready.get()).then(|| view! {
            <span data-testid="editor-write-loading" role="status">
                <Text size="xs" dimmed=true>"Kairos opens the editor."</Text>
            </span>
        })}
        <div class="kairos-write" data-testid="editor-write" node_ref=host></div>
    }
}
