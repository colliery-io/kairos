//! The pages of the sign-in of an MCP client (#459): plain HTML from the
//! server, with no script. maud escapes each value.

use std::sync::LazyLock;

use axum::http::header::{CONTENT_SECURITY_POLICY, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use kairos_db::oauth::ConsentView;
use maud::{DOCTYPE, Markup, PreEscaped, html};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const CSS: &str = "\
:root{color-scheme:light dark;font:16px/1.5 system-ui,sans-serif}\
body{margin:0;min-height:100vh;display:grid;place-items:center;background:Canvas;color:CanvasText}\
main{box-sizing:border-box;width:min(30rem,100%);padding:2rem 1.5rem}\
h1{font-size:1.4rem;line-height:1.3;margin:0 0 1rem;overflow-wrap:anywhere}\
dl{display:grid;grid-template-columns:auto 1fr;gap:.4rem 1rem;margin:1.5rem 0}\
dt{opacity:.75}dd{margin:0;overflow-wrap:anywhere;font-weight:600}\
label{display:block;margin:0 0 1rem}\
input{box-sizing:border-box;width:100%;margin-top:.25rem;padding:.6rem;font:inherit}\
.row{display:flex;gap:.75rem;margin-top:1.5rem}\
button,.button{flex:1;padding:.7rem 1rem;font:inherit;font-weight:600;text-align:center;\
text-decoration:none;border:1px solid currentColor;border-radius:.4rem;background:transparent;\
color:inherit;cursor:pointer}\
button.main{background:#2457d6;border-color:#2457d6;color:#fff}\
.warn{border-left:3px solid #c77700;padding-left:.75rem}\
.error{border-left:3px solid #c62828;padding-left:.75rem}";

/// The policy of each page: nothing but its own style.
///
/// There is no `form-action`. A browser applies it to the redirects after a
/// form too, so it would stop the return to the app, and each redirect that
/// the app makes next. No text of a caller reaches the page as HTML, so no
/// form of a caller can be there.
static CSP: LazyLock<HeaderValue> = LazyLock::new(|| {
    let hash = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(CSS.as_bytes()));
    HeaderValue::from_str(&format!(
        "default-src 'none'; style-src 'sha256-{hash}'; base-uri 'none'; frame-ancestors 'none'"
    ))
    .expect("the policy is ASCII")
});

fn page(status: StatusCode, title: &str, body: Markup) -> Response {
    let html = html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="robots" content="noindex";
                title { (title) " - Kairos" }
                style { (PreEscaped(CSS)) }
            }
            body { main { (body) } }
        }
    };
    (
        status,
        [
            (
                CONTENT_TYPE,
                HeaderValue::from_static("text/html; charset=utf-8"),
            ),
            (CONTENT_SECURITY_POLICY, CSP.clone()),
        ],
        html.into_string(),
    )
        .into_response()
}

/// The sign-in cannot go on. It never sends the browser to the app.
pub(super) fn error(status: StatusCode, message: &str) -> Response {
    page(
        status,
        "The sign-in stopped",
        html! {
            h1 { "The sign-in stopped" }
            p.error { (message) }
            p { "Go back to the app, and start the login again." }
        },
    )
}

/// The form of a local account, and the link to the issuer when there is one.
pub(super) fn sign_in(
    status: StatusCode,
    request: Uuid,
    issuer_url: Option<&str>,
    message: Option<&str>,
) -> Response {
    page(
        status,
        "Sign in",
        html! {
            h1 { "Sign in to Kairos" }
            @if let Some(message) = message { p.error role="alert" { (message) } }
            form method="post" action="/oauth/login" {
                input type="hidden" name="request" value=(request);
                label { "Email"
                    input type="email" name="email" autocomplete="username" required autofocus;
                }
                label { "Password"
                    input type="password" name="password" autocomplete="current-password" required;
                }
                div.row { button.main type="submit" { "Sign in" } }
            }
            @if let Some(url) = issuer_url {
                div.row { a.button href=(url) { "Sign in with your identity provider" } }
            }
        },
    )
}

/// The question to the person. `returns_to` is the host of the redirect URI.
pub(super) fn consent(
    request: Uuid,
    form_token: &str,
    view: &ConsentView,
    returns_to: &str,
    on_this_computer: bool,
) -> Response {
    page(
        StatusCode::OK,
        "Connect an app",
        html! {
            h1 { "Connect \"" (view.client) "\" to Kairos?" }
            p.warn { "The app gave this name itself. Kairos has not verified it." }
            dl {
                dt { "Returns to" }
                dd { (returns_to) @if on_this_computer { " (an app on this computer)" } }
                dt { "Signed in as" } dd { (view.email) }
                dt { "Organization" } dd { (view.organization) }
            }
            p { "It can read and change everything you can through MCP." }
            form method="post" action="/oauth/consent" {
                input type="hidden" name="request" value=(request);
                input type="hidden" name="form_token" value=(form_token);
                div.row {
                    button type="submit" name="answer" value="deny" { "Deny" }
                    button.main type="submit" name="answer" value="allow" { "Allow" }
                }
            }
        },
    )
}
