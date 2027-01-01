//! Wire types of the notifications of a person (KAIROS-T-0381,
//! COLLIERY-I-0614): the settings that turn a kind off, the list, and the
//! mark as read (KAIROS-T-0382).

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// `GET` and `PUT /api/me/notification-settings` response: each kind, and
/// whether it is on. A kind that is off makes no notification for the
/// person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct NotificationSettings {
    /// A person handed off the claim of a task to you.
    pub hand_off: bool,
    /// A blocker of an item that you have the claim on (or own) is done,
    /// archived or purged, or its `blocks` link is removed.
    pub blocker_cleared: bool,
    /// A blocker of an item that you have the claim on (or own, or made)
    /// left a done column, so it blocks again (KAIROS-T-0568).
    pub blocked_again: bool,
    /// A person cancelled a task that you created.
    pub cancelled: bool,
    /// A person cancelled a task that blocks an item that you have the
    /// claim on, own or made. The cancelled task still blocks
    /// (KAIROS-T-0567).
    pub blocker_cancelled: bool,
    /// A person wrote `@your_user_name` in a note or in the content of an
    /// item.
    pub mention: bool,
    /// A bug with the priority P0 (critical) is on the board of your team.
    pub p0_bug: bool,
    /// A webhook target that you own was turned off after failed
    /// deliveries (KAIROS-T-0384).
    pub delivery_failing: bool,
    /// An organization admin revoked an agent key of yours
    /// (KAIROS-T-0388).
    pub agent_key_revoked: bool,
    /// A person left the organization, so their claim on a task of the
    /// board of your team ended. The task is free (KAIROS-T-0531).
    pub claim_dropped: bool,
    /// A claim had no write and no state change for some days: your claim,
    /// or a claim on a task of an initiative that you own (KAIROS-T-0531).
    pub claim_stale: bool,
    /// An agent key of yours, or a key of a service account of your
    /// organization (you are an admin), expires within 7 days
    /// (KAIROS-T-0540).
    pub key_expiring: bool,
    /// A person confirmed or rejected an edge proposal that you made
    /// (KAIROS-T-0558).
    pub proposal_decided: bool,
    /// An item that you watch, or a child of an item that you watch with
    /// its children, moved, was edited, got a note, or is done
    /// (KAIROS-T-0736).
    pub watch: bool,
    /// A person, or an agent key of a person, sent you a notice: to you,
    /// or to a team of yours (KAIROS-T-0737).
    pub notice: bool,
    /// A person moved an initiative back, and its tasks went back to
    /// Backlog (KAIROS-T-0775). The default is for the client only: a
    /// response of an older server has no `moved_back`.
    #[serde(default = "on")]
    pub moved_back: bool,
    #[serde(default = "on")]
    pub reminder: bool,
    /// The agent keys that you muted: a notice from one of them, or from a
    /// key that replaced one of them, makes no notification for you
    /// (KAIROS-T-0737).
    pub muted_keys: Vec<MutedKey>,
}

/// An agent key that the caller muted (KAIROS-T-0737).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MutedKey {
    /// The id of the key (UUID).
    pub id: String,
    /// The name of the key.
    pub name: String,
    /// The display prefix of the key.
    pub prefix: String,
    /// The person of the key (UUID).
    pub owner_id: String,
    /// The name of the person of the key.
    pub owner_name: String,
}

/// `PUT /api/me/notification-settings` body: the kinds to turn on (`true`)
/// or off (`false`). A kind that is not in the body does not change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateNotificationSettingsRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hand_off: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocker_cleared: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_again: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancelled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocker_cancelled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mention: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p0_bug: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_failing: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_key_revoked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim_dropped: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim_stale: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_expiring: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal_decided: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch: Option<bool>,
    pub notice: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_back: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reminder: Option<bool>,
    /// Agent keys to mute (ids). A notice from a muted key makes no
    /// notification for you (KAIROS-T-0737).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mute_keys: Option<Vec<String>>,
    /// Agent keys to unmute (ids).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unmute_keys: Option<Vec<String>>,
}

