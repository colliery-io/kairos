//! The sentence of one activity entry (KAIROS-T-0861, KAIROS-D-0024): what
//! the person did, after the name of the person. `moved it from Todo to
//! Active`, not `column:Todo->Active`. Pure, host-tested.
//!
//! The server writes `details` as `key:value` text. `item_activity::describe`
//! of `kairos-db` reads the forms of an item for the item history; this
//! module reads each form, also of a team, a board, a member and a key. A
//! form that it does not know shows as it is, after the plain words of the
//! action, with a name or a short mark in place of each id.
//!
//! The page is a record. So a sentence says no more than the entry: a value
//! that the module does not know is in the sentence as it is, and an id with
//! no name has its first characters. The hover text of a change has the
//! details as the server wrote them.

use std::collections::HashMap;

use super::{ActivityEntry, Member};

/// The names that the sentences use. An id with no name gets a plain word.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Names {
    /// The people, by user id and by email.
    pub people: HashMap<String, String>,
    /// The teams, by id.
    pub teams: HashMap<String, String>,
    /// The boards, by id.
    pub boards: HashMap<String, String>,
    /// The repositories, by id.
    pub repositories: HashMap<String, String>,
}

/// The name of a member. A person with no name in the identity provider has
/// the email as the display name: then the name is the part before the `@`.
pub(super) fn person_name(member: &Member) -> String {
    name_not_email(&member.display_name)
}

/// The part before the `@` of an email; another text stays as it is.
fn name_not_email(text: &str) -> String {
    match text.split_once('@') {
        Some((name, domain)) if !name.is_empty() && domain.contains('.') && !text.contains(' ') => {
            name.to_string()
        }
        _ => text.to_string(),
    }
}

/// The people of the members, by id and by email. Two people with the same
/// name also get the part of the email that tells them apart.
pub(super) fn people(members: &[Member]) -> HashMap<String, String> {
    let mut count: HashMap<String, usize> = HashMap::new();
    for member in members {
        *count.entry(person_name(member)).or_default() += 1;
    }
    members
        .iter()
        .flat_map(|member| {
            let mut name = person_name(member);
            if count.get(&name).is_some_and(|count| *count > 1) {
                let (local, domain) = member.email.split_once('@').unwrap_or((&member.email, ""));
                let mark = if name == local { domain } else { local };
                name = format!("{name} ({mark})");
            }
            [
                (member.user_id.clone(), name.clone()),
                (member.email.clone(), name),
            ]
        })
        .collect()
}

/// The id that Kairos has as the actor of its own changes.
const KAIROS: &str = "00000000-0000-0000-0000-000000000000";

impl Names {
    /// The person of a user id or an email.
    pub fn person(&self, who: &str) -> String {
        if let Some(name) = self.people.get(who) {
            return name.clone();
        }
        match who {
            KAIROS => "Kairos".to_string(),
            _ if is_uuid(who) => format!("someone ({})", short_id(who)),
            _ => name_not_email(who),
        }
    }

    /// The name of an id in `names`, or the word with the start of the id:
    /// "a team (55555555…)".
    fn named(names: &HashMap<String, String>, id: &str, word: &str) -> String {
        match names.get(id) {
            Some(name) => format!("the {word} {name}"),
            None if is_uuid(id) => format!("a {word} ({})", short_id(id)),
            None => format!("the {word} {id}"),
        }
    }

    fn team(&self, id: &str) -> String {
        Self::named(&self.teams, id, "team")
    }

    fn board(&self, id: &str) -> String {
        Self::named(&self.boards, id, "board")
    }

    fn repository(&self, id: &str) -> String {
        Self::named(&self.repositories, id, "repository")
    }

    /// A text with a name, or a short mark, in place of each id.
    fn tidy(&self, text: &str) -> String {
        let is_part = |c: char| c.is_ascii_hexdigit() || c == '-';
        let mut out = String::new();
        let mut rest = text;
        while let Some(start) = rest.find(is_part) {
            let (before, tail) = rest.split_at(start);
            let end = tail.find(|c| !is_part(c)).unwrap_or(tail.len());
            let (word, after) = tail.split_at(end);
            out.push_str(before);
            if is_uuid(word) {
                let name = [&self.people, &self.teams, &self.boards, &self.repositories]
                    .into_iter()
                    .find_map(|names| names.get(word));
                out.push_str(&name.cloned().unwrap_or_else(|| short_id(word)));
            } else {
                out.push_str(word);
            }
            rest = after;
        }
        out + rest
    }
}

