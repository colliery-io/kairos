## Overview

*Write this section last. It is the pitch on one page. From this section alone, a reader knows what the system is, why it exists now, and what it can do.*

### What it is

*Say what the system is responsible for, not how it works inside. Ask: what stops when the system does not exist?*

- **Responsibility**: one sentence about what it means in practice.

### Why it exists

*Name the problems of today. Write a fact, such as "teams define the same data in different ways", not "things are hard".*

- 

### Capability areas

*Put the main functions into two to four named areas. The PRD groups its requirements by these areas. When you cannot name them, you do not understand the system yet.*

1. **Area**: one sentence.

### Constraints

*List what you cannot change: existing systems, hard dependencies, technical limits, business rules. A constraint is not a requirement: it is a limit that the requirements must fit in.*

- **Constraint**: why it is a constraint and not a choice.

### Principles

*Write the rules that choose between two good solutions. Make them specific to this system: a general rule of engineering is not a principle. When the strategy has a Principles document, write its code and add only what is specific here. When a design choice comes from the value or a measure of the strategy, name it.*

- **Principle**: what it means in practice.

## Documents of the design

*Make each document that the design needs, with the same parent as this document, and write its code here. Delete a row when the design does not need that document.*

| Document | Use it for | Code |
|---|---|---|
| PRD | What the system must do: the requirements. |  |
| System Context | The actors and the external systems, and what each one gives and gets. |  |
| Architecture Framing | The decisions that are open, and the limits on each one. |  |
| ADR | Each decision, when the team makes it. One ADR for each decision. |  |

## Open questions

*List what you do not know yet. For each question, say what can answer it and who owns the answer.*

- 

## Exit criteria

*Publish the design only when each item is true.*

- [ ] The overview says what the system is, why it exists, and what it can do.
- [ ] Each document of the design exists, and the table has its code.
- [ ] Each open question has an owner.
- [ ] The people who own the product and the people who own the engineering reviewed and approved it.
