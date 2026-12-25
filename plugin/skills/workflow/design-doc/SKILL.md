---
name: design-doc
description: Write the design doc set of a capability, a system or an initiative from the templates — a thin draft, a grill of the draft against the guidance, ADR candidates, and a last grill as a reader. Pass an initiative or strategy short code, or a title.
argument-hint: "<initiative or strategy short code> | \"<title of the design>\""
disable-model-invocation: true
---

# Design doc

The arguments are: `$ARGUMENTS`

Write the design of one capability, one system or one initiative as a set of Kairos documents. The set proves that the people agreed before anyone builds. The documents are the record: a compaction loses the conversation, but not the documents.

**Never call `transition_item`.** The user moves the items.

## 1. Find the parent and the entry

The parent is the item that the design belongs to:

- **A design of one initiative**: the initiative (`PREFIX-I-NNNN`).
- **A design of a capability of a strategy**: the strategy (`PREFIX-S-NNNN`). A capability outlives an initiative, so its design stays with the strategy. The initiatives that build it are children of the strategy. Ask which capability the design is for. Start the title of each document of the set with its name: "<Capability>: Design Doc", "<Capability>: PRD".
- **A title, no item**: ask the user which item is the parent. A design with no parent is possible: say so, and go on.

`get_item` the parent and each document that supports it. For a strategy, read its Platform Design, its Principles and its Glossary: the design must agree with them.

The entry is what the user brings. Name it, then follow it:

| Entry | The user has | Do |
|---|---|---|
| A rough idea | a problem, some notes | steps 2 to 7 |
| A partial draft | a document, a transcript, items | read all of it first, then steps 2 to 7 |
| One decision | a choice that is made, or must be made | step 5 only |

## 2. Decide the set

Ask one question: does this work need agreement before anyone builds?

- **Yes** — a new system, a large capability, a large refactor that needs coordination: the full set.
- **Only one decision crosses a team or a system**: an ADR alone (step 5).
- **No** — a small change with a clear scope, a bug, tech debt of one team: no document. Say so. The user decides.

## 3. Make the documents

The Design Doc is the cover. It names each other document of the set in its table "Documents of the design".

| Template | What it holds | When |
|---|---|---|
| `design_doc` | what the system is, why it exists, the capability areas, the constraints, the principles, the open questions | each time |
| `system_context` | the actors, the external systems, the diagram, the interactions | each time |
| `prd` | the requirements and the non-functional requirements, by capability area | each time |
| `architecture_framing` | each open decision, its constraints, the order of the decisions, the ADR candidates | when a decision is open |
| `glossary` | the terms of the design | when a term settles, and the parent strategy has no glossary |

For each one: `create_item {item_type: document, template: <slug>, board: <team_board>, parent: <the parent>, title: ...}`, then fill it in with `update_item` (send version 1). `parent` writes the `supports` edge. Write the short code of each document in the table of the cover. Link each document to its repository with `link_items` (`impacts`) when the design is about one.

`board` is the board that owns the document: `team_board` of the wiring (the SessionStart context, or `kairos config show`). With none, call `my_boards` and ask the user which board owns these documents. A server that refuses one of these templates is older than this skill. Tell the user that the deployment needs an upgrade, and stop.

Name each document only by the short code in the result (the `kairos-vocabulary` skill).

## 4. Draft, then grill the draft

Ground first: [GROUND.md](../../meta/kairos/GROUND.md). Write its "Read: ..." sentence before the draft.

Follow [DRAFT-GRILL.md](../../meta/grilling/DRAFT-GRILL.md): read the templates, take in the material, write the thin draft, grill it against the guidance, close with one line for each section.

The discovery questions, for thin material: what is the system or the capability, in one sentence? What is broken or missing today? Is it a new system, a new capability of a system, or a large refactor? Which other teams or systems does it change? Which notes, items or documents exist?

The order of the draft: the cover without its overview, the System Context, the PRD, the Architecture Framing, then the overview of the cover.

The failure modes that give most of the questions are in [FAILURE-MODES.md](FAILURE-MODES.md). Read it before the first question.

An open question has one home. A decision that is open goes in the Architecture Framing. A requirement that is open goes in the PRD. Each other one goes in the cover.

A target of a non-functional requirement comes from its owner. When nobody gave one, write `PLACEHOLDER` with the owner. Do not write a number of your own.

## 5. Decisions and ADRs

A decision appears at two times: when a grill question settles, and in a last read of the Architecture Framing after the grill. Use one test both times.

A decision is an **ADR candidate** when it is a real choice between valid options, and it is hard to reverse. A choice that is easy to change later is not a candidate: it is a line of the design.

- **Required**: the decision crosses a team or a system. A shared contract, an interface, a data format between teams, shared infrastructure. The test: when it goes wrong or changes later, does a different team pay? Then it needs an ADR before the team acts on it.
- **Recommended**: the decision stays inside one team, and it limits the designs that follow. It stays a row of the table. Write its ADR only when the user asks.

Write each candidate in the table "ADR candidates" of the Architecture Framing: the decision, required or recommended, the owner, the teams with an obligation. Write an ADR for each required candidate when the team makes the decision. The bar is the one of the `domain-modeling` skill ("An ADR is for a foundational decision"): few decisions of a design pass it.

To write one, use "Record this decision" of the `domain-modeling` skill, with `parent` the parent of the design. Two rules add to it:

- **Context**: name the failure of the approach of today, and the teams that it affects.
- **Obligations on other teams**: name each change that the decision makes mandatory for a different team. A person who speaks for that team takes part before the ADR moves to Decided. Tell the user who that is.

Grill the ADR as in step 4 before you leave it. Write its short code in the table.

For the entry "one decision", ask what the template of the ADR needs and the material does not give: the choice, what forced it, the options, the decision and its reason, and who pays for it.

## 6. Terms

When the meaning of a term settles, write it at once. The glossary is the Glossary document of the parent strategy. When there is none, it is a `glossary` document of this design. A term of the organization as a whole goes in the Dictionary: propose it to the user, and do not write it there yourself.

A glossary row is a word and one meaning. It has no design and no decision.

## 7. Grill the set as a reader

Follow [READER-GRILL.md](../../meta/grilling/READER-GRILL.md) with these roots, in this order:

1. What is being built? The documents say it with no inference.
2. Why now? Each problem is a fact that a reader can check.
3. What do the words mean? Each term that a reader needs is in the glossary.
4. What must it do? An engineer can start to split the work from the requirements. Each target has a number, or a `PLACEHOLDER` with an owner.
5. Which decisions are open? Each one has an owner and a way to an answer.
6. Can delivery start? A team can go to tasks with these documents as they are.

## 8. Close

1. `get_item` each document of the set and read it in full.
2. Give the verdict of step 7, the short code of each document and each ADR, and each `PLACEHOLDER` with its owner.
3. A document starts as a draft. When the user agrees with the text, `set_lifecycle` with `lifecycle: published` publishes it. A `PLACEHOLDER` stays visible in a published document: it is work for its owner.
4. When the verdict is Ready and the parent is an initiative, offer `/kairos:decompose` on it. When the parent is a strategy, offer `/kairos:design-strategy <strategy short code>`: it plans the initiatives that build the design, and links the cover to each one with `informs`.

An image in the content (a screenshot, a diagram): `upload_image` gives the markdown, and you write it into the content yourself. See [Images in item content](../../../references/item-images.md).
