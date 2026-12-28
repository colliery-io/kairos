//! The state of an ADR (KAIROS-T-0894, KAIROS-A-0095): draft, decided or
//! superseded. An ADR has an owner and no board, so nothing here moves a card.
//!
//! - [`AdrStatePanel`] shows the state and the decision. A person who writes
//!   the ADRs of the owner marks a draft as decided, corrects who decided and
//!   when, and puts a decided ADR back to a draft.
//! - [`MarkDecidedButton`] is the primary action of a draft: it opens the
//!   panel.
//! - [`NewAdr`] makes a draft.
//!
//! No control sets "superseded": the link from a decided ADR sets it.
//!
//! The server remains the authority. A refusal shows in the panel.

use aurora_dark::components::{Alert, Button, Group, Panel, Pill, Stack, Text, TextInput};
use aurora_dark::frame::Modal;
use aurora_dark::tokens::{ApiError, token};
use leptos::prelude::*;

use super::api;
use super::rail::Rail;
use crate::auth::use_auth;
use crate::pages::doc_owner::{OwnerFields, OwnerSelect, may_write_docs, writes_for_some_owner};

/// The key of the section of the rail.
pub(super) const SECTION: &str = "adr-state";

/// The color of a state, on each page that shows one.
pub(crate) fn state_color(state: &str) -> &'static str {
    match state {
        "decided" => token::OK,
        "superseded" => token::MUTED,
        _ => token::GOLD,
    }
}

/// What the state means for a reader. Pure, host-tested.
fn state_text(state: &str) -> &'static str {
    match state {
        "decided" => "This decision is in force.",
        "superseded" => {
            "A later decision replaces this one. The Relationships section names it. To change the \
             state, remove that link."
        }
        _ => "This decision is not made yet.",
    }
}

/// What is missing for "Mark as decided", as a sentence, or `None`. The
/// server refuses the same two. Pure, host-tested.
fn missing(maker: &str, date: &str) -> Option<&'static str> {
    match (maker.trim().is_empty(), date.trim().is_empty()) {
        (true, true) => Some("Give the decision maker and the decision date."),
        (true, false) => Some("Give the decision maker."),
        (false, true) => Some("Give the decision date."),
        (false, false) => None,
    }
}

/// The day of now in the time zone of the person, `YYYY-MM-DD`.
fn today() -> String {
    let now = js_sys::Date::new_0();
    format!(
        "{:04}-{:02}-{:02}",
        now.get_full_year(),
        now.get_month() + 1,
        now.get_date()
    )
}

/// May the person change the state of the ADR? The owner gives the right
/// (KAIROS-A-0094): a member of the owner team, or an admin.
fn may_decide(team_id: Signal<Option<String>>) -> Memo<bool> {
    let whoami = use_context::<LocalResource<Result<crate::api::Whoami, ApiError>>>();
    Memo::new(move |_| {
        whoami
            .and_then(|resource| resource.get())
            .and_then(Result::ok)
            .is_some_and(|me| team_id.with(|team| may_write_docs(&me, team.as_deref())))
    })
}

/// "Mark as decided" beside the title of a draft. It opens the section that
/// asks who decided and when.
#[component]
pub(super) fn MarkDecidedButton(
    #[prop(into)] state: Signal<Option<String>>,
    #[prop(into)] team_id: Signal<Option<String>>,
    #[prop(into)] archived: Signal<bool>,
    /// The editor is open: "Save" is the filled button of the page then.
    editing: RwSignal<bool>,
) -> impl IntoView {
    let rail = use_context::<Rail>();
    let may = may_decide(team_id);
    move || {
        let draft = state.with(|state| state.as_deref() == Some("draft"));
        (draft && may.get() && !archived.get()).then(|| {
            let variant = if editing.get() { "default" } else { "filled" };
            view! {
                <span class="kairos-item__primary" data-testid="adr-mark-decided">
                    <Button variant size="xs"
                        on_click=Callback::new(move |_| {
                            if let Some(rail) = rail {
                                rail.open(SECTION);
                            }
                        })>
                        "Mark as decided"
                    </Button>
                </span>
            }
        })
    }
}

