//! The tabs of the page of a team (KAIROS-T-0833, KAIROS-D-0024): Board,
//! Stand-up, Docs and About. One name leads to one place: the board of a
//! team and the page of a team are tabs of the same page, and each tab has
//! its own address.
//!
//! - Board: `/boards/<slug>`.
//! - Stand-up: `/teams/<slug>/standup`.
//! - Docs: `/teams/<slug>/docs`.
//! - About: `/teams/<slug>`.
//!
//! The team of an initiative or a strategy board has the tabs Board and
//! Docs only: it has no people of its own.
//!
//! The nav marks the same owner for each tab: [`nav_owner`]
//! (KAIROS-T-0858).
//!
//! `/teams/<slug>/board` goes to the board of the team: the nav and the
//! directory use it, so the name of a team opens its Board tab.

use aurora_dark::components::Loading;
use aurora_dark::frame::{TabItem, Tabs};
use leptos::prelude::*;
use leptos_router::NavigateOptions;
use leptos_router::hooks::{use_navigate, use_params_map};

use super::boards::data;
use super::teams::api as teams_api;
use crate::api::encode_component;
use crate::auth::{Auth, use_auth};

/// One tab of the page of a team.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TeamTab {
    Board,
    Standup,
    Docs,
    About,
}

impl TeamTab {
    fn key(self) -> &'static str {
        match self {
            TeamTab::Board => "board",
            TeamTab::Standup => "standup",
            TeamTab::Docs => "docs",
            TeamTab::About => "about",
        }
    }

    fn label(self) -> &'static str {
        match self {
            TeamTab::Board => "Board",
            TeamTab::Standup => "Stand-up",
            TeamTab::Docs => "Docs",
            TeamTab::About => "About",
        }
    }
}

/// What the page knows about the team when it asks for the tabs.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TabsSource {
    /// A page of the team: it has the slug.
    Team(String),
    /// The page of a board: it has the id of the team, and the board.
    Board {
        team_id: String,
        board_slug: String,
        delivery: bool,
    },
}

/// What the tabs need: the slug of the team, the slug of its board, and
/// whether the board is a delivery board.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TabsModel {
    pub team_slug: String,
    pub board_slug: Option<String>,
    pub delivery: bool,
}

/// The path of the About tab, the page of the team.
pub(crate) fn about_href(team_slug: &str) -> String {
    format!("/teams/{}", encode_component(team_slug))
}

/// The path that opens the Board tab of a team by the slug of the team.
pub(crate) fn team_board_href(team_slug: &str) -> String {
    format!("{}/board", about_href(team_slug))
}

/// The path of a board.
fn board_href(board_slug: &str) -> String {
    format!("/boards/{}", encode_component(board_slug))
}

/// The tabs of a team, in order, each with its path. A team with no board
/// has no Board tab. The team of an initiative or a strategy board has
/// Board and Docs only. Pure, host-tested.
pub(crate) fn tab_items(model: &TabsModel) -> Vec<(TeamTab, String)> {
    let about = about_href(&model.team_slug);
    let mut tabs = Vec::new();
    if let Some(board) = &model.board_slug {
        tabs.push((TeamTab::Board, board_href(board)));
    }
    if model.delivery {
        tabs.push((TeamTab::Standup, format!("{about}/standup")));
    }
    tabs.push((TeamTab::Docs, format!("{about}/docs")));
    if model.delivery {
        tabs.push((TeamTab::About, about));
    }
    tabs
}

/// The team whose tabs the page shows (KAIROS-T-0858). The shell provides
/// it, [`TeamTabs`] writes it, and the nav reads it: the address of a board
/// does not name its team. It stays after the page closes, so the mark does
/// not flicker between two tabs; [`nav_owner`] uses it only for its own
/// addresses.
#[derive(Clone, Copy)]
pub(crate) struct OpenedTeam(RwSignal<Option<TabsModel>>);

pub(crate) fn provide_opened_team() {
    provide_context(OpenedTeam(RwSignal::new(None)));
}

/// The team that [`TeamTabs`] opened last.
pub(crate) fn use_opened_team() -> Signal<Option<TabsModel>> {
    expect_context::<OpenedTeam>().0.into()
}

/// The path of the directory, the nav link "All teams".
const DIRECTORY: &str = "/teams";

