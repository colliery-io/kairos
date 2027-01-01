//! Root component (KAIROS-T-0039): router, the protected app shell
//! (nav + whoami + logout), and the login-redirect guard.
//!
//! Route map:
//!
//! | path            | page                 | lands with |
//! |-----------------|----------------------|------------|
//! | `/login`        | explicit sign-in     | here       |
//! | `/callback`     | PKCE redirect target | here       |
//! | `/`             | For me: the work of the person | T-0490 |
//! | `/boards`       | "All teams": the directory, as `/teams` | KAIROS-T-0832 |
//! | `/boards/:board`| board view           | T-0040     |
//! | `/items/:code`  | item detail          | T-0041     |
//! | `/search`       | unified search       | T-0042     |
//! | `/search/relationships/:code` | goes to the Graph tab of the item | T-0867 |
//! | `/teams`        | "All teams": the boards of the organization, then each team | KAIROS-T-0832 |
//! | `/teams/:slug`  | the About tab of a team (charter, roster, streams) | T-0067, KAIROS-T-0833 |
//! | `/teams/:slug/board` | goes to the board of the team: its Board tab | KAIROS-T-0833 |
//! | `/teams/:slug/docs` | the Docs tab of a team | KAIROS-T-0833 |
//! | `/teams/:slug/standup` | the stand-up of the team | KAIROS-T-0723 |
//! | `/streams/:slug/standup` | the stand-up of a delivery stream | KAIROS-T-0914 |
//! | `/standup-groups/:id` | an AdHoc stand-up: a saved group of people | KAIROS-T-0764 |
//! | `/standups` | the stand-ups of the person: teams and groups | KAIROS-T-0839 |
//! | `/teams/:slug/pages/*path` | one page of the team | T-0086 |
//! | `/admin`        | admin overview       | T-0043     |
//! | `/admin/boards` | board list + create/delete | T-0043 |
//! | `/admin/boards/:board` | board config (columns, transitions, members) | T-0043 |
//! | `/admin/teams`  | teams CRUD + members | T-0043     |
//! | `/admin/streams`| delivery streams CRUD + teams | T-0043 |
//! | `/admin/repositories` | the repositories and their webhooks | T-0109 |
//! | `/admin/code-index` | the providers of the code index | T-0339 |
//! | `/admin/members`| org members + roles  | T-0043     |
//! | `/admin/members/:user` | the grants of one person on many boards, and the teams | T-0413 |
//! | `/admin/templates` | templates CRUD    | T-0043     |
//! | `/admin/metadata`  | metadata definitions CRUD | T-0043 |
//! | `/activity`     | activity feed        | T-0044     |
//! | `/activity/history/:code` | item content history | T-0044 |
//! | `/agent-keys`   | the agent keys of the person | T-0359 |
//! | `/notifications` | the notifications of the person, and the settings | T-0383 |
//!
//! Everything under the shell is auth-guarded: no session → the guard
//! *redirects to the issuer* (A-0015 "unauthenticated hits show the login
//! redirect"), remembering the requested path for after the callback.

use aurora_dark::components::{Loading, Stack, Text};
use aurora_dark::frame::{
    AppShell, CenterScreen, SideNav, SideNavGroup, SideNavLink, ToastStack, provide_toaster,
};
use aurora_dark::theme::provide_theme;
use aurora_dark::tokens::ApiError;
use leptos::prelude::*;
use leptos_router::components::{Outlet, ParentRoute, Redirect, Route, Router, Routes};
use leptos_router::hooks::use_location;
use leptos_router::path;

use crate::api;
use crate::auth::{self, use_auth};
use crate::pages;

/// The application root: provides auth, the theme and the toasts, and
/// declares the route tree. The Aurora stylesheet is a linked file
/// (`index.html`, KAIROS-T-0326).
///
/// COLLIERY-T-1836: the page follows the theme of the operating system;
/// the `ThemeToggle` in the top bar changes it, and `index.html` sets the
/// stored choice before the first paint. KAIROS-T-0397: the toggle offers
/// the hyper theme of Aurora too ([`OFFER_HYPER`]); the default stays
/// System. The toasts are the short notices of a mutation (the board, the
/// item page).
/// KAIROS-T-0397: the theme toggle of the top bar offers Hyper (Light /
/// Dark / Hyper / System). KAIROS-T-0605: a script of `index.html` loads
/// the hyper stylesheet (written by `kairos-web-css`) only for Hyper.
pub const OFFER_HYPER: bool = true;

