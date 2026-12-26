//! The columns of a board on `/admin/boards/:board`, as a table with one
//! line for each column (KAIROS-T-0865, KAIROS-D-0024).
//!
//! - The name and the WIP limit edit in place: Enter saves, Escape cancels.
//! - The handle moves a line: by drag, or with the arrow keys.
//! - Rename, Mark done and Remove are in the "More" menu of the line.
//!
//! The page owns [`ColumnsState`]. Each change reads the board again and
//! builds the table again, so an open edit and the focus live outside it.

use aurora_dark::components::{
    Button, ConfirmDialog, Group, Menu, MenuDivider, MenuItem, Panel, Pill, Stack, Table, Text,
    TextInput,
};
use aurora_dark::tokens::token;
use leptos::prelude::*;
use leptos::wasm_bindgen::JsCast;

use super::api::{self, ColumnFlag};
use super::board_policy::ColumnFlagSwitch;
use super::row_list::About;
use super::{MutationOutcome, run_mutation};
use crate::auth::use_auth;

/// The text that says which keys an open field takes.
const KEYS_ID: &str = "column-keys";

/// A cell that edits in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cell {
    Name,
    WipLimit,
}

/// A line on its way to a different place.
#[derive(Clone, Debug, PartialEq)]
struct Dragged {
    column_id: String,
    name: String,
    index: usize,
}

/// What a new read of the board must not lose.
#[derive(Clone, Copy)]
pub(crate) struct ColumnsState {
    /// The cell that a person edits: the id of the column and the cell.
    editing: RwSignal<Option<(String, Cell)>>,
    text: RwSignal<String>,
    /// Why the text of the open cell is not saved.
    error: RwSignal<String>,
    new_name: RwSignal<String>,
    dragged: RwSignal<Option<Dragged>>,
    /// The line under the pointer during a drag.
    over: RwSignal<Option<usize>>,
    /// The column that "Remove" asks about: its id and its name.
    removing: RwSignal<(String, String)>,
    remove_open: RwSignal<bool>,
    /// The element that gets the focus in the next table.
    focus: StoredValue<Option<String>>,
}

impl ColumnsState {
    pub fn new() -> Self {
        Self {
            editing: RwSignal::new(None),
            text: RwSignal::new(String::new()),
            error: RwSignal::new(String::new()),
            new_name: RwSignal::new(String::new()),
            dragged: RwSignal::new(None),
            over: RwSignal::new(None),
            removing: RwSignal::new((String::new(), String::new())),
            remove_open: RwSignal::new(false),
            focus: StoredValue::new(None),
        }
    }

    fn edit(&self, column_id: String, cell: Cell, value: String) {
        self.text.set(value);
        self.error.set(String::new());
        self.editing.set(Some((column_id, cell)));
    }

    /// Close the open cell. The page can be gone when a save ends.
    fn close(&self) {
        self.editing.try_set(None);
        self.error.try_set(String::new());
    }

    fn focus_next(&self, element: String) {
        self.focus.try_set_value(Some(element));
    }
}

fn cell_id(column_id: &str, cell: Cell) -> String {
    match cell {
        Cell::Name => format!("column-name-{column_id}"),
        Cell::WipLimit => format!("column-wip-{column_id}"),
    }
}

fn handle_id(column_id: &str) -> String {
    format!("column-handle-{column_id}")
}

/// Give the focus to an element after the page shows it.
fn focus_soon(element: String) {
    request_animation_frame(move || {
        if let Some(element) = document()
            .get_element_by_id(&element)
            .and_then(|element| element.dyn_into::<web_sys::HtmlElement>().ok())
        {
            let _ = element.focus();
        }
    });
}

/// The WIP limit that a person typed (KAIROS-T-0371): empty removes the
/// limit; else a whole number above 0. Pure, host-tested.
fn parse_wip_limit(text: &str) -> Result<Option<i32>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    match text.parse::<i32>() {
        Ok(limit) if limit > 0 => Ok(Some(limit)),
        _ => Err(format!(
            "The WIP limit {text:?} is not correct. Type a whole number above 0, or clear the \
             field to remove the limit."
        )),
    }
}

