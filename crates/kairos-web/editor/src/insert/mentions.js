// The source of the "@" list: people, documents, ADRs and work items.

import { closeHistory } from '@milkdown/kit/prose/history';

const PAUSE = 200;
const MOST = 8;
const MOST_PEOPLE = 4; // when items match too
const MOST_LENGTH = 60;
const PEOPLE_WAIT = 250;
const PEOPLE_TRIES = 40;

const KINDS = [
  ['documents', 'Document'], ['adrs', 'ADR'], ['tasks', 'Task'], ['initiatives', 'Initiative'], ['strategies', 'Strategy'],
];

/**
 * `people(query)` gives the people that Kairos can mention here, or `null`
 * while it reads them. `request(path, body, signal)` gives the answer.
 */
export function mentionSource({ people, request }) {
  return {
    trigger: '@',
    label: 'People and items',
    // The rule of a mention on the server: an address is not a mention.
    opensAt(state, $pos) {
      const { parent, parentOffset } = $pos;
      if (parent.type.spec.code || $pos.marks().some(({ type }) => ['inlineCode', 'link'].includes(type.name))) return false;
      return !/[\p{L}\p{N}_.@`]$/u.test(parent.textBetween(0, parentOffset, '\n', '\n'));
    },
    accepts: (query) => query.length <= MOST_LENGTH && !/^\s|[@￼\n]|\s\s|(\s\S*){4}/.test(query),
    search(view, query, show) {
      if (!query) {
        show({ options: [] });
        return undefined;
      }
      const abort = new AbortController();
      const timers = [];
      const found = { people: [], items: null, failed: false, reading: true };
      const draw = () => show(resultOf(found, query));
      const askPeople = (tries) => {
        const list = people?.(query);
        if (list) found.people = list;
        found.reading = list === null && tries > 0;
        if (found.reading) timers.push(setTimeout(() => { askPeople(tries - 1); draw(); }, PEOPLE_WAIT));
      };
      askPeople(PEOPLE_TRIES);
      draw();
      timers.push(setTimeout(async () => {
        try {
          found.items = itemsOf(await request('/api/search', { q: query, limit: MOST }, abort.signal));
        } catch {
          [found.items, found.failed] = [[], true];
        }
        draw();
      }, PAUSE));
      return () => {
        abort.abort();
        timers.forEach(clearTimeout);
      };
    },
  };
}

/** The items of an answer of the search, one of each type in turn. */
export function itemsOf({ results = {} }) {
  const groups = KINDS.map(([name, kind]) => (results[name] ?? []).map((item) => ({ ...item, kind })));
  const items = [];
  for (let at = 0; items.length < MOST && groups.some((group) => at < group.length); at++) {
    for (const group of groups) if (group[at]) items.push(group[at]);
  }
  return items.slice(0, MOST);
}

function resultOf({ people, items, failed, reading }, query) {
  const shown = people.slice(0, items?.length ? MOST_PEOPLE : MOST);
  const options = [
    ...shown.map((person) => ({
      kind: 'Person', label: person.display_name, hint: `@${person.user_name}`, run: insertText(`@${person.user_name} `),
    })),
    ...(items ?? []).map((item) => ({
      kind: item.kind, label: item.title, hint: item.short_code, run: insertText(`${item.short_code} `),
    })),
  ].slice(0, MOST);
  let status = null;
  if (failed) status = 'The search failed. You can type the short code.';
  else if (items === null || reading) status = options.length ? null : 'Kairos searches.';
  // After more than one word, the person can be writing a sentence.
  else if (!options.length && !/\s/.test(query)) status = 'No person or item matches.';
  return { options, status };
}

const insertText = (text) => (view, { from, to }) =>
  view.dispatch(closeHistory(view.state.tr.insertText(text, from, to)).scrollIntoView());