#[component]
pub fn App() -> impl IntoView {
    auth::provide_auth();
    provide_theme();
    provide_toaster();
    view! {
        <Router>
            <Routes fallback=pages::NotFoundPage>
                <Route path=path!("/login") view=pages::LoginPage/>
                <Route path=path!("/callback") view=pages::CallbackPage/>
                <ParentRoute path=path!("") view=Shell>
                    <Route path=path!("") view=pages::ForMePage/>
                    <Route path=path!("boards") view=pages::DirectoryPage/>
                    <Route path=path!("boards/:board") view=pages::BoardPage/>
                    <Route path=path!("items/:code") view=pages::ItemPage/>
                    <Route path=path!("search") view=pages::SearchPage/>
                    <Route path=path!("search/relationships/:code") view=pages::RelationshipsPage/>
                    <Route path=path!("teams") view=pages::DirectoryPage/>
                    <Route path=path!("teams/:slug") view=pages::TeamPage/>
                    <Route path=path!("teams/:slug/board") view=pages::TeamBoardRedirect/>
                    <Route path=path!("teams/:slug/docs") view=pages::TeamPage/>
                    <Route path=path!("teams/:slug/standup") view=pages::StandupPage/>
                    <Route path=path!("streams/:slug/standup") view=pages::StreamStandupPage/>
                    <Route path=path!("standup-groups/:id") view=pages::StandupGroupPage/>
                    <Route path=path!("standups") view=pages::StandupsPage/>
                    <Route path=path!("teams/:slug/pages/*path") view=pages::TeamDocPage/>
                    <ParentRoute path=path!("admin") view=pages::AdminPage>
                        <Route path=path!("") view=pages::admin::AdminHomePage/>
                        <Route path=path!("boards") view=pages::admin::AdminBoardsPage/>
                        <Route path=path!("boards/:board") view=pages::admin::AdminBoardPage/>
                        <Route path=path!("teams") view=pages::admin::AdminTeamsPage/>
                        <Route path=path!("streams") view=pages::admin::AdminStreamsPage/>
                        <Route path=path!("repositories") view=pages::admin::AdminRepositoriesPage/>
                        <Route path=path!("code-index") view=pages::admin::AdminCodeIndexPage/>
                        <Route path=path!("members") view=pages::admin::AdminMembersPage/>
                        <Route path=path!("members/:user") view=pages::admin::AdminMemberGrantsPage/>
                        <Route path=path!("templates") view=pages::admin::AdminTemplatesPage/>
                        <Route path=path!("metadata") view=pages::admin::AdminMetadataPage/>
                    </ParentRoute>
                    <Route path=path!("activity") view=pages::ActivityPage/>
                    <Route path=path!("activity/history/:code") view=pages::ItemHistoryPage/>
                    <Route path=path!("agent-keys") view=pages::AgentKeysPage/>
                    <Route path=path!("notifications") view=pages::NotificationsPage/>
                </ParentRoute>
            </Routes>
        </Router>
        <ToastStack/>
    }
}

