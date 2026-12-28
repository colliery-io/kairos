//! The owner of a document or an ADR (KAIROS-T-0893, KAIROS-A-0094): a team,
//! or the organization. A document has no board.
//!
//! - [`may_write_docs`] is the client mirror of the right: a member of the
//!   owner team, or an organization admin. No capability of a board counts.
//! - [`OwnerSelect`] is the one control that picks an owner, in each dialog
//!   that makes a document and on the item page.
//!
//! The server stays the authority. It refuses a write that the mirror lets
//! through, and the refusal shows in the dialog.

use aurora_dark::components::{Select, Text};
use aurora_dark::tokens::ApiError;
use leptos::prelude::*;
use serde::Serialize;

use super::teams::api::{Team, list_teams};
use crate::api::Whoami;
use crate::auth::use_auth;

/// The value of the option "The organization". A team is its slug, and no
/// slug has the character `@`.
pub(crate) const ORGANIZATION: &str = "@organization";

/// The name of the organization as an owner.
pub(crate) const ORGANIZATION_LABEL: &str = "The organization";

/// The fields of a request that name the owner of a document (mirror of the
/// two fields of `kairos_client::types::CreateDocumentRequest`): `team`, or
/// `organization: true`. A field with no value is not in the body.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct OwnerFields {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub organization: bool,
}

impl OwnerFields {
    /// The owner of a value of [`OwnerSelect`]. Pure, host-tested.
    pub(crate) fn of(value: &str) -> Self {
        if value == ORGANIZATION {
            Self {
                team: None,
                organization: true,
            }
        } else {
            Self {
                team: Some(value.to_string()),
                organization: false,
            }
        }
    }
}

/// May the signed-in person write the documents and the ADRs of this owner?
/// `team_id` `None` is the organization: only an admin may. Mirror of
/// `kairos_db::abac::may_write_docs`. Pure, host-tested.
pub(crate) fn may_write_docs(me: &Whoami, team_id: Option<&str>) -> bool {
    me.organization.role == "admin"
        || team_id.is_some_and(|team| me.teams.iter().any(|mine| mine.id == team))
}

/// May the person edit THIS document or ADR? The creator may too. An empty
/// id matches nobody. Pure, host-tested.
pub(crate) fn may_edit_doc(me: &Whoami, created_by: &str, team_id: Option<&str>) -> bool {
    (!created_by.is_empty() && me.user.id == created_by) || may_write_docs(me, team_id)
}

/// Can the person make a document for some owner? Pure, host-tested.
pub(crate) fn writes_for_some_owner(me: &Whoami) -> bool {
    me.organization.role == "admin" || !me.teams.is_empty()
}

/// The owners that the person can write for, as `(value, label)`: the
/// organization first (an admin only), then the teams in the order of the
/// list. `except` is the value of an owner to leave out: the owner of now.
/// Pure, host-tested.
pub(crate) fn owner_options(
    me: &Whoami,
    teams: &[Team],
    except: Option<&str>,
) -> Vec<(String, String)> {
    let organization = may_write_docs(me, None)
        .then(|| (ORGANIZATION.to_string(), ORGANIZATION_LABEL.to_string()));
    organization
        .into_iter()
        .chain(
            teams
                .iter()
                .filter(|team| may_write_docs(me, Some(&team.id)))
                .map(|team| (team.slug.clone(), team.name.clone())),
        )
        .filter(|(value, _)| Some(value.as_str()) != except)
        .collect()
}