/// The state of an ADR, who decided and when, and the controls.
#[component]
pub(super) fn AdrStatePanel(
    #[prop(into)] code: String,
    #[prop(into)] state: Signal<Option<String>>,
    #[prop(into)] maker: Signal<Option<String>>,
    #[prop(into)] date: Signal<Option<String>>,
    /// The owner team (UUID); `None` is the organization.
    #[prop(into)]
    team_id: Signal<Option<String>>,
    #[prop(into)] archived: Signal<bool>,
    on_changed: Callback<String>,
) -> impl IntoView {
    let auth = use_auth();
    let code = StoredValue::new(code);
    let may = may_decide(team_id);
    let maker_input = RwSignal::new(String::new());
    let date_input = RwSignal::new(String::new());
    let commit_input = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let is_draft = Memo::new(move |_| state.with(|state| state.as_deref() == Some("draft")));
    // The fields follow the item. A draft with no date starts with the day of
    // now; the person who decided is not a guess that the page can make.
    Effect::new(move |_| {
        maker_input.set(maker.get().unwrap_or_default());
        date_input.set(date.get().unwrap_or_else(|| {
            if is_draft.get() {
                today()
            } else {
                String::new()
            }
        }));
    });
    let done = move |result: Result<api::ItemDetail, ApiError>, message: &'static str| {
        let _ = busy.try_set(false);
        match result {
            Ok(_) => on_changed.run(message.to_string()),
            Err(e) => {
                let _ = error.try_set(Some(api::error_text(&e)));
            }
        }
    };
    // The two writes of the fields: the mark, and the correction.
    let write = move |decide: bool| {
        let (maker, date) = (maker_input.get_untracked(), date_input.get_untracked());
        if let Some(text) = missing(&maker, &date) {
            error.set(Some(text.to_string()));
            return;
        }
        busy.set(true);
        error.set(None);
        let commit = commit_input.get_untracked();
        leptos::task::spawn_local(async move {
            let code = code.get_value();
            if decide {
                let result = api::decide_adr(auth, &code, &maker, &date, &commit).await;
                done(result, "The ADR is decided.");
            } else {
                let result = api::set_adr_decision(auth, &code, &maker, &date).await;
                done(result, "The decision is corrected.");
            }
        });
    };
    let reopen = move |_: ()| {
        busy.set(true);
        error.set(None);
        leptos::task::spawn_local(async move {
            done(
                api::reopen_adr(auth, &code.get_value()).await,
                "The ADR is a draft again.",
            );
        });
    };
    let can_write = Memo::new(move |_| may.get() && !archived.get());
    view! {
        <Panel title="State">
            <Stack gap="sm" attr:data-testid="adr-state">
                {move || state.get().map(|state| {
                    let (color, text) = (state_color(&state), state_text(&state));
                    view! {
                        <Group gap="sm">
                            <span data-testid="adr-state-value">
                                <Pill color=color>{state}</Pill>
                            </span>
                            <Text size="xs" dimmed=true>{text}</Text>
                        </Group>
                    }
                })}
                {move || if can_write.get() {
                    view! {
                        <TextInput label="Decision maker" value=maker_input
                            placeholder="Who made the decision"/>
                        <TextInput label="Decision date" input_type="date" value=date_input/>
                        {is_draft.get().then(|| view! {
                            <TextInput label="Commit that contains it (optional)"
                                value=commit_input/>
                        })}
                        <Group gap="sm">
                            {if is_draft.get() {
                                view! {
                                    <Button size="xs" loading=busy loading_label="Saving…"
                                        on_click=Callback::new(move |_| write(true))>
                                        "Mark as decided"
                                    </Button>
                                }.into_any()
                            } else {
                                view! {
                                    <Button variant="default" size="xs" loading=busy
                                        loading_label="Saving…"
                                        on_click=Callback::new(move |_| write(false))>
                                        "Correct the decision"
                                    </Button>
                                }.into_any()
                            }}
                            {move || state
                                .with(|state| state.as_deref() == Some("decided"))
                                .then(|| view! {
                                    <Button variant="default" size="xs" disabled=busy
                                        on_click=Callback::new(reopen)>
                                        "Back to draft"
                                    </Button>
                                })}
                        </Group>
                    }.into_any()
                } else {
                    view! {
                        {move || maker.get().map(|name| view! {
                            <Text size="sm">{format!("Decided by {name}")}</Text>
                        })}
                        {move || date.get().map(|day| view! {
                            <Text size="sm">{format!("Decided on {day}")}</Text>
                        })}
                    }.into_any()
                }}
                {move || error.get().map(|message| view! {
                    <Alert title="Kairos did not change the ADR" color=token::BAD>
                        <Text size="sm">{message}</Text>
                    </Alert>
                })}
            </Stack>
        </Panel>
    }
}