/// The href of the nav link that a page of a team or of a board belongs to
/// (KAIROS-T-0858). `None` for each other page: its link matches by path.
///
/// - A team of the person (`mine`, slugs): the link of the team.
/// - The team of an initiative or a strategy board: the link of the board.
/// - Each other team, and the directory: "All teams".
///
/// A board that no tabs named yet keeps its own path, so the link of an
/// initiative or a strategy board is marked at once. Pure, host-tested.
pub(crate) fn nav_owner(path: &str, opened: Option<&TabsModel>, mine: &[String]) -> Option<String> {
    let mut parts = path.trim_matches('/').split('/');
    // The team of the page, and its tabs when they are known.
    let (team, opened) = match (parts.next()?, parts.next()) {
        ("teams" | "boards", None) => return Some(DIRECTORY.to_string()),
        ("teams", Some(team)) => (team, opened.filter(|model| model.team_slug == team)),
        ("boards", Some(board)) => {
            match opened.filter(|model| model.board_slug.as_deref() == Some(board)) {
                Some(model) => (model.team_slug.as_str(), Some(model)),
                None => return Some(board_href(board)),
            }
        }
        _ => return None,
    };
    if mine.iter().any(|slug| slug == team) {
        return Some(team_board_href(team));
    }
    match opened {
        Some(TabsModel {
            delivery: false,
            board_slug: Some(board),
            ..
        }) => Some(board_href(board)),
        _ => Some(DIRECTORY.to_string()),
    }
}

/// The initiative or strategy board of a team (KAIROS-T-0858). A team names
/// its delivery board only, so the list of boards gives this one. Pure,
/// host-tested.
fn level_board_of<'a>(boards: &'a [data::Board], team_id: &str) -> Option<&'a data::Board> {
    boards.iter().find(|board| {
        board.team_id.as_deref() == Some(team_id)
            && matches!(board.board_level.as_str(), "initiative" | "strategy")
    })
}

async fn load_model(auth: Auth, source: TabsSource) -> Option<TabsModel> {
    match source {
        TabsSource::Board {
            team_id,
            board_slug,
            delivery,
        } => {
            let team: teams_api::Team =
                crate::api::get_json(auth, &format!("/api/teams/{}", encode_component(&team_id)))
                    .await
                    .ok()?;
            Some(TabsModel {
                team_slug: team.slug,
                board_slug: Some(board_slug),
                delivery,
            })
        }
        TabsSource::Team(slug) => {
            let team = teams_api::team_by_slug(auth, &slug).await.ok()?;
            if team.delivery_board_id.is_none() {
                let boards = data::list_boards(auth).await.ok()?;
                if let Some(board) = level_board_of(&boards, &team.id) {
                    return Some(TabsModel {
                        team_slug: team.slug,
                        board_slug: Some(board.slug.clone()),
                        delivery: false,
                    });
                }
            }
            let board = match team.delivery_board_id.as_deref() {
                Some(id) => crate::api::get_json::<data::BoardDetail>(auth, &data::board_path(id))
                    .await
                    .ok(),
                None => None,
            };
            Some(TabsModel {
                team_slug: team.slug,
                // A team with no board is a delivery team with no Board tab.
                delivery: board
                    .as_ref()
                    .is_none_or(|detail| detail.board.board_level == "delivery"),
                board_slug: board.map(|detail| detail.board.slug),
            })
        }
    }
}

/// The tabs. Nothing shows while the team loads, or when the read fails:
/// the page under the tabs is still there.
#[component]
pub(crate) fn TeamTabs(source: TabsSource, active: TeamTab) -> impl IntoView {
    let auth = use_auth();
    let source = StoredValue::new(source);
    let model = LocalResource::new(move || {
        auth.track_session();
        load_model(auth, source.get_value())
    });
    let opened = use_context::<OpenedTeam>();
    Effect::new(move |_| {
        if let (Some(opened), Some(Some(model))) = (opened, model.get()) {
            opened.0.set(Some(model));
        }
    });
    move || {
        model.get().flatten().map(|model| {
            let tabs: Vec<TabItem> = tab_items(&model)
                .into_iter()
                .map(|(tab, href)| TabItem::new(tab.key(), tab.label()).href(href))
                .collect();
            let value = RwSignal::new(active.key().to_string());
            view! {
                <div class="kairos-team-tabs" data-testid="team-tabs">
                    <Tabs tabs value label="Team sections"/>
                </div>
            }
        })
    }
}