/// The control that picks the owner of a document. It starts with no owner:
/// the person must choose one, because the owner gives the right to write the
/// document and the prefix of its code. It reads the teams when it mounts.
#[component]
pub(crate) fn OwnerSelect(
    /// The value: a team slug, [`ORGANIZATION`], or empty for no choice.
    value: RwSignal<String>,
    #[prop(into)] label: String,
    #[prop(into)] testid: String,
    /// The owner of now, which the control does not offer.
    #[prop(optional, into)]
    except: Signal<Option<String>>,
) -> impl IntoView {
    let auth = use_auth();
    let label = StoredValue::new(label);
    let testid = StoredValue::new(testid);
    let whoami = use_context::<LocalResource<Result<Whoami, ApiError>>>();
    let teams = LocalResource::new(move || {
        auth.track_session();
        list_teams(auth)
    });
    let options: Memo<Option<Vec<(String, String)>>> = Memo::new(move |_| {
        let me = whoami
            .and_then(|resource| resource.get())
            .and_then(Result::ok)?;
        let teams = teams.get()?.ok()?;
        Some(except.with(|except| owner_options(&me, &teams, except.as_deref())))
    });
    view! {
        {move || match (options.get(), teams.get()) {
            (_, Some(Err(error))) => view! {
                <Text size="sm" dimmed=true>{super::item::api::error_text(&error)}</Text>
            }.into_any(),
            (None, _) => view! {
                <Text size="xs" dimmed=true>"Loading teams…"</Text>
            }.into_any(),
            (Some(options), _) if options.is_empty() => view! {
                <Text size="sm" dimmed=true>
                    "You can write the documents of no other owner. Ask an organization admin \
                     to add you to a team."
                </Text>
            }.into_any(),
            (Some(options), _) => view! {
                <Select
                    label=label.get_value()
                    option_pairs=options
                    value=value
                    placeholder="Select the owner"
                    attr:data-testid=testid.get_value()
                />
            }.into_any(),
        }}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn me(role: &str, teams: &[&str]) -> Whoami {
        serde_json::from_value(serde_json::json!({
            "user": {"id": "u-1", "display_name": "Robin", "email": "robin@example.test"},
            "organization": {"slug": "demo", "role": role},
            "teams": teams.iter().map(|id| serde_json::json!({
                "id": id, "slug": id, "name": id
            })).collect::<Vec<_>>(),
            // A grant on a board gives no right on a document.
            "capabilities": [{"board_slug": "data", "grants": ["*"]}],
        }))
        .expect("test whoami")
    }

    fn teams() -> Vec<Team> {
        ["data", "web"]
            .iter()
            .map(|slug| {
                serde_json::from_value(serde_json::json!({
                    "id": slug, "slug": slug, "name": slug.to_uppercase(),
                    "team_type": "stream_aligned", "delivery_board_id": null
                }))
                .expect("a team")
            })
            .collect()
    }

    /// KAIROS-A-0094: a member of the owner team, the creator and an admin.
    #[test]
    fn who_writes_a_document() {
        let robin = me("member", &["web"]);
        assert!(may_write_docs(&robin, Some("web")));
        assert!(!may_write_docs(&robin, Some("data")), "a board grant");
        assert!(!may_write_docs(&robin, None), "the organization");
        assert!(may_edit_doc(&robin, "u-1", None), "the creator");
        assert!(!may_edit_doc(&robin, "u-2", None));
        assert!(!may_edit_doc(&robin, "", Some("data")));
        let admin = me("admin", &[]);
        assert!(may_write_docs(&admin, None) && may_write_docs(&admin, Some("data")));
        assert!(writes_for_some_owner(&robin) && writes_for_some_owner(&admin));
        assert!(!writes_for_some_owner(&me("member", &[])));
    }

    #[test]
    fn the_options_are_the_owners_that_the_person_can_write_for() {
        let pair = |value: &str, label: &str| (value.to_string(), label.to_string());
        let robin = me("member", &["web"]);
        assert_eq!(owner_options(&robin, &teams(), None), [pair("web", "WEB")]);
        assert!(owner_options(&robin, &teams(), Some("web")).is_empty());
        let admin = me("admin", &[]);
        assert_eq!(
            owner_options(&admin, &teams(), Some("data")),
            [pair(ORGANIZATION, ORGANIZATION_LABEL), pair("web", "WEB")]
        );
        assert_eq!(
            owner_options(&admin, &teams(), Some(ORGANIZATION)),
            [pair("data", "DATA"), pair("web", "WEB")]
        );
    }

    /// The body names one owner, and never the two.
    #[test]
    fn the_body_names_one_owner() {
        let body = |value: &str| serde_json::to_value(OwnerFields::of(value)).expect("json");
        assert_eq!(body("web"), serde_json::json!({"team": "web"}));
        assert_eq!(
            body(ORGANIZATION),
            serde_json::json!({"organization": true})
        );
    }
}
