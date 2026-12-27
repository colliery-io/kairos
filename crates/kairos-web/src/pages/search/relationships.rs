//! `/search/relationships/:code`: the address that the graph had before it
//! was a tab of the item page (KAIROS-T-0867). An old link goes to the tab,
//! with its trail.

use leptos::prelude::*;
use leptos_router::NavigateOptions;
use leptos_router::hooks::{use_navigate, use_params_map, use_query_map};

use super::graph::trail_of;
use crate::pages::item::graph_href;

/// Go to the Graph tab of the item, in place of this history entry.
#[component]
pub fn RelationshipsPage() -> impl IntoView {
    let params = use_params_map();
    let query = use_query_map();
    let navigate = use_navigate();
    Effect::new(move |_| {
        let code = params.read().get("code").unwrap_or_default().to_uppercase();
        if !code.is_empty() {
            let trail = trail_of(query.read().get("trail").as_deref());
            navigate(
                &graph_href(&code, &trail),
                NavigateOptions {
                    replace: true,
                    ..Default::default()
                },
            );
        }
    });
}
