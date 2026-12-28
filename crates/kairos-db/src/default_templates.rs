//! The default templates of an organization (KAIROS-T-0790, COLLIERY-I-0683,
//! KAIROS-A-0087): one for each item type and task type, and the default
//! document types. The content of each one is a file in
//! `crates/kairos-db/default_templates/`. Each heading has italic guidance:
//! plain text that says how to fill in the section.
//!
//! - A new organization gets them: [`crate::tenant::seed_system_defaults`]
//!   writes them to `public.system_templates`, and the provisioning copies
//!   them.
//! - The migrations `system_templates_with_guidance` (public) and
//!   `templates_with_guidance` (tenant) upgrade what exists: a template with
//!   the content of [`DefaultTemplate::replaces`] (nobody changed it) gets the
//!   new content; a changed one stays; a missing type is added. The tests of
//!   this module check that the migrations have the same text as the files.
//! - The templates of research work (KAIROS-T-0798: `spike`,
//!   `research_brief`, `research_findings`) are in the migrations
//!   `system_research_templates` (public) and `research_templates` (tenant),
//!   which add them where they are missing.
//! - The templates of the design doc set (KAIROS-T-0810: `prd`,
//!   `design_doc`, `adr`, `architecture_framing`) and the `strategy`
//!   template (KAIROS-T-0811) changed after 0.25.0. The migrations
//!   `system_templates_design_pack` (public) and `templates_design_pack`
//!   (tenant) replace a template that has the text of 0.25.0
//!   ([`REPLACED_0_25`]); a changed one stays. The same migrations add the
//!   documents of a strategy ([`STRATEGY_DOCUMENT_SLUGS`]) where they are
//!   missing.
//! - The `support` template changed after 0.26.0 (KAIROS-T-0854: one
//!   sentence of its guidance had a semicolon). The migrations
//!   `system_support_template_plain` (public) and `support_template_plain`
//!   (tenant) replace a template that has the text of 0.26.0
//!   ([`REPLACED_0_26`]); a changed one stays.

/// One default template.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DefaultTemplate {
    pub slug: &'static str,
    pub name: &'static str,
    /// `strategy`, `initiative`, `task`, `document` or `adr`.
    pub item_type: &'static str,
    /// The task type of a task template.
    pub task_type: Option<&'static str>,
    /// When to use the type.
    pub use_when: &'static str,
    /// The content: the starter markdown with its guidance.
    pub content: &'static str,
    /// The content of the seed before KAIROS-T-0790, for a template that
    /// existed then. The upgrade replaces only a template with this content.
    pub replaces: Option<&'static str>,
}

