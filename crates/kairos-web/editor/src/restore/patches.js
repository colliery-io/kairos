// Changes to a text, collected in any order and applied at once.

export class Patches {
  #list = [];

  replace(from, to, text) {
    this.#list.push({ from, to, text, order: this.#list.length });
  }

  insert(at, text) {
    this.replace(at, at, text);
  }

  remove(from, to) {
    this.replace(from, to, '');
  }

  /** The patched text, or `null` when two changes touch the same place. */
  applyTo(source) {
    // At one place, new text goes before the text that it takes the place of.
    const isInsert = (patch) => patch.from === patch.to;
    const sorted = [...this.#list].sort(
      (a, b) => a.from - b.from || isInsert(b) - isInsert(a) || a.order - b.order,
    );
    let result = '';
    let done = 0;
    for (const { from, to, text } of sorted) {
      if (from < done) return null;
      result += source.slice(done, from) + text;
      done = to;
    }
    return result + source.slice(done);
  }
}
