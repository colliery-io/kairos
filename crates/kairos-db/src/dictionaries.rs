//! The dictionary of the organization (KAIROS-T-0733, COLLIERY-I-0664
//! decision 7, KAIROS-A-0079).
//!
//! A dictionary is a document made with the system template `dictionary`.
//! An organization has one dictionary, and the organization owns it
//! (KAIROS-A-0079, KAIROS-A-0094): its `documents.team_id` is NULL. There are
//! no team dictionaries: `items::create_document`,
//! `items::set_document_owner` and `items::restore_item` refuse a
//! dictionary of a team. There is at most one live dictionary: the same
//! writes refuse a second one and name the first ([`live_dictionary`]).
//!
//! [`organization_dictionary`] gives its terms and its bad rows. Each
//! reader uses it and nothing else: the check of the typed sections on an
//! MCP write and the stored mark (`crate::section_checks`), and the block
//! "Terms used" of `get_item` (KAIROS-T-0735), which reads the content in
//! the statement of the other facts of the item
//! ([`organization_dictionary_sql`]) and builds the terms with
//! [`OrganizationDictionary::from_document`].

use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::result::Error as DieselError;
use uuid::Uuid;

use kairos_plain::{DictionaryEntry, DictionaryProblem, Vocabulary, parse_dictionary};

/// The slug of the system template of a dictionary.
pub const DICTIONARY_TEMPLATE_SLUG: &str = "dictionary";

/// The dictionary of the organization, read. With no dictionary, it has no
/// code, no term and no problem.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OrganizationDictionary {
    /// The code of the dictionary document, when there is one.
    pub short_code: Option<String>,
    /// Each entry, sorted by the word (case ignored).
    pub terms: Vec<DictionaryEntry>,
    /// The bad rows of the document, each with its line.
    pub problems: Vec<DictionaryProblem>,
}

impl OrganizationDictionary {
    /// The dictionary of the document `short_code` with the text `content`.
    /// `None`: the organization has no dictionary.
    pub fn from_document(short_code: Option<String>, content: Option<&str>) -> Self {
        let Some(content) = content else {
            return Self::default();
        };
        let parsed = parse_dictionary(content);
        let mut terms = parsed.entries;
        terms.sort_by_cached_key(|entry| entry.word.to_lowercase());
        Self {
            short_code,
            terms,
            problems: parsed.problems,
        }
    }

    /// The words of the terms, for `kairos_plain::Vocabulary::new`.
    pub fn words(&self) -> impl Iterator<Item = &str> {
        self.terms.iter().map(|t| t.word.as_str())
    }

    /// The vocabulary of the `base` word list and the terms.
    pub fn vocabulary<B>(&self, base: B) -> Vocabulary
    where
        B: IntoIterator,
        B::Item: AsRef<str>,
    {
        Vocabulary::new(base, self.words())
    }
}

/// Whether the document `document_id` (live or archived) is a dictionary.
pub fn is_dictionary_document(
    conn: &mut PgConnection,
    document_id: Uuid,
) -> Result<bool, DieselError> {
    use crate::schema::{documents, templates};
    let found: Option<Uuid> = documents::table
        .inner_join(templates::table)
        .filter(documents::id.eq(document_id))
        .filter(templates::slug.eq(DICTIONARY_TEMPLATE_SLUG))
        .select(documents::id)
        .first(conn)
        .optional()?;
    Ok(found.is_some())
}

