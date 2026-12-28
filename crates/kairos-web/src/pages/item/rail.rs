//! The rail of the item page (KAIROS-T-0837, KAIROS-D-0024): a list of the
//! facts of the item, then one closed section for each thing that the
//! person can change. A fact with no value does not show. A section opens
//! in place, from its row or from the fact that it holds. So a person who
//! reads an item sees no form.
//!
//! A person who works on items all day can keep the sections open: the
//! setting "Item panels" of the user menu, kept in this browser.

use aurora_dark::components::Select;
use leptos::prelude::*;

use super::api::{Claim, Family, Owner, State};
use super::state::state_rows;

/// The localStorage key of the setting.
const STORAGE_KEY: &str = "kairos.itemPanels";
const OPEN: &str = "open";
const CLOSED: &str = "closed";

/// The setting: the sections of the rail are open when the page loads.
#[derive(Clone, Copy)]
pub(crate) struct PanelsOpen(pub RwSignal<bool>);

fn local_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

/// The setting, as a signal in the context: read from this browser, and
/// written back on each change. Closed by default.
pub fn provide_panels_setting() {
    let stored = local_storage().and_then(|s| s.get_item(STORAGE_KEY).ok().flatten());
    let open = RwSignal::new(stored.as_deref() == Some(OPEN));
    Effect::new(move |_| {
        let value = if open.get() { OPEN } else { CLOSED };
        if let Some(storage) = local_storage() {
            let _ = storage.set_item(STORAGE_KEY, value);
        }
    });
    provide_context(PanelsOpen(open));
}

/// The control of the setting, for the user menu.
#[component]
pub fn PanelsSetting() -> impl IntoView {
    let PanelsOpen(open) = expect_context::<PanelsOpen>();
    let value = RwSignal::new(if open.get_untracked() { OPEN } else { CLOSED }.to_string());
    Effect::new(move |_| open.set(value.get() == OPEN));
    let pairs = vec![
        (
            CLOSED.to_string(),
            "Item panels: closed until I open one".to_string(),
        ),
        (OPEN.to_string(), "Item panels: always open".to_string()),
    ];
    view! {
        <span data-testid="item-panels-setting">
            <Select option_pairs=pairs value aria_label="Item panels"/>
        </span>
    }
}

/// The rail of one item page: the section that a fact asked to open.
#[derive(Clone, Copy)]
pub(crate) struct Rail {
    request: RwSignal<Option<&'static str>>,
}

impl Rail {
    /// Open the section `key`, and bring it into view.
    pub(crate) fn open(self, key: &'static str) {
        self.request.set(Some(key));
    }
}

/// Call once for each item page, before its sections.
pub(crate) fn provide_rail() -> Rail {
    let rail = Rail {
        request: RwSignal::new(None),
    };
    provide_context(rail);
    rail
}

/// One section of the rail: a row with the name of the section, and its
/// content under the row when it is open. `key` names it for a fact.
/// `inline`: while it is closed, the row sits on one line with the other
/// inline sections (the things to add: a relationship, metadata, a
/// reference).
#[component]
pub(crate) fn RailSection(
    key: &'static str,
    title: &'static str,
    #[prop(optional)] inline: bool,
    children: Children,
) -> impl IntoView {
    let default_open =
        use_context::<PanelsOpen>().is_some_and(|PanelsOpen(open)| open.get_untracked());
    let open = RwSignal::new(default_open);
    let section = NodeRef::<leptos::html::Section>::new();
    if let Some(rail) = use_context::<Rail>() {
        Effect::new(move |_| {
            if rail.request.get() == Some(key) {
                open.set(true);
                rail.request.set(None);
                if let Some(section) = section.get_untracked() {
                    request_animation_frame(move || section.scroll_into_view());
                }
            }
        });
    }
    view! {
        <section
            node_ref=section
            class="kairos-rail__section"
            class:kairos-rail__section--inline=inline
            data-rail=key
            data-open=move || open.get().to_string()
        >
            <button
                type="button"
                class="kairos-rail__head"
                data-testid="rail-toggle"
                aria-expanded=move || open.get().to_string()
                aria-label=move || {
                    let verb = if open.get() { "Close" } else { "Open" };
                    format!("{verb} {title}")
                }
                on:click=move |_| open.update(|open| *open = !*open)
            >
                <span class="kairos-rail__title">{move || if open.get() { "Close" } else { title }}</span>
                <span aria-hidden="true">{move || if open.get() { "▾" } else { "▸" }}</span>
            </button>
            <div class="kairos-rail__body" style:display=move || if open.get() { "" } else { "none" }>
                {children()}
            </div>
        </section>
    }
}

/// One fact of the list: its label, its value, and the section that
/// changes it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Fact {
    pub label: &'static str,
    pub value: String,
    pub section: &'static str,
}

/// What the page knows about the item, for the facts.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct FactSource {
    /// The board and the column: `Kairos / Active`.
    pub place: Option<String>,
    pub claim: Option<Claim>,
    pub state: Option<State>,
    pub repository: Option<String>,
    pub work_class: Option<String>,
    pub owner: Option<Owner>,
    /// The owner of a document or an ADR: the name of the team, or the
    /// organization (KAIROS-A-0094).
    pub doc_owner: Option<String>,
    pub complexity: Option<String>,
    pub lifecycle: Option<String>,
    /// The state of an ADR (KAIROS-A-0095).
    pub adr_state: Option<String>,
}

