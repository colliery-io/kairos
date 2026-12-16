//! The owner of a strategy or an initiative on the item page
//! (KAIROS-T-0411, KAIROS-A-0025).
//!
//! One person at most answers for a strategy or an initiative: its owner.
//! [`OwnerPanel`] shows the owner and the controls that the signed-in
//! person may use:
//!
//! - Claim: a member of the board (a grant on it) or an org admin takes an
//!   item that has no owner.
//! - Hand off: the owner or an org admin gives the item to a different
//!   member of the board (a grant on it). An org admin also sets the owner
//!   of an item with no owner with it. The picker filters as the user types
//!   (KAIROS-T-0808), lists only the people with a grant on the board, and
//!   says so (KAIROS-T-0809): an org admin with no grant is not listed.
//! - Release: the owner gives up the item.
//! - Clear: an org admin removes the owner of a different person.
//!
//! The owner stays in each column and gives no right. The server stays the
//! authority: a refusal shows in the panel.

use aurora_dark::components::{Alert, Anchor, Button, Combobox, Group, Panel, Stack, Text};
use aurora_dark::frame::ConfirmDialog;
use aurora_dark::tokens::{ApiError, token};
use leptos::prelude::*;
use serde::Deserialize;

use super::api::{self, BoardInfo, Family, Owner};
use crate::auth::use_auth;

/// mirror of: `kairos_client::types_org::BoardMember` (partial).
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Member {
    user_id: String,
    email: String,
    display_name: String,
    /// `human` or `service_account`. An older server does not send it.
    #[serde(default)]
    kind: String,
}

/// The kind of a service account (`kairos_db::models::USER_KIND_*`).
const SERVICE_ACCOUNT: &str = "service_account";

/// The text of the owner: who, and since when. Pure, host-tested.
pub(crate) fn owner_text(owner: &Owner) -> String {
    let since = owner.claimed_at.get(..10).unwrap_or(&owner.claimed_at);
    if since.is_empty() {
        format!("{} is the owner.", owner.display_name)
    } else {
        format!("{} is the owner since {since}.", owner.display_name)
    }
}

/// The text when the item has no owner.
pub(crate) const NO_OWNER: &str = "No owner. A member of the board can claim it.";

/// What the signed-in person may do with the owner. Pure, host-tested.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct OwnerPowers {
    pub claim: bool,
    pub hand_off: bool,
    pub release: bool,
    pub clear: bool,
}

/// The rules of the server (`kairos_server::owners`), mirrored: a member
/// of the board or an admin claims an item with no owner; the owner or an
/// admin hands it off; the owner releases it; an admin clears the owner of
/// a different person.
pub(crate) fn owner_powers(
    me: &str,
    admin: bool,
    member: bool,
    owner: Option<&str>,
) -> OwnerPowers {
    let is_owner = !me.is_empty() && owner == Some(me);
    OwnerPowers {
        claim: owner.is_none() && (member || admin),
        hand_off: is_owner || admin,
        release: is_owner,
        clear: owner.is_some() && admin && !is_owner,
    }
}

/// Is the signed-in person a member of the board (a grant on it)?
pub(crate) fn is_board_member(me: &crate::api::Whoami, board_slug: &str) -> bool {
    me.capabilities
        .iter()
        .any(|board| board.board_slug == board_slug && !board.grants.is_empty())
}

/// The members the item can go to: each person with a grant on the board
/// who is not the owner, as `(user id, label)`. A service account cannot
/// own an item (KAIROS-T-0809), so it is not listed. Pure, host-tested.
fn hand_off_options(members: &[Member], owner: Option<&str>) -> Vec<(String, String)> {
    members
        .iter()
        .filter(|m| Some(m.user_id.as_str()) != owner && m.kind != SERVICE_ACCOUNT)
        .map(|m| {
            (
                m.user_id.clone(),
                format!("{} ({})", m.display_name, m.email),
            )
        })
        .collect()
}

/// The question of the hand-off dialog for the chosen member `to`.
/// What the hand-off says about its list (KAIROS-T-0809): the list has the
/// people with a grant on the board, or nobody can take the item. Pure,
/// host-tested.
fn hand_off_hint(board_name: &str, empty: bool) -> String {
    if empty {
        format!(
            "Nobody can take this item. A new owner needs a grant on the board {board_name}, \
             and no other person has one."
        )
    } else {
        format!("Only the people with a grant on the board {board_name} can own this item.")
    }
}

