//! The "for me" page at `/` (KAIROS-T-0490, COLLIERY-I-0624): the work of
//! the signed-in person, from `GET /api/me/work`.
//!
//! Three lanes: Initiatives (the strategies and the initiatives that the
//! person owns), Tasks (the tasks that the person or an agent key of the
//! person claims, the tasks under the initiatives of the person, and the
//! tasks that these block) and Created by me (KAIROS-T-0804: the items
//! that the person created; collapsed when the page loads). Each lane has
//! three columns: Todo, Active and Blocked. The server decides the state
//! of each item; the page only puts each card in its column.
//!
//! A card links to its item, and names its board, its claimant or owner,
//! and its open blockers. The page reads the work again on each item event
//! of the organization (`/ws/events`) and on each reconnect.

use aurora_dark::components::{
    Button, Empty, ErrorState, Group, Loading, PageHeader, Pill, Stack, Text,
};
use aurora_dark::tokens::{ApiError, token};
use leptos::prelude::*;
use serde::Deserialize;

use super::card::{CardCode, CardWho};
use super::item::api::Family;
use super::level_mark::LevelMark;
use crate::auth::{Auth, use_auth};

/// mirror of: `kairos_client::types::TaskClaim` (partial).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct WorkClaim {
    pub display_name: String,
    #[serde(default)]
    pub agent: bool,
}

/// mirror of: `kairos_client::types::ItemOwner` (partial).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct WorkOwner {
    pub display_name: String,
}

/// mirror of: `kairos_client::types_work::WorkBoard` (partial).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct WorkBoard {
    pub slug: String,
    pub name: String,
}

/// mirror of: `kairos_client::types_work::WorkBlocker`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct WorkBlocker {
    pub short_code: String,
    pub title: String,
}

/// mirror of: `kairos_client::types_work::WorkReminder` (partial).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct WorkReminder {
    pub id: String,
    pub text: String,
}

/// mirror of: `kairos_client::types_work::WorkItem` (partial).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct WorkItem {
    pub short_code: String,
    pub title: String,
    pub entity_type: String,
    pub state: String,
    pub board: WorkBoard,
    pub column_name: String,
    #[serde(default)]
    pub claim: Option<WorkClaim>,
    #[serde(default)]
    pub owner: Option<WorkOwner>,
    #[serde(default)]
    pub blockers: Vec<WorkBlocker>,
    #[serde(default)]
    pub reminders: Vec<WorkReminder>,
}

/// mirror of: `kairos_client::types_work::MyWork`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct MyWork {
    pub initiatives: Vec<WorkItem>,
    pub tasks: Vec<WorkItem>,
    /// KAIROS-T-0804: absent from the answer of a stand-up.
    #[serde(default)]
    pub created: Vec<WorkItem>,
}

const WORK: &str = "/api/me/work";

async fn work(auth: Auth) -> Result<MyWork, ApiError> {
    crate::api::get_json(auth, WORK).await
}

/// The columns of a lane: `(state, heading)`, in the order of the page.
const COLUMNS: [(&str, &str); 3] = [
    ("todo", "Todo"),
    ("active", "Active"),
    ("blocked", "Blocked"),
];

/// The items of a lane in each column, in the order of [`COLUMNS`]. An item
/// with a state that the page does not know goes to Todo. Pure,
/// host-tested.
fn columns_of(items: &[WorkItem]) -> [Vec<WorkItem>; 3] {
    let mut out: [Vec<WorkItem>; 3] = Default::default();
    for item in items {
        let index = COLUMNS
            .iter()
            .position(|(state, _)| *state == item.state)
            .unwrap_or(0);
        out[index].push(item.clone());
    }
    out
}

