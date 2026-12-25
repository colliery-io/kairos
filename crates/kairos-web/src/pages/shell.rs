//! The parts of the shell that read data (KAIROS-T-0831, KAIROS-D-0024):
//! the nav links of the initiative and strategy boards, and the user menu
//! of the top bar. `app.rs` places them.
//!
//! The nav is short and fixed: For me, the initiative boards, the strategy
//! boards, then the teams of the person. The settings and the rare pages
//! are in the user menu: they are not chrome.

use aurora_dark::components::{Menu, MenuDivider, MenuItem, MenuLabel};
use aurora_dark::theme::ThemeToggle;
use aurora_dark::tokens::ApiError;
use leptos::prelude::*;

use super::boards::data::{self, Board};
use super::card::initials;
use crate::api::Whoami;
use crate::auth::use_auth;

/// The nav links of the boards above the delivery level: each initiative
/// board, then each strategy board, as `(href, label)`. The boards of one
/// level keep the order of the server. Pure, host-tested.
pub(crate) fn level_links(boards: &[Board]) -> Vec<(String, String)> {
    ["initiative", "strategy"]
        .into_iter()
        .flat_map(|level| {
            boards
                .iter()
                .filter(move |board| board.board_level == level)
                .map(|board| (format!("/boards/{}", board.slug), board.name.clone()))
        })
        .collect()
}

/// The `sessionStorage` key of the nav links of the level boards.
const LINKS_KEY: &str = "kairos-level-boards";

