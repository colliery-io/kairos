# Draft, then grill the draft

A draft shows the gaps that a question in the abstract does not show. So write a thin draft first. Then grill the draft, not the person.

## 1. Read the templates

`list_templates` with `slug` gives the template of each document. The italic text under each heading is the guidance: it says what the section is for. The guidance is the standard of the grill. Read it in each run, and keep no copy of a template.

## 2. Take in the material

Read all that the user gives before you ask a question: notes, a transcript, a Kairos item, a document, a partial draft.

- A summary of a meeting loses detail. When a summary and the transcript disagree, the transcript wins.
- Ground the material in the record: [GROUND.md](../kairos/GROUND.md). Write its "Read: ..." sentence before the draft.
- **Thin material** is a title, or a few lines. A draft from it is a page of gaps. Then ask the discovery questions of the skill first: only those that the material does not answer, one at a time, 5 at most. Then draft.

## 3. Write the thin draft

- `create_item` writes the template as version 1 and gives it back. Fill it in with `update_item` (send version 1). Do not ask for permission to draft.
- Fill in each section with your best reading of the material.
- Mark each gap in its place: `PLACEHOLDER: <what is missing, why it matters, who owns it>`. Do not invent a fact, a number, a target or an owner.
- Keep the guidance of a section until the section meets it. Then remove it.
- Write the overview section last. The other sections give it its words.

## 4. Grill the draft

Run the `grilling` loop on the draft. These rules add to it:

- **The guidance gives the questions.** For each section, ask: does the text do what its guidance says? Each shortfall is one question. The skill that sent you here lists the common failure modes.
- **The material answers first.** A question that the material, the code or Kairos answers is yours. Write the answer into the draft and do not ask.
- **A recommended answer with its evidence.** "My reading is X, because the transcript says Y. Correct?"
- **Dependency order.** A question that other questions depend on comes first: the scope before the requirements, a capability before its targets.
- **Write at once.** When an answer settles, write it into its section (`get_item`, then `edit_item`) before the next question.
- **Answer the substance.** When the user disagrees, answer the argument. A fact changes your position; a tone does not.
- **A corrected fact goes everywhere.** Find each place that has the fact, in each document of the set and each ADR, and change each one.
- **Terms and decisions leave the conversation.** A term goes to the glossary when its meaning settles. A decision goes where the skill says.

## 5. Close the grill

The grill ends when each section meets its guidance, or the user accepts the gap. Give one line for each section: "meets its guidance" or "gap accepted: <the gap>". An accepted gap stays in the document as a `PLACEHOLDER` with its owner.