/// Who has the item: the name and the hover text. The claimant of a task
/// ("(agent)" when an agent key made the claim), or the owner. `None` when
/// nobody has it, and when the person is `about`: the page is about that
/// person, so the card does not name them again (KAIROS-T-0830). Pure,
/// host-tested.
fn who(item: &WorkItem, about: Option<&str>) -> Option<(String, String)> {
    let (name, tip) = if let Some(claim) = &item.claim {
        let tip = if claim.agent {
            format!("{} (agent) has the claim.", claim.display_name)
        } else {
            format!("{} has the claim.", claim.display_name)
        };
        (claim.display_name.clone(), tip)
    } else {
        let owner = item.owner.as_ref()?;
        (
            owner.display_name.clone(),
            format!("{} is the owner.", owner.display_name),
        )
    };
    (about != Some(name.as_str())).then_some((name, tip))
}

/// The flight level of an item of the page, for its square.
fn family_of(entity_type: &str) -> Family {
    match entity_type {
        "strategy" => Family::Strategy,
        "initiative" => Family::Initiative,
        _ => Family::Task,
    }
}

/// What the button "Done" of a reminder does. The "for me" page gives it
/// as a context. A stand-up gives none, so its cards have no button.
#[derive(Clone, Copy)]
struct ReminderDone(Callback<String>);

/// One card of the page (KAIROS-T-0830): the title (the link to the item),
/// then one quiet line: the flight-level square, the full code (the page
/// mixes boards), who has it when that is not the person of the page, and
/// the board and the column. Then the open blockers.
#[component]
pub(super) fn WorkCard(
    item: WorkItem,
    #[prop(optional_no_strip)] about: Option<String>,
    /// Mark a card in the state Blocked: a list with no columns needs it
    /// (KAIROS-T-0838).
    #[prop(optional)]
    mark_blocked: bool,
    /// The slugs of the teams to name (KAIROS-T-0914): the stand-up of a
    /// stream mixes teams.
    #[prop(optional)]
    teams: Vec<String>,
) -> impl IntoView {
    let holder = who(&item, about.as_deref());
    let reminder_done = use_context::<ReminderDone>();
    let WorkItem {
        short_code,
        title,
        entity_type,
        state,
        board,
        column_name,
        blockers,
        reminders,
        ..
    } = item;
    let href = format!("/items/{short_code}");
    let code_attr = short_code.clone();
    let place = format!("{} / {column_name}", board.name);
    let blocked = mark_blocked && state == "blocked";
    view! {
        <article class="kairos-card" data-testid="work-card"
            data-code=code_attr data-state=state>
            <a class="kairos-card__title" href=href>{title}</a>
            <div class="kairos-card__line">
                <LevelMark family=family_of(&entity_type)/>
                <CardCode code=short_code/>
                {holder.map(|(name, tip)| view! {
                    <span class="kairos-card__claim" data-testid="work-holder">
                        <CardWho name tip/>
                    </span>
                })}
                <span data-testid="work-board" data-board=board.slug>{place}</span>
                {teams.into_iter().map(|slug| {
                    let attr = slug.clone();
                    view! {
                        <span class="kairos-card__team" data-team=attr title="team">{slug}</span>
                    }
                }).collect_view()}
                {blocked.then(|| view! {
                    <span data-testid="work-blocked"><Pill color=token::GOLD>"Blocked"</Pill></span>
                })}
            </div>
            {(!reminders.is_empty()).then(|| view! {
                <Stack gap="xs">
                    {reminders.into_iter().map(|reminder| {
                        let done = reminder_done.map(|ReminderDone(done)| {
                            let id = reminder.id.clone();
                            view! {
                                <span data-testid="work-reminder-done">
                                    <Button
                                        variant="default"
                                        size="xs"
                                        on_click=Callback::new(move |_| done.run(id.clone()))
                                    >
                                        "Done"
                                    </Button>
                                </span>
                            }
                        });
                        view! {
                            <Group gap="xs">
                                <span data-testid="work-reminder" title=reminder.text.clone()>
                                    <Pill color=token::GOLD>
                                        {format!("reminder: {}", reminder.text)}
                                    </Pill>
                                </span>
                                {done}
                            </Group>
                        }
                    }).collect_view()}
                </Stack>
            })}
            {(!blockers.is_empty()).then(|| view! {
                <Stack gap="xs">
                    {blockers.into_iter().map(|blocker| {
                        let href = format!("/items/{}", blocker.short_code);
                        view! {
                            <a class="kairos-card__blocks" data-testid="work-blocker"
                                href=href title=blocker.title>
                                <Pill color=token::GOLD>
                                    {format!("blocked by {}", blocker.short_code)}
                                </Pill>
                            </a>
                        }
                    }).collect_view()}
                </Stack>
            })}
        </article>
    }
}

