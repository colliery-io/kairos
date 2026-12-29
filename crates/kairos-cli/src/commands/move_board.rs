//! `kairos boards move-tasks` (KAIROS-T-0912): each live task of a delivery
//! board to a different one, with `keep_state` and `rename`.
//!
//! There is no job on the server. The command reads the live tasks of the
//! board and moves them in batches; each task moves by itself. A second run
//! reads the board again, so it moves only the tasks that are still there.

use kairos_client::KairosClient;
use kairos_client::types::{MoveTasksRequest, MovedTask, RefusedMove};
use kairos_client::types_org::{BoardDetail, BoardItemsQuery};
use serde::Serialize;

use crate::context::{Common, client, print_json};
use crate::error::CliError;

/// The tasks of one request. The server takes 200, but a rename changes
/// each reference to the code in the text of all items, and one request
/// must end before the timeout of the client (60 seconds) and of a proxy.
const BATCH: usize = 50;

/// The refusal of a rename when the code has the prefix of the target
/// board already: a task that comes back to its first board.
const RENAME_NOT_NEEDED: &str = "RENAME_NOT_NEEDED";

pub async fn run(from: &str, to: &str, confirm: bool, common: &Common) -> Result<(), CliError> {
    let client = client(common)?;
    let source = client.get_board(from).await?;
    let target = client.get_board(to).await?;
    check_boards(&source, &target)?;
    let codes = live_tasks(&client, &source.board.id).await?;
    let (from, to) = (&source.board.slug, &target.board.slug);
    if !confirm && !codes.is_empty() {
        return Err(CliError::Failure(confirm_text(codes.len(), from, to)));
    }

    let mut report = Report::default();
    let mut stopped = None;
    for batch in codes.chunks(BATCH) {
        let mut part = Report::default();
        let sent = move_batch(&client, batch, to, &mut part).await;
        // Each batch prints when it ends: a stop in a later batch does not
        // lose the new codes.
        if !common.json {
            for line in part.lines() {
                println!("{line}");
            }
        }
        report.extend(part);
        if let Err(error) = sent {
            stopped = Some(error);
            break;
        }
    }

    if common.json {
        print_json(&report)?;
    } else {
        println!("{}", summary(&report, codes.len(), from, to));
    }
    if let Some(error) = stopped {
        if !common.json {
            eprintln!("The move stopped. To move the other tasks, run the command again.");
        }
        return Err(error);
    }
    if !report.refused.is_empty() {
        return Err(CliError::Failure(format!(
            "{} of {} did not move. The output gives the reason for each one.",
            report.refused.len(),
            tasks(codes.len())
        )));
    }
    // A task that came to the board during the move, or that the pages of
    // the read did not have because the board changed.
    let left = live_tasks(&client, &source.board.id).await?.len();
    if left > 0 {
        return Err(CliError::Failure(format!(
            "{from} has {} more. Run the command again.",
            tasks(left)
        )));
    }
    Ok(())
}

/// What the command did with each task. `--json` prints it.
#[derive(Debug, Default, Serialize)]
struct Report {
    moved: Vec<MovedTask>,
    refused: Vec<RefusedMove>,
    /// The tasks of a request that gave no answer: the server can have
    /// moved them, or can move them still.
    unknown: Vec<String>,
}

impl Report {
    fn extend(&mut self, other: Report) {
        self.moved.extend(other.moved);
        self.refused.extend(other.refused);
        self.unknown.extend(other.unknown);
    }

    /// One line for each task: the old code and the new code, or the reason.
    fn lines(&self) -> Vec<String> {
        let moved = self.moved.iter().map(|task| {
            let note = task.note.as_deref().map(|note| format!("  {note}"));
            format!(
                "{} -> {}{}",
                task.from,
                task.short_code,
                note.unwrap_or_default()
            )
        });
        let refused = self.refused.iter().map(|task| {
            format!(
                "{} did not move. {}: {}",
                task.short_code, task.code, task.message
            )
        });
        let unknown = self.unknown.iter().map(|code| {
            format!("{code}: no answer. The task can be on the new board. This code finds it.")
        });
        moved.chain(refused).chain(unknown).collect()
    }
}

/// The move goes from one delivery board to a different one. The server
/// refuses each task too, but only one refusal is of use here.
fn check_boards(source: &BoardDetail, target: &BoardDetail) -> Result<(), CliError> {
    if source.board.id == target.board.id {
        return Err(CliError::Failure(format!(
            "The tasks are on {} already. Give a different board in --to-board.",
            source.board.slug
        )));
    }
    for detail in [source, target] {
        if detail.board.board_level != "delivery" {
            return Err(CliError::Failure(format!(
                "{} is not a delivery board. Tasks move between delivery boards only.",
                detail.board.slug
            )));
        }
    }
    Ok(())
}

/// The codes of the live tasks of the board, done and cancelled ones too.
async fn live_tasks(client: &KairosClient, board_id: &str) -> Result<Vec<String>, CliError> {
    let items = client
        .board_items_all(board_id, &BoardItemsQuery::default())
        .await?;
    let mut codes: Vec<String> = items
        .columns
        .into_iter()
        .flat_map(|group| group.tasks.into_iter().map(|task| task.short_code))
        .collect();
    codes.sort_by_key(|code| code_order(code));
    Ok(codes)
}

