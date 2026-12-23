//! The hypothesis of a strategy (KAIROS-T-0816, COLLIERY-I-0726): the page
//! shows its text, and a user who can edit the strategy changes it.
//!
//! The hypothesis is not content, so it is not in the shared editor. The
//! save is the update of the strategy (KAIROS-T-0812): it sends the content
//! and the version of the server copy that the page has, with the new
//! hypothesis. An empty text clears the hypothesis. A stale version changes
//! nothing: the panel says so, and the text that the user typed stays.
//!
//! The edit takes the edit rule of the item ([`boards::may_edit_item`]),
//! as the server does. The server remains the authority: a refusal shows
//! in the panel.

use aurora_dark::components::{Alert, Button, Group, Panel, Stack, Text, Textarea};
use aurora_dark::tokens::{ApiError, token};
use leptos::prelude::*;

use super::api::{self, ItemDetail, SaveError};
use crate::auth::use_auth;
use crate::pages::boards;

/// The hypothesis as the page shows it: the text without the spaces around
/// it, or `None` when the strategy has none. Pure, host-tested.
pub(crate) fn shown_hypothesis(hypothesis: Option<&str>) -> Option<String> {
    hypothesis
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// The text of the panel after a save that the server refused.
pub(crate) fn save_error_text(error: &SaveError) -> String {
    match error {
        SaveError::Conflict(_) => "The strategy changed on the server, and Kairos did not save \
                                   the hypothesis. Reload the page, then save again."
            .to_string(),
        SaveError::Api(e) => api::error_text(e),
    }
}

/// The hypothesis of a strategy, with its edit for a user who can edit the
/// strategy.
#[component]
pub fn HypothesisPanel(
    #[prop(into)] code: String,
    /// The server copy of the strategy that the page has.
    current: RwSignal<ItemDetail>,
    /// The page's shared board read: the board of the edit rule.
    board: LocalResource<Result<Option<api::BoardInfo>, ApiError>>,
    /// The user id of the creator of the item.
    #[prop(into)]
    created_by: String,
    /// The item is archived: each write resolves live items only.
    #[prop(into)]
    archived: Signal<bool>,
    /// Fired after a save, with the strategy as the server gave it.
    on_saved: Callback<ItemDetail>,
) -> impl IntoView {
    let auth = use_auth();
    let code = StoredValue::new(code);
    let created_by = StoredValue::new(created_by);
    let hypothesis =
        Memo::new(move |_| current.with(|item| shown_hypothesis(item.hypothesis.as_deref())));
    let editing = RwSignal::new(false);
    let draft = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error: RwSignal<Option<String>> = RwSignal::new(None);
    let whoami = use_context::<LocalResource<Result<crate::api::Whoami, ApiError>>>();
    let can_edit = Memo::new(move |_| {
        let me = whoami
            .and_then(|resource| resource.get())
            .and_then(Result::ok);
        let (Some(me), Some(board)) = (me, board.get()) else {
            return false;
        };
        let board = board.ok().flatten();
        created_by.with_value(|created_by| {
            boards::may_edit_item(
                &me,
                created_by,
                board.as_ref().map(|board| board.slug.as_str()),
                board.as_ref().and_then(|board| board.team_id.as_deref()),
                "manage_strategies",
            )
        })
    });

    let start: Callback<()> = Callback::new(move |()| {
        draft.set(hypothesis.get_untracked().unwrap_or_default());
        error.set(None);
        editing.set(true);
    });
    let cancel: Callback<()> = Callback::new(move |()| {
        error.set(None);
        editing.set(false);
    });
    let save: Callback<()> = Callback::new(move |()| {
        let text = draft.get_untracked().trim().to_string();
        let (content, version) =
            current.with_untracked(|item| (item.content.clone(), item.version));
        busy.set(true);
        error.set(None);
        leptos::task::spawn_local(async move {
            let result =
                api::update_strategy_hypothesis(auth, &code.get_value(), &content, version, &text)
                    .await;
            busy.set(false);
            match result {
                Ok(item) => {
                    editing.set(false);
                    on_saved.run(item);
                }
                // The draft stays: the user saves again after a reload.
                Err(e) => error.set(Some(save_error_text(&e))),
            }
        });
    });

    view! {
        <Panel title="Hypothesis" caption="what must be true for the strategy to work">
            <Stack gap="sm" attr:data-testid="hypothesis">
                {move || if editing.get() {
                    view! {
                        <Stack gap="xs" attr:data-testid="hypothesis-edit">
                            <Textarea label="Hypothesis" value=draft rows=4/>
                            <Text size="xs" dimmed=true>
                                "An empty text clears the hypothesis."
                            </Text>
                            <Group justify="end">
                                <Button variant="default" size="xs"
                                    disabled=move || busy.get()
                                    on_click=Callback::new(move |_| cancel.run(()))>
                                    "Cancel"
                                </Button>
                                <Button size="xs"
                                    disabled=move || busy.get()
                                    on_click=Callback::new(move |_| save.run(()))>
                                    "Save hypothesis"
                                </Button>
                            </Group>
                        </Stack>
                    }.into_any()
                } else {
                    view! {
                        <Stack gap="xs">
                            {move || match hypothesis.get() {
                                Some(text) => view! {
                                    <Text size="sm" attr:data-testid="hypothesis-text">{text}</Text>
                                }.into_any(),
                                None => view! {
                                    <Text size="sm" dimmed=true>"This strategy has no hypothesis."</Text>
                                }.into_any(),
                            }}
                            {move || (!archived.get() && can_edit.get()).then(|| view! {
                                <Group justify="end">
                                    <Button variant="default" size="xs"
                                        on_click=Callback::new(move |_| start.run(()))>
                                        {move || if hypothesis.get().is_some() {
                                            "Change hypothesis"
                                        } else {
                                            "Add hypothesis"
                                        }}
                                    </Button>
                                </Group>
                            })}
                        </Stack>
                    }.into_any()
                }}
                {move || error.get().map(|text| view! {
                    <Alert title="Kairos did not change the hypothesis" color=token::BAD>
                        <Text size="sm">{text}</Text>
                    </Alert>
                })}
            </Stack>
        </Panel>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The page shows the text, and nothing for a hypothesis of spaces.
    #[test]
    fn a_hypothesis_of_spaces_is_no_hypothesis() {
        assert_eq!(
            shown_hypothesis(Some("  Demand exists  ")).as_deref(),
            Some("Demand exists")
        );
        assert_eq!(shown_hypothesis(Some("   ")), None);
        assert_eq!(shown_hypothesis(None), None);
    }
}