/// One notification of the caller (KAIROS-T-0382).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Notification {
    /// The id (UUID). `POST /api/me/notifications/read` takes it.
    pub id: String,
    /// `hand_off|blocker_cleared|blocked_again|cancelled|blocker_cancelled|mention|p0_bug|delivery_failing|agent_key_revoked|claim_dropped|claim_stale|key_expiring|proposal_decided|watch|notice|moved_back|reminder`.
    pub kind: String,
    /// The code of the item now; `null` when the item is gone.
    pub short_code: Option<String>,
    /// `strategy|initiative|task|document|adr`; `null` when the item is
    /// gone.
    pub entity_type: Option<String>,
    /// The title of the item now; `null` when the item is gone.
    pub title: Option<String>,
    /// What happened, in one sentence or two.
    pub text: String,
    /// The person or the service account that made the change (UUID).
    pub actor_id: Option<String>,
    /// When Kairos made the notification (RFC 3339).
    pub created_at: String,
    /// When the person read it (RFC 3339); `null` while unread.
    pub read_at: Option<String>,
    /// The agent key that made it (UUID): a notice from an agent
    /// (KAIROS-T-0737). `null`: a person, or Kairos.
    #[serde(default)]
    pub agent_key_id: Option<String>,
    /// The name of that agent key.
    #[serde(default)]
    pub agent_key_name: Option<String>,
}

/// `GET /api/me/notifications` response: each unread notification (newest
/// first, 100 at most), then the 20 newest read ones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct NotificationList {
    /// The count of all the unread notifications of the caller.
    pub unread: i64,
    pub items: Vec<Notification>,
}

/// `POST /api/me/notifications/read` body: `ids`, or `all: true` with
/// `up_to`. Not both.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MarkNotificationsReadRequest {
    /// The ids of notifications of the caller.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ids: Option<Vec<String>>,
    /// `true`: each unread notification of the caller up to `up_to`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all: Option<bool>,
    /// With `all: true`, required: the id of the newest notification that
    /// the caller read. Kairos marks it and each older unread one, and no
    /// newer one (KAIROS-T-0550).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub up_to: Option<String>,
}

/// `POST /api/me/notifications/read` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MarkNotificationsReadResponse {
    /// The ids that changed from unread to read.
    pub marked: Vec<String>,
    /// The count of the unread notifications after the change.
    pub unread: i64,
}

/// The watch of the caller on one item (KAIROS-T-0736): `GET`, `PUT` and
/// `DELETE /api/items/{short_code}/watch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct WatchState {
    /// The code of the item.
    pub short_code: String,
    /// `true` when the caller watches the item.
    pub watching: bool,
    /// `true` when the watch includes the children of the item (its
    /// `parent` edges, one level). `false` when the caller does not watch.
    pub with_children: bool,
}

/// `PUT /api/items/{short_code}/watch` body. A second `PUT` changes
/// `with_children` of the watch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WatchRequest {
    /// `true`: a change of a child of the item tells you too. Default
    /// `false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub with_children: Option<bool>,
}

/// One watch of the caller, in `GET /api/me/watches`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct WatchedItem {
    /// The code of the item now.
    pub short_code: String,
    /// `strategy|initiative|task|document|adr`.
    pub entity_type: String,
    /// The title of the item now.
    pub title: String,
    /// `true` when the item is archived.
    pub archived: bool,
    /// `true` when the watch includes the children of the item.
    pub with_children: bool,
    /// When the caller started the watch (RFC 3339).
    pub created_at: String,
    /// The name of the board of the item (KAIROS-T-0763). A document has no
    /// board.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board: Option<String>,
    /// For a document: the name of its owner team, or `Organization`
    /// (KAIROS-A-0094).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// The name of the column of the item. A document has no column.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<String>,
    /// The person who claims the task: the display name, else the email.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim: Option<String>,
    /// The last change of the item (RFC 3339).
    #[serde(default)]
    pub updated_at: String,
    /// The state of the item: `todo`, `active`, `blocked` or `done` (the
    /// column of the Watching lane of the "for me" page). Active and
    /// Blocked follow the rule of `GET /api/me/work`; done is a done
    /// column; a document is `todo`.
    #[serde(default)]
    pub state: String,
}

