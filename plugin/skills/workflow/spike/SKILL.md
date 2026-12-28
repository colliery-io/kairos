---
name: spike
description: Run one Kairos spike, a research question with a timebox, from the question to the answer, or run one research initiative. Use when the user names a spike, asks a question that other work waits for, or when implement gets a task of the type spike.
argument-hint: "A spike short code, an initiative short code, or the question"
---

# Spike

A spike is a task of the type `spike`: one research question with a timebox. It removes an unknown that is a risk to the work. The output is an answer, not code.

Kairos records the dependency and does not enforce it (KAIROS-A-0089). No rule of the server reads the answer. You manage the links at the end. A spike that ends with no answer frees the items that waited, as each Completed blocker does. So do each step of "End".

Given a short code, `get_item` it and continue at the step that its notes show. Given a question, start at "Start".

## Start

1. **Search first.** `search` with the words of the question, for a spike or a `research_findings` document that has the answer. When one has it, give it to the user and stop: create nothing.
2. **Create the spike.** `create_item` with `item_type: task`, `task_type: spike` and `board`: the delivery board of the team that does the work. The create takes no content. It gives back the template as version 1: fill in each section with `update_item` (send version 1). When the work is for a different team, send `from_team`: the task is then a request in the support lane of that team ([CROSS-TEAM-FILING.md](../implement/CROSS-TEAM-FILING.md)).
3. **Ask again with the item.** `related_work` on the new spike finds work with the same meaning in other words. When it shows an open spike with the same question, tell the user. Do not archive the new spike without the permission of the user.
4. **Set the timebox.** `set_metadata` with `timebox_end`: a date, `YYYY-MM-DD`. Ask the user for the date when the request gives none. A create does not set it.
5. **Choose the parent.** `parent` on the create, or `set_parent` after it. A spike is a child of an initiative as each task is: the initiative of the work, or a research initiative. One case has no parent: a spike that blocks an initiative is never a child of that initiative. That spike must run before the initiative is in Active, and a board policy can refuse the move of a task to Active while its initiative is not in Active or Monitoring (KAIROS-A-0040).
6. **Link what waits.** `link_items` with `blocks` from the spike to each item that waits for the answer: a task, or an initiative. Give no edge to work that does not wait.
7. `transition_item` to Active before the work.

## Work

Do the work where the spike says: a repository, a notebook, a document. The work ends at an answer, or at `timebox_end`: then go to "Checkpoint". Kairos does not hold the data or the method. `append_note` each finding and each dead end on the spike, and end each note with a `Next step:` line.

When the spike needs reading (docs, papers, the facts of an API), use the `research` skill with the spike as the item that asks. It writes a `research_findings` document with the spike as parent.

When the work is in a repository, open a worktree as `implement` does ("Open the work"). The push policy and the commit rules of `implement` apply.

## Checkpoint

At `timebox_end`, stop and decide with the user. `append_note` a checkpoint note: what you know, what is left, and the decision.

- **Continue**: `set_metadata` with a new `timebox_end`.
- **Change direction**: edit the question in the spike, and say in the note why. Set a new `timebox_end`.
- **Stop**: go to "End" with no answer.

Do not continue after the date with no checkpoint note.

## End

1. **Write the answer.** `append_note` the last note: the answer in one paragraph, and how sure you are. For no answer, write "No answer" and the reason. Fill in "Output" in the spike with a link to each output.
2. **Write the findings, when they are necessary.** A spike that blocks an initiative needs a `research_findings` document, because an `informs` edge to an initiative comes only from a document or an ADR. Large research needs one too. `create_item` with `item_type: document`, `template: research_findings`, `team`: your team, and `parent`: the spike. Then `update_item` (send version 1).
3. **Complete the spike.** `transition_item` to Completed, with an answer or with none. The server tells the claimant of each item that waited that the blocker is cleared. It does not say what the answer is.
4. **Correct the links.**
   - With an answer, "yes" or "no": `link_items` with `informs` to each item that waited. From the spike to a task. From the findings document to an initiative, a strategy or a task.
   - With no answer: the unknown is still there. Create the follow-up spike and link `blocks` from it to each item that waited. When the user wants no follow-up, say so on each item that waited: the work has no answer.
5. **Tell each owner.** `append_note` on each item that waited: what the answer means for that item (go on, change, or stop), with the short code of the spike. Write `@<user name>` for the owner or the claimant when a different person has the item. `list_members` gives the user names.

An answer of "not possible" is an answer. The owner of the item that waited then closes or changes that item. Do not decide for the owner.

## A research initiative

Large research is an initiative. It has many questions, and each question is a spike.

1. `create_item` with `item_type: initiative`, then fill in the template with `update_item` (send version 1). Delete each section that does not apply.
2. `set_metadata` with `initiative_kind: research` and `timebox_end`.
3. Write the brief: `create_item` with `item_type: document`, `template: research_brief`, `team`: your team, and `parent`: the initiative. The team that asks and the team that answers agree on it before Ready.
4. `link_items` with `blocks` from the research initiative to each initiative that waits.
5. In Decompose, create one spike for each question, with the research initiative as parent. The spikes start when the research initiative is in Active. Link the spikes with `blocks` when one must wait for a different one, and give no edge to spikes that can go in parallel.
6. Each spike goes through "Start" to "End". At the end of the initiative, write one `research_findings` document with the initiative as parent, and do steps 4 and 5 of "End" for the items that the initiative blocked.

The columns of the board are the same as for each initiative.

## What stays out

- No dataset, run record or result table in Kairos. Give a link.
- No new note format. A checkpoint and an answer are plain notes.

An image in the content (a screenshot, a diagram): `upload_image` gives the markdown, and you write it into the content yourself. See [Images in item content](../../../references/item-images.md).
