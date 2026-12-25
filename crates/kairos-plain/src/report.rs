//! The report of a text (KAIROS-T-0847, COLLIERY-I-0734): each finding of
//! the checker for one text, with its line and its fix.
//!
//! `kairos plain check` and the MCP tool `check_text` both call [`report`],
//! so the two give the same findings for the same text.
//!
//! The vocabulary (STE-V1) has two kinds of finding. A word that is not
//! approved and that the word list gives a replacement for is always in the
//! report: the writer can fix it at once. A word that is in no list is in the
//! report only on request: it is usually a term that the dictionary does not
//! have yet, so the fix is not in the text.

use crate::Violation;
use crate::code::{check_code_text, code_prose, punctuation_violations};
use crate::prose::{Limit, prose_blocks, violations_in_block};
use crate::vocabulary::Vocabulary;

/// The kind of a text: it sets the rules of the check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextKind {
    /// Markdown prose that tells the reader what to do: a step of a
    /// procedure, an acceptance criterion. A sentence has 20 words or fewer
    /// (STE-S2).
    Instruction,
    /// Markdown prose that describes: a reference page. A sentence has 25
    /// words or fewer (STE-S3).
    Description,
    /// The texts of errors, one on each line. Each text gets the rules of a
    /// text of the code (STE-C1 to STE-C7), with 20 words for an instruction
    /// and 25 words for a description.
    Error,
}

impl TextKind {
    /// Each kind, in the order of the help texts.
    pub const ALL: [TextKind; 3] = [
        TextKind::Instruction,
        TextKind::Description,
        TextKind::Error,
    ];

    /// The name of the kind, as a caller sends it.
    pub fn name(self) -> &'static str {
        match self {
            TextKind::Instruction => "instruction",
            TextKind::Description => "description",
            TextKind::Error => "error",
        }
    }

    /// The kind with this name, or `None`.
    pub fn parse(name: &str) -> Option<TextKind> {
        TextKind::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

/// One finding of [`report`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    /// The rule id, as `STE-S2`.
    pub rule: &'static str,
    /// The 1-based line of the text where the finding starts.
    pub line: usize,
    /// The 1-based column of that line, in characters.
    pub column: usize,
    /// The text that the finding is about: a sentence, a paragraph, a word
    /// or one character.
    pub text: String,
    /// What is wrong, then what to do.
    pub message: String,
}

/// Each finding of `text`, in the order of the text.
///
/// `vocabulary` is the word list with the terms of the dictionary
/// ([`Vocabulary::standard`]). With `unknown_words`, the report also has
/// each word that is in no list.
pub fn report(
    text: &str,
    kind: TextKind,
    vocabulary: &Vocabulary,
    unknown_words: bool,
) -> Vec<Finding> {
    let mut found: Vec<Violation> = match kind {
        TextKind::Instruction | TextKind::Description => {
            let limit = match kind {
                TextKind::Instruction => Limit::Fixed,
                _ => Limit::Description,
            };
            prose_blocks(text)
                .iter()
                .flat_map(|block| {
                    let mut found = violations_in_block(block, limit);
                    found.extend(punctuation_violations(block));
                    found.extend(vocabulary.words_of_block(block, unknown_words));
                    found
                })
                .collect()
        }
        TextKind::Error => error_lines(text)
            .flat_map(|(offset, line)| {
                let mut found = check_code_text(line);
                found.extend(vocabulary.words_of_block(&code_prose(line), unknown_words));
                found.into_iter().map(move |mut violation| {
                    violation.span = violation.span.start + offset..violation.span.end + offset;
                    violation
                })
            })
            .collect(),
    };
    // The order of the text. The sort is stable: two findings at one place
    // keep the order of the rules.
    found.sort_by_key(|violation| violation.span.start);
    found
        .into_iter()
        .map(|violation| finding(text, violation))
        .collect()
}

/// The lines of `text` that have a text of an error, each with its byte
/// offset in `text`.
fn error_lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut offset = 0;
    text.split('\n').filter_map(move |line| {
        let at = offset;
        offset += line.len() + 1;
        let line = line.strip_suffix('\r').unwrap_or(line);
        (!line.trim().is_empty()).then_some((at, line))
    })
}

