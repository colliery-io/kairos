---
title: "Track research work with a spike"
---

Some work has a question that you must answer before you can design it. Is
the work possible? Which option is correct? What does it cost? A spike is a
task for that question. It has a timebox, and its result is an answer, not
code.

Kairos records which work waits for the answer. It does not stop that work.
A team that plans work before the answer takes a risk, and Kairos shows the
risk.

**Before you start:**

- You need `manage_tasks` on the delivery board of the team that does the
  research.
- The item that waits for the answer exists: a task or an initiative.

In a Claude Code session with the Kairos plugin, the skill `spike` does
these steps.

## 1. Look for an answer that exists

Search for the words of the question. A spike or a Research Findings
document can have the answer already.

```sh
kairos search -q "index time large repository"
```

## 2. Create the spike

```sh
kairos tasks create --board delivery --kind spike \
  --title "Can the server index a repository of 2 million lines in 10 minutes"
```

The command writes the spike template. Fill in each section with
`kairos tasks edit`:

| Section | What to write |
|---|---|
| Question | One question that has an answer. |
| Risk | Each item that waits, and what goes wrong without the answer. |
| What is an answer | The result that means "yes", and the result that means "no". |
| Approach | How you find the answer, and where the work is. |
| Timebox | Who decides at the checkpoint. |
| Output | A link to each output. Fill this in at the end. |

A spike can have no repository. When the research is for a different team,
create the spike on the board of that team. That team gets it as a request
in its support lane.

## 3. Set the timebox

The end of the timebox is the metadata `timebox_end`. The create does not
set it.

```sh
kairos tasks metadata set ACME-T-0042 timebox_end=2026-12-15
```

## 4. Link the work that waits

Make a `blocks` link from the spike to each item that waits for the answer.

```sh
kairos link ACME-T-0042 blocks ACME-I-0007
```

The item that waits shows the spike in its blockers. On a delivery board
with the policy `blockers_gate`, a task with an open blocker cannot move to
Active. No policy stops an initiative.

Do not make the spike a child of the initiative that it blocks. The spike
must run before that initiative is in Active. Before that, a board policy
can refuse the move of a child task to Active.

## 5. Write a checkpoint at the end of the timebox

At `timebox_end`, stop and decide: continue, change direction or stop.
Write the decision as a note.

```sh
kairos tasks note ACME-T-0042 --text "Checkpoint: the index of 1 million lines takes 7 minutes. Left: the test with 2 million lines. Decision: continue to 2026-12-22."
kairos tasks metadata set ACME-T-0042 timebox_end=2026-12-22
```

## 6. Write the answer and complete the spike

Write the answer as the last note. "No answer" is a possible result: write
it, with the reason.

```sh
kairos tasks note ACME-T-0042 --text "Answer: yes. 2 million lines take 9 minutes on the standard worker."
kairos tasks transition ACME-T-0042 --to Completed
```

A spike goes to Completed with an answer or with none. A spike in
Completed does not block. The person who has the item that waited gets a
notification. The notification does not have the answer.

## 7. Correct the links

Kairos does not read the answer. You change the links.

**With an answer** ("yes" or "no"), make an `informs` link to each item
that waited.

- To a task, the link comes from the spike:

  ```sh
  kairos link ACME-T-0042 informs ACME-T-0050
  ```

- To an initiative, the link comes from a document. Write a Research
  Findings document with the spike as its parent, then link it:

  ```sh
  kairos documents create --board delivery --template research_findings \
    --parent ACME-T-0042 --title "Findings: index time of a large repository"
  kairos link ACME-D-0009 informs ACME-I-0007
  ```

**With no answer**, the unknown is still there. Create a new spike for the
next question, and make a `blocks` link from it to each item that waited.

Then write a note on each item that waited. Say what the answer means for
that item: the work goes on, changes or stops.

## Large research

Research with many questions is an initiative. Its questions are spikes,
and its columns are the same as for each initiative.

1. Create the initiative, and mark it:

   ```sh
   kairos initiatives metadata set ACME-I-0011 initiative_kind=research timebox_end=2027-01-31
   ```

2. Write a Research Brief document with the initiative as its parent
   (`--template research_brief`). The team that asks and the team that
   answers agree on it.
3. Make a `blocks` link from the research initiative to each initiative
   that waits.
4. Create one spike for each question, with the research initiative as
   parent. The spikes start when the research initiative is in Active.
5. At the end, write one Research Findings document for the initiative.

## Find the spikes

```sh
kairos search --kind spike --board delivery
kairos search --type initiative --metadata initiative_kind=research
```

A search cannot compare dates. To find the spikes that are past the
timebox, list the open spikes of the board. Then read `timebox_end` of
each one.

## Related reading

- [Glossary: spike](../../reference/glossary/#spike)
- [CLI reference](../../reference/cli/)
