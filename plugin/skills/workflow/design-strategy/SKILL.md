---
name: design-strategy
description: Write a strategy and its documents from the templates — the strategy, the Platform Design, the Principles, the Glossary and the Open Questions — then plan its initiatives in an order. Pass a strategy short code, or a title for a new strategy.
argument-hint: "<strategy short code> | \"<title of a new strategy>\""
disable-model-invocation: true
---

# Design a strategy

The arguments are: `$ARGUMENTS`

A strategy is a bet on a direction for many months. Write it as a set of Kairos items: the strategy, and the documents that support it. Then plan the initiatives that serve it. The items are the record: a compaction loses the conversation, but not the items.

A strategy is long. It does not have each initiative at the start. Run this skill again when the strategy changes or gets new initiatives: it reads what exists and adds to it.

**Never call `transition_item`.** The user moves the items.

## 1. Find or create the strategy

- **A short code** (`PREFIX-S-NNNN`): `get_item` it, and each document and ADR that supports it. Then read its initiatives: `get_item` of the strategy lists them as its children. `get_item` each one that is not archived. It gives the column of the initiative, the initiatives that block it and the initiatives that it blocks.
- **A title**: confirm the title and the board with the user. `my_boards` with `board_level: strategy` gives the board. Then `create_item {item_type: strategy, board: <strategy board>, title: ...}`. From then on, name the strategy only by its short code.
- **No argument**: ask the user which strategy. Do not guess.

In a done column, do not grill: offer a new strategy.

## 2. The set

| Item | Template | What it holds |
|---|---|---|
| The strategy | `strategy` | why it exists, the business value, what it does, the table of capabilities, the measures, the risks, the table of its documents |
| Platform Design | `platform_design` | the map: each capability, what it owns, its interfaces, each boundary today and to be |
| Principles | `principles` | the rules that each design below the strategy follows |
| Glossary | `glossary` | the terms of the strategy |
| Open Questions | `open_questions` | each open question with its owner, and each ruling |

Make a document when the strategy needs it, not before: `create_item {item_type: document, template: <slug>, board: <team_board>, parent: <strategy>, title: ...}`, then `update_item` (send version 1). `parent` writes the `supports` edge. Write its short code in the table "Documents of the strategy".

`board` is the board that owns the document: `team_board` of the wiring (the SessionStart context, or `kairos config show`). With none, call `my_boards` and ask the user which board owns these documents. A server that refuses one of these templates is older than this skill. Tell the user that the deployment needs an upgrade, and stop.

When to make each one: the Platform Design when the strategy has more than one capability; the Principles when the first rule settles that more than one design must follow; the Glossary when the first term settles; the Open Questions when the first question crosses capabilities.

A **capability** is a job that must be done. It is a row of the strategy and an entry of the Platform Design. It is not an item, and it is not a team or a system. One initiative or many initiatives build it.

The order of the work is not a document. It is the initiatives of the strategy and their `blocks` edges (step 5).

## 3. Draft, then grill the draft

Ground first: [GROUND.md](../../meta/kairos/GROUND.md), the part "With no task and no repository". Write its "Read: ..." sentence before the draft.

**A strategy that has text already** (a later run): do not draft again. Read the strategy and each document. List each statement that has a state, and what the new material of the user changes. Grill only those. Write each answer with `edit_item`, not with a full update. A statement that a person ruled on stays as it is, unless the user asks to open it again.

**A new strategy**: follow [DRAFT-GRILL.md](../../meta/grilling/DRAFT-GRILL.md): read the templates, take in the material, write the thin draft, grill it against the guidance, close with one line for each section.

The discovery questions, for thin material: who is the strategy for, and what changes for them? What is broken today, as a fact? Which jobs must be done that are not done well today? What is fixed: people, time, systems, rules? Which notes, items or documents exist?

The order: why it exists, the business value, the capabilities, the Platform Design, the Principles, the measures and the risks, then "What it does". An answer goes into its section of the strategy or of the document. It does not go under a Decisions heading.

The failure modes that give most of the questions:

- **A problem that is a feeling.** Each problem of "Why it exists" is a fact of today that a reader can check. Ask for the number or the example.
- **A capability that is a system or a team.** Ask: what is the job, when the system of today is gone? The systems of today go in the last column of the table of the strategy, and in no other place.
- **Two owners of one thing.** A definition, a status or a set of data with two homes. Ask which capability owns it. The others read it from the owner.
- **A boundary with no row.** An arrow of the diagram with no row in the table, or a row that says nothing about how fast or which side starts.
- **A principle that chooses nothing.** Ask which two good options it chooses between, and what it forbids.
- **A value that nobody can count.** "Better" and "faster" are not a value. Ask who gets it, and what changes for them in money, time or risk. Ask for the number of today. With no number, write `PLACEHOLDER` and the owner.
- **No cost of doing nothing.** Ask what one more year of today costs. A strategy with no such cost has no reason to start now.
- **A measure that is an activity.** "The service is live" says that work is done, not that it worked. Ask for the result that a person outside the team can see.
- **A measure with no number of today, no target or no date.** The measures show if the strategy works. Ask what number today, what number, by when, who reads it and where.
- **Only late measures.** Revenue moves after many months. Ask which early measure shows the direction in weeks.
- **No result that shows the strategy is wrong.** Ask which number, at which date, tells the owners to stop or to change the direction.
- **A term with two meanings, or two terms with one meaning.** Propose one. Write it to the Glossary at once, and name the term that it replaced.
- **A work plan inside the map.** A phase, a date or an order in the Platform Design. It goes to step 5.

