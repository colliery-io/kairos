# Simplified Technical English reference

This reference says how to write text that a reader, a translator or a model can read with one meaning only. It is based on ASD-STE100, Simplified Technical English, a standard of the AeroSpace, Security and Defence Industries Association of Europe (ASD). Each rule has an ID. Cite the ID in a finding. Rendered from its source document: do not edit here.

This reference is not the standard. It gives rules in other words, and a text with no finding has no certificate. To get the standard, write to ASD at <https://www.asd-ste100.org>.

## 1. Two levels

A controlled language is good for instructions and bad for arguments. So this reference has two levels.

| Level | Use it for | Checked |
|---|---|---|
| Relaxed | All text. | No |
| Full STE | Procedural text. | Yes |

### 1.1 Full STE: procedural text

Procedural text tells the reader what to do, or gives a fact that the reader looks for. The type of the text sets the level, not its path.

| Type of text | Why |
|---|---|
| A tutorial or a how-to page | The reader does the steps. |
| A reference page | The reader looks for one fact. |
| An acceptance criterion | It is an instruction that a person can test. |
| An error message | The reader cannot continue, and reads under stress. |
| CLI help text | The reader wants the option. |
| A prompt, a skill or a tool description | A model reads it as a procedure. |

### 1.2 The relaxed level: each other text

Full STE does not apply to these texts. The relaxed rules of section 2 apply.

| Type of text | Why not full STE |
|---|---|
| An explanation page | It argues a position. |
| An architecture decision record | It records why a decision won over the alternatives. |
| The body of a work item, a note, a status report | It records reasons, surprises and rejected options. |
| A commit message, the body of a pull request | It explains a change to a later reader. |
| A code comment | It explains why the code has its shape. |
| A reply in a conversation | It answers a person. |

If full STE makes a text worse, first make sure that the text is procedural. If it is not, use the relaxed level.

A person can tell you to use full STE for a text of section 1.2. Then full STE applies to that text.

## 2. The relaxed rules

No check reads the relaxed level. A reviewer can cite a rule.

| ID | Rule |
|---|---|
| STE-R1 | Write one idea in each sentence. Aim for 25 words or fewer. This is a target, not a limit. |
| STE-R2 | Use one term for one concept. Use the terms of the dictionary and of your project. |
| STE-R3 | Keep the facts. Do not remove or add a number, a unit, a qualification or a step to make a sentence short. |
| STE-R4 | Use the plain word: "use", not "utilize". Do not use idioms. |
| STE-R5 | Name the actor when you know it. The passive is permitted. |
| STE-R6 | Let the tense follow the time: past for completed work, present for the state at this time, future for a plan. |
| STE-R7 | State a doubt one time, where it is a fact. Mark what you did not check. |
| STE-R8 | Keep code, commands, paths, names and quotes exact. |

## 3. The rules of full STE

The relaxed rules also apply to full STE. Where a rule of this section is stricter, it wins.

### 3.1 Meaning

| ID | Rule |
|---|---|
| STE-M1 | Keep the facts. Do not remove or add a number, a unit, a qualification, a condition or a step. This rule wins over each other rule. |
| STE-M2 | Do not hedge. Remove "probably", "might" and "in some cases", unless the doubt is a fact. Then state the doubt one time. |

When STE-M1 and a different rule do not agree, keep the fact and name the finding that stays. Example: each word of a sentence of 23 words is necessary. The sentence stays, with the finding STE-S2.

### 3.2 Sentences

| ID | Rule |
|---|---|
| STE-S1 | Write one instruction in one sentence. Two actions are two sentences. |
| STE-S2 | Write 20 words or fewer in a sentence that gives an instruction. |
| STE-S3 | Write 25 words or fewer in a sentence that describes. |
| STE-S4 | Write 6 sentences or fewer in a paragraph. |

When a step must say why, write two sentences: the instruction, then the cause.

### 3.3 Grammar

