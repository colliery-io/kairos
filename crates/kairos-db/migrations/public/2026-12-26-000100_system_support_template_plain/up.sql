-- KAIROS-T-0854 (COLLIERY-I-0734, KAIROS-A-0087): the guidance of the default
-- template `support` had a semicolon in one sentence. The plain-language
-- check reports a semicolon in prose since KAIROS-T-0846 (STE-C4), and the
-- guidance of each default template must pass that check. The sentence is
-- two sentences now. Generated from crates/kairos-db/default_templates/ and
-- crates/kairos-db/src/default_templates.rs; a test of that module checks
-- that this text is the same.
--
-- WHAT THIS DOES TO THE DATA
--
-- An in-place upgrade of one system template, going forward only: no item
-- changes. The row `support` of public.system_templates, the source of the
-- templates of a new tenant, gets the new content when it has the text of
-- 0.26.0 (default_templates/replaced/0.26/). A changed one keeps its content. The table is small.
--
-- Re-runnable.
UPDATE public.system_templates
SET content = E'## Request\n\n*Write the request in the words of the person who asked. Name the person or the team, and how to reach them.*\n\n## Context\n\n*Give the facts that you have: the account, the version, the time, the links.*\n\n## Triage\n\n*Write the decision and the reason: planned work, work now, another team, or will not do. A person on the board decides. An agent writes a proposal.*\n\n## Answer\n\n*Write what you told the person, and when.*\n\n## Exit criteria\n\n*Move the task to Completed only when each item is true.*\n\n- [ ] A person decided the triage, and the task says the decision.\n- [ ] The person who asked has an answer.\n',
    updated_at = now()
WHERE slug = 'support'
  AND content = E'## Request\n\n*Write the request in the words of the person who asked. Name the person or the team, and how to reach them.*\n\n## Context\n\n*Give the facts that you have: the account, the version, the time, the links.*\n\n## Triage\n\n*Write the decision and the reason: planned work, work now, another team, or will not do. A person on the board decides; an agent writes a proposal.*\n\n## Answer\n\n*Write what you told the person, and when.*\n\n## Exit criteria\n\n*Move the task to Completed only when each item is true.*\n\n- [ ] A person decided the triage, and the task says the decision.\n- [ ] The person who asked has an answer.\n';