fn is_uuid(text: &str) -> bool {
    text.len() == 36
        && text.char_indices().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// The first 8 characters of an id, for a person who looks for it.
fn short_id(id: &str) -> String {
    format!("{}…", id.get(..8).unwrap_or(id))
}

/// The words of an action: the filter, and the start of the sentence of an
/// unknown form. `None`: an action that this page does not know.
pub(super) fn action_words(action: &str) -> Option<(&'static str, &'static str)> {
    Some(match action {
        "transition" => ("Moved", "moved"),
        "create" => ("Created", "created"),
        "delete" => ("Archived or deleted", "archived or deleted"),
        "relationship_add" => ("Link added", "added a link"),
        "relationship_remove" => ("Link removed", "removed a link"),
        "capability_grant" => ("Permission given", "gave a permission"),
        "capability_revoke" => ("Permission taken", "took a permission"),
        "board_config" => ("Board changed", "changed the board"),
        "work_class" => ("Lane changed", "changed the lane"),
        "lifecycle" => ("Lifecycle changed", "changed the lifecycle"),
        "repository" => ("Repository changed", "changed the repository"),
        "complexity" => ("Complexity changed", "changed the complexity"),
        "board_move" => ("Moved to a different board", "moved to a different board"),
        "restore" => ("Restored", "restored"),
        "update" => ("Changed", "made a change"),
        "rename" => ("Code changed", "changed the code"),
        "claim" => ("Claimed", "took the claim"),
        "hand_off" => ("Handed off", "handed off the claim"),
        "release" => ("Claim ended", "ended the claim"),
        "cancel" => ("Cancelled", "cancelled"),
        "purge" => ("Deleted for good", "deleted an item for good"),
        "publish" => ("Docs site published", "published the docs site"),
        "unpublish" => ("Docs site removed", "removed the docs site"),
        "retention_sweep" => ("Clean-up of old records", "ran the clean-up of old records"),
        "forge_event" => (
            "Branch, pull request or issue",
            "recorded a change on the forge",
        ),
        _ => return None,
    })
}

/// What the entry says after the name of its person.
pub(super) fn sentence(entry: &ActivityEntry, names: &Names) -> String {
    let details = entry.details.trim();
    if let Some(known) = known(entry, details, names) {
        return known;
    }
    let words = action_words(&entry.action).map_or_else(
        || entry.action.replace('_', " "),
        |(_, words)| words.to_string(),
    );
    if details.is_empty() {
        words
    } else {
        format!("{words}: {}", names.tidy(details))
    }
}

/// `<from>-><to>`.
fn arrow(text: &str) -> Option<(&str, &str)> {
    text.split_once("->")
}

/// The value of `key` in `a:1 key:2 c:3`. A value has no space.
fn field<'a>(details: &'a str, key: &str) -> Option<&'a str> {
    details.split(' ').find_map(|part| part.strip_prefix(key))
}

/// "changed its X from a to b", and the words for a value that starts or
/// ends.
fn change(what: &str, text: &str) -> Option<String> {
    let (from, to) = arrow(text)?;
    Some(match (from, to) {
        ("none" | "", to) => format!("set its {what} to {to}"),
        (from, "none" | "") => format!("removed its {what}, {from}"),
        (from, to) => format!("changed its {what} from {from} to {to}"),
    })
}

fn known(entry: &ActivityEntry, details: &str, names: &Names) -> Option<String> {
    let me = entry.actor_id.as_str();
    // A task has a claim. A strategy and an initiative have an owner, with
    // the same actions.
    let owned = matches!(
        entry.entity_type.as_deref(),
        Some("strategy" | "initiative")
    );
    match entry.action.as_str() {
        "transition" => {
            let (from, to) = arrow(details.strip_prefix("column:")?)?;
            Some(format!("moved it from {from} to {to}"))
        }
        "cancel" => {
            let rest = details.strip_prefix("column:")?;
            Some(match rest.split_once(" reason:") {
                Some((_, reason)) if !reason.trim().is_empty() => {
                    format!("cancelled it. The reason: {}", reason.trim())
                }
                _ => "cancelled it".to_string(),
            })
        }
        "board_move" => {
            let (boards, columns) = details.strip_prefix("board:")?.split_once(" column:")?;
            let (from, to) = arrow(boards)?;
            // KAIROS-A-0097: the move kept the column and the dates.
            let kept = if columns.contains(" kept_since:") {
                " and kept its state"
            } else {
                ""
            };
            Some(format!(
                "moved it from {} to {}{kept}",
                names.board(from),
                names.board(to)
            ))
        }
        "claim" => {
            let who = details.strip_prefix("claim:")?;
            Some(match (who == me, owned) {
                (true, false) => "took the claim".to_string(),
                (true, true) => "became the owner".to_string(),
                (false, false) => format!("gave the claim to {}", names.person(who)),
                (false, true) => format!("made {} the owner", names.person(who)),
            })
        }
        "hand_off" => {
            let (from, to) = arrow(details.strip_prefix("hand_off:")?)?;
            let new = names.person(to);
            // The holder before, when it is a different person.
            let old = (from != "none" && from != me).then(|| names.person(from));
            Some(match (to == me, old, owned) {
                (true, None, false) => "took the claim".to_string(),
                (true, None, true) => "became the owner".to_string(),
                (true, Some(old), false) => format!("took over the claim of {old}"),
                (true, Some(old), true) => format!("became the owner in place of {old}"),
                (false, None, false) => format!("gave the claim to {new}"),
                (false, None, true) => format!("made {new} the owner"),
                (false, Some(old), false) => format!("gave the claim of {old} to {new}"),
                (false, Some(old), true) => format!("made {new} the owner in place of {old}"),
            })
        }
        "release" => {
            let rest = details.strip_prefix("release:")?;
            let (who, reason) = rest.split_once(" reason:").unwrap_or((rest, ""));
            let what = match (who == me, owned) {
                (true, false) => "the claim".to_string(),
                (true, true) => "the ownership".to_string(),
                (false, false) => format!("the claim of {}", names.person(who)),
                (false, true) => format!("the ownership of {}", names.person(who)),
            };
            Some(match reason {
                "release" if !owned => format!("released {what}"),
                "" | "release" | "clear" => format!("ended {what}"),
                "left" => format!("ended {what}: the person left the organization"),
                "archive" => format!("ended {what} with the archive"),
                "column" => format!("ended {what}: the column has no claims now"),
                "transition" | "board_move" => format!("ended {what} with the move"),
                "cancel" => format!("ended {what} with the cancel"),
                reason => format!("ended {what} ({})", reason.replace('_', " ")),
            })
        }
        "work_class" => change("lane", details.strip_prefix("work_class:")?),
        "lifecycle" => change("lifecycle", details.strip_prefix("lifecycle:")?),
        "complexity" => change("complexity", details.strip_prefix("complexity:")?),
        "rename" => change("code", details.strip_prefix("code:")?),
        "relationship_add" => relationship(details, names, true),
        "relationship_remove" => relationship(details, names, false),
        "capability_grant" | "capability_revoke" => {
            let what = field(details, "capability:")?;
            let who = names.person(field(details, "user:")?);
            let scope = match field(details, "scope:") {
                Some("organization") => " in the whole organization".to_string(),
                Some(scope) => match scope.strip_prefix("board:") {
                    Some(board) => format!(" on {}", names.board(board)),
                    None => format!(" ({})", names.tidy(scope)),
                },
                None => String::new(),
            };
            Some(if entry.action == "capability_grant" {
                format!("gave {who} the permission {what}{scope}")
            } else {
                format!("took the permission {what}{scope} from {who}")
            })
        }
        "purge" => {
            let rest = details.strip_prefix("short_code:")?;
            Some(match rest.split_once(" title:") {
                Some((code, title)) => format!("deleted {code} for good: {title}"),
                None => format!("deleted {rest} for good"),
            })
        }
        "forge_event" => forge_event(details),
        "update" if details.starts_with("adr_state:") => adr_state(details),
        "update" if details.starts_with("decision ") => {
            let decision = decision(details.strip_prefix("decision ")?)?;
            Some(format!("corrected the decision: {decision}"))
        }
        "publish" => Some("published the docs site".to_string()),
        "unpublish" => Some("removed the docs site".to_string()),
        "create" if details.starts_with("short_code:") => Some("created it".to_string()),
        "delete" if details.starts_with("short_code:") => {
            let below = below(details, "cascade:");
            let kept = match field(details, "not_reached:") {
                Some(codes) => format!(". Not archived: {}", list(codes)),
                None => String::new(),
            };
            Some(match below {
                Some(below) => format!("archived it, and {below}{kept}"),
                None => format!("archived it{kept}"),
            })
        }
        "restore" if details.starts_with("short_code:") => {
            Some(match below(details, "still_archived:") {
                Some(below) => format!("restored it. Still archived: {below}"),
                None => "restored it".to_string(),
            })
        }
        "repository" if details.starts_with("repository:") => {
            repository_link(details.strip_prefix("repository:")?, names)
        }
        "board_config" => board_config(details),
        action => of_the_organization(action, details, names),
    }
}

