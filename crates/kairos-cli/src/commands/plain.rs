//! `kairos plain` (KAIROS-T-0847, COLLIERY-I-0734): the plain-language
//! check of a text, before the text is written.
//!
//! `check [FILE]` reads a file, or stdin, and prints each finding of
//! `kairos_plain::report`: the rule, the line, and the fix. The MCP tool
//! `check_text` calls the same function, so the two give the same findings.
//!
//! The check needs no deployment. In a folder with a binding and a
//! credential, it reads the dictionary of the organization
//! (`GET /api/org/dictionary`), and a term of the dictionary is not a
//! finding. When the dictionary does not come (no binding, no credential, no
//! network), the check uses the word list alone and says so on stderr.
//!
//! The exit code is 0 with no finding and 1 with one finding or more
//! (KAIROS-A-0031). `--json` prints the envelope of a list (KAIROS-A-0057)
//! with the keys `kind` and `dictionary`.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use clap::{Args, Subcommand};
use kairos_plain::{Finding, TextKind, Vocabulary};
use serde::Serialize;

use crate::context::{Common, client, print_json};
use crate::error::{CliError, EXIT_FAILURE};

/// The wait for the dictionary when `KAIROS_TIMEOUT` is not set. The check
/// must stay fast with no network.
const DICTIONARY_TIMEOUT: Duration = Duration::from_secs(5);

/// The most characters of the text of a finding that the text output shows.
const SHOWN_CHARS: usize = 80;

/// The plain-language check.
#[derive(Subcommand, Debug)]
pub enum PlainCommand {
    /// Check a text against the rules of Simplified Technical English, and
    /// print each finding with its rule, its line and its fix. The exit code
    /// is 1 when the text has a finding
    Check(CheckArgs),
}

/// Arguments of `kairos plain check`.
#[derive(Args, Debug)]
pub struct CheckArgs {
    /// The file to check: markdown or plain text, not source code. With no
    /// file, the command reads the text from stdin
    #[arg(value_name = "FILE")]
    pub file: Option<PathBuf>,
    /// The kind of the text. instruction: a sentence has 20 words or fewer.
    /// description: a sentence has 25 words or fewer. error: each line is the
    /// text of one error
    #[arg(long, value_name = "KIND", default_value = "instruction",
          value_parser = ["instruction", "description", "error"])]
    pub kind: String,
    /// Also report each word that is in no list. Without this flag, the
    /// command reports only a word that the word list gives a replacement
    /// for
    #[arg(long)]
    pub unknown_words: bool,
    /// Do not read the dictionary of the organization. Use the word list
    /// alone
    #[arg(long)]
    pub no_dictionary: bool,
    #[command(flatten)]
    pub common: Common,
}

/// What the check knows about the dictionary of the organization.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct DictionaryUse {
    /// True when the terms of the dictionary are in the vocabulary.
    pub used: bool,
    /// The count of the terms.
    pub terms: usize,
    /// Why the dictionary is not used; `null` when it is used.
    pub note: Option<String>,
}

/// One finding, for `--json`.
#[derive(Debug, Serialize)]
struct FindingRow<'a> {
    rule: &'a str,
    line: usize,
    column: usize,
    text: &'a str,
    message: &'a str,
}

/// The `--json` output: the envelope of a list, then the kind of the text
/// and the use of the dictionary.
#[derive(Debug, Serialize)]
struct Report<'a> {
    items: Vec<FindingRow<'a>>,
    total: usize,
    next_offset: Option<u64>,
    kind: &'a str,
    dictionary: &'a DictionaryUse,
}

impl PlainCommand {
    /// `check` has an exit code of its own: 1 when the text has a finding.
    pub async fn run(self) -> Result<ExitCode, CliError> {
        match self {
            PlainCommand::Check(args) => args.run().await,
        }
    }
}

impl CheckArgs {
    pub async fn run(self) -> Result<ExitCode, CliError> {
        let kind = TextKind::parse(&self.kind)
            .ok_or_else(|| CliError::Failure(format!("The kind {} is not known.", self.kind)))?;
        let text = read_text(self.file.as_deref())?;
        let (terms, dictionary) = if self.no_dictionary {
            (Vec::new(), not_used("--no-dictionary is set".to_string()))
        } else {
            dictionary_terms(&self.common).await
        };
        if let Some(note) = &dictionary.note
            && !self.no_dictionary
        {
            eprintln!("The dictionary is not in use: {note}. The check uses the word list alone.");
        }
        let vocabulary = Vocabulary::standard(&terms);
        let found = kairos_plain::report(&text, kind, &vocabulary, self.unknown_words);
        if self.common.json {
            print_json(&Report {
                items: found.iter().map(row).collect(),
                total: found.len(),
                next_offset: None,
                kind: kind.name(),
                dictionary: &dictionary,
            })?;
        } else {
            print!("{}", render(self.file.as_deref(), &found));
        }
        Ok(if found.is_empty() {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(EXIT_FAILURE)
        })
    }
}

fn row(finding: &Finding) -> FindingRow<'_> {
    FindingRow {
        rule: finding.rule,
        line: finding.line,
        column: finding.column,
        text: &finding.text,
        message: &finding.message,
    }
}

