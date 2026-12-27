//! `/admin/members` — organization membership (KAIROS-T-0043): list,
//! add-by-email, role changes, removal. The server guards the org's last
//! admin (422 `LAST_ADMIN`) and unknown emails (users are JIT-provisioned
//! at first login, so adding one that never logged in is a 404 with that
//! guidance) — both render through [`super::MutationNotice`].
//!
//! KAIROS-T-0388: the section of the agent keys of each person
//! ([`super::agent_keys::OrgAgentKeysPanel`]). A removal revokes the keys
//! of the person.
//!
//! KAIROS-T-0413: the name of each member links to the grants page of the
//! person (`/admin/members/:user`). A holder of `administer_members` on a
//! board who is not an org admin also opens this page: it shows the list
//! and the links only. The controls of the org admin (role, removal, add,
//! agent keys) are hidden for that viewer; the server refuses them anyway.

use aurora_dark::components::{
    Anchor, Button, ConfirmDialog, Divider, Empty, ErrorState, Group, Loading, PageHeader, Panel,
    Pill, Select, Stack, Text, TextInput,
};
use aurora_dark::tokens::token;
use leptos::prelude::*;

use super::api;
use super::gating;
use super::row_list::{Composer, FormToggle};
use super::{MutationNotice, MutationOutcome, run_mutation};
use crate::auth::use_auth;