/// The state of an ADR (KAIROS-A-0095):
/// `adr_state:<from>-><to>[ date:<day> maker:<name>| by:<code>]`.
fn adr_state(details: &str) -> Option<String> {
    let rest = details.strip_prefix("adr_state:")?;
    let (states, why) = rest.split_once(' ').unwrap_or((rest, ""));
    Some(match arrow(states)? {
        // No person sets this state: the link of the other ADR does.
        (_, "superseded") => match why.strip_prefix("by:") {
            Some(code) => format!("superseded it with {code}"),
            None => "superseded it".to_string(),
        },
        ("superseded", to) => format!("ended the replacement of it: it is {to} again"),
        (_, "decided") => match decision(why) {
            Some(decision) => format!("marked it as decided: {decision}"),
            None => "marked it as decided".to_string(),
        },
        (from, to) => format!("changed its state from {from} to {to}"),
    })
}

/// `date:<day> maker:<name>`. The name is last: it can have each character.
fn decision(text: &str) -> Option<String> {
    let (date, maker) = text.strip_prefix("date:")?.split_once(" maker:")?;
    Some(format!("by {maker} on {date}"))
}

/// `A,B` as `A, B`.
fn list(text: &str) -> String {
    text.replace(',', ", ")
}

/// The items below an item: `<key><count> descendants:A,B`. `None` for no
/// item.
fn below(details: &str, key: &str) -> Option<String> {
    let count = field(details, key).filter(|count| *count != "0")?;
    let items = if count == "1" { "item" } else { "items" };
    let codes = field(details, "descendants:")
        .map(|codes| format!(" ({})", list(codes)))
        .unwrap_or_default();
    Some(format!("{count} {items} below it{codes}"))
}

/// The repository of a task: ids, or `none`.
fn repository_link(text: &str, names: &Names) -> Option<String> {
    let (from, to) = arrow(text)?;
    Some(match (from, to) {
        ("none", to) => format!("linked it to {}", names.repository(to)),
        (from, "none") => format!("removed its link to {}", names.repository(from)),
        (from, to) => format!(
            "changed its link from {} to {}",
            names.repository(from),
            names.repository(to)
        ),
    })
}

/// `relationship:<type>:<source>-><target>`.
fn relationship(details: &str, names: &Names, added: bool) -> Option<String> {
    let rest = details.strip_prefix("relationship:")?;
    let (kind, ends) = rest.split_once(':')?;
    let (source, target) = arrow(ends)?;
    if let Some(uri) = target.strip_prefix("uri:") {
        return Some(if added {
            format!("added the reference {uri}")
        } else {
            format!("removed the reference {uri}")
        });
    }
    let target = match target.split_once(':') {
        Some(("team", team)) => format!("the team {}", names.tidy(team)),
        Some(("repository", slug)) => format!("the repository {}", names.tidy(slug)),
        _ => names.tidy(target),
    };
    let source = names.tidy(source);
    let link = match kind {
        "parent" => format!("{source} is the parent of {target}"),
        "blocks" => format!("{source} blocks {target}"),
        "supports" => format!("{source} is supported by {target}"),
        "informs" => format!("{source} informs {target}"),
        "supersedes" => format!("{source} supersedes {target}"),
        "amends" => format!("{source} amends {target}"),
        "impacts" => format!("{source} is about {target}"),
        kind => format!("{source} {} {target}", kind.replace('_', " ")),
    };
    Some(if added {
        format!("added the link: {link}")
    } else {
        format!("removed the link: {link}")
    })
}