/// "New ADR" (the Docs tab of a team): a title and an owner. The server
/// writes the template as the content, and the page of the new draft opens.
#[component]
pub(crate) fn NewAdr(
    /// The owner that the dialog starts with, when the person writes for it.
    #[prop(into)]
    team_slug: String,
    #[prop(into)] team_id: String,
) -> impl IntoView {
    let auth = use_auth();
    let whoami = use_context::<LocalResource<Result<crate::api::Whoami, ApiError>>>();
    let me = Memo::new(move |_| {
        whoami
            .and_then(|resource| resource.get())
            .and_then(Result::ok)
    });
    let team = StoredValue::new((team_id, team_slug));
    let open = RwSignal::new(false);
    let title = RwSignal::new(String::new());
    let owner = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let navigate = leptos_router::hooks::use_navigate();
    Effect::new(move |_| {
        if !open.get() {
            return;
        }
        title.set(String::new());
        error.set(None);
        busy.set(false);
        owner.set(team.with_value(|(id, slug)| {
            me.with_untracked(|me| {
                me.as_ref()
                    .filter(|me| may_write_docs(me, Some(id)))
                    .map(|_| slug.clone())
                    .unwrap_or_default()
            })
        }));
    });
    let submit: Callback<()> = Callback::new(move |()| {
        busy.set(true);
        error.set(None);
        let body = api::CreateAdrBody {
            title: title.get_untracked().trim().to_string(),
            owner: OwnerFields::of(&owner.get_untracked()),
        };
        let navigate = navigate.clone();
        leptos::task::spawn_local(async move {
            match api::create_adr(auth, &body).await {
                Ok(adr) => {
                    // The dialog is over the whole page: open, it would cover the new ADR.
                    let _ = open.try_set(false);
                    navigate(&format!("/items/{}", adr.short_code), Default::default());
                }
                Err(e) => {
                    let _ = busy.try_set(false);
                    let _ = error.try_set(Some(api::error_text(&e)));
                }
            }
        });
    });
    view! {
        {move || me.with(|me| me.as_ref().is_some_and(writes_for_some_owner)).then(|| view! {
            <span data-testid="new-adr">
                <Button variant="default" size="xs"
                    on_click=Callback::new(move |_| open.set(true))>
                    "New ADR"
                </Button>
            </span>
        })}
        <Modal open=open title="New ADR">
            <Stack gap="sm">
                <Text size="xs" dimmed=true>
                    "A new ADR is a draft. Mark it as decided on its page, when the decision is made."
                </Text>
                <TextInput label="Title" value=title placeholder="The decision, in one line"/>
                <OwnerSelect value=owner label="Owner" testid="create-adr-owner"/>
                {move || error.get().map(|message| view! {
                    <Alert title="Could not create" color=token::BAD>
                        <Text size="sm">{message}</Text>
                    </Alert>
                })}
                <Group justify="between">
                    <Button variant="default" size="xs"
                        on_click=Callback::new(move |_| open.set(false))>
                        "Cancel"
                    </Button>
                    <Button size="xs"
                        disabled=Signal::derive(move || {
                            busy.get()
                                || title.with(|title| title.trim().is_empty())
                                || owner.with(String::is_empty)
                        })
                        on_click=submit>
                        "Create"
                    </Button>
                </Group>
            </Stack>
        </Modal>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The mark needs who and when, and the sentence names what is missing.
    #[test]
    fn the_mark_names_what_is_missing() {
        assert_eq!(missing("Robin", "2026-10-01"), None);
        assert_eq!(missing(" ", "2026-10-01"), Some("Give the decision maker."));
        assert_eq!(missing("Robin", ""), Some("Give the decision date."));
        assert_eq!(
            missing("", ""),
            Some("Give the decision maker and the decision date.")
        );
    }

    /// The three states read as three things, and an unknown word is a draft.
    #[test]
    fn each_state_has_its_color_and_its_text() {
        let states = ["draft", "decided", "superseded"];
        let colors: std::collections::HashSet<_> = states.map(state_color).into_iter().collect();
        let texts: std::collections::HashSet<_> = states.map(state_text).into_iter().collect();
        assert_eq!((colors.len(), texts.len()), (3, 3));
    }
}