/// `/teams/:slug/board`: go to the board of the team. A team with no board
/// goes to its About tab.
#[component]
pub fn TeamBoardRedirect() -> impl IntoView {
    let auth = use_auth();
    let params = use_params_map();
    let navigate = StoredValue::new(use_navigate());
    let model = LocalResource::new(move || {
        auth.track_session();
        let slug = params.read().get("slug").unwrap_or_default();
        async move {
            let target = match load_model(auth, TabsSource::Team(slug.clone())).await {
                Some(model) => tab_items(&model)
                    .into_iter()
                    .next()
                    .map(|(_, href)| href)
                    .unwrap_or_else(|| about_href(&model.team_slug)),
                // An unknown team: its page says so.
                None => about_href(&slug),
            };
            Some(target)
        }
    });
    Effect::new(move |_| {
        if let Some(Some(href)) = model.get() {
            navigate.with_value(|go| {
                go(
                    &href,
                    NavigateOptions {
                        replace: true,
                        ..Default::default()
                    },
                )
            });
        }
    });
    view! { <Loading label="Opening the board…"/> }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(model: &TabsModel) -> Vec<(&'static str, String)> {
        tab_items(model)
            .into_iter()
            .map(|(tab, href)| (tab.label(), href))
            .collect()
    }

    /// KAIROS-T-0833: Board is first, and each tab has its own address.
    #[test]
    fn a_delivery_team_has_four_tabs_with_board_first() {
        let model = TabsModel {
            team_slug: "web".into(),
            board_slug: Some("web-delivery".into()),
            delivery: true,
        };
        assert_eq!(
            keys(&model),
            vec![
                ("Board", "/boards/web-delivery".to_string()),
                ("Stand-up", "/teams/web/standup".to_string()),
                ("Docs", "/teams/web/docs".to_string()),
                ("About", "/teams/web".to_string()),
            ]
        );
        assert_eq!(team_board_href("web"), "/teams/web/board");
    }

    #[test]
    fn a_team_with_no_board_has_no_board_tab() {
        let model = TabsModel {
            team_slug: "guild".into(),
            board_slug: None,
            delivery: true,
        };
        assert_eq!(
            keys(&model)
                .iter()
                .map(|(label, _)| *label)
                .collect::<Vec<_>>(),
            vec!["Stand-up", "Docs", "About"]
        );
    }

    fn opened(team: &str, board: &str, delivery: bool) -> TabsModel {
        TabsModel {
            team_slug: team.into(),
            board_slug: Some(board.into()),
            delivery,
        }
    }

    /// KAIROS-T-0858: each tab of a team of the person marks the team, also
    /// when the slug of the board is not the slug of the team.
    #[test]
    fn each_tab_of_my_team_belongs_to_the_team() {
        let mine = vec!["web".to_string()];
        let model = opened("web", "web-delivery", true);
        for path in [
            "/boards/web-delivery",
            "/teams/web",
            "/teams/web/docs",
            "/teams/web/standup",
            "/teams/web/pages/charter",
        ] {
            assert_eq!(
                nav_owner(path, Some(&model), &mine).as_deref(),
                Some("/teams/web/board"),
                "{path}"
            );
        }
        // The address of a page of the team names it: no tabs are needed.
        assert_eq!(
            nav_owner("/teams/web", None, &mine).as_deref(),
            Some("/teams/web/board")
        );
    }

    #[test]
    fn the_directory_and_each_other_team_belong_to_all_teams() {
        let mine = vec!["web".to_string()];
        let model = opened("platform", "platform-delivery", true);
        for path in [
            "/teams",
            "/boards",
            "/teams/platform",
            "/teams/platform/docs",
            "/boards/platform-delivery",
        ] {
            assert_eq!(
                nav_owner(path, Some(&model), &mine).as_deref(),
                Some("/teams"),
                "{path}"
            );
        }
    }

    #[test]
    fn the_tabs_of_a_level_board_belong_to_the_board() {
        let model = opened("initiative-initiatives", "initiatives", false);
        for path in ["/boards/initiatives", "/teams/initiative-initiatives/docs"] {
            assert_eq!(
                nav_owner(path, Some(&model), &[]).as_deref(),
                Some("/boards/initiatives"),
                "{path}"
            );
        }
        // Before the tabs load, and with the tabs of a different team.
        let other = opened("web", "web-delivery", true);
        for before in [None, Some(&other)] {
            assert_eq!(
                nav_owner("/boards/initiatives", before, &[]).as_deref(),
                Some("/boards/initiatives")
            );
        }
    }

    /// KAIROS-T-0858: a team names its delivery board only. The board of an
    /// initiative or a strategy team comes from the list of boards.
    #[test]
    fn the_level_board_of_a_team_comes_from_the_list() {
        let board = |slug: &str, level: &str, team: Option<&str>| data::Board {
            id: format!("id-{slug}"),
            name: slug.into(),
            slug: slug.into(),
            board_level: level.into(),
            team_id: team.map(Into::into),
            size_warning: None,
        };
        let boards = vec![
            board("web-adrs", "adr", Some("web")),
            board("orphan", "strategy", None),
            board("initiatives", "initiative", Some("initiatives-team")),
        ];
        assert_eq!(
            level_board_of(&boards, "initiatives-team").map(|b| b.slug.as_str()),
            Some("initiatives")
        );
        assert_eq!(level_board_of(&boards, "web"), None);
    }

    #[test]
    fn a_page_of_no_team_has_no_owner() {
        for path in ["/", "/standups", "/items/WEB-T-0001", "/admin/teams"] {
            assert_eq!(nav_owner(path, None, &[]), None, "{path}");
        }
    }

    /// The team of an initiative or a strategy board has no people of its
    /// own: Board and Docs.
    #[test]
    fn the_team_of_a_level_board_has_board_and_docs() {
        let model = TabsModel {
            team_slug: "initiative-initiatives".into(),
            board_slug: Some("initiatives".into()),
            delivery: false,
        };
        assert_eq!(
            keys(&model),
            vec![
                ("Board", "/boards/initiatives".to_string()),
                ("Docs", "/teams/initiative-initiatives/docs".to_string()),
            ]
        );
    }
}