/// `pull_request 12 open by robin`, `issue 7 open by sam -> CODE (webhook)`.
fn forge_event(details: &str) -> Option<String> {
    let (event, task) = details.split_once(" -> ").unwrap_or((details, ""));
    let mut words = event.split_whitespace();
    let (kind, id, state) = (words.next()?, words.next()?, words.next()?);
    let what = match kind {
        "pull_request" => format!("the pull request {id}"),
        "issue" => format!("the issue {id}"),
        "branch" => format!("the branch {id}"),
        _ => return None,
    };
    let by = match (words.next(), words.next()) {
        (Some("by"), Some(author)) => format!(", by {author}"),
        _ => String::new(),
    };
    let task = match task.split_whitespace().next() {
        Some(code) => format!(", as {code}"),
        None => String::new(),
    };
    Some(format!("recorded {what}: {state}{by}{task}"))
}

/// The columns and the moves of a board.
fn board_config(details: &str) -> Option<String> {
    let (key, rest) = details.split_once(':')?;
    let flag = |on: &str, off: &str| {
        let (name, value) = rest.rsplit_once('=')?;
        Some(if value == "true" {
            format!("{on} {name}")
        } else {
            format!("{off} {name}")
        })
    };
    Some(match key {
        "column_add" => {
            let name = rest.rsplit_once('@').map_or(rest, |(name, _)| name);
            format!("added the column {name}")
        }
        "column_remove" => format!("removed the column {rest}"),
        "column_rename" => {
            let (from, to) = arrow(rest)?;
            format!("changed the name of the column {from} to {to}")
        }
        "column_done" => flag("marked as done the column", "marked as not done the column")?,
        "column_claims" => flag(
            "turned on claims in the column",
            "turned off claims in the column",
        )?,
        "column_keeps_claims" => flag(
            "turned on the keep of claims in the column",
            "turned off the keep of claims in the column",
        )?,
        "column_wip_limit" => {
            let (name, limit) = rest.rsplit_once('=')?;
            if limit.parse::<u32>().is_ok() {
                format!("set the WIP limit of the column {name} to {limit}")
            } else {
                format!("removed the WIP limit of the column {name}")
            }
        }
        "columns_reorder" => format!("put the columns in the order {}", rest.replace(',', ", ")),
        "transition_add" => {
            let (from, to) = arrow(rest)?;
            format!("allowed the move from {from} to {to}")
        }
        "transition_remove" => {
            let (from, to) = arrow(rest)?;
            format!("stopped the move from {from} to {to}")
        }
        _ => return policy(key, rest),
    })
}

/// A policy or a setting of a board.
fn policy(key: &str, rest: &str) -> Option<String> {
    let what = match key {
        "parent_gate" => "a task starts only while its initiative is active",
        "owner_gate" => "an initiative starts only with an owner",
        "blockers_gate" => "open blockers stop the move of a task",
        "agents_decide_triage" => "agents can triage requests",
        "size_warning" => {
            return Some(format!(
                "set the size warning of an initiative to {rest} tasks"
            ));
        }
        _ => return None,
    };
    let verb = if rest == "true" {
        "turned on"
    } else {
        "turned off"
    };
    Some(format!("{verb} the policy \"{what}\""))
}

/// The things of the organization that a detail names with a slug or a name:
/// `<key><ending>:<name>`. A longer key is before its own start.
const THINGS: [(&str, &str); 13] = [
    ("metadata_definition", "metadata definition"),
    (
        "repository_forge_filters",
        "forge filters of the repository",
    ),
    ("repository_credential", "read token of the repository"),
    ("repository_write_token", "write token of the repository"),
    ("repository", "repository"),
    ("delivery_stream", "delivery stream"),
    ("service_account", "service account"),
    ("org_read_token", "read token of the forge"),
    ("scim_token", "SCIM token"),
    ("agent_key", "agent key"),
    ("api_key", "API key"),
    ("template", "template"),
    ("board", "board"),
];

/// The keys of the details that follow the name of a SCIM token.
const SCIM_KEYS: [&str; 6] = [
    "team",
    "member",
    "member_remove",
    "membership_role",
    "user_profile",
    "agent_key_revoke_on_remove",
];

