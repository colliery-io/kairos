//! The archive (a soft delete) with cascade warning (KAIROS-T-0041, per
//! KAIROS-A-0001; the GUI says "Archive" since KAIROS-T-0362, because a
//! restore brings the item back): archiving an item cascades to ALL of its live `parent`-edge descendants,
//! server-side. The confirm dialog warns with the AUTHORITATIVE transitive
//! descendant set from the cascade-preview endpoint (KAIROS-T-0051 —
//! `GET …/cascade-preview`, the same set the server would cascade to),
//! not merely the item's direct children; after the delete it shows the
//! server's cascade report (`DeleteResponse.cascaded_short_codes`), which
//! matches what the preview warned with.
//!
//! The archive stops at a descendant that the user cannot edit, and takes
//! nothing below it (COLLIERY-T-0234). So the dialog shows two lists,
//! before and after: what the archive takes, and what it leaves and why.
//! The server decides the two lists; the words are [`left_heading`] and
//! [`left_reason`].

use aurora_dark::components::{Alert, Anchor, ErrorState, Group, Loading, Pill, Text};
use aurora_dark::frame::{ConfirmDialog, Modal};
use aurora_dark::tokens::token;
use leptos::prelude::*;

use super::api::{self, DeleteOutcome, Family, NotReached};
use crate::auth::use_auth;

/// The heading of the list of items that stay (COLLIERY-T-0234).
/// `done: false` is the preview, `done: true` is the report.
pub(crate) fn left_heading(count: usize, done: bool) -> String {
    let items = if count == 1 { "item" } else { "items" };
    if done {
        format!("Left {count} {items} live:")
    } else {
        format!("Will leave {count} {items} live:")
    }
}

/// Why one item stays (COLLIERY-T-0234): the capability that the user
/// does not hold, or the item above it where the archive stops. The board
/// is "its board" and not an id: the user can open the item to see it.
pub(crate) fn left_reason(item: &NotReached) -> String {
    match (&item.below, &item.required_capability, &item.board_id) {
        (Some(stop), _, _) => format!("It is below {stop}."),
        (None, Some(capability), Some(_)) => format!("You need {capability} on its board."),
        (None, Some(_), None) => "It has no board. Ask an organization admin.".to_string(),
        (None, None, _) => "You cannot edit it.".to_string(),
    }
}

/// The list of items that stay, with the reason of each. Nothing when the
/// archive takes each descendant.
#[component]
fn LeftLive(items: Vec<NotReached>, done: bool) -> impl IntoView {
    (!items.is_empty()).then(|| {
        let heading = left_heading(items.len(), done);
        view! {
            <Text size="sm" dimmed=true>{heading}</Text>
            {items.into_iter().map(|item| {
                let reason = left_reason(&item);
                view! {
                    <Group>
                        <Pill color=token::MUTED>{item.short_code}</Pill>
                        <Text size="sm" dimmed=true>{reason}</Text>
                    </Group>
                }
            }).collect_view()}
        }
    })
}

/// The archive confirm dialog. `open` is owned by the page header button.
///
/// COLLIERY-T-1836: an Aurora `ConfirmDialog` asks first. Its impact list
/// is the authoritative cascade preview, and the items that the archive
/// leaves show under it. After the delete, an Aurora `Modal` shows the
/// report of the server.
#[component]
pub fn DeleteDialog(
    family: Family,
    #[prop(into)] code: String,
    #[prop(into)] title: String,
    open: RwSignal<bool>,
) -> impl IntoView {
    let code = StoredValue::new(code);
    let title = StoredValue::new(title);
    // The preview loads the first time the dialog opens (the same BFS as
    // the delete), and again at each open.
    let asked = RwSignal::new(0u32);
    Effect::new(move |_| {
        if open.get() {
            asked.update(|n| *n += 1);
        }
    });
    view! {
        {move || (asked.get() > 0).then(|| view! {
            <DeleteFlow
                family
                code=code.get_value()
                title=title.get_value()
                open
                asked
            />
        })}
    }
}