/// The protected shell: Aurora `AppShell` with the Kairos brand, a top
/// bar (the search box, whoami, theme, logout) and the `SideNav`. Unauthenticated → login
/// redirect via [`RedirectToIssuer`].
///
/// Whoami is fetched ONCE here and shared (`LocalResource` is `Copy`) by
/// the header badge and the "My teams" nav section (KAIROS-T-0068) — one
/// identity round-trip per session, not one per consumer. Each page reads
/// it with [`use_whoami`] (KAIROS-T-0622).
///
/// KAIROS-T-0622: a reload that found a cookie session already has the
/// whoami body of the probe; that is the first value here. With no session
/// there is no request: the shell shows the guard, not the identity.
#[component]
fn Shell() -> impl IntoView {
    let auth = use_auth();
    let whoami = LocalResource::new(move || {
        // Track the session so a fresh login refetches.
        auth.track_session();
        let seed = auth.take_whoami_seed();
        let live = auth.has_session_untracked();
        async move {
            match seed {
                Some(me) => Ok(me),
                None if !live => Err(ApiError::Http {
                    status: 401,
                    message: "There is no session.".to_string(),
                    code: None,
                }),
                None => api::whoami(auth).await,
            }
        }
    });
    // Pages under the shell consume the same identity (KAIROS-T-0072: the
    // board view derives its capability mirror from it).
    provide_context(whoami);
    pages::provide_code_peek_mode();
    // KAIROS-T-0837: whether the panels of an item page start open.
    pages::provide_panels_setting();
    // KAIROS-T-0858: the team that the nav marks.
    pages::provide_opened_team();
    // The nav and the rail that the person folded away.
    pages::provide_layout();
    view! {
        <Show when=move || auth.is_authenticated() fallback=GuardFallback>
            <AppShell
                brand=std::sync::Arc::new(|| view! {
                    <BrandMark/>
                    <Text bright=true bold=true>"Kairos"</Text>
                }.into_any())
                // KAIROS-T-0831: the top bar has the search, the inbox and
                // the user menu. The settings are in the menu.
                header=Box::new(move || view! {
                    <div class="kairos-topbar">
                        <pages::NavToggle/>
                        <pages::ShellSearchBox/>
                        <div class="kairos-topbar__end">
                            <pages::NotificationBell/>
                            <pages::UserMenu whoami/>
                        </div>
                    </div>
                }.into_any())
                // KAIROS-T-0831: a short, fixed nav. For me, the initiative
                // and strategy boards, the teams of the person, then the
                // directory. KAIROS-T-0832: the boards and the teams are
                // one directory, "All teams".
                navbar=Box::new(move || view! {
                    <SideNav>
                        <NavLink href="/" label="For me"/>
                        <pages::LevelBoardsNav/>
                        // KAIROS-T-0839: the one place that starts a stand-up.
                        <NavLink href="/standups" label="Stand-ups"/>
                        <MyTeamsNav whoami/>
                        <NavLink href="/teams" label="All teams"/>
                    </SideNav>
                }.into_any())
            >
                // KAIROS-T-0831: on a narrow screen, content that is wider
                // than the screen (a board, a table) scrolls in this box,
                // and the page does not scroll sideways.
                <div class="kairos-page">
                    <Outlet/>
                </div>
            </AppShell>
            <pages::CodePeek/>
            <pages::ImageZoom/>
        </Show>
    }
}

/// "My teams" (KAIROS-T-0068): the caller's own teams from whoami, each
/// linking to its `/teams/:slug` page. Hidden entirely (no empty-state)
/// for users with no team memberships; whoami load/error states render
/// nothing — the header badge already surfaces those.
#[component]
fn MyTeamsNav(whoami: LocalResource<Result<api::Whoami, ApiError>>) -> impl IntoView {
    view! {
        {move || {
            let teams = match whoami.get() {
                Some(Ok(me)) => me.teams,
                _ => Vec::new(),
            };
            // The wrapper keeps the `kairos-nav__section` hook of the
            // e2e/UAT specs; the group itself is Aurora's.
            (!teams.is_empty()).then(|| view! {
                <div class="kairos-nav__section">
                    <SideNavGroup label="My teams">
                        {teams.into_iter().map(|team| view! {
                            // KAIROS-T-0833: the name of a team opens its
                            // Board tab.
                            <NavLink
                                href=pages::team_board_href(&team.slug)
                                label=team.name
                            />
                        }).collect_view()}
                    </SideNavGroup>
                </div>
            })
        }}
    }
}

/// The unauthenticated fallback for the protected shell: while a boot-time
/// session restore is in flight (KAIROS-T-0071 — same-tab reload with a
/// stored refresh token), just wait; after an explicit logout, land on
/// `/login`; otherwise (fresh visit, expired session) run the A-0015
/// issuer redirect.
#[component]
fn GuardFallback() -> impl IntoView {
    let auth = use_auth();
    view! {
        <Show
            when=move || !auth.restoring()
            fallback=|| view! {
                <CenterScreen>
                    <Loading label="Restoring session…"/>
                </CenterScreen>
            }
        >
            <Show when=move || auth.signed_out() fallback=RedirectToIssuer>
                <Redirect path="/login"/>
            </Show>
        </Show>
    }
}