/// The default templates, in the order of the list of the web.
pub const DEFAULT_TEMPLATES: [DefaultTemplate; 25] = [
    DefaultTemplate {
        slug: "task",
        name: "Task",
        item_type: "task",
        task_type: Some("task"),
        use_when: "Use when the team can do the work in one piece, with one result that a person can check.",
        content: include_str!("../default_templates/task.md"),
        replaces: None,
    },
    DefaultTemplate {
        slug: "bug",
        name: "Bug",
        item_type: "task",
        task_type: Some("bug"),
        use_when: "Use when the product does not do what it should do.",
        content: include_str!("../default_templates/bug.md"),
        replaces: None,
    },
    DefaultTemplate {
        slug: "tech_debt",
        name: "Tech debt",
        item_type: "task",
        task_type: Some("tech_debt"),
        use_when: "Use when the code works, but a part of it makes the next change slow, risky or hard to read.",
        content: include_str!("../default_templates/tech_debt.md"),
        replaces: None,
    },
    DefaultTemplate {
        slug: "support",
        name: "Support",
        item_type: "task",
        task_type: Some("support"),
        use_when: "Use when a person or a team asks for help, and nobody has decided what to do yet.",
        content: include_str!("../default_templates/support.md"),
        replaces: None,
    },
    // KAIROS-T-0798, KAIROS-A-0089: a research question with a timebox.
    DefaultTemplate {
        slug: "spike",
        name: "Spike",
        item_type: "task",
        task_type: Some("spike"),
        use_when: "Use when the team must answer a question before it can design or plan the work. The work has a timebox.",
        content: include_str!("../default_templates/spike.md"),
        replaces: None,
    },
    DefaultTemplate {
        slug: "initiative",
        name: "Initiative",
        item_type: "initiative",
        task_type: None,
        use_when: "Use when one objective needs more than one task, or the work of more than one person or team.",
        content: include_str!("../default_templates/initiative.md"),
        replaces: None,
    },
    DefaultTemplate {
        slug: "strategy",
        name: "Strategy",
        item_type: "strategy",
        task_type: None,
        use_when: "Use when the organization bets on a direction for many months, and many initiatives serve it.",
        content: include_str!("../default_templates/strategy.md"),
        replaces: None,
    },
    DefaultTemplate {
        slug: "adr",
        name: "ADR",
        item_type: "adr",
        task_type: None,
        use_when: "Use when a decision is hard to change later, and it crosses teams or limits the designs that follow. Each other decision goes on its item.",
        content: include_str!("../default_templates/adr.md"),
        replaces: None,
    },
    DefaultTemplate {
        slug: "design_doc",
        name: "Design Doc",
        item_type: "document",
        task_type: None,
        use_when: "Use when you design a new system, a large capability, or a large refactor that needs coordination. The test: does the work need agreement before anyone builds? Start here: this document says which other documents the design needs.",
        content: include_str!("../default_templates/design_doc.md"),
        replaces: None,
    },
    DefaultTemplate {
        slug: "prd",
        name: "PRD",
        item_type: "document",
        task_type: None,
        use_when: "Use when you must say what a system must do, so that a team can build it and test it.",
        content: include_str!("../default_templates/prd.md"),
        replaces: Some(
            "# Product Requirements Document\n\n## Problem\n\n## Goals\n\n## Non-Goals\n\n## Requirements\n\n## Open Questions\n",
        ),
    },
    DefaultTemplate {
        slug: "system_context",
        name: "System Context",
        item_type: "document",
        task_type: None,
        use_when: "Use when you must show who uses a system and which other systems it depends on.",
        content: include_str!("../default_templates/system_context.md"),
        replaces: Some(
            "# System Context\n\n## Overview\n\n## Actors\n\n## External Systems\n\n## Data Flows\n",
        ),
    },
    DefaultTemplate {
        slug: "architecture_framing",
        name: "Architecture Framing",
        item_type: "document",
        task_type: None,
        use_when: "Use when a design has open decisions, and the team must agree on each question before it chooses.",
        content: include_str!("../default_templates/architecture_framing.md"),
        replaces: Some(
            "# Architecture Framing\n\n## Context\n\n## Constraints\n\n## Options Considered\n\n## Decision Drivers\n",
        ),
    },
    DefaultTemplate {
        slug: "runbook",
        name: "Runbook",
        item_type: "document",
        task_type: None,
        use_when: "Use when a service runs in production and a person on call must keep it working.",
        content: include_str!("../default_templates/runbook.md"),
        replaces: None,
    },
    DefaultTemplate {
        slug: "postmortem",
        name: "Postmortem",
        item_type: "document",
        task_type: None,
        use_when: "Use when an incident is over. Learn from it and track the fixes. Write it without blame.",
        content: include_str!("../default_templates/postmortem.md"),
        replaces: None,
    },
    // KAIROS-T-0798: the documents of research work.
    DefaultTemplate {
        slug: "research_brief",
        name: "Research Brief",
        item_type: "document",
        task_type: None,
        use_when: "Use when research is large, or when one team asks a different team for an answer. Write it before the work starts.",
        content: include_str!("../default_templates/research_brief.md"),
        replaces: None,
    },
    DefaultTemplate {
        slug: "research_findings",
        name: "Research Findings",
        item_type: "document",
        task_type: None,
        use_when: "Use when research is done. Give the answer first, then how sure the team is and what the answer changes.",
        content: include_str!("../default_templates/research_findings.md"),
        replaces: None,
    },
    DefaultTemplate {
        slug: "team_charter",
        name: "Team Charter",
        item_type: "document",
        task_type: None,
        use_when: "Use when a team starts, or its mission or its responsibilities change.",
        content: include_str!("../default_templates/team_charter.md"),
        replaces: Some(
            "# Team Charter\n\n## Mission\n\n## Scope\n\n## Ways of Working\n\n## Success Measures\n",
        ),
    },
    DefaultTemplate {
        slug: "social_contract",
        name: "Social Contract",
        item_type: "document",
        task_type: None,
        use_when: "Use when a team agrees how its members work together.",
        content: include_str!("../default_templates/social_contract.md"),
        replaces: Some(
            "# Social Contract\n\n## Values\n\n## Agreements\n\n## Communication\n\n## Conflict Resolution\n",
        ),
    },
    DefaultTemplate {
        slug: "company_vision",
        name: "Company Vision",
        item_type: "document",
        task_type: None,
        use_when: "Use when the organization says where it wants to be in some years. The organization has one.",
        content: include_str!("../default_templates/company_vision.md"),
        replaces: Some(
            "# Company Vision\n\n## Where We Are Going\n\n## Why It Matters\n\n## How We Will Know\n",
        ),
    },
    DefaultTemplate {
        slug: "product_vision",
        name: "Product Vision",
        item_type: "document",
        task_type: None,
        use_when: "Use when you say what a product, a repository or a capability is for, and where it goes. It is not the vision of the organization.",
        content: include_str!("../default_templates/product_vision.md"),
        replaces: Some(
            "# Product Vision\n\n## Purpose\n\n## Who It Is For\n\n## Current State\n\n## Future State\n\n## Principles\n\n## What It Is Not\n",
        ),
    },
    DefaultTemplate {
        slug: "dictionary",
        name: "Dictionary",
        item_type: "document",
        task_type: None,
        use_when: "Use when you define a term of the organization. The organization has one dictionary, and the organization owns it.",
        content: include_str!("../default_templates/dictionary.md"),
        replaces: Some(
            "# Dictionary\n\nThe terms of the organization. Write one row for each term. The organization has one dictionary, on the board strategy.\n\n| Word | Part of speech | Meaning |\n|---|---|---|\n",
        ),
    },
    // KAIROS-T-0811 (COLLIERY-I-0726): the documents of a strategy.
    DefaultTemplate {
        slug: "platform_design",
        name: "Platform Design",
        item_type: "document",
        task_type: None,
        use_when: "Use when a strategy has many capabilities, and the teams must see what each one owns and how they connect.",
        content: include_str!("../default_templates/platform_design.md"),
        replaces: None,
    },
    DefaultTemplate {
        slug: "principles",
        name: "Principles",
        item_type: "document",
        task_type: None,
        use_when: "Use when a strategy has rules that each design below it must follow.",
        content: include_str!("../default_templates/principles.md"),
        replaces: None,
    },
    DefaultTemplate {
        slug: "open_questions",
        name: "Open Questions",
        item_type: "document",
        task_type: None,
        use_when: "Use when a strategy has questions that cross its capabilities, and each ruling must stay on record.",
        content: include_str!("../default_templates/open_questions.md"),
        replaces: None,
    },
    DefaultTemplate {
        slug: "glossary",
        name: "Glossary",
        item_type: "document",
        task_type: None,
        use_when: "Use when a strategy or a design has its own terms. The terms of the organization as a whole go in the Dictionary.",
        content: include_str!("../default_templates/glossary.md"),
        replaces: None,
    },
];

