// Opens a list when a person types a trigger ("/" or "@"), and follows the
// text after it. A trigger that is in the text already opens nothing.

import { Plugin, PluginKey } from '@milkdown/kit/prose/state';

import { ListBox } from './listbox.js';

/**
 * @typedef {object} Source
 * @property {string} trigger
 * @property {string} label  the name of the list for a screen reader
 * @property {(state, $pos) => boolean} opensAt
 * @property {(query: string) => boolean} accepts  whether the list stays open
 * @property {(view, query, show) => (() => void) | void} search
 *   Calls `show({ options, status })` now or later. Gives a function that
 *   stops it. An option has `label`, `kind`, `hint` and `run(view, range)`.
 */

/** The plugin, and the handlers that must run before those of the editor. */
export function suggestions(sources) {
  const key = new PluginKey('kairos-suggest');
  let list = null; // of the view, while it lives

  const stateOf = (state) => key.getState(state);
  const close = (view) => view.dispatch(view.state.tr.setMeta(key, { close: true }));

  const plugin = new Plugin({
    key,
    state: {
      init: () => null,
      apply(tr, open, _, state) {
        const meta = tr.getMeta(key);
        if (meta?.close) return null;
        if (meta?.open) return { source: meta.open, from: meta.from };
        if (!open) return null;
        const { pos: from, deleted } = tr.mapping.mapResult(open.from, 1);
        const next = { ...open, from };
        return deleted || queryOf(state, next) === null ? null : next;
      },
    },
    view: (view) => {
      list = new Suggestions(view, stateOf, close);
      return list;
    },
  });

  function handleTextInput(view, from, to, text) {
    if (stateOf(view.state)) {
      // A space after words that nothing matches ends the search.
      if (text === ' ' && list.isEmpty) close(view);
      return false;
    }
    const source = sources.find(({ trigger }) => text === trigger);
    if (!source || !source.opensAt(view.state, view.state.doc.resolve(from))) return false;
    view.dispatch(view.state.tr.insertText(text, from, to).setMeta(key, { open: source, from }).scrollIntoView());
    return true;
  }

  function handleKeyDown(view, event) {
    if (!stateOf(view.state) || event.isComposing || !list.handleKey(event)) return false;
    event.stopPropagation();
    return true;
  }

  return { plugin, handleTextInput, handleKeyDown };
}

/** The text between the trigger and the cursor, or `null` when the list must close. */
function queryOf(state, { source, from }) {
  const { empty, $head } = state.selection;
  if (!empty || !$head.parent.isTextblock || from < $head.start() || $head.pos <= from) return null;
  const text = state.doc.textBetween(from, $head.pos, '\n', '￼');
  return text.startsWith(source.trigger) && source.accepts(text.slice(1)) ? text.slice(1) : null;
}

class Suggestions {
  #view; #stateOf; #close; #box;
  #open = null; #query = null; #stop = null;
  #options = []; #status = null; #selected = 0;

  constructor(view, stateOf, close) {
    this.#view = view;
    this.#stateOf = stateOf;
    this.#close = close;
    this.#box = new ListBox(view.dom, {
      onChoose: (index) => this.#choose(index),
      onHover: (index) => {
        if (index !== this.#selected) this.#select(index);
      },
    });
    view.dom.addEventListener('blur', this.#onBlur);
  }

  get isEmpty() {
    return !this.#options.length;
  }

  update(view) {
    const open = this.#stateOf(view.state);
    if (!open) return this.#reset();
    const query = queryOf(view.state, open);
    const isNew = open.source !== this.#open?.source;
    this.#open = open;
    if (!isNew && query === this.#query) return this.#draw();
    if (isNew) [this.#options, this.#status] = [[], null];
    this.#query = query;
    this.#selected = 0;
    this.#stop?.();
    let isStopped = false;
    const stopSearch = open.source.search(view, query, (found) => {
      if (isStopped) return;
      this.#options = found.options;
      this.#status = found.status ?? null;
      this.#selected = Math.min(this.#selected, Math.max(this.#options.length - 1, 0));
      this.#draw();
    });
    this.#stop = () => {
      isStopped = true;
      stopSearch?.();
    };
    this.#draw();
  }

  handleKey({ key, shiftKey, altKey, ctrlKey, metaKey }) {
    if (shiftKey || altKey || ctrlKey || metaKey) return false;
    if (key === 'Escape') {
      this.#close(this.#view);
      return true;
    }
    const count = this.#options.length;
    if (!count) return false;
    if (key === 'ArrowDown') this.#select((this.#selected + 1) % count);
    else if (key === 'ArrowUp') this.#select((this.#selected + count - 1) % count);
    else if (key === 'Enter' || key === 'Tab') this.#choose(this.#selected);
    else return false;
    return true;
  }

  destroy() {
    this.#reset();
    this.#view.dom.removeEventListener('blur', this.#onBlur);
    this.#box.destroy();
  }

  #onBlur = () => {
    if (this.#open) this.#close(this.#view);
  };

  #reset() {
    if (!this.#open) return;
    this.#stop?.();
    [this.#open, this.#query, this.#stop, this.#options, this.#status] = [null, null, null, [], null];
    this.#box.hide();
  }

  #select(index) {
    this.#selected = index;
    this.#draw();
  }

  #choose(index) {
    const option = this.#options[index];
    if (!option) return;
    const range = { from: this.#open.from, to: this.#view.state.selection.head };
    option.run(this.#view, range);
    // An option that did not change the text must close the list too.
    if (this.#stateOf(this.#view.state)) this.#close(this.#view);
    this.#view.focus();
  }

  #draw() {
    if (!this.#open) return;
    if (!this.#options.length && !this.#status) return this.#box.hide();
    this.#box.show({
      label: this.#open.source.label,
      options: this.#options,
      status: this.#status,
      selected: this.#selected,
      place: () => this.#open && this.#view.coordsAtPos(this.#open.from),
    });
  }
}