/// The text of the file, or of stdin with no file. A file that the CLI
/// cannot read, and a text that is not UTF-8, are refused with the path.
fn read_text(file: Option<&Path>) -> Result<String, CliError> {
    match file {
        Some(path) => std::fs::read_to_string(path).map_err(|err| {
            CliError::Failure(format!(
                "The CLI cannot read the file {}: {err}. Give the path of a text file.",
                path.display()
            ))
        }),
        None => {
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text).map_err(|err| {
                CliError::Failure(format!(
                    "The CLI cannot read the text from stdin: {err}. Send text in UTF-8."
                ))
            })?;
            Ok(text)
        }
    }
}

fn not_used(note: String) -> DictionaryUse {
    DictionaryUse {
        used: false,
        terms: 0,
        note: Some(note),
    }
}

/// The terms of the dictionary of the organization, and what the check
/// knows about it. Each failure gives no term and its reason: the check does
/// not stop for a deployment that does not answer.
async fn dictionary_terms(common: &Common) -> (Vec<String>, DictionaryUse) {
    let client = match client(common) {
        Ok(client) => client,
        Err(err) => return (Vec::new(), not_used(first_sentence(&err.to_string()))),
    };
    let client = match kairos_client::timeout_from_env() {
        Ok(None) => client.with_timeout(DICTIONARY_TIMEOUT),
        _ => client,
    };
    match client.get_organization_dictionary().await {
        Ok(dictionary) => {
            let terms: Vec<String> = dictionary.terms.into_iter().map(|t| t.word).collect();
            let used = DictionaryUse {
                used: true,
                terms: terms.len(),
                note: None,
            };
            (terms, used)
        }
        Err(err) => (Vec::new(), not_used(first_sentence(&err.to_string()))),
    }
}

/// The first sentence of a text, without its period: the reason of a
/// failure, for one line.
fn first_sentence(text: &str) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    let end = line.find(". ").unwrap_or(line.len());
    line[..end].trim_end_matches('.').to_string()
}

/// The text output: one finding on two lines (the place, the rule and the
/// fix, then the text), and the count at the end.
fn render(file: Option<&Path>, found: &[Finding]) -> String {
    let name = file.map_or_else(|| "<stdin>".to_string(), |path| path.display().to_string());
    let mut out = String::new();
    for finding in found {
        out.push_str(&format!(
            "{name}:{}:{}: {} {}\n    {}\n",
            finding.line,
            finding.column,
            finding.rule,
            finding.message,
            shown(&finding.text)
        ));
    }
    out.push_str(&match found.len() {
        0 => "No finding.\n".to_string(),
        1 => "1 finding.\n".to_string(),
        n => format!("{n} findings.\n"),
    });
    out
}

/// The text of a finding on one line, cut after [`SHOWN_CHARS`] characters.
fn shown(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= SHOWN_CHARS {
        return line;
    }
    let cut: String = line.chars().take(SHOWN_CHARS).collect();
    format!("{cut}...")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str, kind: TextKind, unknown_words: bool) -> Vec<Finding> {
        let vocabulary = Vocabulary::standard(Vec::<&str>::new());
        kairos_plain::report(text, kind, &vocabulary, unknown_words)
    }

    #[test]
    fn the_text_output_gives_the_place_the_rule_and_the_fix() {
        let text = "Read the record.\n\nStop the unit; then start it.\n";
        let out = render(
            Some(Path::new("docs/page.md")),
            &found(text, TextKind::Instruction, false),
        );
        assert_eq!(
            out,
            "docs/page.md:3:14: STE-C4 Semicolon. Write two sentences.\n    ;\n1 finding.\n"
        );
    }

    #[test]
    fn a_clean_text_gives_no_finding() {
        let out = render(
            None,
            &found("Read the record.", TextKind::Instruction, false),
        );
        assert_eq!(out, "No finding.\n");
    }

    #[test]
    fn stdin_has_a_name_and_a_long_text_is_cut() {
        let long = "Open the door and read each record that the unit gives when it starts and \
                    then stops again and then starts.";
        let out = render(None, &found(long, TextKind::Instruction, false));
        let mut lines = out.lines();
        assert!(lines.next().unwrap().starts_with("<stdin>:1:1: STE-S2 "));
        let shown = lines.next().unwrap();
        assert!(shown.ends_with("..."), "{shown}");
        assert_eq!(shown.trim_start().chars().count(), SHOWN_CHARS + 3);
    }

    #[test]
    fn the_json_is_the_envelope_of_a_list() {
        let found = found("Utilize the record.", TextKind::Instruction, false);
        let dictionary = not_used("no credential".to_string());
        let value = serde_json::to_value(Report {
            items: found.iter().map(row).collect(),
            total: found.len(),
            next_offset: None,
            kind: "instruction",
            dictionary: &dictionary,
        })
        .unwrap();
        assert_eq!(value["total"], 1);
        assert!(value["next_offset"].is_null());
        assert_eq!(value["kind"], "instruction");
        assert_eq!(value["dictionary"]["used"], false);
        assert_eq!(value["dictionary"]["note"], "no credential");
        let item = &value["items"][0];
        assert_eq!(item["rule"], "STE-V1");
        assert_eq!(
            (item["line"].clone(), item["column"].clone()),
            (1.into(), 1.into())
        );
        assert_eq!(item["text"], "Utilize");
        assert!(item["message"].as_str().unwrap().contains("Write \"use\""));
    }

    #[test]
    fn the_reason_of_a_failure_is_one_sentence() {
        assert_eq!(
            first_sentence("No credentials for this deployment. Run `kairos login`."),
            "No credentials for this deployment"
        );
        assert_eq!(first_sentence("timeout"), "timeout");
    }
}
