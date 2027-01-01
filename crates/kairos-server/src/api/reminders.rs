//! Reminders (GitHub issue 455): the routes under `/api/reminders` and the
//! MCP tools call the same functions. The rules are in
//! [`kairos_db::reminders`].
//!
//! - A service account cannot set or change a reminder: a reminder names a
//!   person.
//! - A reminder is the work of a member (`member` in the scope of an agent
//!   key, on the board of the item), like a notice.
//! - Who can mark it done, snooze it or cancel it: the person who set it,
//!   and each person that it goes to.
//! - The rate limit is `KAIROS_NOTICE_LIMIT_PER_HOUR`, with a count of its
//!   own. Over the limit: 429 `REMINDER_RATE_LIMITED`.

use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, SecondsFormat, Utc};
use diesel::pg::PgConnection;
use kairos_client::types_notifications::{
    Reminder, ReminderList, SetReminderRequest, SnoozeReminderRequest,
};
use kairos_core::notifications::NOTICE_TEXT_MAX;
use kairos_db::notices::{Sender, Target};
use kairos_db::reminders::{self, NewReminder, SetError};
use uuid::Uuid;

use crate::app::AppState;
use crate::body::ApiJson;
use crate::error::ApiError;
use crate::input::ApiQuery;
use crate::middleware::auth::AuthContext;
use crate::middleware::tenant::TenantContext;

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/reminders", get(list_reminders).post(set_reminder))
        .route("/api/reminders/{id}/done", post(complete_reminder))
        .route("/api/reminders/{id}/snooze", post(snooze_reminder))
        .route("/api/reminders/{id}/cancel", post(cancel_reminder))
}

/// A change of an open reminder.
pub(crate) enum Change<'a> {
    Done,
    Cancel,
    Snooze(&'a str),
}

/// The state of a reminder at `now`.
pub(crate) fn state_of(r: &reminders::Reminder, now: DateTime<Utc>) -> &'static str {
    match r.closed_as.as_deref() {
        Some("done") => "done",
        Some(_) => "cancelled",
        None if r.due_at <= now => "due",
        None => "scheduled",
    }
}

pub(crate) fn time_text(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn view(r: reminders::Reminder) -> Reminder {
    Reminder {
        state: state_of(&r, Utc::now()).to_string(),
        id: r.id.to_string(),
        short_code: r.short_code,
        text: r.text,
        at: time_text(r.due_at),
        to: r.to_name,
        created_by: r.created_by.to_string(),
    }
}

/// A time in the future, from RFC 3339 with a time zone.
fn future_time(value: &str) -> Result<DateTime<Utc>, ApiError> {
    let refused = |message: String| {
        ApiError::validation(message).with_details(serde_json::json!({ "field": "at" }))
    };
    let at = DateTime::parse_from_rfc3339(value.trim())
        .map_err(|_| {
            refused(format!(
                "{value:?} is not a time. Send RFC 3339 with a time zone, for example \
                 2027-01-05T17:30:00Z or 2027-01-05T09:30:00-08:00."
            ))
        })?
        .with_timezone(&Utc);
    if at <= Utc::now() {
        return Err(refused(format!(
            "The time {} is not in the future. Send a later time. To tell a person now, \
             send a notice.",
            time_text(at)
        )));
    }
    Ok(at)
}

fn require_person(conn: &mut PgConnection, user: Uuid) -> Result<(), ApiError> {
    if kairos_db::task_claims::is_person(conn, user).map_err(ApiError::internal)? {
        return Ok(());
    }
    Err(ApiError::forbidden(
        "A service account cannot set or change a reminder. A reminder comes from a person, \
         or from an agent key of a person.",
    ))
}

/// The id and the code of the live item of `code`.
fn live_item(conn: &mut PgConnection, code: &str) -> Result<(Uuid, String), ApiError> {
    let code = crate::references::short_code(code);
    match crate::api::resolve_short_code(conn, &code, crate::api::Liveness::LiveOnly)? {
        Some((id, _)) => Ok((id, code)),
        None => {
            crate::api::follow_retired(conn, &code, crate::api::Liveness::LiveOnly)?;
            Err(ApiError::not_found(format!(
                "No live item has the short code {code:?}. Send the code of a live item."
            ))
            .with_details(serde_json::json!({ "field": "short_code" })))
        }
    }
}

/// KAIROS-A-0063 rules 6 and 7: `member` in the scope of the key.
fn require_member_scope(conn: &mut PgConnection, item: Uuid) -> Result<(), ApiError> {
    let board =
        kairos_db::abac::resolve_authorization_board(conn, item).map_err(ApiError::internal)?;
    match ApiError::outside_key_scope(kairos_core::abac::MEMBER, board) {
        Some(refusal) => Err(refusal),
        None => Ok(()),
    }
}

/// Set a reminder for the caller. `limit` is the most reminders of the
/// sender in one hour; 0 is no limit.
pub(crate) fn set_for(
    conn: &mut PgConnection,
    slug: &str,
    user: Uuid,
    agent_key: Option<Uuid>,
    limit: u32,
    input: SetReminderRequest,
) -> Result<reminders::Reminder, ApiError> {
    require_person(conn, user)?;
    let text = input.text.trim();
    let length = text.chars().count();
    if length == 0 || length > NOTICE_TEXT_MAX {
        return Err(ApiError::validation(format!(
            "The text of the reminder has {length} characters. Send 1 to {NOTICE_TEXT_MAX}."
        ))
        .with_details(serde_json::json!({ "field": "text", "limit": NOTICE_TEXT_MAX })));
    }
    let due_at = future_time(&input.at)?;
    let target = match (input.to.as_deref(), input.team.as_deref()) {
        (Some(_), Some(_)) => {
            return Err(
                ApiError::validation("Send `to` (a person) or `team` (a team), not both.")
                    .with_details(serde_json::json!({ "field": "to", "fields": ["to", "team"] })),
            );
        }
        (None, None) => None,
        (Some(to), None) => Some(Target::Person(
            crate::api::notices::resolve_recipient(conn, slug, to, user)?.0,
        )),
        (None, Some(team)) => Some(Target::Team(crate::api::org::teams::team_by_ref(
            conn, team,
        )?)),
    };
    let (item_id, code) = live_item(conn, &input.short_code)?;
    require_member_scope(conn, item_id)?;
    let reader = crate::api::notifications::reader_for(conn, user, agent_key)?;
    let sender = Sender {
        user,
        key: reader.from_key(),
    };
    let new = NewReminder {
        item_id,
        target,
        text,
        due_at,
    };
    reminders::set(conn, &sender, &new, limit, Utc::now()).map_err(|e| match e {
        SetError::RateLimited { limit, retry_after } => ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "REMINDER_RATE_LIMITED",
            format!(
                "You set {limit} reminders in the last hour. That is the limit for each agent \
                 key (a person with no key counts as one). Kairos set nothing. Set the reminder \
                 again after {retry_after} seconds."
            ),
        )
        .with_details(serde_json::json!({ "limit": limit, "retry_after_secs": retry_after })),
        SetError::ItemDone => ApiError::validation(format!(
            "{code} is done. A done item has no reminders. Set the reminder on a live task \
             that does the check."
        ))
        .with_details(serde_json::json!({ "field": "short_code" })),
        SetError::Database(e) => ApiError::internal(e),
    })
}

