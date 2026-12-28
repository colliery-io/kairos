//! The generalized markdown editor (KAIROS-T-0086): title + markdown
//! edit/preview with a syntax toolbar, the A-0004 versioned save, and the
//! 409 merge UI — extracted from the item detail's `ContentEditor`
//! (KAIROS-T-0041) behind a `Saver` callback so team pages (and any
//! future versioned content) reuse the exact same machinery instead of
//! forking the merge dialog.
//!
//! Save carries the version the edit was based on. A 409 opens the merge
//! dialog — a line diff of the server copy and yours, as the history page
//! shows one (KAIROS-T-0578) — with four ways out, all of which carry the
//! *new* version forward:
//!
//! - **Append my change after theirs** (KAIROS-T-0578): the lines that
//!   your draft adds to its base go after the server text
//!   ([`append_after_theirs`]). The result is your draft, based on the
//!   server version; you read it and save it.
//! - **Keep mine**: retry the save immediately, based on the server's
//!   current version (overwrites their text with yours).
//! - **Take theirs**: load the server-current title/content into the
//!   editor and drop your draft.
//! - **Merge manually**: keep your draft, rebase onto the server version,
//!   and pin the server copy below the editor for reference until the
//!   next successful save.
//!
//! A draft survives a reload of the page (KAIROS-T-0581). With a
//! `draft_key`, the dirty draft (title, content, and the version it is
//! based on) is in `sessionStorage`; the next mount restores it. The
//! restored draft keeps its old base version, so a save after a change on
//! the server opens the merge dialog and overwrites nothing. A save, Take
//! theirs and Discard remove it; a logout removes each draft. While the
//! draft is dirty, a `beforeunload` guard asks before the tab closes.
//!
//! The editor stays mounted when its page gets a new copy of the item
//! (KAIROS-T-0618). The page gives the copy as the `server` signal, and
//! [`server_change`] decides what the editor does with it.
//!
//! A person edits in one of two modes (KAIROS-T-0904). **Write** shows the
//! content as a reader sees it ([`write`]); **Markdown** is the text area.
//! The two edit one text, the signal `content`, so the draft and the merge
//! dialog are the same in each. The browser keeps the choice. When the
//! Write mode cannot open, the Markdown mode opens with a message.
//!
//! The Write mode can give a text that is not only the edit of the person
//! (`unsure`). A save of such a text first shows its changes and asks.

mod write;

use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use aurora_dark::components::{
    ActionIcon, Alert, Button, Group, Panel, Pill, SegmentedControl, Stack, Text, TextInput,
};
use aurora_dark::frame::{Card, Modal};
use aurora_dark::tokens::token;
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

use super::activity::{DiffLines, diff_lines};
use super::item::api::{CurrentVersion, SaveError};
use super::item::markdown;
use super::mention::MentionBox;
use write::{WriteArea, Writer};

/// One save attempt: `(title, content, based-on version)` → the new
/// version, or the typed failure the merge UI understands.
pub type SaveFuture = Pin<Box<dyn Future<Output = Result<i32, SaveError>>>>;
/// The domain-specific save call (item content PATCH, team-page PATCH…).
pub type Saver = Rc<dyn Fn(String, String, i32) -> SaveFuture>;

/// One upload of an image: the file → the markdown that shows it, or the
/// reason of the refusal as the person reads it (KAIROS-T-0826).
pub type UploadFuture = Pin<Box<dyn Future<Output = Result<String, String>>>>;
/// The upload call of the page. An editor with none takes no image.
pub type Uploader = Rc<dyn Fn(web_sys::File) -> UploadFuture>;

/// What the editor says under the content when it takes images.
const IMAGE_HINT: &str =
    "Paste or drop an image to add it: png, jpeg, gif or webp, 512 KB at most.";

/// What the editor says after a read of the Write mode that failed.
const UNREAD: &str = "Kairos could not read the text of the editor. Copy your text from the \
                      editor before you close it.";

/// What the Write mode says after a paste or a drop of a file.
const IMAGE_IN_WRITE: &str =
    "Images work in the Markdown mode. Select Markdown, then add the image again.";
const NO_IMAGE: &str = "This text takes no image files.";

/// `value` with `inserted` in the place of the selection `start..end`, and
/// the position of the cursor after it. The positions are UTF-16 code
/// units, as a textarea gives them; a position after the end is the end.
pub(crate) fn splice_utf16(
    value: &str,
    start: usize,
    end: usize,
    inserted: &str,
) -> (String, usize) {
    let units: Vec<u16> = value.encode_utf16().collect();
    let start = start.min(units.len());
    let end = end.clamp(start, units.len());
    let inserted_units: Vec<u16> = inserted.encode_utf16().collect();
    let mut new_units = Vec::with_capacity(units.len() + inserted_units.len());
    new_units.extend_from_slice(&units[..start]);
    new_units.extend_from_slice(&inserted_units);
    new_units.extend_from_slice(&units[end..]);
    (
        String::from_utf16_lossy(&new_units),
        start + inserted_units.len(),
    )
}

/// Whether a paste is an upload of its files (KAIROS-T-0826). `has_text`
/// and `has_html`: the clipboard also has plain text, and HTML.
///
/// A spreadsheet and a word processor put a selection on the clipboard as
/// text, as HTML and as a picture of the text: that paste is a paste of
/// text, and the editor leaves it to the browser. A file from a file
/// manager has its name as text and no HTML, and an image from a web page
/// has HTML and no text: each of those is an upload.
pub(crate) fn paste_is_an_upload(files: usize, has_text: bool, has_html: bool) -> bool {
    files > 0 && !(has_text && has_html)
}

/// The largest image that Kairos takes, as the server has it
/// (`kairos_core::image_type::MAX_IMAGE_BYTES`). The page refuses a larger
/// file with no request, so the person does not wait for the upload of a
/// file that the server refuses.
const MAX_IMAGE_BYTES: f64 = 512.0 * 1024.0;

/// The text that stands in the content while the upload `n` of the file
/// `name` runs. The markdown of the image takes its place, or nothing when
/// Kairos refuses the file. It is not a URL that the renderer shows, so a
/// preview shows it as text.
pub(crate) fn upload_placeholder(n: u32, name: &str) -> String {
    let name: String = name
        .chars()
        .filter(|c| !matches!(c, '[' | ']' | '(' | ')' | '\\') && !c.is_control())
        .take(60)
        .collect();
    format!("![Uploading {name}…](kairos-upload:{n})")
}

/// `content` with the placeholder of an upload replaced by `with` (the
/// markdown of the image, or nothing), and the UTF-16 position of
/// `cursor` in the new text. `None`: the placeholder is not in the text
/// (the person deleted it).
pub(crate) fn replace_placeholder(
    content: &str,
    placeholder: &str,
    with: &str,
    cursor: usize,
) -> Option<(String, usize)> {
    let at = content.find(placeholder)?;
    let before = content[..at].encode_utf16().count();
    let old = placeholder.encode_utf16().count();
    let new = with.encode_utf16().count();
    let mut text = String::with_capacity(content.len() + with.len());
    text.push_str(&content[..at]);
    text.push_str(with);
    text.push_str(&content[at + placeholder.len()..]);
    let cursor = if cursor >= before + old {
        cursor - old + new
    } else if cursor > before {
        before + new
    } else {
        cursor
    };
    Some((text, cursor))
}

/// The files of a list, in order.
fn files_of(list: Option<web_sys::FileList>) -> Vec<web_sys::File> {
    let Some(list) = list else {
        return Vec::new();
    };
    (0..list.length()).filter_map(|i| list.get(i)).collect()
}

/// Whether a drag has files, and not text or a link of a page.
fn drags_files(event: &web_sys::DragEvent) -> bool {
    event
        .data_transfer()
        .is_some_and(|data| data.types().includes(&"Files".into(), 0))
}

/// The toolbar's insertions: `(label, tooltip, prefix, suffix,
/// placeholder-when-nothing-selected)`.
const TOOLBAR: &[(&str, &str, &str, &str, &str)] = &[
    ("H", "Heading", "## ", "", "Heading"),
    ("B", "Bold", "**", "**", "bold"),
    ("I", "Italic", "*", "*", "italic"),
    ("•", "List item", "- ", "", "item"),
    ("🔗", "Link", "[", "](url)", "text"),
    ("`", "Code", "`", "`", "code"),
];

