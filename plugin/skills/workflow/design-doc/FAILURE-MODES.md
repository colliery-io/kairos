# Failure modes of a design doc

Each one is a source of questions for the grill. Find it in the draft, then ask.

- **A vague "why it exists".** The text names a feeling, not a broken thing. "Teams define the same data in different ways" is a fact. "Things are hard" is not. Ask until each problem has a name and a reader can check it.
- **A requirement that is a decision.** "The system uses Kafka" is a choice of how, not a behavior that the system guarantees. Name the error, and ask which one the author meant. A decision goes to the Architecture Framing.
- **A decision that is a requirement.** A behavior that the system must guarantee, written as an open choice. It goes to the PRD.
- **A constraint that is a choice.** A thing listed as fixed that is a default or a preference. For each constraint, ask: what stops us from changing it?
- **A target that nobody can measure.** "Fast" and "reliable" are not requirements. Ask for the number and how it is measured. With no number, write `PLACEHOLDER` and the owner.
- **A service level with no neighbors.** The document gives a target and does not name the service levels of the systems that it uses. A system cannot promise more than they give.
- **A failure with no path.** A known failure with no person who gets the alert, no tool and no time. Ask who, how and how fast.
- **Missing actors.** The draft names the clear users only. Read the interfaces of the system to find the others: the systems that read from it, the teams that operate it, the roles that govern it. Propose them, and ask the user to confirm.
- **A decision that crosses teams, not marked.** A shared contract, an interface or shared infrastructure, decided inside one team. It is a required ADR candidate.
- **A term with two meanings.** One word does two jobs, or the conversation stops at the same word again. Propose one term and one meaning, and write it to the glossary.
- **A diagram with no table.** An arrow of the context diagram with no row in "Key interactions", or a row with no arrow.
