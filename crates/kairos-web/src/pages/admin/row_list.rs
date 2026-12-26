//! The list of an admin page (KAIROS-T-0863, KAIROS-D-0024): one line for
//! each entry, with a filter box above the lines. A click on a line opens
//! the entry in place, and the actions are in its "More" menu. A closed
//! entry builds no form and reads nothing.
//!
//! The page makes one [`RowList`] outside its loaded data, so a new read of
//! the list (each save makes one) keeps the open entries and the filter.

use std::collections::BTreeSet;

use aurora_dark::components::{Menu, Pill, TextInput};
use aurora_dark::tokens::token;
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

    /// Open an entry, for an action that shows its result in it.
    pub fn show(&self, key: &str) {
        self.open.update(|open| {
            open.insert(key.to_string());
        });
    }

    /// Does the filter leave an entry with these texts? Tracked.
    pub fn shows(&self, texts: &[&str]) -> bool {
        self.filter.with(|filter| matches(filter, texts))
    }
}

/// Each word of the filter is in one of the texts, in capital or small
/// letters. An empty filter leaves each entry. Pure, host-tested.
fn matches(filter: &str, texts: &[&str]) -> bool {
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
    /// The texts that the filter reads, with the title and the quiet line.
    #[prop(optional)]
    also: Vec<String>,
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
    let menu_name = format!("More for {title}");
    let texts = {
        let mut texts = vec![title.clone(), quiet.clone()];
        texts.extend(also);
        texts
    };
    let hidden = Memo::new(move |_| {
        let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
        !list.shows(&texts)
    });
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
                    <span class="kairos-row__text">
                        <span class="kairos-card__title">{title}</span>
                        <span class="kairos-row__quiet">{quiet}</span>
                    </span>
                </button>
                {attention
                    .into_iter()
                    .map(|text| view! { <Pill color=token::GOLD>{text}</Pill> })
                    .collect_view()}
                <span class="kairos-row__facts">{facts.join(" · ")}</span>
                <Menu label="More" align="end" aria_label=menu_name children=menu/>
            </div>
            <Show when=move || open.get()>
                <div class="kairos-row__body">{children.with_value(|children| children())}</div>
            </Show>
        </div>
    }
}

/// The rules of the fields of a form, closed until a person asks.
#[component]
pub(crate) fn About(children: Children) -> impl IntoView {
    view! {
        <details class="kairos-about">
            <summary>"About these fields"</summary>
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
        ];
        assert!(matches("", &texts));
        assert!(matches("  ", &texts));
        assert!(matches("PAY", &texts));
        assert!(matches("platform pay", &texts));
        assert!(!matches("platform portal", &texts));
        assert!(!matches("web", &texts));
    }
}