/// The position of a new column: after the last one. A removed column
/// leaves a gap in the positions, so the count of the columns is not it.
/// Pure, host-tested.
fn next_position(columns: &[api::BoardColumn]) -> i32 {
    columns
        .iter()
        .map(|column| column.position + 1)
        .max()
        .unwrap_or(0)
}

/// Where a drop on the line `over` puts the line `from`: it takes the place
/// of that line. Pure, host-tested.
fn drop_side(from: usize, over: usize) -> Option<&'static str> {
    match from.cmp(&over) {
        std::cmp::Ordering::Greater => Some("above"),
        std::cmp::Ordering::Less => Some("below"),
        std::cmp::Ordering::Equal => None,
    }
}

/// The columns of the board. The dead-end mark only SUGGESTS the done flag
/// (KAIROS-T-0080): a person marks a column as done.
#[component]
pub(crate) fn ColumnsPanel(
    board_id: String,
    columns: Vec<api::BoardColumn>,
    transitions: Vec<api::BoardTransition>,
    state: ColumnsState,
    busy: RwSignal<bool>,
    outcome: RwSignal<MutationOutcome>,
    reload: RwSignal<u32>,
) -> impl IntoView {
    let auth = use_auth();
    let board = StoredValue::new(board_id);
    let position = next_position(&columns);
    if let Some(element) = state.focus.try_update_value(Option::take).flatten() {
        focus_soon(element);
    }

    let on_add = move |_| {
        let board_id = board.get_value();
        let name = state.new_name.get_untracked();
        run_mutation(
            busy,
            outcome,
            reload,
            format!("Kairos added the column \"{name}\"."),
            async move {
                api::add_column(auth, &board_id, &name, position).await?;
                state.new_name.try_set(String::new());
                Ok(())
            },
        );
    };
    let on_remove = move |()| {
        let board_id = board.get_value();
        let (column_id, name) = state.removing.get_untracked();
        state.remove_open.set(false);
        run_mutation(
            busy,
            outcome,
            reload,
            format!("Kairos removed the column \"{name}\"."),
            async move {
                api::remove_column(auth, &board_id, &column_id)
                    .await
                    .map(|_| ())
            },
        );
    };

    let count = columns.len();
    let rows = columns
        .into_iter()
        .enumerate()
        .map(|(index, column)| {
            let dead_end =
                !column.is_done && !transitions.iter().any(|t| t.from_column_id == column.id);
            view! {
                <ColumnRow board_id=board.get_value() column index count dead_end state
                    busy outcome reload/>
            }
        })
        .collect_view();

    view! {
        <Panel title="Columns">
            <Stack gap="sm">
                <div class="kairos-columns">
                    <Table label="The columns of the board">
                        <thead>
                            <tr>
                                <th aria-label="Move"></th>
                                <th>"Name"</th>
                                <th>"WIP limit"</th>
                                <th>"Gives claims"</th>
                                <th>"Keeps claims"</th>
                                <th>"State"</th>
                                <th aria-label="Actions"></th>
                            </tr>
                        </thead>
                        <tbody>{rows}</tbody>
                    </Table>
                </div>
                <Group align="end" gap="sm">
                    <TextInput value=state.new_name placeholder="New column name"
                        aria_label="New column name"/>
                    <Button on_click=Callback::new(on_add)>"Add column"</Button>
                </Group>
                <About label="About the columns">
                    <Text dimmed=true size="xs" attr:id=KEYS_ID>
                        "Click a name or a WIP limit to change it. Enter saves. Escape cancels."
                    </Text>
                    <Text dimmed=true size="xs">
                        "The board shows the columns in this order, from left to right. To move \
                         a column, drag its handle, or push the up or down arrow key on it."
                    </Text>
                    <Text dimmed=true size="xs">
                        "WIP limit: the board marks a column with more items than its limit. \
                         Kairos does not refuse the move."
                    </Text>
                    <Text dimmed=true size="xs">
                        "Gives claims: a person who moves a free task into the column gets its \
                         claim. Keeps claims: a task keeps its claim in the column."
                    </Text>
                    <Text dimmed=true size="xs">
                        "Dead end: no transition leaves the column. Mark the column as done if \
                         work ends there."
                    </Text>
                </About>
            </Stack>
        </Panel>
        <ConfirmDialog
            open=state.remove_open
            title=Signal::derive(move || {
                format!("Remove the column {}?", state.removing.get().1)
            })
            confirm_label="Remove"
            busy=busy
            on_confirm=Callback::new(on_remove)
        >
            <Text size="sm">
                "The transitions to the column and from it go too. Kairos refuses the removal \
                 while the column has a live item."
            </Text>
        </ConfirmDialog>
    }
}

