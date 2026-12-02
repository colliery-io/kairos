-- KAIROS-T-0798 (COLLIERY-I-0702, KAIROS-A-0089): the default templates of
-- research work: the task type spike, and the documents Research Brief and
-- Research Findings. Generated from crates/kairos-db/default_templates/ and
-- crates/kairos-db/src/default_templates.rs; a test of that module checks
-- that this text is the same.
--
-- WHAT THIS DOES TO THE DATA OF A TENANT
--
-- 3 rows in templates and 1 in template_metadata, going forward only: no
-- item changes. A slug or a fixed type that the tenant has is not added
-- again, and a template of the tenant stays as it is. The spike template
-- names the metadata timebox_end as required, with no default: a create
-- stamps no value. templates is small.
--
-- Re-runnable.

INSERT INTO templates (name, slug, content, is_system_default, item_type, task_type, use_when) VALUES
    ('Spike', 'spike', E'## Question\n\n*Write one question that has an answer. Example: "Can the server build the index of a repository of 2 million lines in less than 10 minutes?"*\n\n## Risk\n\n*Name each item that waits for the answer, by its short code. Say what goes wrong if the team plans the work without the answer.*\n\n## What is an answer\n\n*Say which result means "yes" and which result means "no". Say the form of the answer: a number, a choice or a prototype.*\n\n## Approach\n\n*Say in a few sentences how you will find the answer. Say where the work is: a repository, a notebook or a document.*\n\n## Timebox\n\n*The metadata `timebox_end` has the end date. Say who decides at the checkpoint: continue, change direction or stop. Write each checkpoint as a note on this task.*\n\n## Output\n\n*Fill in this section at the end. Give a link to each output. The answer is the last note of this task, not a section.*\n\n## Exit criteria\n\n*Move the task to Completed only when each item is true.*\n\n- [ ] The last note has the answer, or it says "no answer" and gives the reason.\n- [ ] Each item that waited has an `informs` link from this task or from its findings document, or a new spike that blocks it.\n- [ ] The owner of each item that waited knows the answer.\n', true, 'task', 'spike', E'Use when the team must answer a question before it can design or plan the work. The work has a timebox.'),
    ('Research Brief', 'research_brief', E'## Questions\n\n*Write each question as one sentence that has an answer. In a research initiative, each question becomes a spike.*\n\n- \n\n## Who asks, who answers\n\n*Name the team that needs the answer and the team that finds it. Name one person in each team.*\n\n- **Asks**:\n- **Answers**:\n\n## What waits\n\n*Name each item that the research blocks, by its short code. Say what goes wrong if that work starts without the answer.*\n\n- \n\n## The answer that is needed\n\n*Say the form of the answer: a number, a choice, a prototype or a recommendation. Say how sure the answer must be, and which result means "stop".*\n\n## Timebox and checkpoints\n\n*Give the end date. Say who decides at each checkpoint: continue, change direction or stop.*\n\n- **End date**:\n- **Who decides**:\n\n## Out of scope\n\n*Say what the research does not answer.*\n\n- \n\n## Exit criteria\n\n*Publish the brief only when each item is true.*\n\n- [ ] The team that asks and the team that answers agree on the questions.\n- [ ] Each item that waits has a `blocks` link from the research.\n- [ ] The timebox has an end date.\n', true, 'document', NULL, E'Use when research is large, or when one team asks a different team for an answer. Write it before the work starts.'),
    ('Research Findings', 'research_findings', E'## Question\n\n*Write the question as the team asked it. Give the short code of the spike or of the research initiative.*\n\n## Answer\n\n*Write the answer first, in one paragraph. "No answer" is a possible answer: say why the research found none.*\n\n## How sure\n\n*Say how sure the team is, and why. Say what can make the answer wrong.*\n\n## How we found it\n\n*Describe the method in a few sentences. Do not put the data here: give a link in "Output".*\n\n## Limits\n\n*Say what the answer does not cover.*\n\n- \n\n## What it means for the work\n\n*Write one row for each item that waited. Say if the work goes on, changes or stops.*\n\n| Item | What the answer means |\n|---|---|\n|  |  |\n\n## Output\n\n*Give a link to each output: the paper, the notebook, the repository, the prototype.*\n\n- \n\n## Follow-up questions\n\n*Write each new question. Give its short code when it has a spike.*\n\n- \n\n## Exit criteria\n\n*Publish the findings only when each item is true.*\n\n- [ ] The answer is in the first paragraph of "Answer".\n- [ ] Each item that waited has a row in "What it means for the work".\n- [ ] Each item that waited has an `informs` link from this document.\n', true, 'document', NULL, E'Use when research is done. Give the answer first, then how sure the team is and what the answer changes.')
ON CONFLICT DO NOTHING;

INSERT INTO template_metadata (template_id, metadata_definition_id, default_value, required)
SELECT t.id, d.id, NULL, true
FROM templates t
JOIN metadata_definitions d ON d.slug = 'timebox_end' AND d.is_system_default
WHERE t.slug = 'spike' AND t.is_system_default AND t.task_type = 'spike'
ON CONFLICT (template_id, metadata_definition_id) DO NOTHING;
