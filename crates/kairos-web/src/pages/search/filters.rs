//! The filter rail of the search page (KAIROS-T-0859, KAIROS-D-0024). The
//! filters are in groups. A group with no value is one closed line, so the
//! results are beside the query and not below a form.

use leptos::prelude::*;

use super::url::SearchState;

/// One group of the rail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FilterGroup {
    Type,
    Place,
    People,
    Dates,
    Metadata,
    Reach,
    Order,
}

impl FilterGroup {
    const ALL: [FilterGroup; 7] = [
        FilterGroup::Type,
        FilterGroup::Place,
        FilterGroup::People,
        FilterGroup::Dates,
        FilterGroup::Metadata,
        FilterGroup::Reach,
        FilterGroup::Order,
    ];

    fn title(self) -> &'static str {
        match self {
            FilterGroup::Type => "Type",
            FilterGroup::Place => "Board and repository",
            FilterGroup::People => "People",
            FilterGroup::Dates => "Dates",
            FilterGroup::Metadata => "Metadata",
            FilterGroup::Reach => "Reachable from an item",
            FilterGroup::Order => "Order and page size",
        }
    }

    /// The hook of the specs.
    fn key(self) -> &'static str {
        match self {
            FilterGroup::Type => "type",
            FilterGroup::Place => "place",
            FilterGroup::People => "people",
            FilterGroup::Dates => "dates",
            FilterGroup::Metadata => "metadata",
            FilterGroup::Reach => "reach",
            FilterGroup::Order => "order",
        }
    }

    /// The number of the filters of the group that have a value. Pure,
    /// host-tested.
    fn values(self, state: &SearchState) -> usize {
        let texts = |texts: &[&String]| texts.iter().filter(|text| !text.is_empty()).count();
        match self {
            FilterGroup::Type => {
                [
                    &state.entity_type,
                    &state.task_type,
                    &state.work_class,
                    &state.state,
                ]
                .iter()
                .filter(|words| !words.is_empty())
                .count()
                    + usize::from(state.is_bucket.is_some())
            }
            FilterGroup::Place => {
                texts(&[&state.board, &state.column, &state.team, &state.repository])
            }
            FilterGroup::People => texts(&[&state.claimed_by, &state.owned_by, &state.created_by]),
            FilterGroup::Dates => texts(&[
                &state.created_after,
                &state.created_before,
                &state.updated_after,
                &state.updated_before,
            ]),
            FilterGroup::Metadata => {
                state.metadata.len() + usize::from(!state.metadata_missing.is_empty())
            }
            FilterGroup::Reach => usize::from(state.traverse.is_some()),
            FilterGroup::Order => {
                usize::from(state.sort.is_some()) + usize::from(state.limit.is_some())
            }
        }
    }
}

/// The state with no filter: the text query, the order and the page size
/// stay. Pure, host-tested.
pub(super) fn without_filters(state: &SearchState) -> SearchState {
    SearchState {
        q: state.q.clone(),
        sort: state.sort.clone(),
        limit: state.limit,
        ..SearchState::default()
    }
}

/// True when "Clear" has something to remove. Pure, host-tested.
pub(super) fn has_filters(state: &SearchState) -> bool {
    state.include_deleted
        || FilterGroup::ALL
            .iter()
            .any(|group| *group != FilterGroup::Order && group.values(state) > 0)
}

/// True when a search that changes the values of a group from `before` to
/// `now` ends what the person chose for it. Pure, host-tested.
fn ends_choice(before: usize, now: usize, chosen: Option<bool>) -> bool {
    match chosen {
        Some(true) => before > 0 && now == 0,
        Some(false) => now > before,
        None => false,
    }
}

