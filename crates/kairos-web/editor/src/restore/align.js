// Which node of the stored text is which node of the edited text.

// Above this number of comparisons, only the equal start and end are matched.
// A document of this size is far over the size limit of an item.
const MOST_COMPARISONS = 4_000_000;

/**
 * Match two lists of keys, in order (the longest common subsequence).
 * Returns the pairs of indexes `[a, b]` whose keys are equal.
 */
export function matchKeys(a, b) {
  let head = 0;
  while (head < a.length && head < b.length && a[head] === b[head]) head++;
  let tail = 0;
  const most = Math.min(a.length, b.length) - head;
  while (tail < most && a[a.length - 1 - tail] === b[b.length - 1 - tail]) tail++;

  const pairs = [];
  for (let at = 0; at < head; at++) pairs.push([at, at]);
  const middle = commonSubsequence(a.slice(head, a.length - tail), b.slice(head, b.length - tail));
  for (const [i, j] of middle) pairs.push([head + i, head + j]);
  for (let at = tail; at > 0; at--) pairs.push([a.length - at, b.length - at]);
  return pairs;
}

function commonSubsequence(a, b) {
  return bestPairs(a.length, b.length, (i, j) => (a[i] === b[j] ? 1 : 0));
}

/**
 * The pairs, in order, with the largest total score. A score of 0 means that
 * the two do not match.
 */
function bestPairs(countA, countB, score) {
  if (!countA || !countB || countA * countB > MOST_COMPARISONS) return [];
  // best[i][j] is the largest total for the items from i and from j on.
  const best = Array.from({ length: countA + 1 }, () => new Float64Array(countB + 1));
  const withPair = (i, j) => {
    const own = score(i, j);
    return own > 0 ? own + best[i + 1][j + 1] : -1;
  };
  for (let i = countA - 1; i >= 0; i--) {
    for (let j = countB - 1; j >= 0; j--) {
      best[i][j] = Math.max(withPair(i, j), best[i + 1][j], best[i][j + 1]);
    }
  }
  const pairs = [];
  let i = 0;
  let j = 0;
  while (i < countA && j < countB) {
    if (best[i][j] === withPair(i, j)) pairs.push([i++, j++]);
    else if (best[i][j] === best[i + 1][j]) i++;
    else j++;
  }
  return pairs;
}

/**
 * Match two lists of nodes. Nodes with the same meaning match first. Between
 * them, a changed node is matched with the node that it was. Returns steps in
 * order: `[a, b]`, `[a, null]` (removed) or `[null, b]` (new).
 */
export function alignNodes(a, b, meaningOf, likeness) {
  const equal = matchKeys(a.map(meaningOf), b.map(meaningOf));
  const steps = [];
  let fromA = 0;
  let fromB = 0;
  for (const [toA, toB] of [...equal, [a.length, b.length]]) {
    steps.push(...alignChanged(range(fromA, toA), range(fromB, toB), (i, j) => likeness(a[i], b[j])));
    if (toA < a.length) steps.push([toA, toB]);
    fromA = toA + 1;
    fromB = toB + 1;
  }
  return steps;
}

const range = (from, to) => Array.from({ length: Math.max(to - from, 0) }, (_, at) => from + at);

function alignChanged(a, b, likeness) {
  if (a.length === b.length) return a.map((i, at) => [i, b[at]]);
  const pairs = bestPairs(a.length, b.length, (i, j) => likeness(a[i], b[j]));
  const steps = [];
  let nextA = 0;
  let nextB = 0;
  for (const [toA, toB] of [...pairs, [a.length, b.length]]) {
    while (nextA < toA) steps.push([a[nextA++], null]);
    while (nextB < toB) steps.push([null, b[nextB++]]);
    if (toA < a.length) steps.push([a[nextA++], b[nextB++]]);
  }
  return steps;
}