/// Confirm → delete → cascade report (own component so the cascade
/// preview only loads once the dialog has opened).
#[component]
fn DeleteFlow(
    family: Family,
    #[prop(into)] code: String,
    #[prop(into)] title: String,
    open: RwSignal<bool>,
    asked: RwSignal<u32>,
) -> impl IntoView {
    let auth = use_auth();
    let code = StoredValue::new(code);
    let deleting = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let outcome = RwSignal::new(None::<DeleteOutcome>);
    let report_open = RwSignal::new(false);
    // Each open starts with no error of an earlier try.
    Effect::new(move |_| {
        if open.get() {
            error.set(None);
        }
    });

    // The AUTHORITATIVE pre-delete warning (KAIROS-T-0051): the full
    // transitive descendant set the server would cascade to, computed by
    // the same BFS as the delete — not just the item's direct children.
    let preview = LocalResource::new(move || {
        auth.track_session();
        let _ = asked.get();
        async move { api::fetch_cascade_preview(auth, family, code.get_value()).await }
    });
    let impacts = Signal::derive(move || match preview.get() {
        Some(Ok(preview)) => preview.cascaded_short_codes,
        _ => Vec::new(),
    });

    let nothing_below = Memo::new(
        move |_| matches!(preview.get(), Some(Ok(preview)) if preview.cascaded_short_codes.is_empty()),
    );

    let confirm = Callback::new(move |_| {
        if deleting.get_untracked() {
            return;
        }
        deleting.set(true);
        error.set(None);
        leptos::task::spawn_local(async move {
            let result = api::delete_item(auth, family, &code.get_value()).await;
            deleting.set(false);
            match result {
                Ok(report) => {
                    outcome.set(Some(report));
                    open.set(false);
                    report_open.set(true);
                }
                Err(e) => error.set(Some(api::error_text(&e))),
            }
        });
    });

    view! {
        // ---- before: warn + confirm --------------------------------------
        <ConfirmDialog
            open
            title=format!("Archive {}?", code.get_value())
            message=title
            impacts
            impacts_label="The archive also takes these live items below it:"
            confirm_label="Archive"
            danger=false
            busy=deleting
            size="md"
            on_confirm=confirm
            // KAIROS-T-0326 (Aurora 0.4.1): the warning goes before the
            // list of descendants, in the `notice` slot.
            notice=std::sync::Arc::new(move || view! {
                // Hidden only when Kairos says that nothing is below: while the
                // answer is late or fails, the archive can still take more.
                {move || (!nothing_below.get()).then(|| view! {
                <Alert title="This cascades" color=token::GOLD>
                    <Text size="sm" dimmed=true>
                        "Kairos archives this item and each live item below it (by parent edges). You can restore each one later. This list shows each item, and the report after the archive shows it again."
                    </Text>
                </Alert>
                })}
            }.into_any())
        >
            {move || match preview.get() {
                None => view! { <Loading label="Computing the cascade…"/> }.into_any(),
                Some(Err(error)) => view! { <ErrorState error/> }.into_any(),
                Some(Ok(preview))
                    if preview.cascaded_short_codes.is_empty()
                        && preview.not_reached.is_empty() => view! {
                    <Text size="sm" dimmed=true>"Nothing is below it. Only this item goes to the archive."</Text>
                }.into_any(),
                Some(Ok(preview)) if preview.cascaded_short_codes.is_empty() => view! {
                    <Text size="sm" dimmed=true>"Only this item goes to the archive."</Text>
                    <LeftLive items=preview.not_reached done=false/>
                }.into_any(),
                Some(Ok(preview)) => view! {
                    <LeftLive items=preview.not_reached done=false/>
                }.into_any(),
            }}
            {move || error.get().map(|message| view! {
                <Alert title="Archive failed" color=token::BAD>
                    <Text size="sm" dimmed=true>{message}</Text>
                </Alert>
            })}
        </ConfirmDialog>

        // ---- after: the server's authoritative cascade report ------------
        <Modal
            open=report_open
            title="Archived"
            footer=std::sync::Arc::new(|| view! {
                <Anchor href="/boards">"Back to boards"</Anchor>
            }.into_any())
        >
            {move || outcome.get().map(|report| view! {
                <Group justify="between">
                    <Text size="sm">"Kairos archived the item. You can restore it."</Text>
                    <Pill color=token::BAD>{report.short_code.clone()}</Pill>
                </Group>
                <Text size="sm" dimmed=true>
                    {if report.cascade_count == 0 {
                        "Nothing below it went to the archive.".to_string()
                    } else {
                        format!(
                            "The archive also took {} live item(s) below it:",
                            report.cascade_count,
                        )
                    }}
                </Text>
                {(!report.cascaded_short_codes.is_empty()).then(|| {
                    let cascaded = report.cascaded_short_codes.clone();
                    view! {
                        <Group gap="xs" wrap=true>
                            {cascaded.into_iter().map(|code| view! {
                                <Pill color=token::GOLD>{code}</Pill>
                            }).collect_view()}
                        </Group>
                    }
                })}
                <LeftLive items=report.not_reached.clone() done=true/>
            })}
        </Modal>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(capability: Option<&str>, board: Option<&str>, below: Option<&str>) -> NotReached {
        NotReached {
            short_code: "ACME-T-0007".into(),
            required_capability: capability.map(str::to_string),
            board_id: board.map(str::to_string),
            below: below.map(str::to_string),
        }
    }

    /// COLLIERY-T-0234: each item that stays has one short reason.
    #[test]
    fn each_item_that_stays_has_a_reason() {
        assert_eq!(
            left_reason(&item(Some("manage_tasks"), Some("b-1"), None)),
            "You need manage_tasks on its board."
        );
        assert_eq!(
            left_reason(&item(None, None, Some("ACME-I-0002"))),
            "It is below ACME-I-0002."
        );
        assert_eq!(
            left_reason(&item(Some("manage_adrs"), None, None)),
            "It has no board. Ask an organization admin."
        );
        assert_eq!(left_reason(&item(None, None, None)), "You cannot edit it.");
    }

    /// COLLIERY-T-0234: the heading counts, and says before or after.
    #[test]
    fn the_heading_says_before_or_after() {
        assert_eq!(left_heading(1, false), "Will leave 1 item live:");
        assert_eq!(left_heading(3, false), "Will leave 3 items live:");
        assert_eq!(left_heading(1, true), "Left 1 item live:");
        assert_eq!(left_heading(2, true), "Left 2 items live:");
    }

    /// COLLIERY-T-0234: the two responses decode with and with no
    /// `not_reached`, so the dialog reads a server of either version.
    #[test]
    fn the_responses_decode_with_and_with_no_list() {
        let old: api::CascadePreview = serde_json::from_str(
            r#"{"short_code":"ACME-I-0001","cascade_count":0,"cascaded_short_codes":[]}"#,
        )
        .expect("decodes");
        assert!(old.not_reached.is_empty());
        let new: DeleteOutcome = serde_json::from_str(
            r#"{"short_code":"ACME-I-0001","cascade_count":0,"cascaded_short_codes":[],
                "not_reached":[{"short_code":"ACME-T-0007","required_capability":"manage_tasks",
                                "board_id":"b-1"},
                               {"short_code":"ACME-T-0008","below":"ACME-T-0007"}]}"#,
        )
        .expect("decodes");
        assert_eq!(new.not_reached.len(), 2);
        assert_eq!(new.not_reached[1].below.as_deref(), Some("ACME-T-0007"));
    }
}
