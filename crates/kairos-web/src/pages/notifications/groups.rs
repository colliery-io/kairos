//! What the list of notifications shows (KAIROS-T-0860, KAIROS-D-0024): the
//! groups by kind, the short reason of a row, and the rule of "Release" on a
//! stale claim. Pure, host-tested.

use super::Notification;
use crate::pages::boards::epoch_ms;

/// The notifications of one kind, all unread or all read.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct KindGroup {
    pub kind: String,
    pub unread: bool,
    pub items: Vec<Notification>,
}

impl KindGroup {
    /// The name of the group for the list of the open groups. It stays the
    /// same when the list is read again.
    pub fn key(&self) -> String {
        let state = if self.unread { "unread" } else { "read" };
        format!("{state}:{}", self.kind)
    }
}

/// The groups: the unread kinds first, then the read ones. A kind is at the
/// place of its newest notification, and a group keeps the order of the list.
pub(super) fn groups(items: &[Notification]) -> Vec<KindGroup> {
    let mut out: Vec<KindGroup> = Vec::new();
    for unread in [true, false] {
        for n in items.iter().filter(|n| n.read_at.is_none() == unread) {
            match out
                .iter_mut()
                .find(|group| group.unread == unread && group.kind == n.kind)
            {
                Some(group) => group.items.push(n.clone()),
                None => out.push(KindGroup {
                    kind: n.kind.clone(),
                    unread,
                    items: vec![n.clone()],
                }),
            }
        }
    }
    out
}

/// The line of a kind that repeats.
pub(super) fn group_text(kind: &str, count: usize) -> String {
    let what = match kind {
        "hand_off" => "hand-offs to you",
        "blocker_cleared" => "items with a blocker that cleared",
        "blocked_again" => "items that are blocked again",
        "cancelled" => "of your tasks are cancelled",
        "blocker_cancelled" => "items with a cancelled blocker",
        "mention" => "mentions of you",
        "p0_bug" => "critical bugs on the boards of your teams",
        "delivery_failing" => "webhook targets are off",
        "agent_key_revoked" => "agent keys are revoked",
        "claim_dropped" => "tasks lost their claim",
        "claim_stale" => "claims with no recent change",
        "key_expiring" => "keys expire soon",
        "proposal_decided" => "of your proposals are decided",
        "watch" => "changes to items that you watch",
        "notice" => "notices",
        "moved_back" => "initiatives moved back",
        _ => "notifications",
    };
    format!("{count} {what}")
}

/// The text under the title of the item. The server writes the title in the
/// text too; the row has it already. A stale claim has its action as a
/// button, so its text is the first sentence only.
pub(super) fn reason(n: &Notification) -> String {
    let mut text = n.text.clone();
    if let Some(title) = n.title.as_deref().filter(|title| !title.is_empty()) {
        text = text.replacen(&format!(": {title}"), "", 1);
    }
    if n.kind == "claim_stale"
        && let Some((first, _)) = text.split_once(". ")
    {
        text = first.to_string();
    }
    if !text.ends_with(['.', '!', '?']) {
        text.push('.');
    }
    text
}

/// The task whose claim "Release" ends: a stale claim that is unread, on a
/// task that is still there.
pub(super) fn releasable(n: &Notification) -> Option<String> {
    (n.kind == "claim_stale" && n.read_at.is_none())
        .then(|| n.short_code.clone())
        .flatten()
}

/// What "Release" does with the task as it is now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReleaseStep {
    /// The claim is the stale one: end it.
    Release,
    /// The task has no claim: the notification is out of date.
    Ended,
    /// The claim is new, or the task changed after the notification.
    Changed,
}