/// The order of the old numbers, so the new codes have the same order.
fn code_order(code: &str) -> (u64, String) {
    let number = code.rsplit('-').next().and_then(|n| n.parse().ok());
    (number.unwrap_or(u64::MAX), code.to_string())
}

/// Move one batch with a rename. A task that has the prefix of the target
/// board already moves with the code that it has. After an error, `report`
/// holds what moved before it, and the codes with no answer.
async fn move_batch(
    client: &KairosClient,
    codes: &[String],
    to: &str,
    report: &mut Report,
) -> Result<(), CliError> {
    let refused = send(client, codes.to_vec(), to, true, report).await?;
    let (keep_code, refused): (Vec<RefusedMove>, Vec<RefusedMove>) = refused
        .into_iter()
        .partition(|refusal| refusal.code == RENAME_NOT_NEEDED);
    report.refused.extend(refused);
    if !keep_code.is_empty() {
        let codes = keep_code.into_iter().map(|r| r.short_code).collect();
        let refused = send(client, codes, to, false, report).await?;
        report.refused.extend(refused);
    }
    Ok(())
}

/// One request. Gives the refused tasks.
async fn send(
    client: &KairosClient,
    codes: Vec<String>,
    to: &str,
    rename: bool,
    report: &mut Report,
) -> Result<Vec<RefusedMove>, CliError> {
    let request = MoveTasksRequest {
        short_codes: codes,
        board: to.to_string(),
        rename,
        keep_state: true,
    };
    match client.move_tasks(&request).await {
        Ok(result) => {
            report.moved.extend(result.moved);
            Ok(result.refused)
        }
        Err(error) => {
            report.unknown.extend(request.short_codes);
            Err(error.into())
        }
    }
}

fn tasks(count: usize) -> String {
    format!("{count} task{}", if count == 1 { "" } else { "s" })
}

fn confirm_text(count: usize, from: &str, to: &str) -> String {
    format!(
        "This command moves {} from {from} to {to}. Each task keeps its state and gets a new code. \
         Archived tasks stay on {from}. To move the tasks, run the command again with --confirm.",
        tasks(count)
    )
}

fn summary(all: &Report, count: usize, from: &str, to: &str) -> String {
    if count == 0 {
        return format!("{from} has no live tasks. Nothing moved.");
    }
    format!(
        "Moved {} of {} from {from} to {to}.",
        all.moved.len(),
        tasks(count)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_confirmation_names_the_count_and_the_two_boards() {
        let text = confirm_text(237, "web", "ops");
        assert!(text.contains("237 tasks from web to ops"), "{text}");
        assert!(text.contains("--confirm"), "{text}");
        assert!(confirm_text(1, "web", "ops").contains("1 task from"));
    }

    /// A request with no answer: its tasks are `unknown`, and the error is
    /// the one of the request.
    #[tokio::test]
    async fn a_batch_with_no_answer_names_its_tasks() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|closed| closed.local_addr())
            .expect("a free port")
            .port();
        let client = KairosClient::with_static_token(format!("http://127.0.0.1:{port}"), "t");
        let mut report = Report::default();
        let codes = ["WEB-T-0001".to_string(), "WEB-T-0002".to_string()];
        let error = move_batch(&client, &codes, "ops", &mut report)
            .await
            .expect_err("no server");
        assert_eq!(error.code(), "TRANSPORT");
        assert_eq!(report.unknown, codes);
        assert!(report.moved.is_empty() && report.refused.is_empty());
    }

    #[test]
    fn the_codes_go_in_the_order_of_their_numbers() {
        let mut codes = ["WEB-T-10000", "WEB-T-0002", "OLD-T-0100", "WEB-T-9999"];
        codes.sort_by_key(|code| code_order(code));
        assert_eq!(
            codes,
            ["WEB-T-0002", "OLD-T-0100", "WEB-T-9999", "WEB-T-10000"]
        );
    }

    #[test]
    fn a_line_has_the_two_codes_or_the_reason() {
        let result = Report {
            moved: vec![
                MovedTask {
                    from: "WEB-T-0001".into(),
                    short_code: "OPS-T-0001".into(),
                    note: None,
                },
                MovedTask {
                    from: "WEB-T-0002".into(),
                    short_code: "OPS-T-0002".into(),
                    note: Some("The claim ended.".into()),
                },
            ],
            refused: vec![RefusedMove {
                short_code: "WEB-T-0003".into(),
                code: "NO_DONE_COLUMN".into(),
                message: "No done column.".into(),
            }],
            unknown: vec!["WEB-T-0004".into()],
        };
        assert_eq!(
            result.lines(),
            [
                "WEB-T-0001 -> OPS-T-0001",
                "WEB-T-0002 -> OPS-T-0002  The claim ended.",
                "WEB-T-0003 did not move. NO_DONE_COLUMN: No done column.",
                "WEB-T-0004: no answer. The task can be on the new board. This code finds it.",
            ]
        );
        assert_eq!(
            summary(&result, 3, "web", "ops"),
            "Moved 2 of 3 tasks from web to ops."
        );
        assert_eq!(
            summary(&result, 0, "web", "ops"),
            "web has no live tasks. Nothing moved."
        );
    }
}