/// The live dictionary document of the organization, as its id and its code.
///
/// The row of the template `dictionary` is locked (`FOR NO KEY UPDATE`) to
/// the end of the transaction, so two writes that each add a dictionary do
/// not both see none. The lock was on the owner board until KAIROS-T-0893,
/// and the organization has no row of its own in the tenant. Each dictionary
/// refers to this row, so it is there. Call it in the transaction of the
/// write.
pub fn live_dictionary(conn: &mut PgConnection) -> Result<Option<(Uuid, String)>, DieselError> {
    use crate::schema::{documents, templates};
    templates::table
        .filter(templates::slug.eq(DICTIONARY_TEMPLATE_SLUG))
        .select(templates::id)
        .for_no_key_update()
        .load::<Uuid>(conn)?;
    documents::table
        .inner_join(templates::table)
        .filter(documents::team_id.is_null())
        .filter(documents::deleted_at.is_null())
        .filter(templates::slug.eq(DICTIONARY_TEMPLATE_SLUG))
        .order(documents::short_code.asc())
        .select((documents::id, documents::short_code))
        .first(conn)
        .optional()
}

/// The dictionary of the organization: the live dictionary that no team owns
/// (KAIROS-A-0094). One statement.
pub fn organization_dictionary(
    conn: &mut PgConnection,
) -> Result<OrganizationDictionary, DieselError> {
    use crate::schema::{documents, templates};
    let row: Option<(String, String)> = documents::table
        .inner_join(templates::table)
        .filter(documents::team_id.is_null())
        .filter(documents::deleted_at.is_null())
        .filter(templates::slug.eq(DICTIONARY_TEMPLATE_SLUG))
        .order(documents::short_code.asc())
        .select((documents::short_code, documents::content))
        .first(conn)
        .optional()?;
    Ok(match row {
        Some((short_code, content)) => {
            OrganizationDictionary::from_document(Some(short_code), Some(&content))
        }
        None => OrganizationDictionary::default(),
    })
}

/// An SQL expression (nullable `text`) of the content of the dictionary of
/// the organization, as [`organization_dictionary`] reads it, for a
/// statement that reads other facts too (`get_item`, KAIROS-T-0735).
/// `NULL`: the organization has no dictionary.
pub fn organization_dictionary_sql() -> String {
    format!(
        "(SELECT dd.content FROM documents dd \
            JOIN templates dtp ON dtp.id = dd.template_id \
                              AND dtp.slug = '{DICTIONARY_TEMPLATE_SLUG}' \
           WHERE dd.team_id IS NULL AND dd.deleted_at IS NULL \
           ORDER BY dd.short_code LIMIT 1)"
    )
}

/// The terms of `terms` that the prose of `texts` uses
/// (`kairos_plain::terms_used`: case ignored, the longest term first at
/// each word, code is not prose), in the order of `terms`.
pub fn terms_used_by<X>(texts: X, terms: &[DictionaryEntry]) -> Vec<&DictionaryEntry>
where
    X: IntoIterator,
    X::Item: AsRef<str>,
{
    let words: Vec<&str> = terms.iter().map(|t| t.word.as_str()).collect();
    kairos_plain::terms_used(texts, &words)
        .into_iter()
        .map(|index| &terms[index])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_terms_are_sorted_and_a_bad_row_is_a_problem() {
        let dictionary = OrganizationDictionary::from_document(
            Some("X-D-0001".to_string()),
            Some(
                "| Word | Part of speech | Meaning |\n|---|---|---|\n\
                 | production | noun | Code that runs for the users. |\n\
                 | Board | noun | A set of columns. |\n\
                 | lane | noun |\n",
            ),
        );
        let words: Vec<&str> = dictionary.words().collect();
        assert_eq!(words, ["Board", "production"]);
        assert_eq!(dictionary.problems.len(), 1, "{:?}", dictionary.problems);
        assert_eq!(dictionary.problems[0].line, 5);
    }

    #[test]
    fn no_document_is_an_empty_dictionary() {
        assert_eq!(
            OrganizationDictionary::from_document(None, None),
            OrganizationDictionary::default()
        );
    }

    #[test]
    fn the_sql_reads_the_organization_and_the_template_dictionary() {
        let sql = organization_dictionary_sql();
        assert!(sql.contains("dd.team_id IS NULL"), "{sql}");
        assert!(sql.contains("dtp.slug = 'dictionary'"), "{sql}");
    }
}
