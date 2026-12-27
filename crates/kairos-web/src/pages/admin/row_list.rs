//! The list of an admin page (KAIROS-T-0863, KAIROS-D-0024): one line for
//! each entry, with a filter box above the lines. A click on a line opens
//! the entry in place, and the actions are in its "More" menu. An entry
//! that nobody opened builds no form and reads nothing. An entry that closes
//! keeps its form, with the text in it (KAIROS-T-0888). An entry with a page
//! of its own is an [`AdminLinkRow`]: a click opens that page
//! (KAIROS-T-0864).
//!
//! The page makes one [`RowList`] outside its loaded data, so a new read of
//! the list (each save makes one) keeps the open entries and the filter.

use std::collections::BTreeSet;

use aurora_dark::components::{Button, Empty, Menu, Pill, TextInput};
use aurora_dark::tokens::token;
use leptos::context::Provider;
use leptos::prelude::*;

/// The open entries and the filter of one list.
#[derive(Clone, Copy)]
pub(crate) struct RowList {
    open: RwSignal<BTreeSet<String>>,
    filter: RwSignal<String>,
}

impl RowList {
    pub fn new() -> Self {
        Self {
            open: RwSignal::new(BTreeSet::new()),
            filter: RwSignal::new(String::new()),
        }
    }

    fn is_open(&self, key: &str) -> bool {
        self.open.with(|open| open.contains(key))
    }

    fn toggle(&self, key: &str) {
        self.open.update(|open| {
            if !open.remove(key) {
                open.insert(key.to_string());
            }
        });
    }

    /// Open an entry, for an action that shows its result in it. The page
    /// can be gone when the action ends.
    pub fn show(&self, key: String) {
        self.open.try_update(|open| open.insert(key));
    }

    /// Does the filter leave an entry with these texts? Tracked.
    fn shows(&self, texts: &[String]) -> bool {
        self.filter.with(|filter| matches(filter, texts))
    }
}

/// The entry that a form is in, as a context of the form. A form stays while
/// its entry is closed, so a refusal that comes then opens the entry again
/// (KAIROS-T-0888).
#[derive(Clone, Copy)]
pub(crate) struct EntryOfForm {
    list: RowList,
    key: StoredValue<String>,
}

impl EntryOfForm {
    pub fn show(&self) {
        if let Some(key) = self.key.try_get_value() {
            self.list.show(key);
        }
    }
}

/// Each word of the filter is in one of the texts, in capital or small
/// letters. An empty filter leaves each entry. Pure, host-tested.
fn matches(filter: &str, texts: &[String]) -> bool {
    let texts: Vec<String> = texts.iter().map(|text| text.to_lowercase()).collect();
    filter
        .to_lowercase()
        .split_whitespace()
        .all(|word| texts.iter().any(|text| text.contains(word)))
}

/// The filter box above the lines. `label` says what it finds.
#[component]
pub(crate) fn RowFilter(list: RowList, #[prop(into)] label: String) -> impl IntoView {
    view! {
        <div class="kairos-rows__filter">
            <TextInput
                value=list.filter
                input_type="search"
                aria_label=label.clone()
                placeholder=label
            />
        </div>
    }
}

/// What the list says when the filter leaves no entry. `texts`: the texts
/// of each entry, as [`AdminRow`] has them.
#[component]
pub(crate) fn NoMatch(list: RowList, texts: Vec<Vec<String>>) -> impl IntoView {
    let none = Memo::new(move |_| !texts.iter().any(|texts| list.shows(texts)));
    move || {
        none.get().then(|| {
            view! { <Empty message="Nothing agrees with the filter. Change the words, or clear them."/> }
        })
    }
}