/// One lane: a heading and the three columns of [`COLUMNS`].
///
/// With `open`, the heading is a button that opens and closes the lane
/// (KAIROS-T-0804). The page holds the signal, so the lane stays open or
/// closed when the page reads the work again.
#[component]
pub(super) fn WorkLane(
    #[prop(into)] title: String,
    testid: &'static str,
    items: Vec<WorkItem>,
    #[prop(optional)] open: Option<RwSignal<bool>>,
    /// The person that the lane is about (KAIROS-T-0830): a card does not
    /// name that person again.
    #[prop(optional_no_strip)]
    about: Option<String>,
) -> impl IntoView {
    let about = StoredValue::new(about);
    let count = items.len();
    let columns = columns_of(&items);
    let shown = move || open.is_none_or(|open| open.get());
    let heading = match open {
        None => view! {
            <Group gap="xs">
                <Text bright=true bold=true>{title}</Text>
                <Text dimmed=true size="xs">{count.to_string()}</Text>
            </Group>
        }
        .into_any(),
        Some(open) => {
            let label = StoredValue::new(title.clone());
            view! {
                <button
                    type="button"
                    class="kairos-board__lane-toggle"
                    data-testid="lane-toggle"
                    aria-expanded=move || open.get().to_string()
                    aria-label=move || {
                        let verb = if open.get() { "Collapse" } else { "Expand" };
                        format!("{verb} the lane {}", label.get_value())
                    }
                    on:click=move |_| open.update(|o| *o = !*o)
                >
                    <Group gap="xs">
                        <span aria-hidden="true">{move || if open.get() { "▾" } else { "▸" }}</span>
                        <Text bright=true bold=true>{title}</Text>
                        <Text dimmed=true size="xs">{count.to_string()}</Text>
                    </Group>
                </button>
            }
            .into_any()
        }
    };
    view! {
        <section data-testid=testid data-open=move || shown().to_string()>
            <Stack gap="xs">
                {heading}
                <div class="kairos-board"
                    style:display=move || if shown() { "" } else { "none" }>
                    {COLUMNS.iter().zip(columns).map(|((state, heading), cards)| {
                        let size = cards.len().to_string();
                        view! {
                            <section class="kairos-board__column" data-column=*state>
                                <header class="kairos-board__column-head">
                                    <Group gap="xs">
                                        <Text bright=true bold=true size="sm">{*heading}</Text>
                                        <Text dimmed=true size="xs">{size}</Text>
                                    </Group>
                                </header>
                                <div class="kairos-board__cards">
                                    <Stack gap="xs">
                                        {cards.is_empty().then(|| view! {
                                            <Text dimmed=true size="xs">"No items in this column."</Text>
                                        })}
                                        {cards.into_iter().map(|item| {
                                            let about = about.get_value();
                                            view! { <WorkCard item about/> }
                                        }).collect_view()}
                                    </Stack>
                                </div>
                            </section>
                        }
                    }).collect_view()}
                </div>
            </Stack>
        </section>
    }
}

/// The items of a stand-up stop (KAIROS-T-0838, KAIROS-A-0093): the items
/// in the state Active, then those in the state Blocked, each in the
/// order of the answer. An item in Todo is not at the stop. Pure,
/// host-tested.
pub(super) fn stop_items(items: &[WorkItem]) -> Vec<WorkItem> {
    ["active", "blocked"]
        .into_iter()
        .flat_map(|state| {
            items
                .iter()
                .filter(move |item| item.state == state)
                .cloned()
        })
        .collect()
}