/// One column: the handle, the two cells that edit in place, the two claim
/// switches, the mark and the menu.
#[component]
fn ColumnRow(
    board_id: String,
    column: api::BoardColumn,
    index: usize,
    count: usize,
    dead_end: bool,
    state: ColumnsState,
    busy: RwSignal<bool>,
    outcome: RwSignal<MutationOutcome>,
    reload: RwSignal<u32>,
) -> impl IntoView {
    let auth = use_auth();
    let ids = StoredValue::new((board_id.clone(), column.id.clone()));
    let name = StoredValue::new(column.name.clone());
    let is_done = column.is_done;

    // The server reads the position as a place in the list, from 0.
    let move_line = move |dragged: Dragged, to: usize| {
        if to >= count || to == dragged.index {
            return;
        }
        let board_id = ids.with_value(|ids| ids.0.clone());
        run_mutation(
            busy,
            outcome,
            reload,
            format!(
                "Kairos moved the column \"{}\" to place {} of {count}.",
                dragged.name,
                to + 1
            ),
            async move {
                let column_id = dragged.column_id;
                api::update_column(auth, &board_id, &column_id, None, Some(to as i32), None)
                    .await?;
                state.focus_next(handle_id(&column_id));
                Ok(())
            },
        );
    };
    let this_line = move || Dragged {
        column_id: ids.with_value(|ids| ids.1.clone()),
        name: name.get_value(),
        index,
    };

    let on_save_name = Callback::new(move |()| {
        let new_name = state.text.get_untracked().trim().to_string();
        if new_name.is_empty() {
            state.error.set("Type a name.".to_string());
            return;
        }
        let (board_id, column_id) = ids.get_value();
        run_mutation(
            busy,
            outcome,
            reload,
            format!("Kairos changed the name of the column to \"{new_name}\"."),
            async move {
                api::update_column(auth, &board_id, &column_id, Some(&new_name), None, None)
                    .await?;
                state.close();
                state.focus_next(cell_id(&column_id, Cell::Name));
                Ok(())
            },
        );
    });
    let on_save_limit = Callback::new(move |()| {
        let limit = match parse_wip_limit(&state.text.get_untracked()) {
            Ok(limit) => limit,
            Err(message) => {
                state.error.set(message);
                return;
            }
        };
        let (board_id, column_id) = ids.get_value();
        run_mutation(
            busy,
            outcome,
            reload,
            match limit {
                Some(n) => format!("Kairos set the WIP limit of the column to {n}."),
                None => "Kairos removed the WIP limit of the column.".to_string(),
            },
            async move {
                api::set_column_wip_limit(auth, &board_id, &column_id, limit).await?;
                state.close();
                state.focus_next(cell_id(&column_id, Cell::WipLimit));
                Ok(())
            },
        );
    });
    let on_toggle_done = move |()| {
        let (board_id, column_id) = ids.get_value();
        run_mutation(
            busy,
            outcome,
            reload,
            format!(
                "Kairos marked the column as {}.",
                if is_done { "not done" } else { "done" }
            ),
            async move {
                api::update_column(auth, &board_id, &column_id, None, None, Some(!is_done))
                    .await
                    .map(|_| ())
            },
        );
    };
    let menu: ChildrenFn = std::sync::Arc::new(move || {
        view! {
            <MenuItem on_click=Callback::new(move |()| {
                // The menu gives the focus back to its button when it
                // closes, so the cell opens after that.
                let (column_id, name) = (ids.get_value().1, name.get_value());
                request_animation_frame(move || state.edit(column_id, Cell::Name, name));
            })>
                "Rename"
            </MenuItem>
            <MenuItem on_click=Callback::new(on_toggle_done)>
                {if is_done { "Unmark done" } else { "Mark done" }}
            </MenuItem>
            <MenuDivider/>
            <MenuItem danger=true on_click=Callback::new(move |()| {
                state.removing.set((ids.get_value().1, name.get_value()));
                state.remove_open.set(true);
            })>
                "Remove"
            </MenuItem>
        }
        .into_any()
    });

    let column_name = column.name.clone();
    let limit = column.wip_limit.map(|n| n.to_string()).unwrap_or_default();
    let limit_shown = column
        .wip_limit
        .map_or_else(|| "none".to_string(), |n| n.to_string());
    let drop_mark = move || {
        let from = state.dragged.get()?.index;
        (state.over.get() == Some(index)).then(|| drop_side(from, index))?
    };
    view! {
        <tr
            data-testid="column-row"
            data-column=column_name.clone()
            data-drop=drop_mark
            on:dragover=move |ev: web_sys::DragEvent| {
                if state.dragged.with_untracked(Option::is_some) {
                    ev.prevent_default();
                    if state.over.get_untracked() != Some(index) {
                        state.over.set(Some(index));
                    }
                }
            }
            on:drop=move |ev: web_sys::DragEvent| {
                let Some(dragged) = state.dragged.get_untracked() else {
                    return;
                };
                ev.prevent_default();
                state.dragged.set(None);
                state.over.set(None);
                move_line(dragged, index);
            }
        >
            <td>
                // Not a <button>: Firefox does not drag one.
                <span
                    id=handle_id(&column.id)
                    class="kairos-columns__handle"
                    role="button"
                    tabindex="0"
                    draggable="true"
                    title="Drag, or use the arrow keys"
                    aria-label=format!(
                        "Move the column {column_name}, place {} of {count}. Use the arrow keys.",
                        index + 1
                    )
                    on:dragstart=move |ev: web_sys::DragEvent| {
                        // Some engines start a drag only with data.
                        if let Some(data) = ev.data_transfer() {
                            let _ = data.set_data("text/plain", &name.get_value());
                            data.set_effect_allowed("move");
                            if let Some(line) = ev
                                .target()
                                .and_then(|target| target.dyn_into::<web_sys::Element>().ok())
                                .and_then(|target| target.closest("tr").ok().flatten())
                            {
                                data.set_drag_image(&line, 0, 0);
                            }
                        }
                        state.dragged.set(Some(this_line()));
                    }
                    on:dragend=move |_| {
                        state.dragged.set(None);
                        state.over.set(None);
                    }
                    on:keydown=move |ev: web_sys::KeyboardEvent| {
                        let to = match ev.key().as_str() {
                            "ArrowUp" => index.checked_sub(1),
                            "ArrowDown" => Some(index + 1),
                            _ => return,
                        };
                        ev.prevent_default();
                        if let Some(to) = to {
                            move_line(this_line(), to);
                        }
                    }
                >
                    "⠿"
                </span>
            </td>
            <td data-testid="column-name">
                <EditCell column_id=column.id.clone() cell=Cell::Name value=column_name.clone()
                    shown=column_name.clone() label=format!("Name of the column {column_name}")
                    state on_save=on_save_name/>
            </td>
            <td data-testid="wip-limit" data-label="WIP limit">
                <EditCell column_id=column.id.clone() cell=Cell::WipLimit value=limit
                    shown=limit_shown label=format!("WIP limit of the column {column_name}")
                    state on_save=on_save_limit/>
            </td>
            <td data-label="Gives claims">
                <ColumnFlagSwitch board_id=board_id.clone() column=column.clone()
                    flag=ColumnFlag::Claims busy outcome reload/>
            </td>
            <td data-label="Keeps claims">
                <ColumnFlagSwitch board_id column=column.clone() flag=ColumnFlag::KeepsClaims
                    busy outcome reload/>
            </td>
            <td>
                {is_done.then(|| view! { <Pill color=token::OK>"done"</Pill> })}
                {dead_end.then(|| view! { <Pill color=token::GOLD>"dead end"</Pill> })}
            </td>
            <td class="cl-num">
                <Menu label="More" align="end" aria_label=format!("More for {column_name}")
                    children=menu/>
            </td>
        </tr>
    }
}