/// The facts of an item, in the order of the rail. A fact with no value
/// is not in the list. Pure, host-tested.
pub(crate) fn facts(family: Family, source: &FactSource) -> Vec<Fact> {
    let mut out = Vec::new();
    let mut push = |label: &'static str, value: Option<String>, section: &'static str| {
        if let Some(value) = value.filter(|value| !value.trim().is_empty()) {
            out.push(Fact {
                label,
                value,
                section,
            });
        }
    };
    push("Board", source.place.clone(), "board");
    if matches!(family, Family::Document | Family::Adr) {
        push("Owner", source.doc_owner.clone(), "doc-owner");
    }
    push("State", source.adr_state.clone(), super::adr::SECTION);
    if family == Family::Task {
        push(
            "Claim",
            source.claim.as_ref().map(|claim| {
                if claim.agent {
                    format!("{} (agent)", claim.display_name)
                } else {
                    claim.display_name.clone()
                }
            }),
            "claim",
        );
        for (label, value) in source.state.as_ref().map(state_rows).unwrap_or_default() {
            push(label, Some(value), "state");
        }
        push("Repository", source.repository.clone(), "board");
        push("Lane", source.work_class.clone(), "board");
    }
    if matches!(family, Family::Strategy | Family::Initiative) {
        push(
            "Owner",
            source
                .owner
                .as_ref()
                .map(|owner| owner.display_name.clone()),
            "owner",
        );
    }
    if family == Family::Initiative {
        push("Complexity", source.complexity.clone(), "board");
    }
    push("Lifecycle", source.lifecycle.clone(), "lifecycle");
    out
}

/// The list of the facts. A click on a fact opens the section that
/// changes it.
#[component]
pub(crate) fn FactList(#[prop(into)] facts: Signal<Vec<Fact>>) -> impl IntoView {
    let rail = use_context::<Rail>();
    view! {
        <dl class="kairos-facts" data-testid="item-facts">
            {move || facts.get().into_iter().map(|fact| {
                let Fact { label, value, section } = fact;
                view! {
                    <div class="kairos-facts__row" data-fact=label>
                        <dt>{label}</dt>
                        <dd>
                            <button
                                type="button"
                                class="kairos-facts__value"
                                title=format!("Open {label}")
                                on:click=move |_| {
                                    if let Some(rail) = rail {
                                        rail.request.set(Some(section));
                                    }
                                }
                            >
                                {value}
                            </button>
                        </dd>
                    </div>
                }
            }).collect_view()}
        </dl>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(family: Family, source: &FactSource) -> Vec<(&'static str, String)> {
        facts(family, source)
            .into_iter()
            .map(|fact| (fact.label, fact.value))
            .collect()
    }

    /// KAIROS-T-0837: a task lists its board, its claim, its state, its
    /// repository and its lane; a fact with no value is not in the list.
    #[test]
    fn a_task_lists_its_facts_and_leaves_out_the_empty_ones() {
        let state: State = serde_json::from_value(serde_json::json!({
            "branch": "web-t-0001", "pushed": true, "next_step": "Open the PR"
        }))
        .expect("the state mirror decodes");
        let claim: Claim = serde_json::from_value(serde_json::json!({
            "user_id": "u", "display_name": "Robin", "agent": true
        }))
        .expect("the claim mirror decodes");
        let source = FactSource {
            place: Some("Web / Active".into()),
            claim: Some(claim),
            state: Some(state.clone()),
            repository: Some("web".into()),
            work_class: Some("planned".into()),
            ..FactSource::default()
        };
        let got = labels(Family::Task, &source);
        assert_eq!(got[0], ("Board", "Web / Active".to_string()));
        assert_eq!(got[1], ("Claim", "Robin (agent)".to_string()));
        let state_labels: Vec<&str> = state_rows(&state)
            .into_iter()
            .map(|(label, _)| label)
            .collect();
        assert!(!state_labels.is_empty());
        for label in state_labels {
            assert!(
                got.iter().any(|(got_label, _)| *got_label == label),
                "{label}"
            );
        }
        assert!(got.contains(&("Repository", "web".to_string())));
        assert!(got.contains(&("Lane", "planned".to_string())));

        // No claim, no state, no repository: only the board and the lane.
        let bare = FactSource {
            place: Some("Web / Backlog".into()),
            work_class: Some("planned".into()),
            ..FactSource::default()
        };
        assert_eq!(
            labels(Family::Task, &bare),
            vec![
                ("Board", "Web / Backlog".to_string()),
                ("Lane", "planned".to_string()),
            ]
        );
    }

    #[test]
    fn an_initiative_and_a_document_list_their_own_facts() {
        let owner: Owner = serde_json::from_value(serde_json::json!({
            "user_id": "u", "display_name": "Sam"
        }))
        .expect("the owner mirror decodes");
        let initiative = FactSource {
            place: Some("Initiatives / Active".into()),
            owner: Some(owner),
            complexity: Some("l".into()),
            // A claim is not a fact of an initiative.
            repository: Some("web".into()),
            ..FactSource::default()
        };
        assert_eq!(
            labels(Family::Initiative, &initiative),
            vec![
                ("Board", "Initiatives / Active".to_string()),
                ("Owner", "Sam".to_string()),
                ("Complexity", "l".to_string()),
            ]
        );
        let document = FactSource {
            doc_owner: Some("Web".into()),
            lifecycle: Some("draft".into()),
            ..FactSource::default()
        };
        assert_eq!(
            labels(Family::Document, &document),
            vec![
                ("Owner", "Web".to_string()),
                ("Lifecycle", "draft".to_string()),
            ]
        );
    }
}