/// The unauthenticated fallback: kick off the PKCE redirect (remembering where the
/// user was headed) and show progress while the browser leaves.
///
/// KAIROS-T-0205: on a deployment with **no issuer**, there is nothing to redirect to,
/// so this lands on `/login` and the password form instead. Without that branch an
/// unauthenticated deep link would render "Sign-in unavailable" on a deployment that
/// can perfectly well sign people in — the worst possible first impression, and the
/// page is one click away.
#[component]
fn RedirectToIssuer() -> impl IntoView {
    let auth = use_auth();
    let error = RwSignal::new(None::<String>);
    let to_login = RwSignal::new(false);
    let location = use_location();
    let return_to = location.pathname.get_untracked();

    // Logout race guard: this component can mount for one tick while a
    // logout is navigating to /login (the session clears before the route
    // swaps). The spawned redirect polls after unmount — cancel it there,
    // or a logout would bounce straight back to the issuer.
    let cancelled = StoredValue::new(false);
    on_cleanup(move || cancelled.set_value(true));

    Effect::new(move |_| {
        let return_to = return_to.clone();
        leptos::task::spawn_local(async move {
            if cancelled.get_value() {
                return;
            }
            // Ask the deployment which sign-in it has before assuming an issuer.
            // A failed /api/config falls through to the redirect, because that is
            // what happened before this page could ask, and an issuer that answers
            // is still the likeliest case.
            if let Ok(config) = auth.config_cached().await
                && !config.can_sso()
            {
                auth::stash_return_to(&return_to);
                to_login.set(true);
                return;
            }
            if let Err(message) = auth::begin_login(auth, &return_to).await {
                error.set(Some(message));
            }
        });
    });

    view! {
        <CenterScreen>
            {move || if to_login.get() {
                view! { <Redirect path="/login"/> }.into_any()
            } else {
                match error.get() {
                    None => view! { <Loading label="Redirecting to sign-in…"/> }.into_any(),
                    Some(message) => view! {
                        <Stack gap="sm" center=true>
                            <Text bright=true bold=true>"Sign-in unavailable"</Text>
                            <Text dimmed=true size="sm">{message}</Text>
                        </Stack>
                    }.into_any(),
                }
            }}
        </CenterScreen>
    }
}

/// The shell's whoami (KAIROS-T-0622): one identity for every page under
/// the shell. A page never fetches whoami on its own.
pub(crate) fn use_whoami() -> LocalResource<Result<api::Whoami, ApiError>> {
    expect_context::<LocalResource<Result<api::Whoami, ApiError>>>()
}

/// The path of the docs sites of the organization of the person
/// (KAIROS-T-0408), `/pages/<org>/`, once whoami has answered.
pub(crate) fn docs_sites_path() -> Option<String> {
    let whoami = use_context::<LocalResource<Result<api::Whoami, ApiError>>>()?;
    whoami
        .get()
        .and_then(|result| result.ok())
        .map(|me| format!("/pages/{}/", me.organization.slug))
}

/// One left-nav entry: an Aurora `SideNavLink`. Plain anchors are fine:
/// the leptos router intercepts same-origin clicks. The link is active on
/// its own path and on each path under it (`aria-current="page"`). A page
/// of a team or of a board has one owner, so one link is active
/// (KAIROS-T-0858, `pages::nav_owner`).
#[component]
pub(crate) fn NavLink(#[prop(into)] href: String, #[prop(into)] label: String) -> impl IntoView {
    let pathname = use_location().pathname;
    let target = href.clone();
    let whoami = use_whoami();
    let opened = pages::use_opened_team();
    let active = Signal::derive(move || {
        let path = pathname.get();
        let mine: Vec<String> = whoami
            .get()
            .and_then(Result::ok)
            .map(|me| me.teams.into_iter().map(|team| team.slug).collect())
            .unwrap_or_default();
        if let Some(owner) = pages::nav_owner(&path, opened.get().as_ref(), &mine) {
            return owner == target;
        }
        path == target || path.starts_with(&format!("{target}/"))
    });
    view! {
        <SideNavLink href=href active=active>{label}</SideNavLink>
    }
}

/// The Kairos brand mark — app-supplied (aurora ships no branding), drawn
/// with token colors only (`style=` so CSS variables apply to SVG).
#[component]
pub fn BrandMark() -> impl IntoView {
    view! {
        <svg width="22" height="22" viewBox="0 0 24 24" fill="none" aria-hidden="true">
            <path d="M6 4 v16" style="stroke:var(--ice);" stroke-width="2.2" stroke-linecap="round"/>
            <path d="M18 5 L8.5 13" style="stroke:var(--teal);" stroke-width="2.2" stroke-linecap="round"/>
            <path d="M10.5 12 L18 19" style="stroke:var(--violet);" stroke-width="2.2" stroke-linecap="round"/>
        </svg>
    }
}