/// An entry about a team, a member, a key or another thing of the
/// organization.
fn of_the_organization(action: &str, details: &str, names: &Names) -> Option<String> {
    // A change that the identity provider sent (SCIM): the name of its
    // token, which can hold a space, then the detail.
    if let Some(rest) = details.strip_prefix("scim token:") {
        let start = SCIM_KEYS
            .iter()
            .filter_map(|key| rest.find(&format!(" {key}:")))
            .min()?;
        let (token, rest) = rest.split_at(start);
        return of_the_organization(action, rest.trim_start(), names)
            .map(|text| format!("{text}, from the identity provider (token {token})"));
    }
    let (key, rest) = details.split_once(':')?;
    let first = rest.split(' ').next().unwrap_or(rest);
    let verb = match action {
        "create" => "created",
        "delete" => "deleted",
        "restore" => "restored",
        _ => "changed",
    };
    match key {
        // The rows before KAIROS-T-0893 name a board.
        "owner_board" => return change("owner board", rest),
        "owner" => return change("owner", rest),
        "metadata" => {
            let (slug, value) = rest.split_once('=')?;
            return Some(if value.is_empty() {
                format!("cleared its {slug}")
            } else {
                format!("set its {slug} to {value}")
            });
        }
        "state" => {
            let fields = rest.replace('_', " ").replace(',', ", ");
            return Some(format!("changed its live state: {fields}"));
        }
        "agent_triage" => {
            return Some(match rest.split_once(':') {
                // The move has an entry of its own, with the column.
                Some(("column", _)) => "triaged the request, with a move".to_string(),
                Some(("board", to)) => format!("triaged the request, to {}", names.board(to)),
                _ => format!("triaged the request: {}", names.tidy(rest)),
            });
        }
        "member" if details.ends_with(" auto_join") => {
            return Some("joined the organization".to_string());
        }
        "member" => {
            let role = match field(details, "role:") {
                Some("admin") => " as an admin",
                _ => "",
            };
            return Some(format!(
                "added {} to the organization{role}",
                names.person(first)
            ));
        }
        "member_remove" => {
            return Some(format!(
                "removed {} from the organization",
                names.person(first)
            ));
        }
        "membership_role" => {
            let (_, role) = arrow(first)?;
            let who = names.person(field(details, "user:")?);
            return Some(format!("gave {who} the role {role}"));
        }
        "user_profile" => {
            let who = names.person(field(details, "user:")?);
            return Some(format!("changed the profile of {who}"));
        }
        "team_member_add" => return Some(format!("added {} to the team", names.person(first))),
        "team_member_remove" => {
            return Some(format!("removed {} from the team", names.person(first)));
        }
        "team_settings" => return Some(format!("changed the settings of the team {first}")),
        "stream_team_add" | "stream_team_remove" => {
            let team = names.team(first);
            return Some(if key == "stream_team_add" {
                format!("added {team} to the delivery stream")
            } else {
                format!("removed {team} from the delivery stream")
            });
        }
        "team" => return team(details, first, verb, names),
        _ => {}
    }
    if let Some(text) = policy(key, rest) {
        return Some(text);
    }
    let (ending, what) = THINGS
        .iter()
        .find_map(|(thing, what)| key.strip_prefix(thing).map(|ending| (ending, what)))?;
    let done = match ending {
        "" => verb,
        "_settings" => return Some(format!("changed the settings of the {what} {rest}")),
        "_created" => "added",
        "_updated" => "changed",
        "_deleted" | "_removed" | "_delete" => "removed",
        "_set" => "set",
        "_replaced" => "replaced",
        "_rotate" | "_rotated" => "rotated",
        "_revoke" | "_revoke_on_remove" => "revoked",
        "_admin_revoke" => {
            let (name, owner) = rest.rsplit_once(" owner:")?;
            return Some(format!(
                "revoked the {what} {name} of {}",
                names.person(owner)
            ));
        }
        _ => return None,
    };
    // A board has its level after its slug, and the filters have the fields.
    let name = match key {
        "board" => first,
        "repository_forge_filters" => rest.split(':').next().unwrap_or(rest),
        _ => rest,
    };
    let fields = match (key, rest.split_once(':')) {
        ("repository_forge_filters", Some((_, fields))) => format!(": {}", list(fields)),
        _ => String::new(),
    };
    Some(format!("{done} the {what} {name}{fields}"))
}