/// One group: a line with its title and the count of its values, and its
/// fields below the line while it is open. The group is open when the search
/// has a value in it, until the person opens or closes it.
#[component]
pub(super) fn FilterSection(
    group: FilterGroup,
    /// The search that the URL holds: it opens and closes the group.
    #[prop(into)]
    applied: Signal<SearchState>,
    /// The form, also before Search: the count.
    #[prop(into)]
    form: Signal<SearchState>,
    children: Children,
) -> impl IntoView {
    let values = Memo::new(move |_| applied.with(|state| group.values(state)));
    let count = Memo::new(move |_| form.with(|state| group.values(state)));
    // What the person chose; `None` until the first click.
    let chosen = RwSignal::new(None::<bool>);
    let open = Memo::new(move |_| chosen.get().unwrap_or(values.get() > 0));
    // A filter that works is in sight, and a group that lost its last value
    // is closed again.
    Effect::new(move |before: Option<usize>| {
        let now = values.get();
        if before.is_some_and(|before| ends_choice(before, now, chosen.get_untracked())) {
            chosen.set(None);
        }
        now
    });
    let expanded = move || open.get().to_string();
    view! {
        <section class="kairos-filter" data-filter=group.key() data-open=expanded>
            <button
                type="button"
                class="kairos-filter__head"
                aria-expanded=expanded
                on:click=move |_| chosen.set(Some(!open.get_untracked()))
            >
                <span>{group.title()}</span>
                {move || (count.get() > 0).then(|| view! {
                    <span class="kairos-filter__count">{count.get()}</span>
                })}
                <span class="kairos-filter__arrow" aria-hidden="true">
                    {move || if open.get() { "▾" } else { "▸" }}
                </span>
            </button>
            <div
                class="kairos-filter__body"
                style:display=move || if open.get() { "" } else { "none" }
            >
                {children()}
            </div>
        </section>
    }
}

#[cfg(test)]
mod tests {
    use super::super::url::TraverseState;
    use super::*;

    fn full() -> SearchState {
        SearchState {
            q: "invoice".into(),
            entity_type: vec!["task".into()],
            task_type: vec!["bug".into(), "spike".into()],
            is_bucket: Some(false),
            board: "web-delivery".into(),
            column: "Todo".into(),
            created_by: "me".into(),
            updated_after: "2026-01-01".into(),
            metadata: vec![("priority".into(), "high".into())],
            metadata_missing: vec!["estimate".into()],
            traverse: Some(TraverseState::default()),
            sort: Some(("title".into(), "asc".into())),
            limit: Some(5),
            include_deleted: true,
            ..SearchState::default()
        }
    }

    /// A group with no value is closed, so each count of an empty state,
    /// and of a text query alone, is 0.
    #[test]
    fn a_text_query_alone_opens_no_group() {
        let state = SearchState {
            q: "invoice".into(),
            ..SearchState::default()
        };
        for group in FilterGroup::ALL {
            assert_eq!(group.values(&state), 0, "{group:?}");
        }
        assert!(!has_filters(&state));
    }

    #[test]
    fn each_group_counts_its_filters() {
        let counts: Vec<usize> = FilterGroup::ALL
            .iter()
            .map(|group| group.values(&full()))
            .collect();
        assert_eq!(counts, vec![3, 2, 1, 1, 2, 1, 2]);
    }

    /// "Clear", Back and "Any" close a group that the person opened. A new
    /// value opens one that the person closed.
    #[test]
    fn a_search_ends_the_choice_of_the_person() {
        assert!(ends_choice(1, 0, Some(true)));
        assert!(ends_choice(0, 1, Some(false)));
        // An empty group that the person opened stays open over a search.
        assert!(!ends_choice(0, 0, Some(true)));
        // A group with a value that the person closed stays closed.
        assert!(!ends_choice(1, 1, Some(false)));
        assert!(!ends_choice(1, 0, None));
    }

    #[test]
    fn clear_keeps_the_query_and_the_order() {
        let cleared = without_filters(&full());
        assert_eq!(cleared.q, "invoice");
        assert_eq!(cleared.sort, Some(("title".into(), "asc".into())));
        assert_eq!(cleared.limit, Some(5));
        assert!(!has_filters(&cleared));
        assert_eq!(FilterGroup::Order.values(&cleared), 2);
    }

    /// "Include work that has been put away" is not in a group, and
    /// "Clear" removes it too.
    #[test]
    fn put_away_work_alone_is_a_filter() {
        let state = SearchState {
            include_deleted: true,
            ..SearchState::default()
        };
        assert!(has_filters(&state));
        assert!(!has_filters(&without_filters(&state)));
    }
}