/// Whether the editor controls show at the start (KAIROS-T-0836). A page
/// that reads first shows the content alone, until the person asks to
/// edit. A restored draft opens the editor: the person was typing.
fn starts_editing(read_first: bool, restored: bool) -> bool {
    !read_first || restored
}

/// The modes of the editor, as its control names them.
const WRITE: &str = "Write";
const MARKDOWN: &str = "Markdown";
const PREVIEW: &str = "Preview";

/// The first mode of the editor (KAIROS-T-0323). A restored draft opens in
/// the mode of the person, `edit_mode` (KAIROS-T-0581): the person was typing.
fn initial_mode(start_in_preview: bool, restored: bool, edit_mode: &'static str) -> &'static str {
    if start_in_preview && !restored {
        PREVIEW
    } else {
        edit_mode
    }
}

/// The `localStorage` key of the mode that the person chose last.
const MODE_KEY: &str = "kairos.editorMode";

/// The mode to edit in (KAIROS-T-0904): Write, until the person chooses
/// Markdown in this browser.
fn edit_mode_of(stored: Option<&str>) -> &'static str {
    if stored == Some(MARKDOWN) {
        MARKDOWN
    } else {
        WRITE
    }
}

fn local_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

fn edit_mode() -> &'static str {
    let stored = local_storage().and_then(|s| s.get_item(MODE_KEY).ok().flatten());
    edit_mode_of(stored.as_deref())
}

fn keep_edit_mode(mode: &str) {
    if let Some(storage) = local_storage() {
        let _ = storage.set_item(MODE_KEY, mode);
    }
}

/// What the editor shows in the place of the content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    /// The copy of the server: the person may not edit.
    ReadOnly,
    /// The draft as a reader sees it.
    Rendered,
    Write,
    Markdown,
}

fn shown_of(read_only: bool, editing: bool, mode: &str) -> Shown {
    match mode {
        _ if read_only => Shown::ReadOnly,
        _ if !editing => Shown::Rendered,
        WRITE => Shown::Write,
        MARKDOWN => Shown::Markdown,
        _ => Shown::Rendered,
    }
}

/// The question before a save of a text that can have a change that the
/// person did not make (KAIROS-T-0904): the text, and the version that the
/// save is based on.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Review {
    content: String,
    version: i32,
}

/// The `sessionStorage` key prefix of each draft.
const DRAFT_PREFIX: &str = "kairos-draft:";

/// The `sessionStorage` key of the draft of one item.
pub(crate) fn draft_key(short_code: &str) -> String {
    format!("{DRAFT_PREFIX}{short_code}")
}

/// One stored draft: what the person typed, and the version it is based on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Draft {
    title: String,
    content: String,
    version: i32,
    /// Whether the text can have a change that the person did not make
    /// (KAIROS-T-0904). A draft from before has no such field.
    #[serde(default)]
    unsure: bool,
}

/// One copy of the content on the server: the title, the markdown and the
/// version (KAIROS-T-0618).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerCopy {
    pub title: String,
    pub content: String,
    pub version: i32,
}

/// What the editor does with a new server copy (KAIROS-T-0618).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ServerChange {
    /// The copy is not newer than the known copy.
    Ignore,
    /// The editor is clean: it shows the new copy, based on its version.
    Adopt,
    /// Only the version moved under the draft: the draft stays and is based
    /// on the new version.
    Rebase,
    /// The text changed under the draft: the draft stays on its old base,
    /// so a save opens the merge dialog and overwrites nothing.
    Keep,
}

/// The rule for a new server copy. `known` is the last copy that the editor
/// knows, `base_version` the version that the draft is based on. Pure,
/// host-tested.
fn server_change(
    known: &ServerCopy,
    incoming: &ServerCopy,
    base_version: i32,
    dirty: bool,
) -> ServerChange {
    if incoming.version <= known.version {
        return ServerChange::Ignore;
    }
    if !dirty {
        return ServerChange::Adopt;
    }
    let same_text = incoming.title == known.title && incoming.content == known.content;
    if same_text && base_version == known.version {
        ServerChange::Rebase
    } else {
        ServerChange::Keep
    }
}

/// The draft to restore on mount: the stored one, when it reads and it
/// differs from the server copy. Pure, host-tested.
fn draft_to_restore(
    stored: Option<&str>,
    server_title: &str,
    server_content: &str,
) -> Option<Draft> {
    let draft: Draft = serde_json::from_str(stored?).ok()?;
    (draft.title != server_title || draft.content != server_content).then_some(draft)
}

/// What to keep after a change: the JSON of the draft while it differs
/// from its baseline, `None` (remove) when it does not. Pure, host-tested.
fn draft_to_store(
    title: &str,
    content: &str,
    orig_title: &str,
    orig_content: &str,
    version: i32,
    unsure: bool,
) -> Option<String> {
    if title == orig_title && content == orig_content {
        return None;
    }
    serde_json::to_string(&Draft {
        title: title.to_string(),
        content: content.to_string(),
        version,
        unsure,
    })
    .ok()
}

/// The text with a newline at its end, so that a line diff does not take
/// the last line for a changed line only because one copy ends with a
/// newline and the other does not.
fn ended(text: &str) -> String {
    if text.is_empty() || text.ends_with('\n') {
        text.to_string()
    } else {
        format!("{text}\n")
    }
}