/// One list of a stand-up stop: a label with a count, then the cards. It
/// renders nothing with no item.
#[component]
fn StopGroup(
    label: &'static str,
    testid: &'static str,
    items: Vec<WorkItem>,
    about: Option<String>,
) -> impl IntoView {
    (!items.is_empty()).then(|| {
        let count = items.len().to_string();
        view! {
            <section data-testid=testid>
                <Stack gap="xs">
                    <Group gap="xs">
                        <Text bright=true bold=true size="sm">{label}</Text>
                        <Text dimmed=true size="xs">{count}</Text>
                    </Group>
                    {items.into_iter().map(|item| {
                        let about = about.clone();
                        view! { <WorkCard item about mark_blocked=true/> }
                    }).collect_view()}
                </Stack>
            </section>
        }
    })
}

/// The work of one person at a stand-up stop (KAIROS-T-0838,
/// KAIROS-A-0093): the Active and the Blocked initiatives, then the Active
/// and the Blocked tasks, as two short lists with no columns. `about`: the
/// person of the stop, whom a card does not name again.
#[component]
pub(super) fn StopWork(
    initiatives: Vec<WorkItem>,
    tasks: Vec<WorkItem>,
    #[prop(optional_no_strip)] about: Option<String>,
) -> impl IntoView {
    let initiatives = stop_items(&initiatives);
    let tasks = stop_items(&tasks);
    let nothing = initiatives.is_empty() && tasks.is_empty();
    view! {
        <div class="kairos-stop" data-testid="standup-work">
            <Stack gap="md">
                {nothing.then(|| view! {
                    <span data-testid="standup-person-empty">
                        <Text dimmed=true size="sm">"Nothing Active."</Text>
                    </span>
                })}
                <StopGroup label="Initiatives" testid="standup-initiatives" items=initiatives
                    about=about.clone()/>
                <StopGroup label="Tasks" testid="standup-tasks" items=tasks about/>
            </Stack>
        </div>
    }
}

/// The columns of the one board of the page (KAIROS-T-0834), as
/// `(index in [`COLUMNS`], state, heading)`: Active is first, because that
/// is where the attention of the person goes.
const BOARD_COLUMNS: [(usize, &str, &str); 3] = [
    (1, "active", "Active"),
    (0, "todo", "Todo"),
    (2, "blocked", "Blocked"),
];

/// One group of a column of the board: a small label, then the cards. It
/// renders nothing with no item.
#[component]
fn BoardGroup(
    label: &'static str,
    testid: &'static str,
    items: Vec<WorkItem>,
    about: Option<String>,
) -> impl IntoView {
    (!items.is_empty()).then(|| {
        view! {
            <div data-testid=testid>
                <Stack gap="xs">
                    <span class="kairos-forme__label">{label}</span>
                    {items.into_iter().map(|item| {
                        let about = about.clone();
                        view! { <WorkCard item about/> }
                    }).collect_view()}
                </Stack>
            </div>
        }
    })
}