/// Pure, host-tested.
fn hand_off_question(members: &[Member], to: &str) -> String {
    match members.iter().find(|m| m.user_id == to) {
        Some(m) => format!("Kairos makes {} ({}) the owner.", m.display_name, m.email),
        None => "Choose a member first.".to_string(),
    }
}

/// The owner panel of a strategy or an initiative.
#[component]
pub fn OwnerPanel(
    family: Family,
    #[prop(into)] code: String,
    /// The owner of the item. A signal (KAIROS-T-0618): the page stays
    /// mounted when the owner changes.
    #[prop(into)]
    owner: Signal<Option<Owner>>,
    /// The page's shared board read.
    board: LocalResource<Result<Option<BoardInfo>, ApiError>>,
    #[prop(into)] archived: Signal<bool>,
    on_moved: Callback<String>,
) -> impl IntoView {
    let code = StoredValue::new(code);
    let whoami = use_context::<LocalResource<Result<crate::api::Whoami, ApiError>>>();
    let powers = Memo::new(move |_| {
        let Some(me) = whoami
            .and_then(|resource| resource.get())
            .and_then(Result::ok)
        else {
            return OwnerPowers::default();
        };
        let member = match board.get() {
            Some(Ok(Some(board))) => is_board_member(&me, &board.slug),
            _ => false,
        };
        owner.with(|o| {
            owner_powers(
                &me.user.id,
                me.organization.role == "admin",
                member,
                o.as_ref().map(|o| o.user_id.as_str()),
            )
        })
    });
    view! {
        <Panel title="Owner" caption="who answers for the item">
            <div class="kairos-item__owner" data-testid="owner-panel">
                <Stack gap="sm">
                    {move || match owner.with(|o| o.as_ref().map(owner_text)) {
                        Some(text) => view! {
                            <Text size="sm" bright=true>{text}</Text>
                        }.into_any(),
                        None => view! {
                            <Text size="sm" dimmed=true>{NO_OWNER}</Text>
                        }.into_any(),
                    }}
                    {move || (!archived.get() && powers.get() != OwnerPowers::default()).then(|| view! {
                        <OwnerControls
                            family
                            code=code.get_value()
                            board_slug=match board.get() {
                                Some(Ok(Some(board))) => Some(board.slug),
                                _ => None,
                            }
                            board_name=match board.get() {
                                Some(Ok(Some(board))) => board.name,
                                _ => "of the item".to_string(),
                            }
                            can_grant=match (board.get(), whoami.and_then(|r| r.get())) {
                                (Some(Ok(Some(board))), Some(Ok(me))) => {
                                    crate::pages::admin::gating::may_administer_board(&me, &board.slug)
                                }
                                _ => false,
                            }
                            owner=owner.with(|o| o.as_ref().map(|o| o.user_id.clone()))
                            powers=powers.get()
                            on_moved
                        />
                    })}
                </Stack>
            </div>
        </Panel>
    }
}

