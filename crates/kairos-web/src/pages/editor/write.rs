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
}

/// Take an editor away. Its last calls can come until `destroy` ends.
fn destroy(mounted: Mounted) {
    leptos::task::spawn_local(async move {
        let _ = mounted.handle.destroy().await;
        drop(mounted.on_change);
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
    mounted: StoredValue<Option<Mounted>, LocalStorage>,
    /// The text that the editor and the page agreed on last. When `content`
    /// is another text, the page replaced it.
    agreed: StoredValue<String>,
    /// Whether the text that the editor got was unsure.
    base_unsure: StoredValue<bool>,
}

impl Writer {
    pub(super) fn new(
        content: RwSignal<String>,
        unsure: RwSignal<bool>,
        failed: RwSignal<Option<String>>,
    ) -> Self {
        Self {
            content,
            unsure,
            failed,
            mounted: StoredValue::new_local(None),
            agreed: StoredValue::new(String::new()),
            base_unsure: StoredValue::new(false),
        }
    }

    /// Read the text of the editor into `content` now. It does nothing with
    /// no editor, and when the page replaced the text a moment ago.
    pub(super) fn pull(self) {
        let current = self
            .content
            .try_with_untracked(|content| self.agreed.try_with_value(|agreed| agreed == content));
        if current.flatten() != Some(true) {
            return;
        }
        let reading = self.mounted.try_with_value(|mounted| {
            let result = mounted.as_ref()?.handle.get().ok()?;
            reading_of(&result)
        });
        if let Some(reading) = reading.flatten() {
            self.take(reading);
        }
    }

    fn take(self, reading: Reading) {
        let unsure = !reading.sure || self.base_unsure.try_get_value() == Some(true);
        if self.unsure.try_get_untracked() != Some(unsure) {
            let _ = self.unsure.try_set(unsure);
        }
        let same = self.agreed.try_with_value(|agreed| *agreed == reading.text);
        if same == Some(false) {
            let _ = self.agreed.try_set_value(reading.text.clone());
            let _ = self.content.try_set(reading.text);
        }
    }

    /// Kairos stored `text`: the next edit is compared with it. The cursor
    /// and the undo steps stay. When the person typed during the save, the
    /// editor keeps its base, and its text stays.
    pub(super) fn saved(self, text: &str) {
        self.pull();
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
                let _ = self.agreed.try_set_value(text.to_string());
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
fn options_of(markdown: &str, on_change: &Closure<dyn FnMut(JsValue)>) -> JsValue {
    let options = js_sys::Object::new();
    for (name, value) in [
        ("markdown", JsValue::from_str(markdown)),
        ("label", JsValue::from_str("Content")),
        ("onChange", on_change.as_ref().clone()),
    ] {
        // A set on a new plain object cannot fail.
        let _ = js_sys::Reflect::set(&options, &name.into(), &value);
    }
    options.into()
}

/// The editor in place of the content. `leaving` runs after the last read of
/// the text, when the editor goes away: the page stores the draft.
#[component]
pub(super) fn WriteArea(writer: Writer, leaving: Callback<()>) -> impl IntoView {
    // Each switch to the Write mode is one more try.
    writer.failed.set(None);
    let host = NodeRef::<leptos::html::Div>::new();
    let ready = RwSignal::new(false);
    let alive = Rc::new(Cell::new(true));

    let open = {
        let alive = alive.clone();
        move |element: web_sys::Element| {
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
                        let agree = writer.content.try_with_untracked(|content| {
                            writer.agreed.try_with_value(|agreed| agreed == content)
                        });
                        if !alive.get() || agree.flatten() != Some(true) {
                            return;
                        }
                        if let Some(reading) = reading_of(&result) {
                            writer.take(reading);
                        }
                    })
                };
                let options = options_of(&text, &on_change);
                let handle = match mount_editor(&element, &options).await {
                    Ok(handle) => handle.unchecked_into::<EditorHandle>(),
                    Err(_) => {
                        if alive.get() {
                            let _ = writer.failed.try_set(Some(CANNOT_OPEN.to_string()));
                        }
                        return;
                    }
                };
                let mounted = Mounted { handle, on_change };
                if !alive.get() {
                    destroy(mounted);
                    return;
                }
                let _ = writer.agreed.try_set_value(text);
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
        let replaced = writer
            .content
            .with(|content| writer.agreed.with_value(|agreed| agreed != content));
        if ready.get() && replaced {
            writer.show(&writer.content.get_untracked());
        }
    });
    // `on_cleanup` asks for `Send`; the page has one thread.
    let alive = StoredValue::new_local(alive);
    on_cleanup(move || {
        writer.pull();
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
        <div class="kairos-write kairos-markdown" data-testid="editor-write" node_ref=host></div>
    }
}
