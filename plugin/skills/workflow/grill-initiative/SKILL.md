---
name: grill-initiative
description: A relentless interview that sharpens a Kairos initiative and writes each settled answer into the item at once. Pass an initiative short code, or a title for a new initiative. A strategy is /kairos:design-strategy.
argument-hint: "<initiative short code> | \"<title of a new initiative>\""
disable-model-invocation: true
---

# Grill an initiative

The arguments are: `$ARGUMENTS`

Run the `grilling` skill against one Kairos initiative. Read `grilling` first: it gives the interview loop, one question at a time, and that loop does not change here. This skill says which item you sharpen, which questions to ask, and where each answer goes.

The item is the record of the interview. A compaction loses the conversation, but not the item.

## 1. Find or create the item

- **A strategy short code** (`PREFIX-S-NNNN`): this skill does not grill a strategy. `/kairos:design-strategy <short code>` writes a strategy and its documents, and plans its initiatives. Tell the user, and stop.
- **A short code** (`PREFIX-I-NNNN`): call `get_item`. If it does not find the item, tell the user and stop. Then read:
  - each document that supports it (for example the PRD), with `get_item`;
  - the parent strategy of an initiative;
  - the ADRs that support it;
  - the ADRs and the documents that impact the repository, and `related_work` on the item: [GROUND.md](../../meta/kairos/GROUND.md). Write its "Read: ..." sentence before the first question.
- **A title**: confirm the title and the board with the user. The board is `initiative_board` of the wiring (the SessionStart context, or `kairos config show`), else find it with `my_boards`. Then call `create_item` (`item_type: initiative`). Send `parent` only when the user names a parent strategy. From then on, name the initiative only by the short code in the result.
- **No argument**: ask the user which item to grill. Do not guess.

Every answer must trace back to the parent strategy, when there is one. When an answer does not, say so.

## 2. The column sets the depth

Read the column from `get_item`. The default columns of an initiative board are Discovery, Design, Decompose, Ready, Active, Monitoring and Completed. A board can have different columns: use its own order. The entry column is the first one.

| Column | What to grill |
|---|---|
| The entry column (Discovery) | The context, the unknowns that are a risk, the goals and the non-goals. Is the problem clear enough to design? Is the initiative one objective, and does its work stay inside it (KAIROS-T-0780)? Name each dependency on another initiative as a `blocks` edge between the two. |
| The design columns (Design) | The design, the alternatives, the plan and the tests. When the work needs agreement before anyone builds (a new system, a large capability, a large refactor), offer `/kairos:design-doc <short code>`: it writes the design as a set of documents. |
| After the design (Decompose, Ready) | Only what the user asks to open again. Tell the user that a changed answer can make the existing tasks wrong. |
| Active, Monitoring | Only what the user asks. The work has started. |
| A done column (Completed) | Do not grill. Ask no design question. Offer a new initiative. |

**Never call `transition_item`.** The user moves the item.

## 3. Seed the questions

Each branch below is a root of the design tree. Look up each fact before you ask: the code, the documents, the ADRs, other items (`search`, `get_repository`). Ask only for decisions. Expect new branches as answers come in.

Code index first. Find code with the tools of the `kairos-code` MCP server before you read a file. `code_search` finds what the code does; `symbol` finds one name. `callers` and `references` find its uses; `path` finds how one symbol reaches another. Then read only the files that they name. grep is for literal text only: a log line, a config key, an error message. After you change code, run `kairos index update`.

- **Context.** What is true today that makes this work necessary now? Check it against the code and the strategy. Who asks for it? Who does it change, without a request from them? What did people try before, and why did it stop?
- **Unknowns.** What must be true for this work that nobody checked? Which unknown stops the design: is the work possible, which option is correct, what does it cost? Each such unknown is a risk. It becomes a task of the type `spike`, or a research initiative, with a `blocks` edge to this initiative (KAIROS-A-0089). Write each unknown in the initiative. This skill does not create the spike: at the close, offer the `spike` skill for each one.
- **Goals and non-goals.** What can a user do after this initiative that they cannot do now? How do you see that a goal is met? If nobody can tell, it is not a goal yet.
  What will people think is in scope that is not? Write each such thing as a non-goal. Which goal stays if the others go?
- **Design.** What are the parts, and where are they in the code now? What is the interface to what exists: the data, the API, the owner? Walk through the main scenario, then the failure scenario, then the concurrent one. Which term in the design has two meanings?
- **Alternatives.** What is the simplest thing that can work, and why is it not enough? For each rejected alternative: which fact or value rules it out?
- **Plan.** Which first vertical slice proves the approach? What must be true before decomposition starts? Which other initiatives, teams or repositories does it depend on?
- **Tests.** How does the user know that it works? How does the code know? What would be bad to ship broken? Which check needs a person, and who does it?

An answer that is a separate capability is a candidate initiative. Name it as a quoted title marked "not yet created" (the `kairos-vocabulary` skill). Do not give it a code or "phase 2". Write it on the item, and do not grow the item to hold it.

## 4. Write as you go

When a decision settles, write it into the item at once, before the next question. Do not keep edits for the end.

1. Call `get_item` to read the current version.
2. Call `edit_item` on the initiative. When the initiative has a PRD and the decision is about the product, edit the PRD.
3. Put the decision under a heading `## Decisions (<who>, <date>)`, for example `## Decisions (Dylan, 2026-10-02)`. Write one line for each decision. Use one heading for each session, and add to it during the session.

Rules for the text:

- When the user reverses a decision, change its line in place, so that the text says what is true now. The history of the item keeps the old text.
- A decision is prose. Do not number decisions (`D1`, `D2`).
- When a term settles, it has one meaning from then on. Use only that term in the item, and do not use a synonym for it.
- The decisions are reasoning, so write them in plain, short sentences, not in STE. An acceptance criterion or a goal that a test checks is procedural: write it in STE ([the STE reference](../../../references/simplified-technical-english.md)).

## 5. ADRs

Offer an ADR only when the decision passes the bar of `engineering/domain-modeling` ("An ADR is for a foundational decision"). It is hard to reverse, and it is wider than this initiative: it crosses a team or a system, or it limits the designs that follow. Most decisions are lines under the Decisions heading, and stay there. When the user agrees, record the ADR with `engineering/domain-modeling/ADR-FORMAT.md`:

- `create_item` with `parent` the initiative (a `supports` edge);
- `link_items` with `impacts` from the ADR to each repository that it is about.

Then write the short code of the ADR on its line under the Decisions heading.

## 6. Close

When no open question is left:

1. Call `get_item` and read the item in full.
2. Give a summary of the settled design in a few lines. Ask the user to confirm that you have the same understanding.
3. Tell the user the column of the item. Do not move it.
4. When the user confirms, offer `/kairos:decompose` to make the tasks, then `/kairos:grill-decomposition` to review the tasks as a set.