/// `team:<slug or id> …`: the team, a member of it, or its docs.
fn team(details: &str, team: &str, verb: &str, names: &Names) -> Option<String> {
    let name = names.team(team);
    if let Some(who) = field(details, "member:") {
        return Some(format!("added {} to {name}", names.person(who)));
    }
    if let Some(who) = field(details, "member_remove:") {
        return Some(format!("removed {} from {name}", names.person(who)));
    }
    if details.contains(" pinned:") {
        let pinned = if field(details, "pinned:") == Some("true") {
            "a pinned announcement"
        } else {
            "an announcement"
        };
        return Some(format!("posted {pinned} to {name}"));
    }
    if let Some(item) = field(details, "item:") {
        return Some(format!("placed {} in the docs of {name}", names.tidy(item)));
    }
    if let Some(slug) = field(details, "slug:") {
        // Only a create says whether it is a page or a folder. A delete of
        // a page is an archive.
        let what = match field(details, "kind:") {
            Some(kind) => format!("the {kind} {slug}"),
            None => format!("\"{slug}\""),
        };
        let below = match field(details, "archived:").and_then(|n| n.parse::<u32>().ok()) {
            Some(count) if count > 1 => format!(" ({count} nodes)"),
            _ => String::new(),
        };
        let verb = if verb == "deleted" { "archived" } else { verb };
        return Some(format!("{verb} {what} in the docs of {name}{below}"));
    }
    Some(format!("{verb} {name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALICE: &str = "6e4ff04d-1c92-4c66-9e46-94e0d9e0f70f";
    const BOB: &str = "b7a7f5b6-83fb-46f6-a3ed-9a0d1a11e001";
    const GONE: &str = "11111111-83fb-46f6-a3ed-9a0d1a11e001";
    const BOARD: &str = "22222222-83fb-46f6-a3ed-9a0d1a11e001";
    const OTHER: &str = "33333333-83fb-46f6-a3ed-9a0d1a11e001";
    const REPO: &str = "44444444-83fb-46f6-a3ed-9a0d1a11e001";
    const TEAM: &str = "55555555-83fb-46f6-a3ed-9a0d1a11e001";

    fn member(id: &str, email: &str, name: &str) -> Member {
        Member {
            user_id: id.into(),
            email: email.into(),
            display_name: name.into(),
        }
    }

    fn names() -> Names {
        let pair = |id: &str, name: &str| (id.to_string(), name.to_string());
        Names {
            people: people(&[
                member(ALICE, "alice@example.com", "Alice"),
                member(BOB, "bob.lee@example.com", "bob.lee@example.com"),
            ]),
            teams: HashMap::from([pair(TEAM, "Platform")]),
            boards: HashMap::from([pair(BOARD, "web"), pair(OTHER, "platform")]),
            repositories: HashMap::from([pair(REPO, "payments-api")]),
        }
    }

    /// The sentence of an entry of Alice.
    fn say(action: &str, details: &str) -> String {
        say_of("task", action, details)
    }

    fn say_of(entity_type: &str, action: &str, details: &str) -> String {
        let entry: ActivityEntry = serde_json::from_value(serde_json::json!({
            "id": "e", "actor_id": ALICE, "action": action, "entity_id": null,
            "entity_type": entity_type, "details": details, "occurred_at": "2026-12-20T09:00:00Z"
        }))
        .expect("an entry");
        sentence(&entry, &names())
    }

    /// Each form of `details` that the server writes, with its sentence. A
    /// new form of the server gets a line here.
    #[test]
    fn each_form_of_the_server_is_a_sentence() {
        let cases: Vec<(&str, String, &str)> = vec![
            ("transition", "column:Todo->Active".into(), "moved it from Todo to Active"),
            ("cancel", "column:Active->Completed reason:Not needed: a copy".into(), "cancelled it. The reason: Not needed: a copy"),
            ("board_move", format!("board:{BOARD}->{OTHER} column:{BOARD}->{OTHER}"), "moved it from the board web to the board platform"),
            ("board_move", format!("board:{BOARD}->{OTHER} column:{BOARD}->{OTHER} kept_since:2026-12-01T09:00:00.000000Z"), "moved it from the board web to the board platform and kept its state"),
            ("board_move", format!("board:{BOARD}->{GONE} column:{BOARD}->{OTHER}"), "moved it from the board web to a board (11111111…)"),
            ("update", "adr_state:draft->decided date:2026-12-27 maker:Robin (web): yes".into(), "marked it as decided: by Robin (web): yes on 2026-12-27"),
            ("update", "adr_state:decided->draft date:2026-12-27 maker:Robin".into(), "changed its state from decided to draft"),
            ("update", "adr_state:decided->superseded by:WEB-A-0002".into(), "superseded it with WEB-A-0002"),
            ("update", "adr_state:superseded->decided".into(), "ended the replacement of it: it is decided again"),
            ("update", "decision date:2026-12-27 maker:Sam".into(), "corrected the decision: by Sam on 2026-12-27"),
            ("claim", format!("claim:{ALICE}"), "took the claim"),
            ("claim", format!("claim:{BOB}"), "gave the claim to bob.lee"),
            ("hand_off", format!("hand_off:{ALICE}->{BOB}"), "gave the claim to bob.lee"),
            ("hand_off", format!("hand_off:none->{BOB}"), "gave the claim to bob.lee"),
            ("hand_off", format!("hand_off:none->{ALICE}"), "took the claim"),
            ("hand_off", format!("hand_off:{BOB}->{ALICE}"), "took over the claim of bob.lee"),
            ("hand_off", format!("hand_off:{BOB}->{GONE}"), "gave the claim of bob.lee to someone (11111111…)"),
            ("release", format!("release:{ALICE} reason:release"), "released the claim"),
            ("release", format!("release:{BOB} reason:release"), "released the claim of bob.lee"),
            ("release", format!("release:{ALICE} reason:transition"), "ended the claim with the move"),
            ("release", format!("release:{ALICE} reason:board_move"), "ended the claim with the move"),
            ("release", format!("release:{ALICE} reason:cancel"), "ended the claim with the cancel"),
            ("release", format!("release:{BOB} reason:left"), "ended the claim of bob.lee: the person left the organization"),
            ("release", format!("release:{BOB} reason:archive"), "ended the claim of bob.lee with the archive"),
            ("release", format!("release:{BOB} reason:column"), "ended the claim of bob.lee: the column has no claims now"),
            ("release", format!("release:{BOB} reason:new_rule"), "ended the claim of bob.lee (new rule)"),
            ("work_class", "work_class:planned->support".into(), "changed its lane from planned to support"),
            ("lifecycle", "lifecycle:draft->review".into(), "changed its lifecycle from draft to review"),
            ("complexity", "complexity:none->l".into(), "set its complexity to l"),
            ("complexity", "complexity:l->none".into(), "removed its complexity, l"),
            ("rename", "code:WEB-T-0001->PLATFORM-T-0009".into(), "changed its code from WEB-T-0001 to PLATFORM-T-0009"),
            ("create", "short_code:WEB-T-0001".into(), "created it"),
            ("delete", "short_code:WEB-T-0001 cascade:0".into(), "archived it"),
            ("delete", "short_code:WEB-I-0001 cascade:1 descendants:WEB-T-0001".into(), "archived it, and 1 item below it (WEB-T-0001)"),
            ("delete", "short_code:WEB-I-0001 cascade:2 descendants:WEB-T-0001,WEB-T-0002 not_reached:WEB-T-0003".into(), "archived it, and 2 items below it (WEB-T-0001, WEB-T-0002). Not archived: WEB-T-0003"),
            ("restore", "short_code:WEB-T-0001 still_archived:0".into(), "restored it"),
            ("restore", "short_code:WEB-I-0001 still_archived:2 descendants:WEB-T-0001,WEB-T-0002".into(), "restored it. Still archived: 2 items below it (WEB-T-0001, WEB-T-0002)"),
            ("purge", "short_code:WEB-T-0001 title:A leak: the key".into(), "deleted WEB-T-0001 for good: A leak: the key"),
            ("repository", format!("repository:none->{REPO}"), "linked it to the repository payments-api"),
            ("repository", format!("repository:{REPO}->none"), "removed its link to the repository payments-api"),
            ("repository", format!("repository:{REPO}->{GONE}"), "changed its link from the repository payments-api to a repository (11111111…)"),
            ("repository", "repository_created:web".into(), "added the repository web"),
            ("repository", "repository_updated:web".into(), "changed the repository web"),
            ("repository", "repository_deleted:web".into(), "removed the repository web"),
            ("repository", "repository_credential_set:web".into(), "set the read token of the repository web"),
            ("repository", "repository_credential_removed:web".into(), "removed the read token of the repository web"),
            ("repository", "repository_write_token_replaced:web".into(), "replaced the write token of the repository web"),
            ("repository", "repository_forge_filters:web:branches,labels".into(), "changed the forge filters of the repository web: branches, labels"),
            ("relationship_add", "relationship:parent:WEB-I-0001->WEB-T-0001".into(), "added the link: WEB-I-0001 is the parent of WEB-T-0001"),
            ("relationship_remove", "relationship:blocks:WEB-T-0001->WEB-T-0002".into(), "removed the link: WEB-T-0001 blocks WEB-T-0002"),
            ("relationship_add", "relationship:supports:WEB-T-0001->WEB-D-0001".into(), "added the link: WEB-T-0001 is supported by WEB-D-0001"),
            ("relationship_add", "relationship:external:WEB-T-0001->uri:https://example.com/a".into(), "added the reference https://example.com/a"),
            ("relationship_add", "relationship:impacts:WEB-D-0001->repository:web".into(), "added the link: WEB-D-0001 is about the repository web"),
            ("relationship_add", "relationship:impacts:WEB-I-0001->team:platform".into(), "added the link: WEB-I-0001 is about the team platform"),
            ("capability_grant", format!("capability:manage_tasks user:{BOB}"), "gave bob.lee the permission manage_tasks"),
            ("capability_grant", format!("capability:manage_structure user:{BOB} scope:organization"), "gave bob.lee the permission manage_structure in the whole organization"),
            ("capability_revoke", format!("capability:manage_structure user:{BOB} scope:board:{BOARD}"), "took the permission manage_structure on the board web from bob.lee"),
            ("update", "owner_board:web->platform".into(), "changed its owner board from web to platform"),
            ("update", "owner:web->organization".into(), "changed its owner from web to organization"),
            ("update", "metadata:priority=P1".into(), "set its priority to P1"),
            ("update", "metadata:priority=".into(), "cleared its priority"),
            ("update", "state:branch,next_step".into(), "changed its live state: branch, next step"),
            ("update", "agent_triage:planned".into(), "triaged the request: planned"),
            ("update", "agent_triage:cancelled".into(), "triaged the request: cancelled"),
            ("update", format!("agent_triage:column:{GONE}"), "triaged the request, with a move"),
            ("update", format!("agent_triage:board:{BOARD}"), "triaged the request, to the board web"),
            ("update", format!("agent_triage:board:{GONE}"), "triaged the request, to a board (11111111…)"),
            ("create", "member:bob.lee@example.com role:member".into(), "added bob.lee to the organization"),
            ("create", "member:sam@example.com role:admin".into(), "added sam to the organization as an admin"),
            ("create", "member:sam@example.com role:member auto_join".into(), "joined the organization"),
            ("delete", format!("member_remove:{BOB}"), "removed bob.lee from the organization"),
            ("update", format!("membership_role:member->admin user:{BOB}"), "gave bob.lee the role admin"),
            ("update", format!("membership_role:->member user:{BOB}"), "gave bob.lee the role member"),
            ("update", format!("user_profile:display_name user:{BOB}"), "changed the profile of bob.lee"),
            ("update", "team_member_add:bob.lee@example.com".into(), "added bob.lee to the team"),
            ("update", format!("team_member_remove:{BOB}"), "removed bob.lee from the team"),
            ("update", "team_settings:web".into(), "changed the settings of the team web"),
            ("create", "team:web delivery_board:web-delivery".into(), "created the team web"),
            ("create", "team:web for board:web-initiatives level:initiative".into(), "created the team web"),
            ("delete", "team:web".into(), "deleted the team web"),
            ("create", format!("team:{TEAM} kind:folder slug:runbooks"), "created the folder runbooks in the docs of the team Platform"),
            ("update", format!("team:{TEAM} slug:charter"), "changed \"charter\" in the docs of the team Platform"),
            ("delete", format!("team:{TEAM} slug:old archived:1"), "archived \"old\" in the docs of the team Platform"),
            ("delete", format!("team:{TEAM} slug:old archived:3"), "archived \"old\" in the docs of the team Platform (3 nodes)"),
            ("restore", format!("team:{TEAM} slug:old"), "restored \"old\" in the docs of the team Platform"),
            ("update", format!("team:{GONE} item:WEB-D-0001 position:3"), "placed WEB-D-0001 in the docs of a team (11111111…)"),
            ("create", format!("team:{TEAM} pinned:true"), "posted a pinned announcement to the team Platform"),
            ("create", format!("team:{TEAM} pinned:false"), "posted an announcement to the team Platform"),
            ("create", "delivery_stream:portal".into(), "created the delivery stream portal"),
            ("update", "delivery_stream_settings:portal".into(), "changed the settings of the delivery stream portal"),
            ("update", format!("stream_team_add:{TEAM}"), "added the team Platform to the delivery stream"),
            ("update", format!("stream_team_remove:{GONE}"), "removed a team (11111111…) from the delivery stream"),
            ("create", "board:web level:delivery".into(), "created the board web"),
            ("delete", "board:web".into(), "deleted the board web"),
            ("update", "board_settings:web".into(), "changed the settings of the board web"),
            ("board_config", "column_add:In review@3".into(), "added the column In review"),
            ("board_config", "column_done:Shipped=true".into(), "marked as done the column Shipped"),
            ("board_config", "column_claims:Active=false".into(), "turned off claims in the column Active"),
            ("board_config", "column_keeps_claims:Blocked=true".into(), "turned on the keep of claims in the column Blocked"),
            ("board_config", "column_wip_limit:Active=3".into(), "set the WIP limit of the column Active to 3"),
            ("board_config", "column_wip_limit:Active=none".into(), "removed the WIP limit of the column Active"),
            ("board_config", "column_rename:Doing->Active".into(), "changed the name of the column Doing to Active"),
            ("board_config", "column_remove:Old".into(), "removed the column Old"),
            ("board_config", "columns_reorder:Todo,Active".into(), "put the columns in the order Todo, Active"),
            ("board_config", "transition_add:Todo->Active".into(), "allowed the move from Todo to Active"),
            ("board_config", "transition_remove:Todo->Active".into(), "stopped the move from Todo to Active"),
            ("board_config", "parent_gate:true".into(), "turned on the policy \"a task starts only while its initiative is active\""),
            ("board_config", "owner_gate:false".into(), "turned off the policy \"an initiative starts only with an owner\""),
            ("board_config", "blockers_gate:true".into(), "turned on the policy \"open blockers stop the move of a task\""),
            ("board_config", "size_warning:15".into(), "set the size warning of an initiative to 15 tasks"),
            ("board_config", "agents_decide_triage:true".into(), "turned on the policy \"agents can triage requests\""),
            ("create", "service_account:ci deploy".into(), "created the service account ci deploy"),
            ("delete", "service_account_delete:ci".into(), "removed the service account ci"),
            ("create", "api_key:laptop 2".into(), "created the API key laptop 2"),
            ("delete", "api_key_revoke:laptop".into(), "revoked the API key laptop"),
            ("create", "agent_key:laptop".into(), "created the agent key laptop"),
            ("update", "agent_key_rotate:laptop".into(), "rotated the agent key laptop"),
            ("delete", "agent_key_revoke_on_remove:laptop".into(), "revoked the agent key laptop"),
            ("delete", format!("agent_key_admin_revoke:laptop owner:{BOB}"), "revoked the agent key laptop of bob.lee"),
            ("create", "scim_token:okta".into(), "created the SCIM token okta"),
            ("delete", "scim_token_revoke:okta".into(), "revoked the SCIM token okta"),
            ("update", "org_read_token_set:github.com".into(), "set the read token of the forge github.com"),
            ("update", "template_settings:prd".into(), "changed the settings of the template prd"),
            ("update", "metadata_definition_settings:priority".into(), "changed the settings of the metadata definition priority"),
            ("update", "scim token:Okta prod team:web member:bob.lee@example.com".into(), "added bob.lee to the team web, from the identity provider (token Okta prod)"),
            ("create", "scim token:Okta prod member:bob.lee@example.com role:member".into(), "added bob.lee to the organization, from the identity provider (token Okta prod)"),
            ("publish", format!("site publish:{GONE} md5:abc"), "published the docs site"),
            ("unpublish", format!("site publish:{GONE}"), "removed the docs site"),
            ("retention_sweep", "mode:archive skipped: no target".into(), "ran the clean-up of old records: mode:archive skipped: no target"),
            ("forge_event", "pull_request 12 open by robin".into(), "recorded the pull request 12: open, by robin"),
            ("forge_event", "issue 7 open by sam -> WEB-T-0001 (webhook)".into(), "recorded the issue 7: open, by sam, as WEB-T-0001"),
            ("forge_event", "branch main open".into(), "recorded the branch main: open"),
        ];
        for (action, details, want) in &cases {
            assert_eq!(&say(action, details), want, "{action} {details}");
        }
        // No id, no raw key and no arrow is in a sentence.
        for (action, details, _) in &cases {
            let got = say(action, details);
            assert!(!got.contains("->"), "{got}");
            assert!(!got.split([' ', '(', ')', ',', ':']).any(is_uuid), "{got}");
            assert!(!got.contains('@'), "{got}");
        }
    }

    /// A strategy and an initiative have an owner, with the actions of a
    /// claim.
    #[test]
    fn the_owner_of_an_initiative_is_not_a_claim() {
        let say = |action: &str, details: String| say_of("initiative", action, &details);
        assert_eq!(say("claim", format!("claim:{ALICE}")), "became the owner");
        assert_eq!(
            say("hand_off", format!("hand_off:{ALICE}->{BOB}")),
            "made bob.lee the owner"
        );
        assert_eq!(
            say("hand_off", format!("hand_off:{GONE}->{BOB}")),
            "made bob.lee the owner in place of someone (11111111…)"
        );
        assert_eq!(
            say("release", format!("release:{ALICE} reason:release")),
            "ended the ownership"
        );
        assert_eq!(
            say("release", format!("release:{BOB} reason:clear")),
            "ended the ownership of bob.lee"
        );
    }

    /// Two people with the same name are not the same person.
    #[test]
    fn two_people_with_one_name_stay_apart() {
        let people = people(&[
            member("1", "sam@example.com", "sam@example.com"),
            member("2", "sam@example.org", "sam@example.org"),
            member("3", "r.lee@example.com", "Robin"),
            member("4", "robin@example.com", "Robin"),
            member("5", "jamie@example.com", "Jamie"),
        ]);
        assert_eq!(people["1"], "sam (example.com)");
        assert_eq!(people["2"], "sam (example.org)");
        assert_eq!(people["3"], "Robin (r.lee)");
        assert_eq!(people["4"], "Robin (robin)");
        assert_eq!(people["5"], "Jamie");
    }

    /// A form that the page does not know shows as it is, with no id.
    #[test]
    fn an_unknown_form_keeps_its_details_after_plain_words() {
        assert_eq!(
            say("update", &format!("colour:blue by:{BOB} for:{GONE}")),
            "made a change: colour:blue by:bob.lee for:11111111…"
        );
        assert_eq!(say("transition", "strange"), "moved: strange");
        assert_eq!(say("new_thing", ""), "new thing");
        assert_eq!(say("new_thing", "a:1"), "new thing: a:1");
        assert_eq!(say("transition", ""), "moved");
    }

    #[test]
    fn a_person_has_a_name_and_not_an_email() {
        let names = names();
        assert_eq!(names.person(ALICE), "Alice");
        assert_eq!(names.person(BOB), "bob.lee");
        assert_eq!(names.person("bob.lee@example.com"), "bob.lee");
        assert_eq!(names.person(KAIROS), "Kairos");
        assert_eq!(names.person(GONE), "someone (11111111…)");
        assert_eq!(name_not_email("Robin @ Web"), "Robin @ Web");
    }

    #[test]
    fn each_action_of_the_filter_has_words() {
        for action in super::super::ACTIONS {
            assert!(action_words(action).is_some(), "{action}");
        }
        assert_eq!(action_words("new_thing"), None);
    }
}