/// The slugs of the templates that KAIROS-T-0811 added: the documents of a
/// strategy. The migrations `design_pack` add them where they are missing.
pub const STRATEGY_DOCUMENT_SLUGS: [&str; 4] = [
    "platform_design",
    "principles",
    "open_questions",
    "glossary",
];

/// A default template as 0.25.0 released it, for a template that changed
/// after (KAIROS-T-0810). The upgrade replaces only a template with this
/// content, and a "use when" with this line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplacedTemplate {
    pub slug: &'static str,
    /// The content of 0.25.0.
    pub content: &'static str,
    /// The "use when" of 0.25.0, when the line changed after.
    pub use_when: Option<&'static str>,
}

/// The templates that changed after 0.25.0, with their text of 0.25.0.
pub const REPLACED_0_25: [ReplacedTemplate; 5] = [
    ReplacedTemplate {
        slug: "prd",
        content: include_str!("../default_templates/replaced/0.25/prd.md"),
        use_when: None,
    },
    ReplacedTemplate {
        slug: "design_doc",
        content: include_str!("../default_templates/replaced/0.25/design_doc.md"),
        use_when: Some(
            "Use when you design a new system or a large feature. Start here: this document says which other documents the design needs.",
        ),
    },
    ReplacedTemplate {
        slug: "adr",
        content: include_str!("../default_templates/replaced/0.25/adr.md"),
        use_when: Some(
            "Use when you make a decision that is hard to change later, or that other teams must follow.",
        ),
    },
    ReplacedTemplate {
        slug: "architecture_framing",
        content: include_str!("../default_templates/replaced/0.25/architecture_framing.md"),
        use_when: None,
    },
    // KAIROS-T-0811: the strategy takes the shape of an executive summary.
    ReplacedTemplate {
        slug: "strategy",
        content: include_str!("../default_templates/replaced/0.25/strategy.md"),
        use_when: None,
    },
];