/// A value that becomes a field on a click. Enter saves and Escape cancels.
/// A field with a changed text stays open when the focus leaves it, so no
/// text is lost. The field takes the space of the value: a field that closes
/// on a click must not move what the person clicks.
#[component]
fn EditCell(
    column_id: String,
    cell: Cell,
    /// The text that the field starts with.
    value: String,
    /// What the closed cell shows.
    shown: String,
    label: String,
    state: ColumnsState,
    on_save: Callback<()>,
) -> impl IntoView {
    let element = cell_id(&column_id, cell);
    let open = {
        let column_id = column_id.clone();
        Memo::new(move |_| {
            state.editing.with(|editing| {
                editing
                    .as_ref()
                    .is_some_and(|(id, open)| *id == column_id && *open == cell)
            })
        })
    };
    move || {
        let (column_id, value, element) = (column_id.clone(), value.clone(), element.clone());
        if !open.get() {
            return view! {
                <button
                    type="button"
                    id=element
                    class="kairos-columns__value"
                    aria-label=format!("{label}: {shown}")
                    title="Click to change"
                    on:click=move |_| state.edit(column_id.clone(), cell, value.clone())
                >
                    {shown.clone()}
                </button>
            }
            .into_any();
        }
        let before = value.clone();
        view! {
            <span
                class="kairos-columns__field"
                title="Enter saves. Escape cancels."
                on:keydown=move |ev: web_sys::KeyboardEvent| match ev.key().as_str() {
                    // The Enter that ends the word of an input method is
                    // not a save.
                    "Enter" if !ev.is_composing() => {
                        ev.prevent_default();
                        if state.text.with_untracked(|text| text.trim() == before) {
                            state.close();
                            focus_soon(element.clone());
                        } else {
                            on_save.run(());
                        }
                    }
                    "Escape" => {
                        state.close();
                        focus_soon(element.clone());
                    }
                    _ => {}
                }
                on:focusout=move |_| {
                    if state.text.with_untracked(|text| *text == value) {
                        state.close();
                    }
                }
            >
                <TextInput value=state.text aria_label=label.clone() error=state.error
                    described_by=KEYS_ID autofocus=true/>
            </span>
        }
        .into_any()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wip_limit_is_empty_or_a_number_above_0() {
        assert_eq!(parse_wip_limit(""), Ok(None));
        assert_eq!(parse_wip_limit(" 3 "), Ok(Some(3)));
        assert!(parse_wip_limit("0").is_err());
        assert!(parse_wip_limit("-2").is_err());
        assert!(parse_wip_limit("three").is_err());
    }

    /// The remove of a middle column leaves a gap: 0, 2. The count is 2,
    /// which a column has.
    #[test]
    fn a_new_column_goes_after_the_last_position() {
        let column = |position: i32| -> api::BoardColumn {
            serde_json::from_value(serde_json::json!({
                "id": position.to_string(), "name": "Todo", "position": position
            }))
            .expect("a column")
        };
        assert_eq!(next_position(&[]), 0);
        assert_eq!(next_position(&[column(0), column(1)]), 2);
        assert_eq!(next_position(&[column(0), column(2)]), 3);
    }

    #[test]
    fn a_drop_takes_the_place_of_the_line() {
        assert_eq!(drop_side(3, 1), Some("above"));
        assert_eq!(drop_side(1, 3), Some("below"));
        assert_eq!(drop_side(2, 2), None);
    }
}
