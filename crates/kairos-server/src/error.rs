//! The API error type and its KAIROS-S-0005 JSON envelope
//! (`{"error": {"code", "message", "details"}}`), produced by every
//! middleware layer and handler in this crate (KAIROS-T-0017).

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

/// An API-surface error: an HTTP status plus the S-0005 envelope fields.
///
/// Constructors exist for the codes this crate emits today; new codes are
/// added as new constructors (the code vocabulary is part of the API
/// contract, so it stays centralized here).
#[derive(Debug, Clone)]
pub struct ApiError {
    /// HTTP status the envelope ships with.
    pub status: StatusCode,
    /// Stable machine-readable code (e.g. `UNAUTHORIZED`).
    pub code: &'static str,
    /// Human-readable message.
    pub message: String,
    /// Structured extras; `{}` when there is nothing structured to add.
    pub details: Value,
}

impl ApiError {
    /// Build an error with empty `details`.
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            details: json!({}),
        }
    }

    /// Attach structured details.
    #[must_use]
    pub fn with_details(mut self, details: Value) -> Self {
        self.details = details;
        self
    }

    /// 401 `UNAUTHORIZED` — missing/invalid bearer token (KAIROS-A-0010).
    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "UNAUTHORIZED", message)
    }

    /// 429 `TOO_MANY_REQUESTS` — the auth throttle is holding this caller off
    /// (KAIROS-T-0202).
    ///
    /// The message is deliberately uniform. It says nothing about which subject
    /// tripped the limit, and nothing about the account: a throttled attempt
    /// against an account that does not exist must read exactly like one against
    /// an account that does, or the 429 becomes an account-enumeration oracle.
    ///
    /// `Retry-After` is attached by the caller, not here — see
    /// [`crate::rate_limit::locked_out_response`].
    pub fn too_many_requests(retry_after_secs: u64) -> Self {
        Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "TOO_MANY_REQUESTS",
            "The number of incorrect logins is too large. Wait, and then try again.",
        )
        .with_details(json!({ "retry_after_secs": retry_after_secs }))
    }

    /// 429 `KEY_LOCKED_OUT` — one API key failed too often (KAIROS-T-0539).
    /// The other keys from the same address still work. The text is the same
    /// for each key, so it says nothing about the key or its organization.
    pub fn key_locked_out(retry_after_secs: u64) -> Self {
        Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "KEY_LOCKED_OUT",
            "This API key failed too many times. The server refuses this key for a short \
             time. Other keys continue to work. Wait, and then try again. If the key \
             expired or someone revoked it, use a new key.",
        )
        .with_details(json!({ "retry_after_secs": retry_after_secs, "limit": "key" }))
    }

    /// 429 `ADDRESS_LOCKED_OUT` — too many API keys failed from one address
    /// (KAIROS-T-0539): the second, higher limit. The server refuses each key
    /// from the address that it does not have in its auth cache.
    pub fn address_locked_out(retry_after_secs: u64) -> Self {
        Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "ADDRESS_LOCKED_OUT",
            "Too many API keys from this address failed. The server refuses the keys from \
             this address for a short time. Wait, and then try again.",
        )
        .with_details(json!({ "retry_after_secs": retry_after_secs, "limit": "address" }))
    }

    /// 403 `MEMBERSHIP_REQUIRED` — authenticated but not a member of the
    /// resolved organization; per KAIROS-A-0010 the message tells the user
    /// to request access from an org admin.
    pub fn membership_required(slug: &str) -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "MEMBERSHIP_REQUIRED",
            format!(
                "You are not a member of the organization {slug:?}. Ask an organization admin \
                 for access."
            ),
        )
        .with_details(json!({ "organization": slug }))
    }

    /// 403 `FORBIDDEN` — authenticated and a member, but not allowed.
    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "FORBIDDEN", message)
    }

    /// 404 `TENANT_NOT_FOUND` — no organization for the resolved slug (or
    /// no slug was resolvable from the request at all).
    pub fn tenant_not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "TENANT_NOT_FOUND", message)
    }

    /// 503 `TENANT_NOT_READY` — the schema of the organization did not
    /// migrate at startup (KAIROS-T-0330); the other organizations serve.
    pub fn tenant_not_ready(message: impl Into<String>) -> Self {
        Self::new(StatusCode::SERVICE_UNAVAILABLE, "TENANT_NOT_READY", message)
    }

    /// 404 `NOT_FOUND` — generic missing resource.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "NOT_FOUND", message)
    }

    /// 409 `CONFLICT` — KAIROS-A-0004 optimistic-concurrency rejection.
    /// Callers attach the current entity state as `details.current` (S-0005
    /// "Conflict: 409 with current entity state").
    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, "CONFLICT", message)
    }

    /// 422 with a caller-chosen code — the semantic-rejection family
    /// (`VALIDATION`, `INVALID_TRANSITION`, `ITEM_NOT_ON_BOARD`, ...).
    pub fn unprocessable(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, code, message)
    }

    /// 422 `VALIDATION` — a body/reference the request names is malformed
    /// or does not exist (bad UUID string, unknown board/template/parent,
    /// missing required field, unknown enum value).
    pub fn validation(message: impl Into<String>) -> Self {
        Self::unprocessable("VALIDATION", message)
    }

    /// 403 `FORBIDDEN` naming the missing KAIROS-A-0006 capability in
    /// `details.required_capability` (+ `details.board_id` when the check
    /// was board-scoped; `null` = the org-admin-only fallback applied).
    ///
    /// KAIROS-T-0337: when the capability is one that `manage_structure`
    /// covers (`configure_boards`, `administer_members`), the refusal says
    /// so, names the two scopes of that grant, and says who grants it.
    /// `details.or_capability` is then `manage_structure`.
    ///
    /// KAIROS-T-0536: when the request uses an agent key whose scope does
    /// not let it do the action, the refusal is [`ApiError::key_scope`]
    /// instead. The scope is then the reason, whatever the person holds.
    pub fn capability_required(capability: &str, board_id: Option<uuid::Uuid>) -> Self {
        if let Some(refusal) = Self::outside_key_scope(capability, board_id) {
            return refusal;
        }
        let structure = kairos_core::abac::MANAGE_STRUCTURE;
        match board_id {
            Some(board_id) if kairos_core::abac::structure_covers(capability) => {
                Self::forbidden(format!(
                    "This action requires the capability {capability:?} on the board \
                     {board_id}, or the capability {structure:?} on that board or on the \
                     organization. Ask an organization admin for one of them."
                ))
                .with_details(json!({
                    "required_capability": capability,
                    "board_id": board_id,
                    "or_capability": structure,
                }))
            }
            Some(board_id) => Self::forbidden(format!(
                "This action requires the capability {capability:?} on the board {board_id}."
            ))
            .with_details(json!({
                "required_capability": capability,
                "board_id": board_id,
            })),
            None => Self::forbidden("This action requires the organization admin role.")
                .with_details(json!({
                    "required_capability": capability,
                    "board_id": board_id,
                })),
        }
    }

    /// 403 `FORBIDDEN` for a write of a document or an ADR by a person who is
    /// not a member of its owner team (KAIROS-A-0094). `owner` is the slug of
    /// the team, or `organization` with `team_id` `None`. A creator can edit
    /// what they created, so the text of an edit says so (`edit`).
    ///
    /// `details.required_capability` is `write_docs`: the name of this right
    /// in the scope of an agent key. No board grants it, so
    /// `details.board_id` is null. The caller checks the scope first
    /// ([`ApiError::outside_key_scope_of`]).
    pub fn docs_write_refused(owner: &str, team_id: Option<uuid::Uuid>, edit: bool) -> Self {
        let who = match team_id {
            Some(_) => format!(
                "Only a member of the team {owner:?} or an organization admin can write the \
                 documents and the ADRs of the team."
            ),
            None => "Only an organization admin can write the documents and the ADRs of the \
                     organization."
                .to_string(),
        };
        let creator = if edit {
            " The creator of an item can also edit it."
        } else {
            ""
        };
        Self::forbidden(format!("{who}{creator}")).with_details(json!({
            "required_capability": kairos_core::abac::WRITE_DOCS,
            "board_id": null,
            "team_id": team_id,
            "owner": owner,
        }))
    }

    /// [`ApiError::key_scope`] when the request uses an agent key whose
    /// scope does not let it do `capability` on `board_id`; `None` when the
    /// scope lets it, or when the request has no scope (KAIROS-T-0536).
    pub fn outside_key_scope(capability: &str, board_id: Option<uuid::Uuid>) -> Option<Self> {
        let scope = crate::blocking::current_key_scope()?;
        let gap = scope.gap(capability, board_id)?;
        Some(Self::key_scope(capability, board_id, &scope, gap))
    }

    /// [`ApiError::outside_key_scope`] for a check about `user`: `None`
    /// when `user` is not the principal of the agent key of the request.
    pub fn outside_key_scope_of(
        user: uuid::Uuid,
        capability: &str,
        board_id: Option<uuid::Uuid>,
    ) -> Option<Self> {
        let scope = crate::blocking::key_scope_of(user)?;
        let gap = scope.gap(capability, board_id)?;
        Some(Self::key_scope(capability, board_id, &scope, gap))
    }

    /// 403 `KEY_SCOPE` (KAIROS-T-0536): the request uses an agent key, and
    /// the scope of the key does not let it do the action. The person can
    /// perhaps do it with a different key or with the login. A scope never
    /// adds a right, so a wider key does not help when the person does not
    /// have the capability either.
    ///
    /// `details`: `required_capability` (the capability of the action),
    /// `board_id`, `scope_needs` (the capability that the scope must
    /// have: `manage_structure` for the work of the admin role), `reason`
    /// (`capability`, `board` or `no_board`) and `key_scope` (the
    /// capabilities and the boards of the key; `boards` null = each
    /// board).
    pub fn key_scope(
        capability: &str,
        board_id: Option<uuid::Uuid>,
        scope: &kairos_core::key_scope::KeyScope,
        gap: kairos_core::key_scope::ScopeGap,
    ) -> Self {
        use kairos_core::key_scope::ScopeGap;
        let needs = kairos_core::key_scope::KeyScope::needed(capability);
        let (reason, text) = match gap {
            ScopeGap::Capability(_) => (
                "capability",
                format!("The scope of this agent key does not have the capability {needs:?}."),
            ),
            ScopeGap::Board => (
                "board",
                format!(
                    "The scope of this agent key does not have the board {}.",
                    board_id.map(|b| b.to_string()).unwrap_or_default()
                ),
            ),
            ScopeGap::NoBoard => (
                "no_board",
                "The scope of this agent key has a list of boards, and this action is not \
                 on a board."
                    .to_string(),
            ),
        };
        let boards: Option<Vec<String>> = scope
            .boards
            .as_ref()
            .map(|boards| boards.iter().map(|b| b.to_string()).collect());
        Self::new(
            StatusCode::FORBIDDEN,
            "KEY_SCOPE",
            format!(
                "{text} The key cannot do this action. Make a key with a wider scope with \
                 your own login (`kairos keys create --scope`), or do the action with your \
                 login."
            ),
        )
        .with_details(json!({
            "required_capability": capability,
            "board_id": board_id,
            "scope_needs": needs,
            "reason": reason,
            "key_scope": {
                "capabilities": scope.capabilities,
                "boards": boards,
            },
        }))
    }

    /// 403 `FORBIDDEN` for a change to the structure of the organization
    /// (KAIROS-T-0337): a team, a team member, a board, a repository. The
    /// principal is not an organization admin and has no grant of
    /// `manage_structure` at the organization. A grant on one board does
    /// not count. `details.scope` is `organization`.
    pub fn structure_required() -> Self {
        let structure = kairos_core::abac::MANAGE_STRUCTURE;
        Self::forbidden(format!(
            "This action requires the capability {structure:?} on the organization, or the \
             organization admin role. A grant of {structure:?} on one board does not give \
             it. Ask an organization admin to do this, or to grant you {structure:?} on the \
             organization."
        ))
        .with_details(json!({
            "required_capability": structure,
            "scope": "organization",
            "board_id": null,
        }))
    }

    /// 500 `INTERNAL` — the message is logged; the envelope carries a
    /// generic message so internals never leak to clients.
    pub fn internal(context: impl std::fmt::Display) -> Self {
        tracing::error!(error = %context, "internal error");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL",
            "The server had an internal error. Try again. If the error stays, tell an admin.",
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = json!({
            "error": {
                "code": self.code,
                "message": self.message,
                "details": self.details,
            }
        });
        (self.status, Json(body)).into_response()
    }
}