/// The links as one text for the store: a line for each link, the href,
/// a tab, the label. Pure, host-tested.
pub(crate) fn encode_links(links: &[(String, String)]) -> String {
    links
        .iter()
        .map(|(href, label)| format!("{href}\t{label}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The links of a stored text. A line with no tab is dropped. Pure,
/// host-tested.
pub(crate) fn decode_links(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(href, label)| (href.to_string(), label.to_string()))
        .collect()
}

fn session_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.session_storage().ok().flatten()
}

fn stored_links() -> Option<Vec<(String, String)>> {
    let text = session_storage()?.get_item(LINKS_KEY).ok().flatten()?;
    Some(decode_links(&text))
}

fn store_links(links: &[(String, String)]) {
    if let Some(storage) = session_storage() {
        let _ = storage.set_item(LINKS_KEY, &encode_links(links));
    }
}

/// Forget the stored links: at log out, the next person reads them again.
fn forget_links() {
    if let Some(storage) = session_storage() {
        let _ = storage.remove_item(LINKS_KEY);
    }
}

/// The nav links of the initiative and strategy boards (KAIROS-T-0831):
/// people did not find the initiatives board behind the list of boards.
///
/// The shell is on each page, and a page load reads no list of boards
/// (KAIROS-T-0618). So the links are read once for each tab and kept in
/// `sessionStorage`: a reload and each later page take them from there. A
/// board that is added later shows in a new tab. Nothing shows while the
/// first read runs or when it fails: the list of boards still has each
/// board.
#[component]
pub fn LevelBoardsNav() -> impl IntoView {
    let auth = use_auth();
    let links = LocalResource::new(move || {
        auth.track_session();
        async move {
            if let Some(links) = stored_links() {
                return links;
            }
            match data::list_boards(auth).await {
                Ok(boards) => {
                    let links = level_links(&boards);
                    store_links(&links);
                    links
                }
                Err(_) => Vec::new(),
            }
        }
    });
    move || {
        links
            .get()
            .unwrap_or_default()
            .into_iter()
            .map(|(href, label)| view! { <crate::app::NavLink href label/> })
            .collect_view()
    }
}

/// The user menu of the top bar (KAIROS-T-0831): the initials of the
/// person open it. It holds who the person is, the theme, the code
/// preview, the pages that are not daily work, and Log out.
#[component]
pub fn UserMenu(whoami: LocalResource<Result<Whoami, ApiError>>) -> impl IntoView {
    let auth = use_auth();
    let me = Signal::derive(move || whoami.get().and_then(Result::ok));
    let label = Signal::derive(move || {
        me.get()
            .map(|me| initials(&me.user.display_name))
            .unwrap_or_else(|| "…".to_string())
    });
    let name = Signal::derive(move || me.get().map(|me| me.user.display_name));
    view! {
        <span class="kairos-user" data-testid="user-menu">
            <Menu
                align="end"
                aria_label="Your account"
                trigger_class="kairos-user__trigger"
                trigger=Box::new(move || view! {
                    // The eye gets the initials. The name stays in the text,
                    // for a screen reader.
                    <span class="kairos-user__initials" aria-hidden="true">{move || label.get()}</span>
                    {move || name.get().map(|name| view! { <span class="cl-sr-only">{name}</span> })}
                }.into_any())
            >
                {move || me.get().map(|me| view! {
                    <div class="kairos-user__who" data-testid="whoami">
                        <span class="kairos-user__name">{me.user.display_name.clone()}</span>
                        <span class="kairos-user__org">
                            {format!("{} · {}", me.organization.slug, me.organization.role)}
                        </span>
                    </div>
                })}
                <MenuDivider/>
                <MenuLabel>"Theme"</MenuLabel>
                <div class="kairos-user__setting">
                    <ThemeToggle hyper=crate::app::OFFER_HYPER/>
                </div>
                <MenuLabel>"Code preview"</MenuLabel>
                <div class="kairos-user__setting">
                    <super::CodePeekSetting/>
                </div>
                <MenuLabel>"Item page"</MenuLabel>
                <div class="kairos-user__setting">
                    <super::PanelsSetting/>
                </div>
                <MenuDivider/>
                <MenuItem href="/activity">"Activity"</MenuItem>
                <MenuItem href="/agent-keys">"Agent keys"</MenuItem>
                {move || me.get().filter(super::admin::can_access_admin).map(|_| view! {
                    <MenuItem href="/admin">"Admin"</MenuItem>
                })}
                {move || me.get().map(|me| {
                    // The server renders the docs sites: a full page load,
                    // not a route of the app (KAIROS-T-0408).
                    let href = format!("/pages/{}/", me.organization.slug);
                    view! { <MenuItem href=href attr:rel="external">"Docs sites"</MenuItem> }
                })}
                <MenuDivider/>
                <MenuItem on_click=Callback::new(move |_| {
                    forget_links();
                    auth.logout();
                })>"Log out"</MenuItem>
            </Menu>
        </span>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board(slug: &str, name: &str, level: &str) -> Board {
        serde_json::from_value(serde_json::json!({
            "id": slug, "name": name, "slug": slug, "board_level": level,
        }))
        .expect("the board mirror decodes")
    }

    /// KAIROS-T-0831: the initiative boards, then the strategy boards, and
    /// no delivery or ADR board.
    #[test]
    fn the_nav_has_the_initiative_boards_then_the_strategy_boards() {
        let boards = vec![
            board("strategy", "Strategy", "strategy"),
            board("web", "Web", "delivery"),
            board("initiatives", "Initiatives", "initiative"),
            board("web-adrs", "Web ADRs", "adr"),
        ];
        assert_eq!(
            level_links(&boards),
            vec![
                ("/boards/initiatives".to_string(), "Initiatives".to_string()),
                ("/boards/strategy".to_string(), "Strategy".to_string()),
            ]
        );
        assert!(level_links(&[]).is_empty());
    }

    /// The stored text gives the same links back, and a broken line is
    /// dropped.
    #[test]
    fn the_stored_links_come_back() {
        let links = vec![
            ("/boards/initiatives".to_string(), "Initiatives".to_string()),
            ("/boards/strategy".to_string(), "Our strategy".to_string()),
        ];
        assert_eq!(decode_links(&encode_links(&links)), links);
        assert!(decode_links("").is_empty());
        assert_eq!(
            decode_links("no tab here\n/boards/a\tA"),
            vec![("/boards/a".to_string(), "A".to_string())]
        );
    }
}
