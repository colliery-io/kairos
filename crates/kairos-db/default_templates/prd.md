## Context

*Optional when a Design Doc exists: write its code. Else, say the problem and the capability areas in a few sentences.*

## Requirements

*A requirement says a behavior that the system guarantees, not how the system does it. It is not a user story, a task or a design decision. A test must be able to check it: when no test can, write it again. Use "must", not "should". Number each one: REQ-area.sub-area.number.*

### 1. [Capability area]

*Use the capability areas of the Design Doc. Say what this area owns.*

#### 1.1 [Sub-area]

**REQ-1.1.1: Name.** What the system must do, in one to three sentences. Give the reason when it is not clear.

**REQ-1.1.2: Name.** 

#### 1.2 [Sub-area]

**REQ-1.2.1: Name.** 

### 2. [Capability area]

#### 2.1 [Sub-area]

**REQ-2.1.1: Name.** 

### 3. Cross-cutting requirements

#### 3.1 Onboarding

**REQ-3.1.1: Onboarding workflow of [actor].** A documented workflow that a person can repeat must exist to onboard [actor]. The actor must be able to do each step alone, where that is possible.

#### 3.2 Governance

**REQ-3.2.1: Ownership model.** What must have an owner, who owns it, and what the owner must do.

**REQ-3.2.2: Change management process.** How a change to what the system manages is proposed, reviewed, validated and deployed.

## Non-functional requirements

*A non-functional requirement is a requirement, not a soft goal. Each one has a target that you can measure, or a condition that you can test. Write "a lookup adds less than 10 ms", not "fast". When you do not know a target, do not invent one: write PLACEHOLDER and name the owner.*

*People often miss two things. The first is the service levels of the systems around this one, and each contract with an external party. The second is the response to a known failure: who gets the alert, by which tool, and how fast.*

### 4.1 Performance and latency

**NFR-4.1.1: Name.** What must be true about speed or throughput, with a target or a limit.

### 4.2 Availability and reliability

**NFR-4.2.1: Failure isolation.** A failure of [component] must not prevent [the behavior that depends on it].

**NFR-4.2.2: Graceful degradation.** When [component] is degraded, [what must continue to work, and what the system can lose].

### 4.3 Security and compliance

**NFR-4.3.1: Authentication.** Which authentication is necessary, and where.

**NFR-4.3.2: Encryption in transit.** What must be encrypted, and where.

### 4.4 Operational service levels

*Give the service level objective of each main workflow or capability area. A system cannot promise a tighter service level than a system that it uses. Show each contract with an external party here. A service level that nobody set yet is a risk: name it and give it an owner.*

**NFR-4.4.1: Time to [main workflow].** The time from [start state] to [end state] must have a service level objective: the target, and how it is measured.

**NFR-4.4.2: Service levels of upstream systems.** This system uses [upstream systems]. Their service levels are [list]. The availability and latency targets of this system must agree with them, or the difference must be written down with an owner.

### 4.5 Operational escalation

*A failure mode is a condition where the system does not do what it must. Examples: slow, old data, not available, a failed dependency, a wrong output. For each one that you know or expect, give the full path. A failure mode that you do not know yet is an open question with an owner.*

**NFR-4.5.1: Escalation for [failure mode].** When [condition], [team or role] gets an alert by [paging tool] in [time]. [Team] owns the response in [time].

**NFR-4.5.2: Escalation for [failure mode].** Write one for each failure mode. Cover at least: a failed dependency, late or old data, and the service not available.

## Out of scope

*List what this PRD does not cover, so that nobody expects it.*

## Open questions

*List what you do not know yet, and who owns each answer.*

## Exit criteria

*Publish the PRD only when each item is true.*

- [ ] Each requirement has a number and a test can check it.
- [ ] Each non-functional requirement has a target or a condition, or a PLACEHOLDER with an owner.
- [ ] The people who own the product reviewed and approved it.