/// `GET /api/me/watches` response: each watch of the caller, by code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct WatchList {
    pub items: Vec<WatchedItem>,
}

/// One watcher of an item (KAIROS-T-0762), in `GET
/// /api/items/{short_code}/watchers`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ItemWatcher {
    /// The watcher (UUID).
    pub user_id: String,
    pub user_name: String,
    pub display_name: String,
    /// Who added the watch (UUID): the watcher for a self-watch.
    pub added_by: String,
    /// The display name, else the user name, of who added the watch.
    pub added_by_name: Option<String>,
    /// `true` when the watch includes the children of the item.
    pub with_children: bool,
    /// When the watch started (RFC 3339).
    pub created_at: String,
    /// `true` when the caller can remove this watch: the caller is the
    /// watcher, or added the watch.
    pub can_remove: bool,
}

/// `GET`, `PUT` and `DELETE /api/items/{short_code}/watchers...` response
/// (KAIROS-T-0762): each person who watches the item, oldest watch first.
/// A person who watches a parent with its children is not in the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ItemWatchers {
    /// The code of the item.
    pub short_code: String,
    pub watchers: Vec<ItemWatcher>,
}

/// `POST /api/notices` body (KAIROS-T-0737): a notice to a person (`to`) or
/// to each member of a team (`team`). Send one of the two.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SendNoticeRequest {
    /// A person of the organization: `me`, a UUID, an email or a user
    /// name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// A live team: its slug or its UUID. Each member gets the notice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    /// The text: 1 to 2000 characters.
    pub text: String,
    /// The short code of a live item to link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_code: Option<String>,
}

/// `POST /api/notices` response (KAIROS-T-0737).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SendNoticeResponse {
    /// The id of the notice (UUID).
    pub id: String,
    /// The persons who got a notification (UUIDs). A person who turned
    /// the kind `notice` off, or muted the key, is not in it.
    pub told: Vec<String>,
    /// The notices that the sender can still send in this hour; `null`
    /// when the deployment has no limit.
    pub remaining: Option<i64>,
}

/// The default of a kind that an older server does not send: on.
fn on() -> bool {
    true
}

/// `POST /api/reminders` body (GitHub issue 455): a reminder on an item,
/// for a person (`to`) or a team (`team`), at a set time. With neither, it
/// goes to the holder of the claim, else the creator of the item.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SetReminderRequest {
    /// The short code of a live item that is not done.
    pub short_code: String,
    /// The time: RFC 3339 with a time zone, in the future
    /// (`2027-01-05T17:30:00Z`, `2027-01-05T09:30:00-08:00`).
    pub at: String,
    /// What to check: 1 to 2000 characters.
    pub text: String,
    /// A person of the organization: `me`, a UUID, an email or a user name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// A live team: its slug or its UUID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
}

/// `POST /api/reminders/{id}/snooze` body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SnoozeReminderRequest {
    /// The new time: RFC 3339 with a time zone, in the future.
    pub at: String,
}

/// A reminder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Reminder {
    /// The id (UUID).
    pub id: String,
    /// The code of the item.
    pub short_code: Option<String>,
    pub text: String,
    /// The time (RFC 3339, UTC).
    pub at: String,
    /// The person (name) or the team (slug). `null`: the holder of the
    /// claim, else the creator of the item.
    pub to: Option<String>,
    /// `scheduled`, `due`, `done` or `cancelled`.
    pub state: String,
    /// The person who set it (UUID).
    pub created_by: String,
}

/// `GET /api/reminders` response: the open reminders, the first due first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ReminderList {
    pub reminders: Vec<Reminder>,
}