/// The one board of the page (KAIROS-T-0834, KAIROS-D-0024): the
/// initiatives and the tasks of the person share the columns, with a
/// label between them. Active is first and wide. A column with no item is
/// narrow.
#[component]
fn MyBoard(
    initiatives: Vec<WorkItem>,
    tasks: Vec<WorkItem>,
    about: Option<String>,
) -> impl IntoView {
    let initiatives = columns_of(&initiatives);
    let tasks = columns_of(&tasks);
    view! {
        <div class="kairos-board kairos-forme" data-testid="for-me-board">
            {BOARD_COLUMNS.iter().map(|(index, state, heading)| {
                let column_initiatives = initiatives[*index].clone();
                let column_tasks = tasks[*index].clone();
                let size = column_initiatives.len() + column_tasks.len();
                let empty = size == 0;
                let about_initiatives = about.clone();
                let about_tasks = about.clone();
                view! {
                    <section
                        class="kairos-board__column kairos-forme__column"
                        class:kairos-forme__column--wide=*state == "active"
                        class:kairos-board__column--narrow=empty
                        data-column=*state
                    >
                        <header class="kairos-board__column-head">
                            <Group gap="xs">
                                <Text bright=true bold=true size="sm">{*heading}</Text>
                                <Text dimmed=true size="xs">{size.to_string()}</Text>
                            </Group>
                        </header>
                        <div class="kairos-board__cards">
                            <Stack gap="sm">
                                {empty.then(|| view! {
                                    <Text dimmed=true size="xs">"No items."</Text>
                                })}
                                <BoardGroup label="Initiatives" testid="for-me-initiatives"
                                    items=column_initiatives about=about_initiatives/>
                                <BoardGroup label="Tasks" testid="for-me-tasks"
                                    items=column_tasks about=about_tasks/>
                            </Stack>
                        </div>
                    </section>
                }
            }).collect_view()}
        </div>
    }
}

/// The page when the person has no work: what to do next.
#[component]
fn NoWork() -> impl IntoView {
    view! {
        <div data-testid="for-me-empty">
            <Stack gap="sm">
                <Empty
                    message="You have no work in Kairos now."
                    hint="Open the board of your team and move a task to Active: the task is \
                          then yours. Or claim an initiative that has no owner. Your agent's \
                          claims show here too."
                />
                <Group gap="sm">
                    <Button variant="default" size="xs" href="/boards">"Open the boards"</Button>
                    <Button variant="subtle" size="xs" href="/search">"Search the work"</Button>
                </Group>
            </Stack>
        </div>
    }
}

/// How long the page waits after an event before it reads again
/// (KAIROS-T-0617): a burst of events is one read.
pub(super) const DEBOUNCE_MS: u64 = 250;

/// The debounce of the live refetch (KAIROS-T-0617): `arm` says whether to
/// start the timer (false while one runs), `fire` ends it. Pure, host-tested.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Debounce {
    armed: bool,
}

impl Debounce {
    /// An event came. `true`: start the timer. `false`: one runs already.
    pub(super) fn arm(&mut self) -> bool {
        !std::mem::replace(&mut self.armed, true)
    }

    /// The timer fired: the next event starts a new one.
    pub(super) fn fire(&mut self) {
        self.armed = false;
    }
}