/// The templates that changed after 0.26.0, with their text of 0.26.0
/// (KAIROS-T-0854): one sentence of the guidance of `support` had a
/// semicolon, and the plain-language check reports a semicolon in prose.
/// The migrations `system_support_template_plain` (public) and
/// `support_template_plain` (tenant) replace a template that has this text.
pub const REPLACED_0_26: [ReplacedTemplate; 1] = [ReplacedTemplate {
    slug: "support",
    content: include_str!("../default_templates/replaced/0.26/support.md"),
    use_when: None,
}];

/// The SQL literal of a text, as the migrations of KAIROS-T-0790 write it:
/// `E'…'`, with `\`, `'` and the newline escaped. Pure.
pub fn sql_literal(text: &str) -> String {
    let escaped = text
        .replace('\\', "\\\\")
        .replace('\'', "\\'")
        .replace('\n', "\\n");
    format!("E'{escaped}'")
}

#[cfg(test)]
mod tests {
    use super::*;

    const TENANT_UP: &str =
        include_str!("../migrations/tenant/2026-11-25-000200_templates_with_guidance/up.sql");
    const PUBLIC_UP: &str = include_str!(
        "../migrations/public/2026-11-25-000200_system_templates_with_guidance/up.sql"
    );

    const TENANT_RESEARCH_UP: &str =
        include_str!("../migrations/tenant/2026-12-01-000300_research_templates/up.sql");
    const PUBLIC_RESEARCH_UP: &str =
        include_str!("../migrations/public/2026-12-01-000200_system_research_templates/up.sql");

    const TENANT_DESIGN_PACK_UP: &str =
        include_str!("../migrations/tenant/2026-12-21-000100_templates_design_pack/up.sql");
    const PUBLIC_DESIGN_PACK_UP: &str =
        include_str!("../migrations/public/2026-12-21-000100_system_templates_design_pack/up.sql");

    const TENANT_SUPPORT_PLAIN_UP: &str =
        include_str!("../migrations/tenant/2026-12-26-000100_support_template_plain/up.sql");
    const PUBLIC_SUPPORT_PLAIN_UP: &str =
        include_str!("../migrations/public/2026-12-26-000100_system_support_template_plain/up.sql");

    const TENANT_DICTIONARY_UP: &str = include_str!(
        "../migrations/tenant/2026-12-28-000500_dictionary_of_the_organization/up.sql"
    );
    const PUBLIC_DICTIONARY_UP: &str = include_str!(
        "../migrations/public/2026-12-28-000100_system_dictionary_of_the_organization/up.sql"
    );

    /// KAIROS-T-0893: the new migrations replace the "use when" of the
    /// dictionary, only where a released migration wrote it.
    #[test]
    fn the_dictionary_migrations_replace_the_released_use_when() {
        for (name, released, migration) in [
            ("tenant", TENANT_UP, TENANT_DICTIONARY_UP),
            ("public", PUBLIC_UP, PUBLIC_DICTIONARY_UP),
        ] {
            let (_, old) = migration
                .split_once("AND use_when = ")
                .expect("the match on the old line");
            assert!(
                released.contains(old.trim().trim_end_matches(';')),
                "{name}"
            );
        }
    }