fn finding(text: &str, violation: Violation) -> Finding {
    let before = &text[..violation.span.start];
    let line_start = before.rfind('\n').map_or(0, |at| at + 1);
    Finding {
        rule: violation.rule,
        line: before.matches('\n').count() + 1,
        column: before[line_start..].chars().count() + 1,
        text: text[violation.span].to_owned(),
        message: violation.message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn standard() -> Vocabulary {
        Vocabulary::standard(Vec::<&str>::new())
    }

    fn rules(text: &str, kind: TextKind) -> Vec<&'static str> {
        report(text, kind, &standard(), false)
            .into_iter()
            .map(|f| f.rule)
            .collect()
    }

    /// 22 words: over the limit of an instruction, under the limit of a
    /// description.
    const TWENTY_TWO: &str = "Open the door and read each line of the record that the unit \
                              gives when it starts and then stops again.";

    #[test]
    fn the_kind_sets_the_sentence_limit() {
        assert_eq!(rules(TWENTY_TWO, TextKind::Instruction), ["STE-S2"]);
        assert!(rules(TWENTY_TWO, TextKind::Description).is_empty());
        let long = format!(
            "{} And then do it one more time today.",
            TWENTY_TWO.trim_end_matches('.')
        );
        assert_eq!(rules(&long, TextKind::Description), ["STE-S3"]);
    }

    #[test]
    fn a_finding_has_its_line_its_column_and_its_text() {
        let text = "Read the record.\n\nStop the unit; then start it.\n";
        let found = report(text, TextKind::Instruction, &standard(), false);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].rule, "STE-C4");
        assert_eq!((found[0].line, found[0].column), (3, 14));
        assert_eq!(found[0].text, ";");
        assert_eq!(found[0].message, "Semicolon. Write two sentences.");
    }

    #[test]
    fn the_findings_are_in_the_order_of_the_text() {
        let text = "Stop the unit; then start it.\n\nThe unit is stopped by the door.";
        let found = report(text, TextKind::Instruction, &standard(), false);
        let places: Vec<(usize, &str)> = found.iter().map(|f| (f.line, f.rule)).collect();
        assert_eq!(places, [(1, "STE-C4"), (3, "STE-G1")]);
    }

    #[test]
    fn a_word_with_a_replacement_is_always_in_the_report() {
        let found = report(
            "Utilize the unit.",
            TextKind::Instruction,
            &standard(),
            false,
        );
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].rule, "STE-V1");
        assert_eq!(found[0].text, "Utilize");
        assert!(
            found[0].message.contains("Write \"use\""),
            "{}",
            found[0].message
        );
        assert!(
            found[0].message.contains("add it to the dictionary"),
            "{}",
            found[0].message
        );
    }

    /// "list" is not approved as a verb, and the word list allows it as a
    /// technical name: the message does not give the word as its own
    /// replacement.
    #[test]
    fn a_word_is_not_a_replacement_of_itself() {
        let found = report("Read the list.", TextKind::Instruction, &standard(), false);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0]
                .message
                .contains("Write \"record\" or \"show\", not \"list\"."),
            "{}",
            found[0].message
        );
    }

    #[test]
    fn a_word_in_no_list_is_in_the_report_only_on_request() {
        let text = "Start the webhook.";
        assert!(report(text, TextKind::Instruction, &standard(), false).is_empty());
        let found = report(text, TextKind::Instruction, &standard(), true);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            (found[0].rule, found[0].text.as_str()),
            ("STE-V1", "webhook")
        );
        assert!(
            found[0].message.contains("not in the vocabulary"),
            "{}",
            found[0].message
        );
    }

    #[test]
    fn a_term_of_the_dictionary_is_not_in_the_report() {
        let with_term = Vocabulary::standard(["utilize", "webhook"]);
        let text = "Utilize the webhook.";
        assert!(report(text, TextKind::Instruction, &with_term, true).is_empty());
    }

    #[test]
    fn each_line_of_an_error_text_is_one_text() {
        let text = "The unit does not start.\n\nthe door is closed; open it\n";
        let found = report(text, TextKind::Error, &standard(), false);
        let places: Vec<(usize, usize, &str)> =
            found.iter().map(|f| (f.line, f.column, f.rule)).collect();
        assert_eq!(
            places,
            [
                (3, 1, "STE-C1"),
                (3, 10, "STE-G1"),
                (3, 19, "STE-C4"),
                (3, 27, "STE-C2")
            ]
        );
    }

    #[test]
    fn the_kinds_have_names() {
        for kind in TextKind::ALL {
            assert_eq!(TextKind::parse(kind.name()), Some(kind));
        }
        assert_eq!(TextKind::parse("essay"), None);
    }
}