/// `/admin/members`.
#[component]
pub fn AdminMembersPage() -> impl IntoView {
    let auth = use_auth();
    let reload = RwSignal::new(0u32);
    let outcome: RwSignal<MutationOutcome> = RwSignal::new(None);
    let busy = RwSignal::new(false);

    let members = LocalResource::new(move || {
        auth.track_session();
        reload.get();
        api::list_org_members(auth)
    });
    let whoami = crate::app::use_whoami();
    // The org-admin controls show only when whoami says so.
    let viewer_is_admin = move || matches!(whoami.get(), Some(Ok(me)) if gating::is_org_admin(&me));

    let add_email = RwSignal::new(String::new());
    let add_role = RwSignal::new("member".to_string());

    let on_add = move |_| {
        let email = add_email.get_untracked();
        let role = add_role.get_untracked();
        run_mutation(
            busy,
            outcome,
            reload,
            format!("Kairos added {email} as {role}."),
            async move { api::add_org_member(auth, &email, &role).await.map(|_| ()) },
        );
    };

    let adding = RwSignal::new(false);
    let set_role = move |(user_id, email): (String, String), role: &'static str| {
        run_mutation(
            busy,
            outcome,
            reload,
            format!("The role of {email} is {role}."),
            async move {
                api::set_org_member_role(auth, &user_id, role)
                    .await
                    .map(|_| ())
            },
        );
    };
    // What "Make member" asks about: the id and the name.
    let demoting = RwSignal::new((String::new(), String::new()));
    let demote_open = RwSignal::new(false);
    let on_demote = move |()| {
        demote_open.set(false);
        set_role(demoting.get_untracked(), "member");
    };
    // What "Remove" asks about: the id and the name.
    let deleting = RwSignal::new((String::new(), String::new()));
    let delete_open = RwSignal::new(false);
    let on_delete = move |()| {
        let (id, name) = deleting.get_untracked();
        delete_open.set(false);
        run_mutation(
            busy,
            outcome,
            reload,
            format!(
                "Kairos removed {name} from the organization, and revoked each agent key of \
                 {name}."
            ),
            async move { api::remove_org_member(auth, &id).await.map(|_| ()) },
        );
    };

    view! {
        <PageHeader title="Organization members"
            sub="Click a name to set the grants of the person on many boards."
            right=Box::new(move || view! {
                <Show when=viewer_is_admin>
                    <FormToggle open=adding new="New member"/>
                </Show>
            }.into_any())/>
        <Stack gap="md">
            <MutationNotice outcome/>
            <Show when=viewer_is_admin>
            <Composer open=adding>
            <Panel title="Add member by email">
                <Group align="end" gap="sm" wrap=true>
                    <TextInput label="Email" value=add_email placeholder="someone@example.com"
                        description="The person must log in to Kairos one time first."/>
                    <Select label="Role"
                        options=vec!["member".to_string(), "admin".to_string()]
                        value=add_role/>
                    <Button on_click=Callback::new(on_add)>"Add member"</Button>
                </Group>
            </Panel>
            </Composer>
            </Show>
            <Panel title="Members">
                {move || match members.get() {
                    None => view! { <Loading/> }.into_any(),
                    Some(Err(error)) => view! {
                        <ErrorState error on_retry=Callback::new(move |_| reload.update(|n| *n += 1))/>
                    }.into_any(),
                    Some(Ok(list)) if list.is_empty() => view! {
                        <Empty message="The list of members is empty. This is a fault, \
                                        because you are a member."/>
                    }.into_any(),
                    Some(Ok(list)) => list.into_iter().map(|member| {
                        let grants_href = format!("/admin/members/{}", member.user_id);
                        let user_id = StoredValue::new(member.user_id);
                        let is_admin = member.role == "admin";
                        let role_color = if is_admin { token::GOLD } else { token::ICE };
                        let email = member.email.clone();
                        let toggled_email = email.clone();
                        let removed_email = email.clone();
                        // A new admin needs no question. To take the role away
                        // can close the admin pages for the person who clicks.
                        let on_toggle_role = move |_| {
                            let person = (user_id.get_value(), toggled_email.clone());
                            if is_admin {
                                demoting.set(person);
                                demote_open.set(true);
                            } else {
                                set_role(person, "admin");
                            }
                        };
                        let on_remove = move |_| {
                            deleting.set((user_id.get_value(), removed_email.clone()));
                            delete_open.set(true);
                        };
                        let on_toggle_role = Callback::new(on_toggle_role);
                        let on_remove = Callback::new(on_remove);
                        view! {
                            <Stack gap="xs">
                                <Group justify="between" wrap=true>
                                    <Group gap="sm">
                                        <Anchor href=grants_href>
                                            {member.display_name.clone()}
                                        </Anchor>
                                        <Text dimmed=true size="sm">{email.clone()}</Text>
                                        <Pill color=role_color>
                                            {member.role.clone()}
                                        </Pill>
                                    </Group>
                                    <Show when=viewer_is_admin>
                                    <Group gap="xs">
                                        <Button variant="default" size="xs"
                                            on_click=on_toggle_role>
                                            {if is_admin { "Make member" } else { "Make admin" }}
                                        </Button>
                                        <Button variant="default" size="xs" bad=true
                                            on_click=on_remove>
                                            "Remove"
                                        </Button>
                                    </Group>
                                    </Show>
                                </Group>
                                <Divider/>
                            </Stack>
                        }
                    }).collect_view().into_any(),
                }}
            </Panel>
            <Show when=viewer_is_admin>
            <super::agent_keys::OrgAgentKeysPanel reload/>
            // KAIROS-T-0587: the service accounts and their keys.
            <super::service_accounts::ServiceAccountsPanel reload/>
            </Show>
        </Stack>
        <ConfirmDialog
            open=demote_open
            title=Signal::derive(move || format!("Make {} a member?", demoting.get().1))
            confirm_label="Make member"
            busy=busy
            on_confirm=Callback::new(on_demote)
        >
            <Text size="sm">
                "The person is not an admin of the organization after this. An organization \
                 must have one admin or more."
            </Text>
        </ConfirmDialog>
        <ConfirmDialog
            open=delete_open
            title=Signal::derive(move || format!("Remove {}?", deleting.get().1))
            confirm_label="Remove"
            busy=busy
            on_confirm=Callback::new(on_delete)
        >
            <Text size="sm">
                "The person has no access to the organization after this. Kairos revokes each \
                 agent key of the person. The strategies and the initiatives of the person \
                 have no owner, and the claims of the person end. The teams and the grants of \
                 the person stay: they apply again if you add the person again. Kairos does \
                 not remove the last admin."
            </Text>
        </ConfirmDialog>
    }
}