    /// KAIROS-T-0854: the new migrations replace the text of 0.26.0 with
    /// the text of the file, only where the template has the text of
    /// 0.26.0, and the released migrations keep that text.
    #[test]
    fn the_support_migrations_replace_the_text_of_0_26() {
        for replaced in REPLACED_0_26 {
            let slug = replaced.slug;
            let template = DEFAULT_TEMPLATES
                .iter()
                .find(|t| t.slug == slug)
                .expect("a default template");
            assert_ne!(template.content, replaced.content, "{slug}: no change");
            assert!(replaced.content.contains("decides; an agent"), "{slug}");
            assert!(!template.content.contains(';'), "{slug}: a semicolon");
            let new = sql_literal(template.content);
            let old = sql_literal(replaced.content);
            for (name, released, migration, target) in [
                (
                    "tenant",
                    TENANT_UP,
                    TENANT_SUPPORT_PLAIN_UP,
                    "UPDATE templates\n",
                ),
                (
                    "public",
                    PUBLIC_UP,
                    PUBLIC_SUPPORT_PLAIN_UP,
                    "UPDATE public.system_templates\n",
                ),
            ] {
                assert!(released.contains(&old), "{name}: 0.26.0 has {slug}");
                assert!(!released.contains(&new), "{name}: the released text");
                assert!(migration.contains(target), "{name}: the table");
                assert!(
                    migration.contains(&format!("SET content = {new},")),
                    "{name}: the new {slug}"
                );
                assert!(
                    migration.contains(&format!("AND content = {old};")),
                    "{name}: the match on the old {slug}"
                );
                assert_eq!(migration.matches("UPDATE ").count(), 1, "{name}");
                assert!(
                    migration.contains(&format!("WHERE slug = '{slug}'")),
                    "{name}"
                );
            }
        }
        // Only a system default of a tenant changes.
        assert!(TENANT_SUPPORT_PLAIN_UP.contains("WHERE slug = 'support' AND is_system_default"));
    }

    /// KAIROS-T-0811: the documents of a strategy are in the new migrations
    /// only, as an insert that a slug of the table stops.
    #[test]
    fn the_design_pack_migrations_add_the_documents_of_a_strategy() {
        for slug in STRATEGY_DOCUMENT_SLUGS {
            let template = DEFAULT_TEMPLATES
                .iter()
                .find(|t| t.slug == slug)
                .expect("a default template");
            assert_eq!(template.item_type, "document", "{slug}");
            let row = format!(
                "('{}', '{slug}', {}, ",
                template.name,
                sql_literal(template.content)
            );
            for (name, released, migration) in [
                ("tenant", TENANT_UP, TENANT_DESIGN_PACK_UP),
                ("public", PUBLIC_UP, PUBLIC_DESIGN_PACK_UP),
            ] {
                assert!(migration.contains(&row), "{name}: the row of {slug}");
                assert!(!released.contains(&row), "{name}: {slug} is new");
            }
        }
    }

    /// KAIROS-T-0810: the new migrations replace the text of 0.25.0 with
    /// the text of the files, and the released migrations keep the text of
    /// 0.25.0.
    #[test]
    fn the_design_pack_migrations_replace_the_text_of_0_25() {
        for replaced in REPLACED_0_25 {
            let slug = replaced.slug;
            let template = DEFAULT_TEMPLATES
                .iter()
                .find(|t| t.slug == slug)
                .expect("a default template");
            assert_ne!(template.content, replaced.content, "{slug}: no change");
            let new = sql_literal(template.content);
            let old = sql_literal(replaced.content);
            for (name, released, migration) in [
                ("tenant", TENANT_UP, TENANT_DESIGN_PACK_UP),
                ("public", PUBLIC_UP, PUBLIC_DESIGN_PACK_UP),
            ] {
                assert!(released.contains(&old), "{name}: 0.25.0 has {slug}");
                assert!(migration.contains(&new), "{name}: the new {slug}");
                assert!(
                    migration.contains(&format!("AND content = {old};")),
                    "{name}: the match on the old {slug}"
                );
                if let Some(old_use_when) = replaced.use_when {
                    assert_ne!(template.use_when, old_use_when, "{slug}: no change");
                    assert!(
                        migration.contains(&format!(
                            "SET use_when = {} WHERE slug = '{slug}'",
                            sql_literal(template.use_when)
                        )),
                        "{name}: the new use_when of {slug}"
                    );
                    assert!(
                        migration
                            .contains(&format!("AND use_when = {};", sql_literal(old_use_when))),
                        "{name}: the match on the old use_when of {slug}"
                    );
                }
            }
        }
    }

    /// The templates of KAIROS-T-0798 are in the new migrations only: the
    /// released ones do not change.
    #[test]
    fn the_research_templates_are_in_their_own_migrations() {
        for slug in ["spike", "research_brief", "research_findings"] {
            let template = DEFAULT_TEMPLATES
                .iter()
                .find(|t| t.slug == slug)
                .expect("a default template");
            let content = sql_literal(template.content);
            for (name, old, new) in [
                ("tenant", TENANT_UP, TENANT_RESEARCH_UP),
                ("public", PUBLIC_UP, PUBLIC_RESEARCH_UP),
            ] {
                assert!(new.contains(&content), "{name}: {slug} is in the new one");
                assert!(
                    !old.contains(&content),
                    "{name}: {slug} is not in the old one"
                );
            }
        }
    }