#[cfg(test)]
mod tests {
    /// COLLIERY-T-1836: `index.html` carries the Aurora theme script as it
    /// is, in the `<head>`, before the stylesheet, so the first paint has
    /// the stored theme.
    #[test]
    fn index_html_sets_the_theme_before_the_stylesheet() {
        let html = include_str!("../index.html");
        let script = format!("<script>{}</script>", aurora_dark::THEME_INIT_SCRIPT);
        let at = html
            .find(&script)
            .expect("index.html has THEME_INIT_SCRIPT as it is");
        let css = html
            .find("rel=\"css\"")
            .expect("index.html links a stylesheet");
        let head_end = html.find("</head>").expect("index.html has a head");
        assert!(at < css, "the theme script comes before the stylesheet");
        assert!(at < head_end, "the theme script is in the head");
        assert!(html.contains(r#"<meta name="color-scheme" content="light dark" />"#));
    }

    /// KAIROS-T-0397: the toggle offers Hyper after Light and Dark, and
    /// System stays (with no stored choice, the page follows the OS).
    #[test]
    fn the_theme_toggle_offers_hyper() {
        use aurora_dark::theme::{Theme, toggle_choices};
        assert_eq!(
            toggle_choices(super::OFFER_HYPER),
            vec![Theme::Light, Theme::Dark, Theme::Hyper, Theme::System]
        );
    }

    /// KAIROS-T-0904: a build of the editor changes the names of its files,
    /// and `index.html` is the one place that names them. It copies each
    /// file, and its loader asks for the same one.
    #[test]
    fn index_html_names_the_files_of_the_vendored_editor() {
        let html = include_str!("../index.html");
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/vendor/editor");
        let mut vendored: Vec<String> = std::fs::read_dir(folder)
            .expect("vendor/editor")
            .map(|entry| entry.expect("a file").file_name().into_string().unwrap())
            .filter(|name| name.ends_with(".js") || name.ends_with(".css"))
            .collect();
        vendored.sort();
        assert_eq!(vendored.len(), 2, "one script and one stylesheet");
        for name in &vendored {
            let copy =
                format!(r#"<link data-trunk rel="copy-file" href="vendor/editor/{name}" />"#);
            assert!(html.contains(&copy), "index.html does not copy {name}");
            assert!(
                html.contains(&format!(r#" = "/{name}";"#)),
                "the loader of index.html does not ask for {name}"
            );
        }
        assert_eq!(
            html.matches("/kairos-editor-").count(),
            4,
            "index.html names another file of the editor"
        );
    }

    /// KAIROS-T-0605: `index.html` links one stylesheet (Aurora, then the
    /// Kairos rules) and no hyper stylesheet. The script that loads the
    /// hyper file comes after the stylesheet (Aurora asks for this order);
    /// the theme script comes before each of them.
    #[test]
    fn index_html_loads_the_hyper_stylesheet_after_the_stylesheet() {
        let html = include_str!("../index.html");
        let script = html
            .find(&format!(
                "<script>{}</script>",
                aurora_dark::THEME_INIT_SCRIPT
            ))
            .expect("index.html has THEME_INIT_SCRIPT as it is");
        let css = html
            .find(r#"<link data-trunk rel="css" href="style/kairos.css" />"#)
            .expect("index.html links style/kairos.css");
        assert_eq!(html.matches(r#"rel="css""#).count(), 1, "one stylesheet");
        let hyper = html
            .find(r#"<link data-trunk rel="copy-file" href="style/hyper-"#)
            .expect("index.html copies the hyper file with no link");
        let loader = html
            .find(
                r#"document.write('<link id="' + ID + '" rel="stylesheet" href="' + H + '" />');"#,
            )
            .expect("index.html writes the hyper link for a stored hyper");
        assert!(script < css && css < hyper && hyper < loader);
        assert!(
            html.contains(
                r#"<link rel="preconnect" href="https://fonts.gstatic.com" crossorigin />"#
            )
        );
    }
}