/// `/`: the work of the signed-in person.
#[component]
pub fn ForMePage() -> impl IntoView {
    let auth = use_auth();
    let reload = RwSignal::new(0u32);
    // KAIROS-T-0617: one read at a time, and a burst of events is one read.
    // The gate (the board's, `data::RefetchGate`) merges the events that
    // come during a read into one more read; the debounce waits 250 ms
    // after an event before it asks, so N events in a burst ask once.
    let gate = StoredValue::new(super::boards::data::RefetchGate::default());
    let debounce = StoredValue::new(Debounce::default());
    let my_work = LocalResource::new(move || {
        auth.track_session();
        reload.get();
        async move {
            gate.update_value(|g| g.started());
            let result = work(auth).await;
            if gate.try_update_value(|g| g.finished()).unwrap_or(false) {
                reload.try_update(|n| *n += 1);
            }
            result
        }
    });
    let me = crate::app::use_whoami();
    let ask = move || {
        let now = gate.try_update_value(|g| g.request()).unwrap_or(false);
        if now {
            reload.try_update(|n| *n += 1);
        }
    };
    // Live: each item event of the organization, and each reconnect, reads
    // the work again, through the debounce and the gate.
    let guard = super::boards::live::subscribe_all_events(auth, move |_| {
        if debounce.try_update_value(Debounce::arm).unwrap_or(false) {
            set_timeout(
                move || {
                    debounce.try_update_value(Debounce::fire);
                    ask();
                },
                std::time::Duration::from_millis(DEBOUNCE_MS),
            );
        }
    });
    let live_guard: StoredValue<Option<super::boards::live::LiveBoardGuard>, LocalStorage> =
        StoredValue::new_local(Some(guard));
    on_cleanup(move || live_guard.set_value(None));
    // A reminder that is due, or that changes, is an event of the person.
    let person_guard: StoredValue<Option<super::boards::live::LiveBoardGuard>, LocalStorage> =
        StoredValue::new_local(Some(super::boards::live::subscribe_person_events(
            auth, ask,
        )));
    on_cleanup(move || person_guard.set_value(None));
    // The button "Done" of a reminder. The page reads the work again after
    // the call; a refusal shows above the board.
    let reminder_error = RwSignal::new(None::<ApiError>);
    provide_context(ReminderDone(Callback::new(move |id: String| {
        leptos::task::spawn_local(async move {
            let path = format!("/api/reminders/{id}/done");
            let result = crate::api::post_empty::<serde_json::Value>(auth, &path).await;
            reminder_error.set(result.err());
            ask();
        });
    })));
    // KAIROS-T-0804: the items that the person created are closed when the
    // page loads. The page holds the state, so a read of the work keeps it.
    // KAIROS-T-0834: a link in the header opens them; they are not a block
    // of the page.
    let created_open = RwSignal::new(false);
    let created_count = Memo::new(move |_| {
        my_work
            .get()
            .and_then(Result::ok)
            .map_or(0, |work| work.created.len())
    });
    let header_right: Children = Box::new(move || {
        view! {
            {move || (created_count.get() > 0).then(|| view! {
                <span data-testid="for-me-created-link">
                    <Button
                        variant="default"
                        size="xs"
                        on_click=Callback::new(move |_| created_open.update(|open| *open = !*open))
                    >
                        {move || format!("Created by me · {}", created_count.get())}
                    </Button>
                </span>
            })}
        }
        .into_any()
    });

    view! {
        <PageHeader title="For me" sub="Your initiatives and your tasks that are not done."
            right=header_right/>
        <div data-testid="for-me">
            {move || reminder_error.get().map(|error| view! { <ErrorState error/> })}
            {move || match my_work.get() {
                None => view! { <Loading/> }.into_any(),
                Some(Err(error)) => view! {
                    <ErrorState error on_retry=Callback::new(move |_| reload.update(|n| *n += 1))/>
                }.into_any(),
                // The items that the person created are not work that the
                // person holds: with no initiative and no task, the page
                // says so, and the lane "Created by me" still shows.
                Some(Ok(work)) if work.initiatives.is_empty() && work.tasks.is_empty() => {
                    view! {
                        <Stack gap="lg">
                            <NoWork/>
                            {move || {
                                let created = work.created.clone();
                                (created_open.get() && !created.is_empty()).then(|| view! {
                                    <WorkLane title="Created by me" testid="for-me-created"
                                        items=created/>
                                })
                            }}
                        </Stack>
                    }.into_any()
                }
                Some(Ok(work)) => {
                    // KAIROS-T-0830: the page is about the person, so a
                    // card names only a different person.
                    let me = me.get().and_then(Result::ok).map(|me| me.user.display_name);
                    view! {
                        <Stack gap="lg">
                            <MyBoard initiatives=work.initiatives tasks=work.tasks about=me.clone()/>
                            {move || {
                                let created = work.created.clone();
                                let me = me.clone();
                                (created_open.get() && !created.is_empty()).then(|| view! {
                                    <WorkLane title="Created by me" testid="for-me-created"
                                        items=created about=me/>
                                })
                            }}
                        </Stack>
                    }.into_any()
                }
            }}
            // KAIROS-T-0763: the items that the person watches.
            <super::watching::WatchingLane reload/>
        </div>
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_burst_of_events_arms_one_timer() {
        let mut debounce = super::Debounce::default();
        assert!(debounce.arm(), "the first event starts the timer");
        assert!(!debounce.arm(), "the second does not");
        assert!(!debounce.arm());
        debounce.fire();
        assert!(debounce.arm(), "after the timer, the next event starts one");
    }

    use super::*;

    /// KAIROS-T-0838: a stand-up stop has the Active items, then the
    /// Blocked items, and no Todo item.
    #[test]
    fn a_stop_has_the_active_then_the_blocked_items() {
        let items = vec![
            item("WEB-T-0001", "todo"),
            item("WEB-T-0002", "blocked"),
            item("WEB-T-0003", "active"),
            item("WEB-T-0004", "active"),
        ];
        let codes: Vec<String> = stop_items(&items)
            .into_iter()
            .map(|item| item.short_code)
            .collect();
        assert_eq!(codes, vec!["WEB-T-0003", "WEB-T-0004", "WEB-T-0002"]);
        assert!(stop_items(&[item("WEB-T-0001", "todo")]).is_empty());
    }

    fn item(code: &str, state: &str) -> WorkItem {
        WorkItem {
            short_code: code.into(),
            title: "A title".into(),
            entity_type: "task".into(),
            state: state.into(),
            board: WorkBoard {
                slug: "web-delivery".into(),
                name: "Web".into(),
            },
            column_name: "Todo".into(),
            claim: None,
            owner: None,
            blockers: Vec::new(),
            reminders: Vec::new(),
        }
    }

    #[test]
    fn each_state_has_its_column() {
        let [todo, active, blocked] = columns_of(&[
            item("WEB-T-0001", "active"),
            item("WEB-T-0002", "blocked"),
            item("WEB-T-0003", "todo"),
            item("WEB-T-0004", "later"),
        ]);
        let codes = |items: &[WorkItem]| -> Vec<String> {
            items.iter().map(|i| i.short_code.clone()).collect()
        };
        assert_eq!(codes(&todo), vec!["WEB-T-0003", "WEB-T-0004"]);
        assert_eq!(codes(&active), vec!["WEB-T-0001"]);
        assert_eq!(codes(&blocked), vec!["WEB-T-0002"]);
    }

    #[test]
    fn the_chip_names_the_claimant_or_the_owner() {
        let mut task = item("WEB-T-0001", "active");
        assert_eq!(who(&task, None), None);
        task.claim = Some(WorkClaim {
            display_name: "Robin".into(),
            agent: true,
        });
        assert_eq!(
            who(&task, None),
            Some((
                "Robin".to_string(),
                "Robin (agent) has the claim.".to_string()
            ))
        );
        // KAIROS-T-0830: the page of Robin does not name Robin again.
        assert_eq!(who(&task, Some("Robin")), None);
        assert!(who(&task, Some("Sam")).is_some());
        let mut initiative = item("DEMO-I-0001", "todo");
        initiative.owner = Some(WorkOwner {
            display_name: "Sam".into(),
        });
        assert_eq!(
            who(&initiative, None),
            Some(("Sam".to_string(), "Sam is the owner.".to_string()))
        );
        assert_eq!(family_of("initiative"), Family::Initiative);
        assert_eq!(family_of("task"), Family::Task);
    }

    #[test]
    fn the_answer_of_the_server_parses() {
        let work: MyWork = serde_json::from_value(serde_json::json!({
            "initiatives": [],
            "tasks": [{
                "id": "x", "short_code": "WEB-T-0001", "title": "T", "entity_type": "task",
                "state": "blocked", "reasons": ["claimed"],
                "board": {"id": "b", "slug": "web-delivery", "name": "Web"},
                "column_id": "c", "column_name": "Active",
                "claim": {"user_id": "u", "display_name": "Robin", "agent": false,
                          "claimed_at": "2026-10-15T00:00:00Z"},
                "blockers": [{"short_code": "WEB-T-0002", "title": "B"}]
            }]
        }))
        .expect("parses");
        assert_eq!(work.tasks[0].blockers[0].short_code, "WEB-T-0002");
        assert_eq!(work.tasks[0].claim.as_ref().map(|c| c.agent), Some(false));
    }
}
