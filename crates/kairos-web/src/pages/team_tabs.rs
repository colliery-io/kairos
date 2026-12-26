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

/// The tabs of a team, in order, each with its path. A team with no board
/// has no Board tab. The team of an initiative or a strategy board has
/// Board and Docs only. Pure, host-tested.
pub(crate) fn tab_items(model: &TabsModel) -> Vec<(TeamTab, String)> {
    let about = about_href(&model.team_slug);
    let mut tabs = Vec::new();
    if let Some(board) = &model.board_slug {
        tabs.push((
            TeamTab::Board,
            format!("/boards/{}", encode_component(board)),
        ));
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