/// The open reminders of an item, or with no code, of the caller.
pub(crate) fn list_for(
    conn: &mut PgConnection,
    user: Uuid,
    short_code: Option<&str>,
) -> Result<Vec<reminders::Reminder>, ApiError> {
    match short_code {
        Some(code) => {
            let (item_id, _) = live_item(conn, code)?;
            reminders::open_for_item(conn, item_id)
        }
        None => reminders::open_for_person(conn, user),
    }
    .map_err(ApiError::internal)
}

/// Mark done, snooze or cancel an open reminder.
pub(crate) fn change_for(
    conn: &mut PgConnection,
    user: Uuid,
    id: &str,
    change: Change<'_>,
) -> Result<reminders::Reminder, ApiError> {
    require_person(conn, user)?;
    let unknown = || {
        ApiError::not_found(format!(
            "No reminder has the id {id:?}. list_reminders and GET /api/reminders give the ids."
        ))
        .with_details(serde_json::json!({ "field": "id" }))
    };
    let uuid = Uuid::parse_str(id.trim()).map_err(|_| unknown())?;
    let reminder = reminders::get(conn, uuid)
        .map_err(ApiError::internal)?
        .ok_or_else(unknown)?;
    require_member_scope(conn, reminder.item_id)?;
    let recipients = reminders::recipients(conn, &reminder).map_err(ApiError::internal)?;
    if reminder.created_by != user && !recipients.contains(&user) {
        return Err(ApiError::forbidden(
            "This reminder is not yours. The person who set it, and each person that it goes \
             to, can change it.",
        ));
    }
    let changed = match change {
        Change::Done => reminders::complete(conn, uuid, user),
        Change::Cancel => reminders::cancel(conn, uuid, user),
        Change::Snooze(at) => {
            let at = future_time(at)?;
            reminders::snooze(conn, uuid, at)
        }
    }
    .map_err(ApiError::internal)?
    .ok_or_else(|| {
        ApiError::conflict(format!(
            "A person closed the reminder {uuid} before this call. Kairos changed nothing."
        ))
    })?;
    // The open pages of the recipients read their work again.
    reminders::tell_changed(conn, &changed, &recipients, user).map_err(ApiError::internal)?;
    Ok(changed)
}

