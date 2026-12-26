---
name: plain
description: Rewrite a text in full Simplified Technical English, check it, and show each finding that stays. Use when the user wants a text, a file or the last reply in STE.
argument-hint: "[text | path of a file]"
disable-model-invocation: true
---

# Rewrite a text in full STE

The arguments are: `$ARGUMENTS`

Full STE is for procedural text. Use this skill to get full STE for a different text, when the user tells you to. The rules are in [the STE reference](../../../references/simplified-technical-english.md).

## 1. Find the text

- The arguments are the path of a file: read the file. Its text is the text.
- The arguments are other text: they are the text.
- There are no arguments: the text is your last reply in this conversation.

If you cannot find the text, tell the user. Do not guess.

## 2. Rewrite the text

Change the language only.

- Do not add a fact. Do not remove a fact, a number, a unit, a qualification, a condition or a step (STE-M1).
- Keep code, commands, paths, names and quotes exact. Keep each code block as it is.
- Keep each term of the project and of the dictionary. Do not put a different word in its position.
- Write one instruction in one sentence, with 20 words or fewer. Write 25 words or fewer in a sentence that describes.
- Use the active voice and the imperative. Use the simple present, the simple past and the simple future only.
- Put a condition before its instruction. Put a warning before its step. Number the steps of a sequence.
- Use no contraction, no semicolon, no dash as punctuation and no Latin abbreviation.
- Use the words of the vocabulary. The reference lists frequent words and their replacements in section 5.

Keep the structure of the text: its headings, its lists and its tables.

## 3. Check the result

Do the step of [CHECK-TEXT.md](../kairos/CHECK-TEXT.md) on the result:

- The kind is `instruction` for a procedure, `description` for other text, `error` for the texts of errors.
- Call the MCP tool `check_text` with the result as `text`.
- Correct each finding, and do the check again. Stop after 2 checks.
- If `check_text` is not available, send the result to `kairos plain check` on stdin.

When a rule and a fact do not agree, keep the fact. The finding stays.

## 4. Give the result

Give these parts, in this sequence:

1. The text in full STE.
2. **Findings that stay**: each one with its rule ID and its text. Write "None." when there is none.
3. **Not checked**: say this when the check was not available.

Do not write the file. Do not change an item. Show the text. If the user then tells you to write the result, write it.
