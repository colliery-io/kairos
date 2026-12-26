# Check procedural text before you write it

Procedural text follows full STE: [the STE reference](../../../references/simplified-technical-english.md). Section 1.1 of the reference lists the types of procedural text. Examples are an acceptance criterion, an error message and a how-to page. Do this step before you write such a text to an item or to a file.

Do not do this step for the text of the relaxed level. Section 1.2 of the reference lists that text: for example an ADR, a note, a commit message, a code comment.

## The step

1. Find the kind of the text.
   - An acceptance criterion, or a step of a procedure: `instruction`.
   - A reference text, or a definition: `description`.
   - The text of an error: `error`. Put each text on its own line.
2. Do the check.
   - For a text that goes to an item: call the MCP tool `check_text` with `text` and `kind`.
   - For a file: run `kairos plain check <file> --kind <kind>`.
3. Correct each finding. A finding gives the rule, the position and what to do.
4. Do the check again.
5. Stop after 2 checks. Write the text.
6. Name each finding that stays, with its rule ID. Put it in the reply. For a text on an item, also put it in a note.

## When a rule and a fact do not agree

Keep the fact (STE-M1). Do not remove a number, a unit, a qualification, a condition or a step to get a short sentence. Name the finding that stays.

## A word that the check reports

- The check names a replacement, and the word is not a term: write the replacement.
- The word is a term of the project: keep it. Tell the user to add the term to the dictionary of the organization. Only the user adds a term.

## When the check is not available

Some deployments have no `check_text`. Some versions of the CLI have no `kairos plain check`. Then follow the reference, write the text, and say "not checked" for the text.