/// An error of the system (a file, a process) in Kairos words
/// (KAIROS-T-0697): the kind of the error, not the text of the library.
pub fn io_words(error: &std::io::Error) -> String {
    use std::io::ErrorKind;
    let words = match error.kind() {
        ErrorKind::NotFound => "the file or the program is not there",
        ErrorKind::PermissionDenied => "the server has no permission for it",
        ErrorKind::AlreadyExists => "it is there already",
        ErrorKind::StorageFull => "the disk is full",
        ErrorKind::TimedOut => "it took too long",
        ErrorKind::Interrupted => "it stopped before the end",
        ErrorKind::InvalidData | ErrorKind::InvalidInput => "the data is not correct",
        ErrorKind::UnexpectedEof => "the file ends too soon",
        ErrorKind::IsADirectory => "it is a folder",
        ErrorKind::NotADirectory => "a part of the path is not a folder",
        ErrorKind::ReadOnlyFilesystem => "the file system is read-only",
        _ => {
            return match error.raw_os_error() {
                Some(code) => format!("the system gave the error {code}"),
                None => "the system gave an error".to_string(),
            };
        }
    };
    words.to_string()
}

#[cfg(test)]
mod tests {
    /// KAIROS-T-0697: an error of the system in Kairos words.
    #[test]
    fn an_error_of_the_system_is_in_kairos_words() {
        use std::io::{Error, ErrorKind};
        assert_eq!(
            super::io_words(&Error::from(ErrorKind::NotFound)),
            "the file or the program is not there"
        );
        assert_eq!(
            super::io_words(&Error::from_raw_os_error(9999)),
            "the system gave the error 9999"
        );
        assert_eq!(
            super::io_words(&Error::other("library text")),
            "the system gave an error"
        );
    }

    use super::*;

    #[test]
    fn envelope_matches_s0005_shape() {
        let err = ApiError::unauthorized("bad token");
        let body = json!({
            "error": {
                "code": err.code,
                "message": err.message,
                "details": err.details,
            }
        });
        assert_eq!(body["error"]["code"], "UNAUTHORIZED");
        assert_eq!(body["error"]["message"], "bad token");
        assert_eq!(body["error"]["details"], json!({}));
    }

    #[test]
    fn membership_required_names_the_org_and_access_path() {
        let err = ApiError::membership_required("acme");
        assert_eq!(err.status, StatusCode::FORBIDDEN);
        assert_eq!(err.code, "MEMBERSHIP_REQUIRED");
        assert!(err.message.contains("Ask an organization admin"));
        assert_eq!(err.details["organization"], "acme");
    }
}