/// The lines that `mine` adds to `base`, in their order (KAIROS-T-0578).
/// Added lines that are apart in `mine` are apart here: a blank line goes
/// between two blocks. Pure, host-tested.
fn added_lines(base: &str, mine: &str) -> String {
    let (base, mine) = (ended(base), ended(mine));
    let mut blocks: Vec<String> = Vec::new();
    let mut block = String::new();
    for change in similar::TextDiff::from_lines(&base, &mine).iter_all_changes() {
        if change.tag() == similar::ChangeTag::Insert {
            block.push_str(change.value());
        } else if change.tag() == similar::ChangeTag::Equal && !block.is_empty() {
            blocks.push(std::mem::take(&mut block));
        }
    }
    blocks.push(block);
    blocks
        .iter()
        .map(|block| block.trim_end())
        .filter(|block| !block.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// "Append my change after theirs" (KAIROS-T-0578): the title and the
/// content of the new draft. The draft adds its lines (against its base)
/// after the server text; a title that the draft changed wins over the
/// server title. `None` when the draft adds nothing and keeps the title:
/// there is nothing to append. Pure, host-tested.
fn append_after_theirs(
    base: (&str, &str),
    mine: (&str, &str),
    theirs: (&str, &str),
) -> Option<(String, String)> {
    let added = added_lines(base.1, mine.1);
    let title_changed = mine.0 != base.0;
    if added.is_empty() && !title_changed {
        return None;
    }
    let title = if title_changed { mine.0 } else { theirs.0 };
    let content = if added.is_empty() {
        theirs.1.to_string()
    } else if theirs.1.trim().is_empty() {
        added
    } else {
        format!("{}\n\n{added}", theirs.1.trim_end())
    };
    Some((title.to_string(), content))
}

fn session_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.session_storage().ok().flatten()
}

fn read_draft(key: &str) -> Option<String> {
    session_storage()?.get_item(key).ok().flatten()
}

/// Set by a logout, until the next editor mounts (KAIROS-T-0904). The editor
/// of the page that goes away stores its last keys, and a logout must leave
/// no draft for the next person.
static NO_MORE_DRAFTS: AtomicBool = AtomicBool::new(false);

/// Write (`Some`) or remove (`None`) one draft. Best-effort: a blocked
/// storage only means that a reload loses the draft, as before.
fn write_draft(key: &str, value: Option<&str>) {
    let Some(storage) = session_storage() else {
        return;
    };
    let _ = match value {
        Some(_) if NO_MORE_DRAFTS.load(Ordering::Relaxed) => return,
        Some(value) => storage.set_item(key, value),
        None => storage.remove_item(key),
    };
}

/// Remove each stored draft (a logout): the next person in this tab must
/// not see them.
pub(crate) fn clear_drafts() {
    NO_MORE_DRAFTS.store(true, Ordering::Relaxed);
    let Some(storage) = session_storage() else {
        return;
    };
    let count = storage.length().unwrap_or(0);
    let keys: Vec<String> = (0..count)
        .filter_map(|i| storage.key(i).ok().flatten())
        .filter(|key| key.starts_with(DRAFT_PREFIX))
        .collect();
    for key in keys {
        let _ = storage.remove_item(&key);
    }
}

#[component]
pub fn MarkdownEditor(
    #[prop(into)] initial_title: String,
    #[prop(into)] initial_content: String,
    initial_version: i32,
    /// Render the content instead of offering to edit it: no textarea, no
    /// toolbar, Save disabled (KAIROS-T-0164 — an archived item's content
    /// PATCH resolves live-only, and an editor whose Save 404s reads as a
    /// bug rather than as a rule). A signal since KAIROS-T-0581: the right
    /// to edit is known when `whoami` resolves.
    #[prop(optional, into)]
    read_only: Signal<bool>,
    /// Why editing is off — shown next to the disabled Save, because a
    /// disabled control with no reason reads as a broken page.
    #[prop(optional, into)]
    read_only_reason: Signal<String>,
    /// Keep the dirty draft in `sessionStorage` under this key
    /// (KAIROS-T-0581, [`draft_key`]). `None` keeps it in memory only.
    #[prop(optional, into)]
    draft_key: Option<String>,
    /// Fired after a successful save; the parent refetches (server state
    /// is the source of truth) and posts the page-level notice.
    on_saved: Callback<i32>,
    /// The domain's versioned save call.
    saver: Saver,
    /// Open in Preview instead of Edit (KAIROS-T-0323): a page that people
    /// read more than they change, such as the page of an item.
    #[prop(optional)]
    start_in_preview: bool,
    /// Show the content alone, with no editor control, until the person
    /// clicks Edit (KAIROS-T-0836, KAIROS-D-0024: read first). Cancel goes
    /// back to the content; a save keeps the editor open. The frame has
    /// no panel header.
    #[prop(optional)]
    read_first: bool,
    /// The page holds whether the editor is open (KAIROS-T-0835): its
    /// header has the Edit button, and the editor shows none. With none,
    /// the editor holds the state and shows its own Edit button.
    #[prop(optional)]
    editing_signal: Option<RwSignal<bool>>,
    /// The copy on the server as the page knows it (KAIROS-T-0618). The
    /// page gives a new copy after a save or a panel action, and the
    /// editor stays mounted: [`server_change`] decides. `None` for a page
    /// that mounts the editor again for each copy.
    #[prop(optional, into)]
    server: Option<Signal<ServerCopy>>,
    /// The terms of the dictionary of the organization (KAIROS-T-0734). The
    /// rendered content links each term, with its meaning on hover. Empty:
    /// no links.
    #[prop(optional, into)]
    terms: Signal<Vec<markdown::TermLink>>,
    /// The upload of an image (KAIROS-T-0826). With one, a paste or a drop
    /// of an image file in the content uploads the file and puts its
    /// markdown at the cursor. With none (a team page, an initiative, a
    /// strategy), a paste and a drop are those of the browser.
    #[prop(optional_no_strip)]
    uploader: Option<Uploader>,
) -> impl IntoView {
    NO_MORE_DRAFTS.store(false, Ordering::Relaxed);
    // KAIROS-T-0581: a stored draft of this item, when it differs from
    // the server copy.
    let restored = draft_key.as_deref().and_then(|key| {
        draft_to_restore(read_draft(key).as_deref(), &initial_title, &initial_content)
    });
    let draft_restored = RwSignal::new(restored.is_some());
    let mode =
        RwSignal::new(initial_mode(start_in_preview, restored.is_some(), edit_mode()).to_string());
    let own_edit_button = editing_signal.is_none();
    let editing = editing_signal.unwrap_or_else(|| RwSignal::new(false));
    editing.set(starts_editing(read_first, restored.is_some()));
    // KAIROS-T-0835: the Edit button of the page opens the editor in the
    // mode of the person.
    Effect::new(move |before: Option<bool>| {
        let now = editing.get();
        if now && before == Some(false) {
            mode.set(edit_mode().to_string());
        }
        now
    });

    // Draft + baseline (baseline moves on take-theirs so the dirty check
    // stays honest).
    let (draft_title, draft_content, draft_version, draft_unsure) = match restored {
        Some(draft) => (draft.title, draft.content, draft.version, draft.unsure),
        None => (
            initial_title.clone(),
            initial_content.clone(),
            initial_version,
            false,
        ),
    };
    let title = RwSignal::new(draft_title);
    let content = RwSignal::new(draft_content);
    let orig_title = RwSignal::new(initial_title);
    let orig_content = RwSignal::new(initial_content);
    // The version the current draft is based on (A-0004: submitted with
    // every save; rebased by the merge dialog's outcomes). A restored
    // draft keeps its own base version.
    let base_version = RwSignal::new(draft_version);
    // The last server copy that the editor knows: the copy of the mount,
    // a save, the merge dialog, or a copy from the page (KAIROS-T-0618).
    let known = StoredValue::new(ServerCopy {
        title: orig_title.get_untracked(),
        content: orig_content.get_untracked(),
        version: initial_version,
    });
    let draft_key = StoredValue::new(draft_key);
    let saving = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    // Some = the merge dialog is open on this server-current snapshot.
    let conflict = RwSignal::new(None::<CurrentVersion>);
    // Some = manual merge in progress; the server copy stays visible.
    let reference = RwSignal::new(None::<CurrentVersion>);
    // True after "Append my change after theirs", until the next save.
    let appended = RwSignal::new(false);

    // KAIROS-T-0904: whether `content` can have a change that the person did
    // not make, the open question about it, and the text that the person
    // accepted.
    let unsure = RwSignal::new(draft_unsure);
    let review = RwSignal::new(None::<Review>);
    let accepted = StoredValue::new(None::<String>);
    // Why the Write mode did not open.
    let write_failed = RwSignal::new(None::<String>);
    // The Write mode has a text that Kairos could not read, so `content` is
    // older than what the person sees.
    let unread = RwSignal::new(false);
    let writer = Writer::new(content, unsure, write_failed, unread);
    // The next change of the mode is not a choice of the person.
    let mode_not_chosen = StoredValue::new(false);
    let markdown_for_now = move || {
        if mode.with_untracked(|mode| mode != MARKDOWN) {
            mode_not_chosen.set_value(true);
            mode.set(MARKDOWN.to_string());
        }
    };
    Effect::new(move |_| {
        if write_failed.with(Option::is_some) {
            markdown_for_now();
        }
    });
    Effect::new(move |before: Option<String>| {
        let now = mode.get();
        if before.is_some_and(|before| before != now) {
            let chosen = !mode_not_chosen.get_value();
            mode_not_chosen.set_value(false);
            if chosen && now != PREVIEW {
                keep_edit_mode(&now);
            }
        }
        now
    });
    // The control of the mode. A click does not leave the Write mode with a
    // text that Kairos cannot read: the switch would drop it.
    let choice = RwSignal::new(mode.get_untracked());
    Effect::new(move |_| {
        let now = mode.get();
        if choice.with_untracked(|choice| *choice != now) {
            choice.set(now);
        }
    });
    Effect::new(move |_| {
        let chosen = choice.get();
        let now = mode.get_untracked();
        if chosen == now {
            return;
        }
        if writer.pull() {
            mode.set(chosen);
        } else {
            choice.set(now);
        }
    });
    let shown =
        Memo::new(move |_| mode.with(|mode| shown_of(read_only.get(), editing.get(), mode)));

    let textarea_ref = NodeRef::<leptos::html::Textarea>::new();

    let dirty = move || title.get() != orig_title.get() || content.get() != orig_content.get();
    let dirty_untracked = move || {
        title.with_untracked(|t| orig_title.with_untracked(|o| t != o))
            || content.with_untracked(|c| orig_content.with_untracked(|o| c != o))
    };

    // KAIROS-T-0581: the draft follows each change into `sessionStorage`,
    // and leaves it when it equals its baseline.
    let store_draft = move || {
        let stored = draft_to_store(
            &title.read(),
            &content.read(),
            &orig_title.read(),
            &orig_content.read(),
            base_version.get(),
            unsure.get(),
        );
        draft_key.with_value(|key| {
            if let Some(key) = key {
                write_draft(key, stored.as_deref());
            }
        });
    };
    Effect::new(move |_| store_draft());
    // The page can go away before an effect runs (KAIROS-T-0904).
    let store_draft_now = Callback::new(move |()| untrack(store_draft));
    // Ask before the tab closes or reloads with a dirty draft. The router
    // does not fire this event; the stored draft covers a navigation.
    let unload_guard = window_event_listener(leptos::ev::beforeunload, move |event| {
        // The last keys in the Write mode are not in the draft yet.
        let read = writer.pull();
        store_draft_now.run(());
        if (dirty_untracked() || !read) && !read_only.get_untracked() {
            event.prevent_default();
            event.set_return_value("");
        }
    });
    on_cleanup(move || unload_guard.remove());
    // Discard the restored draft: back to the last known server copy.
    let discard = Callback::new(move |_| {
        writer.give_up();
        unsure.set(false);
        let copy = known.get_value();
        title.set(copy.title.clone());
        content.set(copy.content.clone());
        orig_title.set(copy.title);
        orig_content.set(copy.content);
        base_version.set(copy.version);
        draft_restored.set(false);
    });
    // KAIROS-T-0836: Cancel drops the draft and goes back to the content.
    let cancel = Callback::new(move |_| {
        discard.run(());
        error.set(None);
        appended.set(false);
        reference.set(None);
        editing.set(false);
    });
    let start_edit = Callback::new(move |_| {
        mode.set(edit_mode().to_string());
        editing.set(true);
    });
    // KAIROS-T-0618: a new copy from the page. The editor stays mounted,
    // so the draft and the read-only state stay as they are.
    if let Some(server) = server {
        Effect::new(move |_| {
            let incoming = server.get();
            // A text that Kairos cannot read is a change of the person.
            let dirty_now = !untrack(move || writer.pull()) || dirty_untracked();
            let change = known.with_value(|known| {
                server_change(known, &incoming, base_version.get_untracked(), dirty_now)
            });
            match change {
                ServerChange::Ignore => return,
                ServerChange::Adopt => {
                    unsure.set(false);
                    title.set(incoming.title.clone());
                    content.set(incoming.content.clone());
                    orig_title.set(incoming.title.clone());
                    orig_content.set(incoming.content.clone());
                    base_version.set(incoming.version);
                    draft_restored.set(false);
                }
                ServerChange::Rebase => base_version.set(incoming.version),
                ServerChange::Keep => {}
            }
            known.set_value(incoming);
        });
    }

    // One save routine; the merge dialog re-enters it with the rebased
    // version ("keep mine"). `new_local`: the saver is an `Rc` (wasm is
    // single-threaded; futures here are !Send by design).
    let saver = StoredValue::new_local(saver);
    let save_as = move |version: i32| {
        if saving.get_untracked() {
            return;
        }
        if !writer.pull() {
            // The text of `content` is old: the page says so (`UNREAD`).
            return;
        }
        // KAIROS-T-0904: no text that Kairos is not sure of is saved before
        // the person accepts its changes. Each save goes through here.
        let not_accepted =
            accepted.with_value(|text| content.with_untracked(|c| text.as_ref() != Some(c)));
        if unsure.get_untracked() && not_accepted {
            conflict.set(None);
            review.set(Some(Review {
                content: content.get_untracked(),
                version,
            }));
            return;
        }
        saving.set(true);
        error.set(None);
        let sent_title = title.get_untracked();
        let sent_content = content.get_untracked();
        leptos::task::spawn_local(async move {
            let future = saver.with_value(|s| s(sent_title.clone(), sent_content.clone(), version));
            let result = future.await;
            if saving.try_set(false).is_some() {
                // The person left the page.
                return;
            }
            match result {
                Ok(new_version) => {
                    conflict.set(None);
                    reference.set(None);
                    // The saved text is the new baseline: the stored
                    // draft goes (KAIROS-T-0581).
                    known.set_value(ServerCopy {
                        title: sent_title.clone(),
                        content: sent_content.clone(),
                        version: new_version,
                    });
                    writer.saved(&sent_content);
                    accepted.set_value(None);
                    orig_title.set(sent_title);
                    orig_content.set(sent_content);
                    base_version.set(new_version);
                    draft_restored.set(false);
                    appended.set(false);
                    // The editor stays open after a save (KAIROS-T-0618,
                    // and Dylan on 2026-12-25): Cancel goes back to the
                    // content.
                    // A page with no `server` closes the editor after a
                    // save. Text that came during the save keeps it open.
                    let all_saved = !unread.get_untracked() && !dirty_untracked();
                    if server.is_some() || all_saved {
                        on_saved.run(new_version);
                    }
                }
                Err(SaveError::Conflict(current)) => {
                    // The dialog shows the text as it is now, or says that
                    // Kairos cannot read it.
                    let _ = writer.pull();
                    conflict.set(Some(current));
                }
                Err(SaveError::Api(e)) => {
                    error.set(Some(super::item::api::error_text(&e)));
                }
            }
        });
    };
    let save = move |_| {
        // An edit and its undo: the text is the stored one, so there is
        // nothing to save (KAIROS-T-0904).
        if writer.pull() && dirty_untracked() {
            save_as(base_version.get_untracked());
        }
    };
    // The question before a save of an unsure text.
    let review_open = RwSignal::new(false);
    Effect::new(move |_| review_open.set(review.with(Option::is_some)));
    let accept_review = Callback::new(move |_| {
        if let Some(asked) = review.get_untracked() {
            accepted.set_value(Some(asked.content));
            review.set(None);
            save_as(asked.version);
        }
    });
    let review_as_markdown = Callback::new(move |_| {
        review.set(None);
        if writer.pull() {
            markdown_for_now();
        }
    });

    // The merge dialog is open while there is a conflict. Its three ways
    // out read the server copy at the time of the click.
    let conflict_open = RwSignal::new(false);
    Effect::new(move |_| conflict_open.set(conflict.with(Option::is_some)));
    let keep_mine = Callback::new(move |_| {
        if let Some(version) = conflict.with_untracked(|c| c.as_ref().map(|s| s.version)) {
            save_as(version);
        }
    });
    let take_theirs = Callback::new(move |_| {
        if let Some(s) = conflict.get_untracked() {
            writer.give_up();
            unsure.set(false);
            title.set(s.title.clone());
            content.set(s.content.clone());
            orig_title.set(s.title.clone());
            orig_content.set(s.content.clone());
            base_version.set(s.version);
            known.set_value(ServerCopy {
                title: s.title,
                content: s.content,
                version: s.version,
            });
        }
        draft_restored.set(false);
        appended.set(false);
        conflict.set(None);
        reference.set(None);
    });
    // KAIROS-T-0578: the draft that "Append my change after theirs" makes,
    // from the base of the draft, the draft, and the server copy.
    let appended_draft = Memo::new(move |_| {
        conflict.with(|server| {
            server.as_ref().and_then(|server| {
                append_after_theirs(
                    (&orig_title.read(), &orig_content.read()),
                    (&title.read(), &content.read()),
                    (&server.title, &server.content),
                )
            })
        })
    });
    let append_mine = Callback::new(move |_| {
        if !writer.pull() {
            return;
        }
        let (Some(server), Some((new_title, new_content))) =
            (conflict.get_untracked(), appended_draft.get_untracked())
        else {
            return;
        };
        title.set(new_title);
        content.set(new_content);
        orig_title.set(server.title.clone());
        orig_content.set(server.content.clone());
        base_version.set(server.version);
        known.set_value(ServerCopy {
            title: server.title,
            content: server.content,
            version: server.version,
        });
        if mode.with_untracked(|mode| mode == PREVIEW) {
            mode.set(edit_mode().to_string());
        }
        editing.set(true);
        draft_restored.set(false);
        appended.set(true);
        conflict.set(None);
        reference.set(None);
    });
    let merge_manually = Callback::new(move |_| {
        if let Some(s) = conflict.get_untracked() {
            base_version.set(s.version);
            known.set_value(ServerCopy {
                title: s.title.clone(),
                content: s.content.clone(),
                version: s.version,
            });
            reference.set(Some(s));
        }
        conflict.set(None);
    });

    // Toolbar insertion at the cursor (KAIROS-T-0086). Selection indexes
    // are UTF-16 code units, so splicing happens in UTF-16 space — byte
    // indexes would panic mid-codepoint on non-ASCII content.
    let apply_syntax = move |prefix: &str, suffix: &str, placeholder: &str| {
        let Some(el) = textarea_ref.get_untracked() else {
            return;
        };
        let value = el.value();
        let units: Vec<u16> = value.encode_utf16().collect();
        let start = (el.selection_start().ok().flatten().unwrap_or(0) as usize).min(units.len());
        let end =
            (el.selection_end().ok().flatten().unwrap_or(0) as usize).clamp(start, units.len());
        let selected = String::from_utf16_lossy(&units[start..end]);
        let inserted = if selected.is_empty() {
            format!("{prefix}{placeholder}{suffix}")
        } else {
            format!("{prefix}{selected}{suffix}")
        };
        let inserted_units: Vec<u16> = inserted.encode_utf16().collect();
        let mut new_units = Vec::with_capacity(units.len() + inserted_units.len());
        new_units.extend_from_slice(&units[..start]);
        new_units.extend_from_slice(&inserted_units);
        new_units.extend_from_slice(&units[end..]);
        let new_value = String::from_utf16_lossy(&new_units);
        // Element first (cursor placement), then the signal — same string,
        // so the reactive re-render leaves the cursor where we put it.
        el.set_value(&new_value);
        let cursor = (start + inserted_units.len()) as u32;
        let _ = el.set_selection_range(cursor, cursor);
        let _ = el.focus();
        content.set(new_value);
    };

    // KAIROS-T-0826: the uploads that run, and the refusals. An upload
    // does not block the editor: a placeholder stands at the cursor, and
    // the markdown of the image takes its place when the server answers.
    // Save waits for the uploads, so that no placeholder is saved.
    let uploading = RwSignal::new(0u32);
    let upload_refusals = RwSignal::new(Vec::<String>::new());
    let next_upload = StoredValue::new(0u32);
    let takes_images = uploader.is_some();
    let uploader = StoredValue::new_local(uploader);
    // Put `with` in the place of `placeholder`. Each read and write is a
    // `try_`: the upload can end after the person left the page.
    let settle = move |placeholder: String, with: String| {
        let Some(current) = content.try_get_untracked() else {
            return;
        };
        let live = textarea_ref
            .try_get_untracked()
            .flatten()
            .filter(|el| el.is_connected());
        let cursor = live
            .as_ref()
            .and_then(|el| el.selection_start().ok().flatten())
            .unwrap_or(0) as usize;
        let Some((text, cursor)) = replace_placeholder(&current, &placeholder, &with, cursor)
        else {
            return;
        };
        if let Some(el) = &live {
            // Element first, then the signal: the same string, so the
            // reactive write leaves the cursor where it is put here.
            el.set_value(&text);
            let _ = el.set_selection_range(cursor as u32, cursor as u32);
        }
        let _ = content.try_set(text);
    };
    // Upload each file. The placeholders go at the cursor now, in the
    // order of the files; a refused file shows its reason, and its
    // placeholder goes.
    let upload_files = move |files: Vec<web_sys::File>| {
        let Some(upload) = uploader.get_value() else {
            return;
        };
        let Some(el) = textarea_ref.get_untracked() else {
            return;
        };
        upload_refusals.set(Vec::new());
        let mut queued = Vec::new();
        for file in files {
            if file.size() > MAX_IMAGE_BYTES {
                upload_refusals.update(|all| {
                    all.push(format!(
                        "{}: The image is larger than 512 KB. Make the image smaller, then \
                         add it again.",
                        file.name()
                    ));
                });
                continue;
            }
            let n = next_upload.get_value() + 1;
            next_upload.set_value(n);
            let placeholder = upload_placeholder(n, &file.name());
            let value = el.value();
            let start = el.selection_start().ok().flatten().unwrap_or(0) as usize;
            let end = el.selection_end().ok().flatten().unwrap_or(0) as usize;
            let (new_value, cursor) = splice_utf16(&value, start, end, &placeholder);
            el.set_value(&new_value);
            let _ = el.set_selection_range(cursor as u32, cursor as u32);
            content.set(new_value);
            queued.push((file, placeholder));
        }
        let _ = el.focus();
        if queued.is_empty() {
            return;
        }
        uploading.update(|n| *n += 1);
        leptos::task::spawn_local(async move {
            for (file, placeholder) in queued {
                let name = file.name();
                match upload(file).await {
                    Ok(markdown) => settle(placeholder, markdown),
                    Err(reason) => {
                        settle(placeholder, String::new());
                        let _ =
                            upload_refusals.try_update(|all| all.push(format!("{name}: {reason}")));
                    }
                }
            }
            let _ = uploading.try_update(|n| *n = n.saturating_sub(1));
        });
    };
    let on_paste = move |event: web_sys::ClipboardEvent| {
        if !takes_images {
            return;
        }
        let Some(data) = event.clipboard_data() else {
            return;
        };
        let files = files_of(data.files());
        let has = |kind: &str| data.get_data(kind).is_ok_and(|text| !text.is_empty());
        if !paste_is_an_upload(files.len(), has("text/plain"), has("text/html")) {
            return;
        }
        event.prevent_default();
        upload_files(files);
    };
    let on_drop = move |event: web_sys::DragEvent| {
        if !takes_images {
            return;
        }
        let files = files_of(event.data_transfer().and_then(|data| data.files()));
        if files.is_empty() {
            // A drop of text or of a link: that of the browser.
            return;
        }
        // The browser would open the file in the place of the page.
        event.prevent_default();
        upload_files(files);
    };
    let on_dragover = move |event: web_sys::DragEvent| {
        // Only for a drag of files: the textarea then takes the drop. A
        // drag of text keeps the caret that the browser shows.
        if takes_images && drags_files(&event) {
            event.prevent_default();
        }
    };
    // KAIROS-T-0904: the Write mode takes no image file yet. It says so, and
    // the browser does not open the file in the place of the page.
    let image_refused = RwSignal::new(false);
    Effect::new(move |_| {
        shown.track();
        image_refused.set(false);
    });
    let refuse_paste = move |event: web_sys::ClipboardEvent| {
        image_refused.set(false);
        let Some(data) = event.clipboard_data() else {
            return;
        };
        let has = |kind: &str| data.get_data(kind).is_ok_and(|text| !text.is_empty());
        let files = files_of(data.files()).len();
        if paste_is_an_upload(files, has("text/plain"), has("text/html")) {
            event.prevent_default();
            event.stop_propagation();
            image_refused.set(true);
        }
    };
    let refuse_drop = move |event: web_sys::DragEvent| {
        if drags_files(&event) {
            event.prevent_default();
            event.stop_propagation();
            image_refused.set(true);
        }
    };
    let on_dragover_files = move |event: web_sys::DragEvent| {
        if drags_files(&event) {
            event.prevent_default();
        }
    };

    let body = view! {
        <div class="kairos-editor">
            {move || (own_edit_button && !editing.get() && !read_only.get()).then(|| view! {
                <Group justify="end">
                    <span data-testid="content-edit">
                        <Button variant="default" size="xs" on_click=start_edit>"Edit"</Button>
                    </span>
                </Group>
            })}
            {move || editing.get().then(|| view! {
            <Group justify="between">
                {move || (!read_only.get()).then(|| view! {
                    <SegmentedControl
                        options=vec![WRITE.to_string(), MARKDOWN.to_string(), PREVIEW.to_string()]
                        value=choice
                    />
                })}
                <Group gap="sm">
                    <Pill color=token::ICE>
                        {move || if read_only.get() {
                            format!("v{} — read-only", base_version.get())
                        } else {
                            format!("editing v{}", base_version.get())
                        }}
                    </Pill>
                    <Button
                        disabled=move || {
                            read_only.get() || !(dirty() || unread.get()) || uploading.get() != 0
                        }
                        loading=saving
                        loading_label="Saving…"
                        on_click=Callback::new(save)
                    >
                        "Save"
                    </Button>
                    {(read_first).then(|| view! {
                        <span data-testid="content-cancel">
                            <Button variant="default" on_click=cancel>"Cancel"</Button>
                        </span>
                    })}
                </Group>
            </Group>
            })}

            {move || {
                let reason = read_only_reason.get();
                (read_only.get() && !reason.is_empty()).then(|| view! {
                    <span data-testid="editor-read-only-reason">
                        <Text size="xs" dimmed=true>{reason}</Text>
                    </span>
                })
            }}

            {move || (draft_restored.get() && dirty() && !read_only.get()).then(|| view! {
                <div data-testid="editor-draft-restored">
                    <Alert title="Draft restored" color=token::GOLD>
                        <Group justify="between">
                            <Text size="sm" dimmed=true>
                                "This is your draft from before. Save it, or discard it."
                            </Text>
                            <Button variant="default" size="xs" on_click=discard>
                                "Discard draft"
                            </Button>
                        </Group>
                    </Alert>
                </div>
            })}

            {move || (appended.get() && dirty() && !read_only.get()).then(|| view! {
                <div data-testid="editor-appended">
                    <Alert title="Your change is after their text" color=token::GOLD>
                        <Text size="sm" dimmed=true>
                            "Read the draft, then save it. Kairos saves nothing until you click Save."
                        </Text>
                    </Alert>
                </div>
            })}

            {move || error.get().map(|message| view! {
                <Alert title="Save failed" color=token::BAD>
                    <Text size="sm" dimmed=true>{message}</Text>
                </Alert>
            })}

            {move || (unread.get() && shown.get() == Shown::Write).then(|| view! {
                <div data-testid="editor-unread" role="alert">
                    <Alert title="Kairos cannot save this text" color=token::BAD>
                        <Text size="sm" dimmed=true>{UNREAD}</Text>
                    </Alert>
                </div>
            })}

            {move || write_failed.get().filter(|_| shown.get() == Shown::Markdown).map(|message| view! {
                <div data-testid="editor-write-failed">
                    <Alert title="This is the Markdown mode" color=token::GOLD>
                        <Text size="sm" dimmed=true>{message}</Text>
                    </Alert>
                </div>
            })}

            {move || match shown.get() {
                // Read-only renders the content as it stands on the
                // server: the title as text, the markdown rendered. No
                // textarea, so there is nothing to type into and lose.
                // A stored draft is not shown here and stays stored.
                Shown::ReadOnly => view! {
                    {(!read_first).then(|| view! {
                        <Text bright=true bold=true>{orig_title.get()}</Text>
                    })}
                    <div class="kairos-markdown" inner_html=terms.with(|terms| {
                        markdown::to_html_with_terms(&orig_content.get(), terms)
                    })></div>
                }.into_any(),
                Shown::Rendered => view! {
                    <div class="kairos-markdown" inner_html=terms.with(|terms| {
                        markdown::to_html_with_terms(&content.get(), terms)
                    })></div>
                }.into_any(),
                Shown::Write => view! {
                    <TextInput label="Title" value=title/>
                    {move || image_refused.get().then(|| view! {
                        <div data-testid="editor-write-image">
                            <Alert title="Kairos did not add the image" color=token::GOLD>
                                <Text size="sm" dimmed=true>
                                    {if takes_images { IMAGE_IN_WRITE } else { NO_IMAGE }}
                                </Text>
                            </Alert>
                        </div>
                    })}
                    <div
                        on:paste:capture=refuse_paste
                        on:drop:capture=refuse_drop
                        on:dragover=on_dragover_files
                    >
                        <WriteArea writer leaving=store_draft_now/>
                    </div>
                }.into_any(),
                Shown::Markdown => view! {
                    <TextInput label="Title" value=title/>
                    <Group justify="between">
                        <label class="cl-field__label" for="kairos-editor-content">"Content"</label>
                        <Group gap="xs">
                            {TOOLBAR.iter().map(|(label, tooltip, prefix, suffix, placeholder)| {
                                view! {
                                    <ActionIcon
                                        title=*tooltip
                                        on_click=Callback::new(move |_| apply_syntax(prefix, suffix, placeholder))
                                    >
                                        {*label}
                                    </ActionIcon>
                                }
                            }).collect_view()}
                        </Group>
                    </Group>
                    // KAIROS-T-0826: above the content, so that the person
                    // sees them without a scroll.
                    {move || (uploading.get() != 0).then(|| view! {
                        <span data-testid="editor-image-uploading" role="status">
                            <Text size="xs" dimmed=true>
                                "Kairos uploads the image. You can save when the upload ends."
                            </Text>
                        </span>
                    })}
                    {move || {
                        let refusals = upload_refusals.get();
                        (!refusals.is_empty()).then(|| view! {
                            <div data-testid="editor-image-refused">
                                <Alert title="Kairos did not take the image" color=token::BAD>
                                    <Group justify="between">
                                        <Stack gap="xs">
                                            {refusals.into_iter().map(|reason| view! {
                                                <Text size="sm" dimmed=true>{reason}</Text>
                                            }).collect_view()}
                                        </Stack>
                                        <ActionIcon
                                            title="Dismiss"
                                            on_click=Callback::new(move |_| upload_refusals.set(Vec::new()))
                                        >
                                            "×"
                                        </ActionIcon>
                                    </Group>
                                </Alert>
                            </div>
                        })
                    }}
                    <MentionBox value=content>
                        <textarea
                            class="kairos-editor__textarea"
                            id="kairos-editor-content"
                            node_ref=textarea_ref
                            prop:value=move || content.get()
                            on:input=move |e| {
                                let text = event_target_value(&e);
                                if orig_content.with_untracked(|orig| *orig == text) {
                                    unsure.set(false);
                                }
                                content.set(text);
                            }
                            on:paste=on_paste
                            on:drop=on_drop
                            on:dragover=on_dragover
                        ></textarea>
                    </MentionBox>
                    {takes_images.then(|| view! {
                        <span data-testid="editor-image-hint">
                            <Text size="xs" dimmed=true>{IMAGE_HINT}</Text>
                        </span>
                    })}
                }.into_any(),
            }}

            // Manual merge: the server copy stays pinned for reference.
            {move || reference.get().map(|server| view! {
                <Alert title=format!("Merging by hand onto v{}", server.version) color=token::GOLD>
                    <div class="kairos-editor__reference">
                        <Group justify="between">
                            <Text size="sm" dimmed=true>
                                "The server copy is below for reference; edit your draft above and save when merged."
                            </Text>
                            <ActionIcon title="Dismiss the server copy" on_click=Callback::new(move |_| reference.set(None))>
                                "×"
                            </ActionIcon>
                        </Group>
                        <Text size="sm" bright=true>{server.title.clone()}</Text>
                        <textarea
                            class="kairos-editor__textarea kairos-editor__textarea--pane"
                            readonly=true
                            prop:value=server.content.clone()
                        ></textarea>
                    </div>
                </Alert>
            })}
        </div>
    };

    view! {
        {if read_first {
            view! { <Card>{body}</Card> }.into_any()
        } else {
            view! { <Panel title="Content">{body}</Panel> }.into_any()
        }}

        // ---- the question before a save that Kairos is not sure of --------
        <Modal
            open=review_open
            title="Read the changes before you save"
            size="xl"
            on_close=Callback::new(move |_| review.set(None))
            footer=std::sync::Arc::new(move || view! {
                <Button variant="default" on_click=Callback::new(move |_| review.set(None))>
                    "Go back"
                </Button>
                {(shown.get() == Shown::Write).then(|| view! {
                    <Button variant="default" on_click=review_as_markdown>"Edit as Markdown"</Button>
                })}
                <Button on_click=accept_review>"Save"</Button>
            }.into_any())
        >
            {move || review.get().map(|asked| {
                let lines =
                    diff_lines(&ended(&orig_content.get_untracked()), &ended(&asked.content));
                view! {
                    <Stack gap="sm">
                        <Text size="sm" dimmed=true>
                            "Kairos could not be sure that only your edit changed."
                        </Text>
                        <Text size="xs" dimmed=true>
                            "A line with a minus sign goes away. A line with a plus sign is new."
                        </Text>
                        <div class="kairos-editor__diff" data-testid="review-diff"
                            style="max-height:420px;overflow:auto;">
                            <DiffLines lines/>
                        </div>
                    </Stack>
                }
            })}
        </Modal>

        // ---- the 409 merge dialog ------------------------------------------
        // COLLIERY-T-1836: an Aurora `Modal` (xl, 1060px) replaces the local
        // dialog. Escape, the scrim and × cancel, as the Cancel button
        // does; the dialog is locked while a save runs.
        <Modal
            open=conflict_open
            title="Edit conflict"
            size="xl"
            locked=saving
            on_close=Callback::new(move |_| conflict.set(None))
            footer=std::sync::Arc::new(move || view! {
                <Button variant="default" on_click=Callback::new(move |_| conflict.set(None))>
                    "Cancel"
                </Button>
                <Button variant="default" on_click=take_theirs>"Take theirs"</Button>
                <Button variant="default" on_click=merge_manually>"Merge manually"</Button>
                <Button
                    variant="default"
                    disabled=Signal::derive(move || appended_draft.with(Option::is_none))
                    on_click=append_mine
                >
                    "Append my change after theirs"
                </Button>
                <Button loading=saving loading_label="Saving…" on_click=keep_mine>
                    "Keep mine (overwrite)"
                </Button>
            }.into_any())
        >
            {move || conflict.get().map(|server| {
                // KAIROS-T-0578: a line diff, as the history page shows one:
                // "-" is only on the server, "+" is only in your edit.
                let mine_title = title.get_untracked();
                let title_lines = (server.title != mine_title)
                    .then(|| diff_lines(&server.title, &mine_title));
                let content_lines =
                    diff_lines(&ended(&server.content), &ended(&content.get_untracked()));
                let nothing_to_append = appended_draft.with_untracked(Option::is_none);
                view! {
                    <Stack gap="sm">
                        <Group justify="between">
                            <Text size="sm" dimmed=true>
                                "Someone saved this content while you edited it. Kairos did not overwrite their change. Select how to continue."
                            </Text>
                            <Pill color=token::BAD>
                                {format!(
                                    "server is at v{} — you edited v{}",
                                    server.version,
                                    base_version.get_untracked(),
                                )}
                            </Pill>
                        </Group>
                        <Text size="xs" dimmed=true>
                            "A line with a minus sign is only on the server. A line with a plus sign is only in your edit."
                        </Text>
                        {move || unread.get().then(|| view! {
                            <Text size="sm" bright=true>{UNREAD}</Text>
                        })}
                        {nothing_to_append.then(|| view! {
                            <Text size="xs" dimmed=true>
                                "Your edit adds no line, so there is nothing to append."
                            </Text>
                        })}
                        <div class="kairos-editor__diff" data-testid="merge-diff"
                            style="max-height:420px;overflow:auto;">
                            <Stack gap="xs">
                                {title_lines.map(|lines| view! {
                                    <Text dimmed=true size="xs" bold=true>"Title"</Text>
                                    <DiffLines lines/>
                                })}
                                <Text dimmed=true size="xs" bold=true>"Content"</Text>
                                <DiffLines lines=content_lines/>
                            </Stack>
                        </div>
                    </Stack>
                }
            })}
        </Modal>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// KAIROS-T-0826: the markdown of an image goes in the place of the
    /// selection, and the cursor goes after it. Positions are UTF-16 units.
    #[test]
    fn the_markdown_of_an_image_goes_at_the_cursor() {
        let image = "![shot](/images/6f1c2f4e-58a0-4c6e-9d1f-0a8a3c1d2e3f)";
        // At the cursor, with no selection.
        assert_eq!(
            splice_utf16("See  here.", 4, 4, image),
            (format!("See {image} here."), 4 + image.len())
        );
        // In the place of a selection.
        assert_eq!(
            splice_utf16("See THIS here.", 4, 8, "![x](/images/1)"),
            ("See ![x](/images/1) here.".to_string(), 19)
        );
        // After a character that is two UTF-16 units: the position counts
        // units, not bytes and not characters.
        assert_eq!(
            splice_utf16("😀 end", 3, 3, "X"),
            ("😀 Xend".to_string(), 4)
        );
        // A position after the end is the end.
        assert_eq!(splice_utf16("ab", 9, 12, "c"), ("abc".to_string(), 3));
        assert_eq!(
            splice_utf16("", 0, 0, image),
            (image.to_string(), image.len())
        );
    }

    /// KAIROS-T-0826: a paste of text is left to the browser, also when
    /// the clipboard has a picture of that text.
    #[test]
    fn a_paste_of_text_is_not_an_upload() {
        // (files, text, HTML)
        assert!(paste_is_an_upload(1, false, false), "a screenshot");
        assert!(paste_is_an_upload(2, false, false));
        assert!(
            paste_is_an_upload(1, true, false),
            "a file of a file manager, with its name"
        );
        assert!(paste_is_an_upload(1, false, true), "an image of a web page");
        assert!(
            !paste_is_an_upload(1, true, true),
            "cells of a spreadsheet, and a picture of them"
        );
        assert!(!paste_is_an_upload(0, true, false), "text alone");
        assert!(!paste_is_an_upload(0, true, true));
        assert!(!paste_is_an_upload(0, false, false), "nothing");
    }

    /// KAIROS-T-0826: the markdown of the image takes the place of the
    /// placeholder of its upload, where the placeholder is at that time,
    /// and the cursor stays at its text.
    #[test]
    fn the_markdown_takes_the_place_of_the_placeholder() {
        let placeholder = upload_placeholder(1, "shot.png");
        assert_eq!(placeholder, "![Uploading shot.png…](kairos-upload:1)");
        let image = "![shot.png](/images/6f1c2f4e-58a0-4c6e-9d1f-0a8a3c1d2e3f)";
        // The person typed before and after the placeholder in the wait.
        let content = format!("More. Before {placeholder} after, and more.");
        let units = |text: &str| text.encode_utf16().count();
        let end = units(&content);
        let (text, cursor) =
            replace_placeholder(&content, &placeholder, image, end).expect("the placeholder");
        assert_eq!(text, format!("More. Before {image} after, and more."));
        assert_eq!(
            cursor,
            units(&text),
            "a cursor after the placeholder moves with the text"
        );
        // A cursor before the placeholder stays.
        let (_, cursor) = replace_placeholder(&content, &placeholder, image, 3).expect("there");
        assert_eq!(cursor, 3);
        // A cursor in the placeholder goes after the image.
        let inside = units("More. Before ") + 4;
        let (text, cursor) =
            replace_placeholder(&content, &placeholder, image, inside).expect("there");
        assert_eq!(cursor, units("More. Before ") + units(image));
        assert!(text.contains(image));
        // A refused file: the placeholder goes, and the content is as before.
        let (text, _) = replace_placeholder(&content, &placeholder, "", 0).expect("there");
        assert_eq!(text, "More. Before  after, and more.");
        // The person deleted the placeholder: nothing to replace.
        assert_eq!(
            replace_placeholder("no placeholder", &placeholder, image, 0),
            None
        );
        // Each upload has a placeholder of its own, and a name cannot end it.
        assert_ne!(
            upload_placeholder(1, "a.png"),
            upload_placeholder(2, "a.png")
        );
        assert_eq!(
            upload_placeholder(3, "a](x)[b.png"),
            "![Uploading axb.png…](kairos-upload:3)"
        );
    }

    /// KAIROS-T-0323: the page of an item opens in Preview; the other
    /// editors open in Edit, as before. A restored draft opens in Edit
    /// (KAIROS-T-0581).
    #[test]
    fn the_editor_opens_in_preview_only_when_asked() {
        assert_eq!(initial_mode(true, false, WRITE), PREVIEW);
        assert_eq!(initial_mode(false, false, WRITE), WRITE);
        assert_eq!(initial_mode(true, true, MARKDOWN), MARKDOWN);
        // KAIROS-T-0836: a page that reads first shows no editor control,
        // but a restored draft opens the editor.
        assert!(!starts_editing(true, false));
        assert!(starts_editing(true, true));
        assert!(starts_editing(false, false));
    }

    /// KAIROS-T-0904: a person edits in Write until they choose Markdown.
    #[test]
    fn the_editor_opens_in_the_mode_of_the_person() {
        assert_eq!(edit_mode_of(None), WRITE);
        assert_eq!(edit_mode_of(Some("Write")), WRITE);
        assert_eq!(edit_mode_of(Some("Markdown")), MARKDOWN);
        assert_eq!(edit_mode_of(Some("Preview")), WRITE);
        assert_eq!(shown_of(false, true, WRITE), Shown::Write);
        assert_eq!(shown_of(false, true, MARKDOWN), Shown::Markdown);
        assert_eq!(shown_of(false, true, PREVIEW), Shown::Rendered);
        assert_eq!(shown_of(false, false, WRITE), Shown::Rendered);
        assert_eq!(shown_of(true, true, WRITE), Shown::ReadOnly);
    }

    /// KAIROS-T-0904: a reload does not forget that Kairos is not sure of
    /// the text. A draft of an older page has no such mark.
    #[test]
    fn a_draft_keeps_that_its_text_is_unsure() {
        let stored = draft_to_store("t", "mine", "t", "c", 3, true);
        let restored = draft_to_restore(stored.as_deref(), "t", "c").expect("restored");
        assert!(restored.unsure);
        let older = r#"{"title":"t","content":"mine","version":3}"#;
        let restored = draft_to_restore(Some(older), "t", "c").expect("restored");
        assert!(!restored.unsure);
    }

    /// KAIROS-T-0581: a draft that differs from its baseline is stored; a
    /// clean one is removed.
    #[test]
    fn only_a_dirty_draft_is_stored() {
        assert_eq!(draft_to_store("t", "c", "t", "c", 3, false), None);
        let stored = draft_to_store("t", "mine", "t", "c", 3, false).expect("dirty draft");
        let draft: Draft = serde_json::from_str(&stored).expect("draft json");
        assert_eq!(
            draft,
            Draft {
                title: "t".to_string(),
                content: "mine".to_string(),
                version: 3,
                unsure: false,
            }
        );
        assert!(draft_to_store("new title", "c", "t", "c", 3, false).is_some());
    }

    /// KAIROS-T-0581: the mount restores a stored draft with its own base
    /// version, and nothing for a draft that equals the server copy, an
    /// unreadable value, or no value.
    #[test]
    fn the_mount_restores_a_draft_that_differs() {
        let stored = draft_to_store("t", "mine", "t", "c", 3, false);
        let restored = draft_to_restore(stored.as_deref(), "t", "c").expect("restored");
        assert_eq!(restored.content, "mine");
        // The server moved on: the draft keeps v3, so a save gets 409.
        let after_change = draft_to_restore(stored.as_deref(), "t", "theirs").expect("restored");
        assert_eq!(after_change.version, 3);
        // Someone saved the same text: nothing to restore.
        assert_eq!(draft_to_restore(stored.as_deref(), "t", "mine"), None);
        assert_eq!(draft_to_restore(Some("not json"), "t", "c"), None);
        assert_eq!(draft_to_restore(None, "t", "c"), None);
    }

    fn copy(title: &str, content: &str, version: i32) -> ServerCopy {
        ServerCopy {
            title: title.to_string(),
            content: content.to_string(),
            version,
        }
    }

    /// KAIROS-T-0618: a copy that is not newer changes nothing. The page
    /// gives the copy of a save after the editor knows it.
    #[test]
    fn an_older_or_equal_copy_is_ignored() {
        let known = copy("t", "c", 4);
        assert_eq!(
            server_change(&known, &copy("t", "c", 4), 4, false),
            ServerChange::Ignore
        );
        assert_eq!(
            server_change(&known, &copy("t", "old", 3), 4, true),
            ServerChange::Ignore
        );
    }

    /// KAIROS-T-0618: a clean editor shows the new copy (a move gave a new
    /// version, or someone else saved).
    #[test]
    fn a_clean_editor_takes_the_new_copy() {
        let known = copy("t", "c", 4);
        assert_eq!(
            server_change(&known, &copy("t", "c", 5), 4, false),
            ServerChange::Adopt
        );
        assert_eq!(
            server_change(&known, &copy("t", "theirs", 5), 4, false),
            ServerChange::Adopt
        );
    }

    /// KAIROS-T-0618: a panel action moves the version and not the text.
    /// The draft stays, and a save does not open the merge dialog.
    #[test]
    fn a_draft_moves_its_base_when_only_the_version_moved() {
        let known = copy("t", "c", 4);
        assert_eq!(
            server_change(&known, &copy("t", "c", 5), 4, true),
            ServerChange::Rebase
        );
    }

    /// KAIROS-T-0618: the text changed under the draft, or the draft is
    /// based on an older copy (a restored draft). The draft keeps its base:
    /// a save opens the merge dialog and overwrites nothing.
    #[test]
    fn a_draft_keeps_its_base_when_the_text_changed() {
        let known = copy("t", "c", 4);
        assert_eq!(
            server_change(&known, &copy("t", "theirs", 5), 4, true),
            ServerChange::Keep
        );
        assert_eq!(
            server_change(&known, &copy("new", "c", 5), 4, true),
            ServerChange::Keep
        );
        assert_eq!(
            server_change(&known, &copy("t", "c", 5), 2, true),
            ServerChange::Keep
        );
    }

    /// One key for each item, under the prefix that a logout clears.
    #[test]
    fn the_draft_key_names_the_item() {
        assert_eq!(draft_key("DEMO-T-0007"), "kairos-draft:DEMO-T-0007");
        assert!(draft_key("X-T-0001").starts_with(DRAFT_PREFIX));
    }

    /// KAIROS-T-0578: the lines that the draft adds, block by block; a
    /// missing newline at the end is not a change.
    #[test]
    fn the_added_lines_of_a_draft() {
        assert_eq!(added_lines("a\nb", "a\nb\nmine"), "mine");
        assert_eq!(
            added_lines("a\nb\n", "a\nmine 1\nb\nmine 2\n"),
            "mine 1\n\nmine 2"
        );
        assert_eq!(added_lines("a\nb", "a\nb\n"), "");
        assert_eq!(added_lines("a\nb", "a"), "");
        assert_eq!(added_lines("a\nb", "a\nB"), "B");
        assert_eq!(added_lines("", "mine"), "mine");
    }

    /// KAIROS-T-0578: "Append my change after theirs" keeps their note and
    /// puts the lines of the draft after it.
    #[test]
    fn append_puts_my_change_after_theirs() {
        let base = ("Title", "Intro.");
        let theirs = ("Title", "Intro.\n\n## Note n-1\n\nTheir note.");
        let mine = ("Title", "Intro.\nMy line.");
        assert_eq!(
            append_after_theirs(base, mine, theirs),
            Some((
                "Title".to_string(),
                "Intro.\n\n## Note n-1\n\nTheir note.\n\nMy line.".to_string()
            ))
        );
        // A new title of the draft wins; the content is theirs when the
        // draft adds no line.
        assert_eq!(
            append_after_theirs(base, ("My title", "Intro."), theirs),
            Some(("My title".to_string(), theirs.1.to_string()))
        );
        // The title of the server stays when the draft did not change it.
        assert_eq!(
            append_after_theirs(base, mine, ("Their title", "")),
            Some(("Their title".to_string(), "My line.".to_string()))
        );
        // Nothing to append: the draft only removes lines.
        assert_eq!(append_after_theirs(base, ("Title", ""), theirs), None);
    }
}
