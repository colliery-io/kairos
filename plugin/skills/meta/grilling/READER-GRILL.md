# Grill the documents as a reader

A set of documents is ready when a person with no context can carry it forward. Do not grade this yourself from memory. Read the set as a person who has only the documents: no conversation, no source material, no memory of the session.

A sub-agent is the surest reader. When you can start one, give it the short codes of the documents and the roots below, and nothing else. It gives back each question that the documents do not answer.

## The rule

- A question that the documents answer gets a quote from the documents. It passes, and the user does not see it.
- A question that the documents do not answer is a failure. Put it to the user, one at a time, with a recommended fix.
- An answer that is only in the conversation fails. The page must have it.

## The walk

Start from the roots that the skill gives, in their order. At each answer, ask what a reader asks next, and go on until the documents have no answer or the reader has no question.

Write each fix into its document at once. A fix that is a term goes to the glossary too.

## The verdict

Give **Ready** or **Not ready**, with one paragraph. For Not ready, name each gap that stays. The verdict moves no item: the user decides what comes next.