/// Claim, Hand off, Release and Clear.
#[component]
fn OwnerControls(
    family: Family,
    code: String,
    /// The board of the item: a new owner is a member of it.
    board_slug: Option<String>,
    /// The name of the board, for the text of the hand-off.
    board_name: String,
    /// May the signed-in person give grants on the board? The hand-off then
    /// links to the members of the board.
    can_grant: bool,
    owner: Option<String>,
    powers: OwnerPowers,
    on_moved: Callback<String>,
) -> impl IntoView {
    let auth = use_auth();
    let grants_href = board_slug
        .as_ref()
        .filter(|_| can_grant)
        .map(|slug| format!("/admin/boards/{slug}"));
    let board_name = StoredValue::new(board_name);
    let grants_href = StoredValue::new(grants_href);
    let title = format!("Hand off {code}?");
    let code = StoredValue::new(code);
    let owner = StoredValue::new(owner);
    // KAIROS-T-0535: the picker starts with no member, and a dialog asks
    // before the hand-off.
    let to = RwSignal::new(String::new());
    let asking = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<ApiError>);
    let members = LocalResource::new(move || {
        auth.track_session();
        let board_slug = board_slug.clone();
        async move {
            match (powers.hand_off, board_slug.as_deref()) {
                (true, Some(slug)) => {
                    crate::api::get_json::<Vec<Member>>(
                        auth,
                        &format!("/api/boards/{slug}/members"),
                    )
                    .await
                }
                _ => Ok(Vec::new()),
            }
        }
    });
    let name_of = |response: api::OwnerResponse| {
        response
            .owner
            .map(|o| o.display_name)
            .unwrap_or_else(|| "the person".to_string())
    };
    let claim: Callback<()> = Callback::new(move |()| {
        busy.set(true);
        error.set(None);
        leptos::task::spawn_local(async move {
            match api::claim_owner(auth, family, &code.get_value()).await {
                Ok(_) => on_moved.run("You are the owner.".to_string()),
                Err(e) => {
                    error.set(Some(e));
                    busy.set(false);
                }
            }
        });
    });
    let hand_off: Callback<()> = Callback::new(move |()| {
        asking.set(false);
        let person = to.get_untracked();
        if person.is_empty() {
            return;
        }
        busy.set(true);
        error.set(None);
        leptos::task::spawn_local(async move {
            match api::hand_off_owner(auth, family, &code.get_value(), &person).await {
                Ok(response) => {
                    on_moved.run(format!("{} is the owner.", name_of(response)));
                }
                Err(e) => {
                    error.set(Some(e));
                    busy.set(false);
                }
            }
        });
    });
    let release: Callback<()> = Callback::new(move |()| {
        busy.set(true);
        error.set(None);
        leptos::task::spawn_local(async move {
            match api::release_owner(auth, family, &code.get_value()).await {
                Ok(_) => on_moved.run("The item has no owner.".to_string()),
                Err(e) => {
                    error.set(Some(e));
                    busy.set(false);
                }
            }
        });
    });
    let question = move || match members.get() {
        Some(Ok(list)) => hand_off_question(&list, &to.get()),
        _ => String::new(),
    };
    view! {
        <Stack gap="xs">
            {powers.claim.then(|| view! {
                <Group gap="sm">
                    <Button size="xs" disabled=busy on_click=claim>"Claim"</Button>
                </Group>
            })}
            {move || powers.hand_off.then(|| match members.get() {
                None => view! { <Text size="xs" dimmed=true>"Loading members…"</Text> }.into_any(),
                Some(Err(_)) => view! {
                    <Text size="xs" dimmed=true>"The members of the board are not available."</Text>
                }.into_any(),
                Some(Ok(list)) => {
                    let options = owner.with_value(|o| hand_off_options(&list, o.as_deref()));
                    let hint = hand_off_hint(&board_name.get_value(), options.is_empty());
                    let link = grants_href.get_value().map(|href| view! {
                        <Anchor href=href>"Give a grant on the board"</Anchor>
                    });
                    let picker = (!options.is_empty()).then(|| view! {
                        <Group align="end" gap="sm" wrap=true>
                            <span data-testid="owner-hand-off-select">
                                <Combobox label="Hand off to" placeholder="Type a name or an email"
                                    options=options value=to/>
                            </span>
                            <Button size="xs"
                                disabled=move || busy.get() || to.with(String::is_empty)
                                on_click=Callback::new(move |_| asking.set(true))>
                                "Hand off"
                            </Button>
                        </Group>
                    });
                    view! {
                        <Stack gap="xs">
                            {picker}
                            <Text size="xs" dimmed=true>
                                <span data-testid="owner-hand-off-hint">{hint}</span>
                            </Text>
                            {link}
                        </Stack>
                    }.into_any()
                }
            })}
            {powers.release.then(|| view! {
                <Group gap="sm">
                    <Button variant="default" size="xs" disabled=busy on_click=release>
                        "Release"
                    </Button>
                </Group>
            })}
            {powers.clear.then(|| view! {
                <Group gap="sm">
                    <Button variant="default" size="xs" disabled=busy on_click=release>
                        "Clear owner"
                    </Button>
                </Group>
            })}
            {move || error.get().map(|e| view! {
                <Alert title="Could not change the owner" color=token::BAD>
                    <Text size="sm">{api::error_text(&e)}</Text>
                </Alert>
            })}
            <ConfirmDialog
                open=asking
                title=title
                confirm_label="Hand off"
                danger=false
                busy=busy
                on_confirm=hand_off
            >
                <Text size="sm">{question}</Text>
            </ConfirmDialog>
        </Stack>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_names_the_owner_and_the_day() {
        let owner = Owner {
            user_id: "u1".to_string(),
            display_name: "Robin".to_string(),
            claimed_at: "2026-10-12T10:00:00Z".to_string(),
        };
        assert_eq!(owner_text(&owner), "Robin is the owner since 2026-10-12.");
    }

    #[test]
    fn the_powers_follow_the_rules_of_the_server() {
        // A member claims an item with no owner; nobody claims an owned one.
        assert!(owner_powers("u1", false, true, None).claim);
        assert!(!owner_powers("u1", false, true, Some("u2")).claim);
        assert!(!owner_powers("u1", false, false, None).claim);
        assert!(owner_powers("u1", true, false, None).claim);
        // The owner and an admin hand off; a member does not.
        assert!(owner_powers("u1", false, false, Some("u1")).hand_off);
        assert!(!owner_powers("u2", false, true, Some("u1")).hand_off);
        assert!(owner_powers("u2", true, false, Some("u1")).hand_off);
        // The owner releases; a member does not; an admin who is the owner
        // releases too.
        assert!(owner_powers("u1", false, true, Some("u1")).release);
        assert!(!owner_powers("u2", false, true, Some("u1")).release);
        assert!(owner_powers("u1", true, false, Some("u1")).release);
        // An admin clears the owner of a different person, and only an
        // owned item.
        assert!(!owner_powers("u1", false, true, Some("u1")).clear);
        assert!(!owner_powers("u1", true, false, Some("u1")).clear);
        assert!(owner_powers("u2", true, false, Some("u1")).clear);
        assert!(!owner_powers("u2", true, false, None).clear);
        assert_eq!(owner_powers("", false, false, None), OwnerPowers::default());
    }

    #[test]
    fn the_options_leave_out_the_owner() {
        let members = vec![
            Member {
                user_id: "u1".to_string(),
                email: "robin@example.test".to_string(),
                display_name: "Robin".to_string(),
                kind: "human".to_string(),
            },
            Member {
                user_id: "u2".to_string(),
                email: "sam@example.test".to_string(),
                display_name: "Sam".to_string(),
                kind: "human".to_string(),
            },
        ];
        assert_eq!(
            hand_off_options(&members, Some("u1")),
            vec![("u2".to_string(), "Sam (sam@example.test)".to_string())]
        );
        assert_eq!(hand_off_options(&members, None).len(), 2);
        // The dialog names the chosen member; no choice asks for one.
        assert_eq!(
            hand_off_question(&members, "u2"),
            "Kairos makes Sam (sam@example.test) the owner."
        );
        assert_eq!(hand_off_question(&members, ""), "Choose a member first.");
    }

    /// KAIROS-T-0809: a service account cannot own an item, so the list
    /// leaves it out; an older server sends no kind, and the member stays.
    #[test]
    fn the_options_leave_out_a_service_account() {
        let member = |id: &str, kind: &str| Member {
            user_id: id.to_string(),
            email: format!("{id}@example.test"),
            display_name: id.to_string(),
            kind: kind.to_string(),
        };
        let members = vec![
            member("u1", "human"),
            member("svc", "service_account"),
            member("u3", ""),
        ];
        let ids: Vec<String> = hand_off_options(&members, None)
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(ids, vec!["u1".to_string(), "u3".to_string()]);
    }

    /// KAIROS-T-0809: the hand-off names the board of its list, and says
    /// when nobody can take the item.
    #[test]
    fn the_hint_names_the_board() {
        assert_eq!(
            hand_off_hint("Initiatives", false),
            "Only the people with a grant on the board Initiatives can own this item."
        );
        let empty = hand_off_hint("Initiatives", true);
        assert!(empty.starts_with("Nobody can take this item."), "{empty}");
        assert!(empty.contains("board Initiatives"), "{empty}");
    }
}