## 4. States and rulings

A strategy is written over weeks, by more than one person. So each statement that has no ruling yet shows its state, in the text, in capitals:

- `SUGGESTED`: a proposal that waits for a ruling. Yours are of this kind until the user rules.
- `OPEN`: no answer yet. Name the owner.
- `PLACEHOLDER`: nobody wrote it yet. Name the owner.
- `TO CONFIRM`: written, but nobody checked it.

When a person rules, remove the state and write who ruled and the date: "(Robin, 2026-12-21)".

A question that crosses capabilities goes in the Open Questions document, under Open, with its owner. When the owner rules:

1. Move it under Resolved, with the ruling, who ruled, the date, and the place that it changes.
2. Change that place: the strategy, the Platform Design, the Principles or the Glossary.
3. When a later ruling changes an earlier one, add "Amended (who, date): ..." below the earlier one. Do not write the earlier one again.
4. Most rulings stay in the Open Questions document. Offer an ADR only when the ruling passes the bar of the `domain-modeling` skill: it is hard to reverse, and it crosses a team or a system or limits the designs that follow. Then use "Record this decision" of that skill, with `parent` the strategy, and write the short code of the ADR in the ruling.

When a capability decision changes a boundary or an interface, change the Platform Design in the same session.

## 5. Plan the initiatives

Do this step only when the user asks. It can run many times.

1. **Read what exists.** The initiatives that are children of the strategy, their columns and their `blocks` edges (the `get_item` calls of step 1). Do not change an existing initiative without a question to the user.
2. **Propose.** For each capability, ask: which objectives take it from today to the Platform Design? Each objective is one initiative (KAIROS-T-0780). Show each proposed initiative as a quoted title marked "not yet created", with the initiatives that must finish first. Do not name them "phase 1" or "I1" (the `kairos-vocabulary` skill). Propose only what the strategy can say now: a later run adds the others.
3. **Ask.** Is each one a single objective? Is each `blocks` edge real: can the later initiative not start before the earlier one is done? Which ones can go in parallel? Iterate until the user approves.
4. **Create**, blockers first: `create_item {item_type: initiative, board: <initiative_board>, parent: <strategy>, title: ...}`. The board is `initiative_board` of the wiring (the SessionStart context, or `kairos config show`), else `my_boards`. The initiative goes to the entry column of its board. Fill in its Context and its Goals & Non-Goals from the strategy with `update_item` (send version 1): the problem of the strategy that it answers, and what is true when it is done. An initiative does not name a capability: it is a child of the strategy, and that is enough. Call `set_team` when the user names the team. When a Design Doc of the strategy gives the design that the initiative builds, `link_items {source: <the Design Doc>, target: <the initiative>, relationship: informs}`.
5. **Order**: `link_items {source: <blocker>, target: <the initiative>, relationship: blocks}`. Give no edge to initiatives that can go in parallel. The edges are the order: write no order section, no date and no phase. Read the answer of each call. An answer that names a proposal is not an edge yet: a person who can edit the blocked initiative confirms it.
6. **Report** the initiatives in the order of their edges, by short code and title. Name each proposal that waits and who confirms it. Tell the user where to see the order: the Graph tab of the strategy in the web (`/items/<strategy short code>?view=graph`) draws the initiatives with their `blocks` arrows.

A design of one capability is the job of `/kairos:design-doc <strategy short code>`: offer it for each capability that needs a design before its initiatives start.

## 6. Grill the set as a reader

Follow [READER-GRILL.md](../../meta/grilling/READER-GRILL.md) with these roots, in this order:

1. Why does the strategy exist? Each problem is a fact of today.
2. What will be different? A reader can name each capability and its job.
3. Who owns what? Each shared thing has one owner, and each boundary has a row.
4. What do the words mean? Each term that a reader needs is in the Glossary.
5. Who gets the value, and how much? A reader can say what changes for them, with a number.
6. How do we know that it works? Each measure has a number of today, a target and a date. One result shows that the strategy is wrong.
7. What has no ruling yet? Each such statement has a state and an owner.
8. What comes first? The initiatives and their `blocks` edges give an order that a reader can follow.

## 7. Close

1. `get_item` the strategy and each document, and read each in full.
2. Give the verdict of step 6, the short code of each document, each statement that waits for a ruling with its owner, and the initiatives in order.
3. A document starts as a draft. When the user agrees with the text, `set_lifecycle` with `lifecycle: published` publishes it.
4. Tell the user the column of the strategy. Do not move it.

An image in the content (a screenshot, a diagram): `upload_image` gives the markdown, and you write it into the content yourself. See [Images in item content](../../../references/item-images.md).