| ID | Rule |
|---|---|
| STE-G1 | Use the active voice. Name who does the action. |
| STE-G2 | Use only the simple present, the simple past and the simple future. |
| STE-G3 | Use the imperative for an instruction: "Set the variable", not "the variable should be set". |
| STE-G4 | Do not chain gerunds. "Starting the server after setting the variable" becomes two sentences. |
| STE-G5 | Keep each article: "Set the variable", not "Set variable". |
| STE-G6 | Do not write a noun cluster of more than 3 words. |

### 3.4 Words

| ID | Rule |
|---|---|
| STE-V1 | Use a word of the vocabulary, in its approved meaning. Replace a word that is not approved. Do not explain it in parentheses. |
| STE-V2 | Use one term for one concept, always. A synonym for variety is a defect. |
| STE-V3 | Use the term of the project for a concept of the project. See section 4. |
| STE-V4 | Write an abbreviation in full the first time on a page. |
| STE-V5 | Do not use an idiom. Do not use a phrasal verb when one verb is sufficient: "start", not "kick off". |
| STE-V6 | Use each word as one part of speech. "Test" is a noun: "do a test", not "test the unit". |
| STE-V7 | Write a number in digits: "3 steps", not "three steps". |

### 3.5 Punctuation

| ID | Rule |
|---|---|
| STE-C3 | Do not use a contraction: "does not", not "doesn't". |
| STE-C4 | Do not use a semicolon. Write two sentences. |
| STE-C5 | Do not use a dash or an arrow as punctuation. Write two sentences, or use a comma. A hyphen in a word is permitted: "read-only". |
| STE-C6 | Do not use a Latin abbreviation: "for example", not "e.g.". |

### 3.6 Procedures

| ID | Rule |
|---|---|
| STE-P1 | Put a condition before the instruction: "If the login fails, read the log". |
| STE-P2 | Give a warning before the step that it applies to. |
| STE-P3 | Number the steps when their sequence is important. Use a list when it is not. |

### 3.7 The text of an error

These rules apply to the text of an error, with the rules above.

| ID | Rule |
|---|---|
| STE-C1 | Start the text with a capital letter, a placeholder or the name of a field. |
| STE-C2 | End the text with a period. |
| STE-C7 | Do not write a plural in parentheses, as in "item(s)". Write the plural. |

Say what is incorrect, then what to do. An instruction in the text has 20 words or fewer. A description has 25 words or fewer.

## 4. Terms

The words of your project are terms. Rule STE-V2 and rule STE-V3 use one list of them.

- The dictionary of the organization in Kairos holds the terms: the word, its part of speech and its meaning. A term of the dictionary is a correct word for each check.
- A project can also keep a table of its terms, with the words that the writer must not use for them.

An example of a table of terms:

| Write | Do not write | Note |
|---|---|---|
| account | user, profile, login | "User" is the person. "Account" is the record. |
| server | host, box, instance | |
| restart | bounce, cycle | A verb of the project, in this meaning only. |

To add a concept to a project, add its term in the same change. Do not make a new term in a page.

## 5. The vocabulary

Kairos has a word list. The list comes from ASD-STE100, Issue 9. It has two parts:

- The approved words, each with its part of speech and its meaning.
- The not-approved words, each with the words to write in its position.

The vocabulary of a check is the word list and the terms of the dictionary of the organization.

These words are frequent in technical text. They are in the second part of the list:

| Do not write | Write |
|---|---|
| every | each, all |
| never | do not |
| create | make |
| delete | remove |
| both | the two |
| another | one more, different |
| once | one time, when |
| may, would | can |
| now | at this time |
| kind | type |
| way | procedure |
| reason | cause |

A check reports a word of two types:

1. The word list gives a replacement for the word. The check always reports the word and names the replacement. If the word is a term of your project, add it to the dictionary.
2. The word is in no list. The check reports the word only when you tell it to. Such a word is usually a term that the dictionary does not have.

The check cannot tell a noun from a verb. Some verbs of the second part are also the names of things: "list", "switch", "pump". The check reports the name and gives a verb to write in its position. Then add the name to the dictionary.