    /// One template for each fixed type, and each fixed type has one.
    #[test]
    fn each_fixed_type_has_one_template() {
        let fixed = [
            ("task", Some("task")),
            ("task", Some("bug")),
            ("task", Some("tech_debt")),
            ("task", Some("support")),
            ("task", Some("spike")),
            ("initiative", None),
            ("strategy", None),
            ("adr", None),
        ];
        for (item_type, task_type) in fixed {
            let count = DEFAULT_TEMPLATES
                .iter()
                .filter(|t| t.item_type == item_type && t.task_type == task_type)
                .count();
            assert_eq!(count, 1, "{item_type} {task_type:?}");
        }
        let mut slugs: Vec<&str> = DEFAULT_TEMPLATES.iter().map(|t| t.slug).collect();
        slugs.sort_unstable();
        slugs.dedup();
        assert_eq!(slugs.len(), DEFAULT_TEMPLATES.len(), "each slug one time");
    }

    /// The shape of each template: guidance under each `##` heading (or a
    /// `###` heading that has it), no title (the item has one), no emoji,
    /// and a "use when" that starts so.
    #[test]
    fn each_template_has_guidance_and_no_title_or_emoji() {
        for template in DEFAULT_TEMPLATES {
            let slug = template.slug;
            assert!(template.use_when.starts_with("Use when "), "{slug}");
            assert!(
                !template.content.lines().any(|l| l.starts_with("# ")),
                "{slug}: a title"
            );
            assert!(
                !template
                    .content
                    .chars()
                    .any(|c| ('\u{2600}'..='\u{27BF}').contains(&c) || c >= '\u{1F000}'),
                "{slug}: an emoji"
            );
            let lines: Vec<&str> = template.content.lines().collect();
            for (index, line) in lines.iter().enumerate() {
                if !line.starts_with("## ") {
                    continue;
                }
                let next = lines[index + 1..]
                    .iter()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or_else(|| panic!("{slug}: nothing under {line}"));
                let guidance = next.starts_with('*') && !next.starts_with("**");
                assert!(
                    guidance || next.starts_with("### "),
                    "{slug}: no guidance under {line}"
                );
            }
        }
    }

    /// The guidance and the "use when" pass the plain-language check
    /// (KAIROS-D-0009).
    #[test]
    fn the_guidance_is_plain_language() {
        let mut failures = Vec::new();
        for template in DEFAULT_TEMPLATES {
            let mut texts = vec![template.use_when.to_string()];
            texts.extend(
                template
                    .content
                    .lines()
                    .filter(|l| l.starts_with('*') && !l.starts_with("**") && l.ends_with('*'))
                    .map(|l| l.trim_matches('*').to_string()),
            );
            for text in texts {
                for violation in kairos_plain::check_text(&text) {
                    failures.push(format!(
                        "{}: {} {}: {text:?}",
                        template.slug, violation.rule, violation.message
                    ));
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// The migrations have the text of the files: a change of a file needs
    /// a new migration (the old ones are released and do not change). A
    /// template of KAIROS-T-0798 is in the migrations `research_templates`,
    /// and a template of KAIROS-T-0810 in the migrations `design_pack`.
    #[test]
    fn the_migrations_have_the_text_of_the_files() {
        let tenant = format!(
            "{TENANT_UP}{TENANT_RESEARCH_UP}{TENANT_DESIGN_PACK_UP}{TENANT_SUPPORT_PLAIN_UP}{TENANT_DICTIONARY_UP}"
        );
        let public = format!(
            "{PUBLIC_UP}{PUBLIC_RESEARCH_UP}{PUBLIC_DESIGN_PACK_UP}{PUBLIC_SUPPORT_PLAIN_UP}{PUBLIC_DICTIONARY_UP}"
        );
        for template in DEFAULT_TEMPLATES {
            let content = sql_literal(template.content);
            let use_when = sql_literal(template.use_when);
            for (name, migration) in [("tenant", tenant.as_str()), ("public", public.as_str())] {
                assert!(
                    migration.contains(&content),
                    "{name} migration: the content of {}",
                    template.slug
                );
                assert!(
                    migration.contains(&use_when),
                    "{name} migration: the use_when of {}",
                    template.slug
                );
                if let Some(old) = template.replaces {
                    assert!(
                        migration.contains(&sql_literal(old)),
                        "{name} migration: the old content of {}",
                        template.slug
                    );
                }
            }
        }
    }
}
