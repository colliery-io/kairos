---
name: domain-modeling
description: Build and sharpen a project's domain model. Use when the user wants to pin down domain terminology or a ubiquitous language, maintain the glossary in CONTEXT.md, record an architectural decision as an ADR, or when another skill needs to maintain the domain model.
---

# Domain Modeling

Actively build and sharpen the project's domain model as you design. This is the *active* discipline — challenging terms, inventing edge-case scenarios, and writing the glossary and decisions down the moment they crystallise. (Merely *reading* `CONTEXT.md` for vocabulary is not this skill — that's a one-line habit any skill can do. This skill is for when you're changing the model, not just consuming it.)

## Where the model lives

The glossary is a repo file; the decisions are Kairos ADRs.

Work with no repository keeps its terms in Kairos. A strategy, or a design that crosses repositories, has a Glossary document (the template `glossary`) with the strategy or the design as its parent. `/kairos:design-strategy` and `/kairos:design-doc` write it, a term at the moment that its meaning settles. The Dictionary of the organization holds the terms of the organization as a whole.

Most repos have a single context — one `CONTEXT.md` at the root:

```
/
├── CONTEXT.md
└── src/
```

If a `CONTEXT-MAP.md` exists at the root, the repo has multiple contexts. The map points to where each one lives:

```
/
├── CONTEXT-MAP.md
└── src/
    ├── ordering/
    │   └── CONTEXT.md
    └── billing/
        └── CONTEXT.md
```

Create files lazily — only when you have something to write. If no `CONTEXT.md` exists, create one when the first term is resolved. Decisions never get repo files: record them as Kairos ADRs per [ADR-FORMAT.md](./ADR-FORMAT.md).

## During the session

### Challenge against the glossary

When the user uses a term that conflicts with the existing language in `CONTEXT.md`, call it out immediately. "Your glossary defines 'cancellation' as X, but you seem to mean Y — which is it?"

### Sharpen fuzzy language

When the user uses vague or overloaded terms, propose a precise canonical term. "You're saying 'account' — do you mean the Customer or the User? Those are different things."

### Discuss concrete scenarios

When domain relationships are being discussed, stress-test them with specific scenarios. Invent scenarios that probe edge cases and force the user to be precise about the boundaries between concepts.

### Cross-reference with code

When the user states how something works, check whether the code agrees. If you find a contradiction, surface it: "Your code cancels entire Orders, but you just said partial cancellation is possible — which is right?"

Code index first. Find code with the tools of the `kairos-code` MCP server before you read a file. `code_search` finds what the code does; `symbol` finds one name. `callers` and `references` find its uses; `path` finds how one symbol reaches another. Then read only the files that they name. grep is for literal text only: a log line, a config key, an error message. After you change code, run `kairos index update`.

### Update CONTEXT.md inline

When a term is resolved, update `CONTEXT.md` right there. Don't batch these up — capture them as they happen. Use the format in [CONTEXT-FORMAT.md](./CONTEXT-FORMAT.md).

`CONTEXT.md` should be totally devoid of implementation details. Do not treat `CONTEXT.md` as a spec, a scratch pad, or a repository for implementation decisions. It is a glossary and nothing else.

### An ADR is for a foundational decision

Write an ADR only when the two are true:

1. **Hard to reverse.** A change later costs weeks, a migration, or a break for the callers.
2. **Wider than this work.** It crosses a team or a system: a shared contract, an interface, a data format, shared infrastructure. Or it limits the designs that follow: the shape of the architecture, a technology that locks in, who owns what.

Most decisions do not pass, and that is correct. Each one still needs a home that the next reader finds. A decision with no home is undone by a later agent (KAIROS-T-0704).

| The decision | Its home |
|---|---|
| A choice that a reader of the code would "fix": against a library default, a rejected option that will come back, a choice of the user that the code does not explain | A comment at the code, or the name of a test: the reason in one line, and the short code of the task. Example: `// KAIROS-T-0673: the alias list is deliberate. Do not shorten it.` |
| A decision about one initiative | A line under `## Decisions (<who>, <date>)` on the initiative |
| A ruling about a strategy | The Open Questions document of the strategy, under Resolved |
| What a task chose on its way, and what it ruled out | A note on the task |

Skip routine bug fixes. Skip the choice that any reader expects. In doubt, it is not an ADR: use the lighter home, and say which one. An ADR that nobody needs hides the ones that matter.

Create an ADR per [ADR-FORMAT.md](./ADR-FORMAT.md).

### Cite, do not copy

A code comment or a test that depends on the decision names the ADR short code, for example `// KAIROS-A-0069`. It does not repeat the reasoning. The ADR holds the reason; the citation leads the reader to it.

## Record this decision

One short path when the user says "record this decision", or when `implement` finds one at the end of a task (COLLIERY-I-0628). A decision about the system under work goes to Kairos, not to local memory.

First apply the bar above. A decision that does not pass gets its lighter home: put it there, and tell the user which home it is. Make the ADR only when the decision passes, or when the user asks for an ADR after you said so.

1. Find the owner: your team for a decision about its work (`whoami` lists your teams), or the organization for a decision that crosses teams. Only an organization admin writes an ADR of the organization.
2. Draft from the conversation: the title (the decision in one clause), the context (what was true, what forced the choice), the decision, the consequences (what changes for the code and the people). Show the draft to the user. Keep the words the conversation used.
3. `create_item` with `item_type: adr`, `team: <your team>` (or `organization: true`), `parent: <the task or the initiative that produced it>`. The create takes no content: it writes the template of the type as version 1 and gives it back. Fill it in with `update_item` (send version 1). Put the draft in the sections of the template ([ADR-FORMAT.md](./ADR-FORMAT.md)).
4. `link_items` with `impacts` from the ADR to each repository that it is about.
5. A decision that changes an existing ADR. It changes a part of it: `link_items` with `amends` from the new ADR to the old one, and the new ADR names the part. It replaces all of it: `link_items` with `supersedes` from the new ADR to the old one. The text of the old one stays as it is, and it becomes superseded when the new ADR is decided (KAIROS-A-0069).
6. The user decided: mark the ADR with `set_adr_state` and `state: decided`, `decision_maker` (the name of the person, not yours), `decision_date`, and `accepted_commit` (`git rev-parse --short origin/main`). When the decision is still open, leave the ADR a draft and say so.
7. Show the short code of the ADR, and write it on the task or the initiative.
8. A spec or a plan that the decision needs is a document, not an ADR. `promote_note` with `kind: document` and `team: <your team>` makes a draft. When the user agrees with the text, `set_lifecycle` with `lifecycle: published` publishes it. A document is not on a board, so `transition_item` does not move it.

An image in the content (a screenshot, a diagram): `upload_image` gives the markdown, and you write it into the content yourself. See [Images in item content](../../../references/item-images.md).