## 6. Worked examples

**A step of a procedure (STE-S2, STE-G1, STE-G4).** Before:

> Having configured the issuer, the server should be restarted so that the new settings are picked up on boot.

After:

> Restart the server. The server reads the new settings when it starts.

**A condition (STE-P1).** Before:

> Read the log to find out whether the account was made if the login fails.

After:

> If the login fails, read the log. The log says whether the server made the account.

**One term (STE-V2).** Before:

> An admin adds the user to the workspace. The administrator can then give the member rights.

After:

> An administrator adds the person to the organization. The administrator then gives rights to the person.

**Articles and a noun cluster (STE-G5, STE-G6).** Before:

> Set bootstrap admin password hash environment variable value.

After:

> Set the `BOOTSTRAP_PASSWORD_HASH` variable.

**An acceptance criterion (STE-S1, STE-G1, STE-M2).** Before:

> Unknown fields should probably be rejected and the error should ideally include the field name.

After:

> The server refuses an unknown field. The refusal names the field.

**CLI help text (STE-G3, STE-C5, STE-V7).** Before:

> --retries: number of retry attempts - defaults to three, zero disables retrying

After:

> --retries: Try the request again this many times. The default is 3. The value 0 stops the retries.

**A word that the check refuses (STE-V1).** The check reports:

> "utilize" is not in the vocabulary. Write "use", not "utilize".

Before:

> Utilize the key to open the session.

After:

> Use the key to open the session.

**Keep the facts (STE-M1).** Before:

> The backup takes approximately 4 minutes on a database of less than 2 GB, unless a migration runs at the same time.

Incorrect, because a fact is not there:

> The backup takes 4 minutes.

After:

> The backup takes approximately 4 minutes on a database of less than 2 GB. A migration at the same time makes the backup slower.

## 7. How to check a text

Check procedural text before you write it. There are two checks, and they give the same findings for the same text.

| Check | Use it for |
|---|---|
| `kairos plain check [FILE]` | A file, or a text on stdin. |
| The MCP tool `check_text` | The text of a work item, before the write. |

The argument `kind` gives the type of the text. It sets the rules:

| Kind | Use it for | The rules |
|---|---|---|
| `instruction` (the default) | A procedure, an acceptance criterion. | 20 words in a sentence. |
| `description` | A reference page. | 25 words in a sentence. |
| `error` | The texts of errors, 1 on each line. | The rules of section 3.7 also. |

The procedure:

1. Do a check of the text.
2. Correct each finding. A finding gives the rule, the position in the text and what to do.
3. Do the check again.
4. After 2 checks, stop. Name each finding that stays, with its rule.
5. If no check is available, follow this reference and say "not checked".

### 7.1 The rules that a check reports

| ID | The check reports |
|---|---|
| STE-S2, STE-S3 | A sentence with too many words. |
| STE-S4 | A paragraph of more than 6 sentences. |
| STE-G1 | A passive: a form of "to be", then a past participle. |
| STE-G4 | Two or more gerunds in one sentence. |
| STE-V1 | A word that is not in the vocabulary (section 5). |
| STE-C3, STE-C4, STE-C5, STE-C6 | A contraction, a semicolon, a dash or an arrow as punctuation, a Latin abbreviation. |
| STE-C1, STE-C2, STE-C7 | Only for the kind `error`. |

The check does not read code, headings, tables and quotes.

Kairos also checks a typed section of a document template on each write through MCP. A `plain` section gets the same rules, and Kairos refuses a write with a finding.

### 7.2 The rules that a reviewer checks

STE-M1, STE-M2, STE-S1, STE-G2, STE-G3, STE-G5, STE-G6, STE-V2, STE-V3, STE-V4, STE-V5, STE-V6, STE-V7, STE-P1, STE-P2 and STE-P3. A reviewer cites the rule ID.

### 7.3 What no check reads

The texts of section 1.2. The relaxed level has rules, and no check.
