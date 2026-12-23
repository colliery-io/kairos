*This document is the map of the strategy. It shows the capabilities, what each one owns and does, its interfaces, and how each boundary works. It gives direction, not detail. The Design Doc of each capability gives the detail and agrees with this map. When a decision changes a boundary or an interface, change this map. This document is not the order of the work, and it names no system of today.*

*Give a state to each statement that has no ruling yet, and name its owner. SUGGESTED: a proposal that waits for a ruling. OPEN: no answer yet. PLACEHOLDER: nobody wrote it yet. TO CONFIRM: written, but nobody checked it. After a ruling, write who ruled and the date.*

## The whole at a glance

*Say in a few sentences how the capabilities fit together. Say what is at the center, what is around it, and the rules that hold everywhere. Add a diagram of the capabilities and the boundaries. Kairos draws a mermaid block. Give each arrow the number of its row in the table of boundaries.*

```mermaid
flowchart LR
  a[Capability A] -->|1| b[Capability B]
```

## Capabilities

*Write one entry for each capability. Put the capabilities that belong together under one heading. A capability can have two postures.*

*The posture says what the work is. Build: new. Generalize: grow something that runs. Keep: continue as it is. Consolidate: many things become one. Carve out: a part moves to a different capability.*

### [Capability]: [posture]

*Say what it does in one sentence.*

- **Provides**: what the others get from it.
- **Owns**: the data, the definitions and the logic that have their one home here.
- **Actions**: what it does, in order.
- **Interfaces**: what it gives to the others, and what each output records about its inputs.
- **Depends on**: the capabilities and the outside sources that it needs.
- **Boundaries**: in from, and out to, with the row numbers of the table.
- **Cognitive load**: how much one team must know to own the capability well. Low, medium or high, and why. When it is too much for one team, name the line where it can split.
- **Not here**: what people expect here that has its home in a different place.

## Boundaries

*A boundary is the interface between two teams. Write one row for each boundary. Name each partner outside the strategy by its role, not by its team, and say each role above the table. Say one time what is the same for each boundary. Examples: how an interface changes, and how a team asks for something new.*

*Trigger: push (the provider sends when something changes), pull (the user asks when it needs it), or both.*

*Today and To be give the mode of work. Collaboration: two teams work closely for a time to discover something new. Service: one team uses what the other provides through a clear interface, with little need to talk. Facilitating: one team helps the other to learn or adopt something, then steps back.*

| # | Boundary | What crosses it | How fast | Trigger | Today | To be |
|---|---|---|---|---|---|---|
| 1 | [From] → [To] |  |  |  |  |  |

## Cognitive load

*Write one row for each capability, and one for each group of capabilities that one team holds.*

| Capability | Load | Why | Response |
|---|---|---|---|
|  |  |  |  |

## Cross-cutting notes

*Write the rules and the facts that no single capability owns. Examples: each shared definition and its one owner, what each output records, and what is out of scope.*

- 

## Coverage

*Write one row for each job that the strategy must do. Name the capability or the rule that covers it. PLACED: a ruling puts it there. SUGGESTED: a proposal that waits for a ruling. OPEN: no home yet. RETIRES: left out on purpose.*

| Job | Covered by | State | Note |
|---|---|---|---|
|  |  |  |  |

## Exit criteria

*Publish the document only when each item is true.*

- [ ] Each capability of the strategy has an entry with a posture.
- [ ] Each arrow of the diagram has a row in the table of boundaries.
- [ ] Each job has a row in the coverage table.
- [ ] Each statement that is not settled has a state and an owner.
- [ ] The document names no system of today.
