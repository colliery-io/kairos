# ADR Format

ADRs are Kairos items, not repo files. To record one:

1. `create_item` with `item_type: adr`, the decision's short title as `title`, and `decision_maker` when known. The create takes no content: it writes the template of the type as version 1 and gives it back. Fill it in with `update_item` (send version 1). Send `parent`: the item whose work produced the decision (the task, the initiative, or the other item under discussion). Kairos makes a `supports` edge from the ADR to it, and `get_item` on that item lists the ADR. With no such item, send no `parent`. `create_item` also needs the owner: `team: <your team>` for a decision about the work of your team, or `organization: true` for a decision of the organization. An ADR has no board. Its code has the prefix of the owner.
2. `link_items` (`impacts`) from the new ADR to each repository that the decision is about: `target` is the slug of the repository. `get_repository` then lists the decision for each agent that works in that repository. The link gives no right on the ADR. If the decision is about no repository, skip the link.
3. `set_adr_state` with `state: decided`, when a person decided. It needs `decision_maker` (that person, not the agent) and `decision_date`, and takes `accepted_commit`. The four are one write. An open decision stays a draft.

Kairos assigns the short code; there is no manual numbering and no `docs/adr/` directory. In a multi-context repo (one with a `CONTEXT-MAP.md`), name the bounded context in the ADR's title so the decision's scope stays visible.

## The body of an ADR

The ADR template of the organization gives the sections (KAIROS-A-0087): `create_item` gives it back, and `list_templates` with `slug: adr` shows it. Do not keep a copy of it here. Fill in Context, Decision, Rationale and Consequences; the italic text under each heading says how. Delete each optional section that does not apply (Alternatives Analysis when there is one clear option, Review Schedule when the decision is permanent). A short ADR is good: the value is in recording *that* a decision was made and *why*.

Status lives in the system, not the content: the ADR has a state: draft, decided or superseded. To revisit a decision, create a new ADR and never rewrite the old one (KAIROS-A-0069):

- The new ADR changes a part of the old one, and the rest stays in force: `link_items` (`amends`) from the new one to the old. Name the part in the new ADR ("amends rule 6 of KAIROS-A-0021"). `get_item` of the old ADR lists its amendments, oldest first.
- The new ADR replaces all of the old one: `link_items` (`supersedes`) from the new one to the old. The old one becomes superseded when the new one is decided. Nobody sets that state.

## Revisit when, and the commit at acceptance

Three metadata values of an ADR tell `kairos adrs check` when the decision needs a new look (KAIROS-A-0070). Set them with `set_metadata` on the ADR:

- `accepted_commit`: the commit of the main branch when the ADR is decided (`git rev-parse --short origin/main`). `set_adr_state` takes it with the mark. The check then flags the ADR when the files that cite it changed by many lines since that commit.
- `revisit_when`: one sentence, when the decision rests on a fact that can change: "when a second forge is added", "when the tenant count passes 100". Skip it when nothing foreseeable would change the decision.
- `revisit_on`: a date (YYYY-MM-DD), only when the fact has a date: a contract end, a deprecation, a trial period. From that day the check flags the ADR.

A flag is a reason to read the ADR again, not to change it. If the decision still holds, set a new `accepted_commit` or `revisit_on`. If it does not, write a new ADR: one that amends it when a part changes, one that supersedes it when all of it changes.

## When to offer an ADR

The bar is in [SKILL.md](./SKILL.md), "An ADR is for a foundational decision". The two parts must be true: the decision is hard to reverse, and it is wider than this work. Each other decision has a lighter home there: a comment at the code, a Decisions line, a ruling, a note.

## Cite it, do not copy it

The code that depends on the decision cites the ADR by its short code: a code comment (`// KAIROS-A-0069: amend for part, supersede for all`) or the name or doc comment of a test. The citation does not repeat the reasoning. The ADR holds it, and a copy goes stale when the ADR is amended.

### What qualifies

- **Architectural shape.** "We're using a monorepo." "The write model is event-sourced, the read model is projected into Postgres."
- **Integration patterns between contexts.** "Ordering and Billing communicate via domain events, not synchronous HTTP."
- **Technology choices that carry lock-in.** Database, message bus, auth provider, deployment target. Not every library — just the ones that would take a quarter to swap out.
- **Boundary and ownership decisions.** "Customer data is owned by the Customer context; other contexts reference it by ID only." The explicit no-s are as valuable as the yes-s.
- **A contract that other teams build on.** An interface, a data format, an event schema, a rule of the organization that each team must follow.
- **A constraint from outside that binds the design.** "We can't use AWS because of compliance requirements." "Response times must be under 200ms because of the partner API contract."

### What does not qualify

- **A deviation from the obvious path in one place.** "Manual SQL here, not the ORM, because X." It gets a comment at the code.
- **A rejected alternative inside one piece of work.** It gets a Decisions line on the initiative, or a note on the task.
- **A choice of the user about one behaviour.** It gets a comment or a test name at the code, with the short code of the task.
- **A decision that is easy to change.** A name, a default value, a layout.