/// One entry: a line, and its content below the line while it is open.
#[component]
pub(crate) fn AdminRow(
    list: RowList,
    /// The entry in [`RowList`]: an id, which a rename does not change.
    #[prop(into)]
    key: String,
    #[prop(into)] title: String,
    /// The quiet line under the title.
    #[prop(into)]
    quiet: String,
    /// The texts that the filter reads.
    texts: Vec<String>,
    /// The facts at the end of the line.
    #[prop(optional)]
    facts: Vec<String>,
    /// What needs a person, each in the colour of a warning.
    #[prop(optional)]
    attention: Vec<&'static str>,
    /// The items of the "More" menu.
    menu: ChildrenFn,
    children: ChildrenFn,
) -> impl IntoView {
    let key = StoredValue::new(key);
    let open = Memo::new(move |_| key.with_value(|key| list.is_open(key)));
    let expanded = move || open.get().to_string();
    // It stays true after the first open: a close hides the form only.
    let opened = Memo::new(move |before: Option<&bool>| before == Some(&true) || open.get());
    let name = title.clone();
    let hidden = Memo::new(move |_| !list.shows(&texts));
    let children = StoredValue::new(children);
    view! {
        <div
            class="kairos-row"
            data-open=expanded
            style:display=move || if hidden.get() { "none" } else { "" }
        >
            <div class="kairos-row__line">
                <button
                    type="button"
                    class="kairos-row__toggle"
                    aria-expanded=expanded
                    on:click=move |_| key.with_value(|key| list.toggle(key))
                >
                    <span aria-hidden="true">{move || if open.get() { "▾" } else { "▸" }}</span>
                    <RowText title quiet/>
                </button>
                <RowEnd name facts attention menu=Some(menu)/>
            </div>
            <Show when=move || opened.get()>
                <div
                    class="kairos-row__body"
                    style:display=move || if open.get() { "" } else { "none" }
                >
                    // A `provide_context` here would be one for all entries: a
                    // component has no owner of its own.
                    <Provider value=EntryOfForm { list, key }>
                        {children.with_value(|children| children())}
                    </Provider>
                </div>
            </Show>
        </div>
    }
}

/// One entry that has a page of its own: a click on the line opens `href`.
#[component]
pub(crate) fn AdminLinkRow(
    list: RowList,
    #[prop(into)] href: String,
    #[prop(into)] title: String,
    /// The quiet line under the title.
    #[prop(into)]
    quiet: String,
    /// The texts that the filter reads.
    texts: Vec<String>,
    /// The facts at the end of the line.
    #[prop(optional)]
    facts: Vec<String>,
    /// The items of the "More" menu. `None`: the person has no action here.
    menu: Option<ChildrenFn>,
) -> impl IntoView {
    let hidden = Memo::new(move |_| !list.shows(&texts));
    let name = title.clone();
    view! {
        <div class="kairos-row" style:display=move || if hidden.get() { "none" } else { "" }>
            <div class="kairos-row__line">
                <a class="kairos-row__toggle" href=href>
                    <RowText title quiet/>
                </a>
                <RowEnd name facts attention=Vec::new() menu/>
            </div>
        </div>
    }
}

/// The name of an entry and the quiet words after it.
#[component]
fn RowText(title: String, quiet: String) -> impl IntoView {
    view! {
        <span class="kairos-row__text">
            <span class="kairos-card__title">{title}</span>
            <span class="kairos-row__quiet">{quiet}</span>
        </span>
    }
}

/// The end of a line: the marks, the facts and the "More" menu.
#[component]
fn RowEnd(
    name: String,
    facts: Vec<String>,
    attention: Vec<&'static str>,
    menu: Option<ChildrenFn>,
) -> impl IntoView {
    view! {
        {attention
            .into_iter()
            .map(|text| view! { <Pill color=token::GOLD>{text}</Pill> })
            .collect_view()}
        <span class="kairos-row__facts">{facts.join(" · ")}</span>
        {menu.map(|menu| view! {
            <Menu label="More" align="end" aria_label=format!("More for {name}") children=menu/>
        })}
    }
}

/// The button that opens and closes the form of a new entry. `new` is its
/// text while the form is closed: "New team".
#[component]
pub(crate) fn FormToggle(open: RwSignal<bool>, new: &'static str) -> impl IntoView {
    view! {
        <Button variant="default" size="xs"
            on_click=Callback::new(move |()| open.update(|open| *open = !*open))>
            {move || if open.get() { "Close the form" } else { new }}
        </Button>
    }
}

/// A form that shows on request (KAIROS-D-0024). It keeps its text while it
/// is closed.
#[component]
pub(crate) fn Composer(open: RwSignal<bool>, children: Children) -> impl IntoView {
    view! { <div style:display=move || if open.get() { "" } else { "none" }>{children()}</div> }
}

/// The rules of the fields of a form, closed until a person asks.
#[component]
pub(crate) fn About(
    #[prop(default = "About these fields")] label: &'static str,
    children: Children,
) -> impl IntoView {
    view! {
        <details class="kairos-about">
            <summary>{label}</summary>
            <div class="kairos-about__text">{children()}</div>
        </details>
    }
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn the_filter_needs_each_word_in_some_text() {
        let texts = [
            "payments-api",
            "github · acme/payments-api · owner: platform",
        ]
        .map(String::from);
        assert!(matches("", &texts));
        assert!(matches("  ", &texts));
        assert!(matches("PAY", &texts));
        assert!(matches("platform pay", &texts));
        assert!(!matches("platform portal", &texts));
        assert!(!matches("web", &texts));
    }
}