/// The rule of the server (`kairos_db::task_claims`): the last write of a
/// claim is the latest of the claim, the task and its state. A notification
/// can be days old, so a write after it means that the claim is not stale,
/// or is not the same claim. A time that does not parse is a change.
pub(super) fn release_step(
    claimed_at: Option<&str>,
    task_updated_at: &str,
    state_updated_at: Option<&str>,
    notified_at: &str,
) -> ReleaseStep {
    let Some(claimed_at) = claimed_at else {
        return ReleaseStep::Ended;
    };
    let Some(notified) = epoch_ms(notified_at) else {
        return ReleaseStep::Changed;
    };
    let before = |at: &str| epoch_ms(at).is_some_and(|at| at <= notified);
    if before(claimed_at) && before(task_updated_at) && state_updated_at.is_none_or(before) {
        ReleaseStep::Release
    } else {
        ReleaseStep::Changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(id: &str, kind: &str, read: bool) -> Notification {
        Notification {
            id: id.into(),
            kind: kind.into(),
            short_code: Some("WEB-T-0001".into()),
            title: Some("Add the export".into()),
            text: "Robin gave you the claim on WEB-T-0001: Add the export".into(),
            created_at: "2026-12-20T09:00:00Z".into(),
            read_at: read.then(|| "2026-12-20T10:00:00Z".into()),
            agent_key_id: None,
            agent_key_name: None,
        }
    }

    #[test]
    fn a_kind_is_one_group_and_the_unread_ones_come_first() {
        let items = vec![
            note("a", "claim_stale", false),
            note("b", "mention", false),
            note("c", "claim_stale", false),
            note("d", "mention", true),
        ];
        let got: Vec<(String, Vec<String>)> = groups(&items)
            .into_iter()
            .map(|g| (g.key(), g.items.into_iter().map(|n| n.id).collect()))
            .collect();
        assert_eq!(
            got,
            vec![
                ("unread:claim_stale".into(), vec!["a".into(), "c".into()]),
                ("unread:mention".into(), vec!["b".into()]),
                ("read:mention".into(), vec!["d".into()]),
            ]
        );
        assert!(groups(&[]).is_empty());
    }

    #[test]
    fn each_kind_has_a_group_line() {
        for kind in super::super::KINDS {
            assert_ne!(group_text(kind, 3), "3 notifications", "{kind}");
        }
        assert_eq!(
            group_text("claim_stale", 14),
            "14 claims with no recent change"
        );
        assert_eq!(group_text("other", 2), "2 notifications");
    }

    #[test]
    fn the_reason_leaves_out_the_title() {
        let mut n = note("a", "hand_off", false);
        assert_eq!(reason(&n), "Robin gave you the claim on WEB-T-0001.");
        // The reason of a cancel stays.
        n.kind = "cancelled".into();
        n.text = "Robin cancelled WEB-T-0001, which you created: Add the export. \
                  The reason: not needed"
            .into();
        assert_eq!(
            reason(&n),
            "Robin cancelled WEB-T-0001, which you created. The reason: not needed."
        );
        // The title changed after the notification: the text stays whole.
        n.title = Some("A new title".into());
        assert!(reason(&n).contains("Add the export"));
    }

    #[test]
    fn the_reason_of_a_stale_claim_is_one_sentence() {
        let mut n = note("a", "claim_stale", false);
        n.text = "Your claim on WEB-T-0001 has no write and no state change for 14 days: \
                  Add the export. Write a note or the state, or release the task."
            .into();
        assert_eq!(
            reason(&n),
            "Your claim on WEB-T-0001 has no write and no state change for 14 days."
        );
    }

    #[test]
    fn only_an_unread_stale_claim_on_a_live_task_has_release() {
        assert_eq!(
            releasable(&note("a", "claim_stale", false)).as_deref(),
            Some("WEB-T-0001")
        );
        assert_eq!(releasable(&note("a", "claim_stale", true)), None);
        assert_eq!(releasable(&note("a", "hand_off", false)), None);
        let mut gone = note("a", "claim_stale", false);
        gone.short_code = None;
        assert_eq!(releasable(&gone), None);
    }

    #[test]
    fn release_ends_only_the_claim_of_the_notification() {
        let told = "2026-12-20T09:00:00Z";
        let old = "2026-12-01T09:00:00.123456+00:00";
        let new = "2026-12-21T09:00:00+00:00";
        assert_eq!(
            release_step(Some(old), old, Some(old), told),
            ReleaseStep::Release
        );
        assert_eq!(
            release_step(Some(old), old, None, told),
            ReleaseStep::Release
        );
        assert_eq!(release_step(None, old, None, told), ReleaseStep::Ended);
        // A new claim, an edit of the task, or a new state after it.
        for (claim, task, state) in [
            (new, old, None),
            (old, new, None),
            (old, old, Some(new)),
            ("", old, None),
        ] {
            assert_eq!(
                release_step(Some(claim), task, state, told),
                ReleaseStep::Changed
            );
        }
        assert_eq!(
            release_step(Some(old), old, None, "yesterday"),
            ReleaseStep::Changed
        );
    }
}