/// Set a reminder on an item (GitHub issue 455). At the time, each recipient
/// gets a notification of the kind `reminder`.
#[utoipa::path(
    post,
    path = "/api/reminders",
    tag = "me",
    request_body = SetReminderRequest,
    responses(
        (status = 201, description = "The reminder", body = Reminder),
        (status = 403, description = "The caller is a service account, or the agent key has no `member` in its scope", body = kairos_client::types::ErrorEnvelope),
        (status = 404, description = "The team or the item is not found", body = kairos_client::types::ErrorEnvelope),
        (status = 422, description = "A bad time or text, `to` and `team` both, an unknown person, or a done item", body = kairos_client::types::ErrorEnvelope),
        (status = 429, description = "REMINDER_RATE_LIMITED", body = kairos_client::types::ErrorEnvelope),
    ),
)]
pub(crate) async fn set_reminder(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    ApiJson(body): ApiJson<SetReminderRequest>,
) -> Result<(StatusCode, Json<Reminder>), ApiError> {
    let (user, key) = (auth.user_id, auth.agent_key);
    let limit = state.config.notice_limit_per_hour;
    let slug = tenant.slug.clone();
    let reminder = state
        .blocking
        .run(&tenant.slug, move |conn| {
            set_for(conn, &slug, user, key, limit, body)
        })
        .await?;
    Ok((StatusCode::CREATED, Json(view(reminder))))
}

/// Query parameters of [`list_reminders`].
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ListQuery {
    /// The code of an item. Not sent: the reminders of the caller.
    pub short_code: Option<String>,
}

/// The open reminders of an item. With no item, the open reminders of the
/// caller.
#[utoipa::path(
    get,
    path = "/api/reminders",
    tag = "me",
    params(("short_code" = Option<String>, Query, description = "The code of an item. Not sent: the reminders of the caller")),
    responses(
        (status = 200, description = "The open reminders, the first due first", body = ReminderList),
        (status = 404, description = "The item is not found", body = kairos_client::types::ErrorEnvelope),
    ),
)]
pub(crate) async fn list_reminders(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    ApiQuery(query): ApiQuery<ListQuery>,
) -> Result<Json<ReminderList>, ApiError> {
    let user = auth.user_id;
    let found = state
        .blocking
        .run(&tenant.slug, move |conn| {
            list_for(conn, user, query.short_code.as_deref())
        })
        .await?;
    Ok(Json(ReminderList {
        reminders: found.into_iter().map(view).collect(),
    }))
}

/// Mark a reminder done.
#[utoipa::path(
    post,
    path = "/api/reminders/{id}/done",
    tag = "me",
    params(("id" = String, Path, description = "The id of the reminder")),
    responses(
        (status = 200, description = "The reminder", body = Reminder),
        (status = 403, description = "The reminder is not the caller's", body = kairos_client::types::ErrorEnvelope),
        (status = 404, description = "No such reminder", body = kairos_client::types::ErrorEnvelope),
        (status = 409, description = "It is closed already", body = kairos_client::types::ErrorEnvelope),
    ),
)]
pub(crate) async fn complete_reminder(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(id): Path<String>,
) -> Result<Json<Reminder>, ApiError> {
    let user = auth.user_id;
    let reminder = state
        .blocking
        .run(&tenant.slug, move |conn| {
            change_for(conn, user, &id, Change::Done)
        })
        .await?;
    Ok(Json(view(reminder)))
}

/// Move a reminder to a new time. It fires again at that time.
#[utoipa::path(
    post,
    path = "/api/reminders/{id}/snooze",
    tag = "me",
    params(("id" = String, Path, description = "The id of the reminder")),
    request_body = SnoozeReminderRequest,
    responses(
        (status = 200, description = "The reminder", body = Reminder),
        (status = 403, description = "The reminder is not the caller's", body = kairos_client::types::ErrorEnvelope),
        (status = 404, description = "No such reminder", body = kairos_client::types::ErrorEnvelope),
        (status = 409, description = "It is closed already", body = kairos_client::types::ErrorEnvelope),
        (status = 422, description = "A bad time", body = kairos_client::types::ErrorEnvelope),
    ),
)]
pub(crate) async fn snooze_reminder(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<SnoozeReminderRequest>,
) -> Result<Json<Reminder>, ApiError> {
    let user = auth.user_id;
    let reminder = state
        .blocking
        .run(&tenant.slug, move |conn| {
            change_for(conn, user, &id, Change::Snooze(&body.at))
        })
        .await?;
    Ok(Json(view(reminder)))
}

/// Cancel a reminder.
#[utoipa::path(
    post,
    path = "/api/reminders/{id}/cancel",
    tag = "me",
    params(("id" = String, Path, description = "The id of the reminder")),
    responses(
        (status = 200, description = "The reminder", body = Reminder),
        (status = 403, description = "The reminder is not the caller's", body = kairos_client::types::ErrorEnvelope),
        (status = 404, description = "No such reminder", body = kairos_client::types::ErrorEnvelope),
        (status = 409, description = "It is closed already", body = kairos_client::types::ErrorEnvelope),
    ),
)]
pub(crate) async fn cancel_reminder(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(id): Path<String>,
) -> Result<Json<Reminder>, ApiError> {
    let user = auth.user_id;
    let reminder = state
        .blocking
        .run(&tenant.slug, move |conn| {
            change_for(conn, user, &id, Change::Cancel)
        })
        .await?;
    Ok(Json(view(reminder)))
}
