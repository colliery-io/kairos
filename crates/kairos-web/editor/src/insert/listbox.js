// The list under the cursor. The focus stays in the text: the editor names
// the chosen option with `aria-activedescendant`, the pattern of a combo box.

const MARGIN = 8;
const MOST_HEIGHT = 320;
let count = 0;

export class ListBox {
  #dom; #root; #list; #status; #onChoose; #onHover; #place = null;

  constructor(dom, { onChoose, onHover }) {
    this.#dom = dom;
    this.#onChoose = onChoose;
    this.#onHover = onHover;
    this.#root = element('div', 'kairos-suggest');
    this.#root.hidden = true;
    this.#list = this.#root.appendChild(element('ul', 'kairos-suggest__list'));
    this.#list.id = `kairos-suggest-${++count}`;
    this.#list.setAttribute('role', 'listbox');
    this.#status = this.#root.appendChild(element('div', 'kairos-suggest__status'));
    this.#status.setAttribute('role', 'status');
    // A press must not take the focus from the text.
    this.#root.addEventListener('mousedown', (event) => {
      event.preventDefault();
      const index = indexOf(event);
      if (index !== null) this.#onChoose(index);
    });
    this.#root.addEventListener('mousemove', (event) => {
      const index = indexOf(event);
      if (index !== null) this.#onHover(index);
    });
    document.body.append(this.#root);
    window.addEventListener('scroll', this.#move, true);
    window.addEventListener('resize', this.#move);
  }

  /** `place` gives the box of the text that opened the list, in the window. */
  show({ label, options, status, selected, place }) {
    this.#place = place;
    this.#list.setAttribute('aria-label', label);
    this.#list.hidden = !options.length;
    this.#list.replaceChildren(...options.map((option, index) => this.#option(option, index, index === selected)));
    this.#status.textContent = status ?? '';
    this.#status.hidden = !status;
    this.#root.hidden = false;
    this.#move();
    this.#list.children[selected]?.scrollIntoView({ block: 'nearest' });
    this.#describe(options.length ? `${this.#list.id}-${selected}` : null);
  }

  hide() {
    if (this.#root.hidden) return;
    this.#root.hidden = true;
    this.#place = null;
    for (const name of ['haspopup', 'expanded', 'controls', 'activedescendant']) this.#dom.removeAttribute(`aria-${name}`);
  }

  destroy() {
    this.hide();
    window.removeEventListener('scroll', this.#move, true);
    window.removeEventListener('resize', this.#move);
    this.#root.remove();
  }

  #option({ label, kind, hint }, index, isSelected) {
    const option = element('li', 'kairos-suggest__option');
    option.id = `${this.#list.id}-${index}`;
    option.dataset.index = index;
    option.setAttribute('role', 'option');
    option.setAttribute('aria-selected', String(isSelected));
    if (kind) option.append(element('span', 'kairos-suggest__kind', kind), ' ');
    option.append(element('span', 'kairos-suggest__label', label));
    if (hint) option.append(' ', element('span', 'kairos-suggest__hint', hint));
    return option;
  }

  #describe(active) {
    this.#dom.setAttribute('aria-haspopup', 'listbox');
    this.#dom.setAttribute('aria-expanded', String(active !== null));
    this.#dom.setAttribute('aria-controls', this.#list.id);
    if (active) this.#dom.setAttribute('aria-activedescendant', active);
    else this.#dom.removeAttribute('aria-activedescendant');
  }

  // Below the text, or above it when there is more room. Always in the window.
  #move = () => {
    const at = this.#place?.();
    if (!at) return;
    const { clientWidth, clientHeight } = document.documentElement;
    const [below, above] = [clientHeight - at.bottom - MARGIN * 1.5, at.top - MARGIN * 1.5];
    const { style } = this.#root;
    style.maxHeight = `${MOST_HEIGHT}px`;
    const isBelow = below >= Math.min(this.#root.scrollHeight, MOST_HEIGHT) || below >= above;
    style.maxHeight = `${Math.max(Math.min(MOST_HEIGHT, isBelow ? below : above), 0)}px`;
    const { width, height } = this.#root.getBoundingClientRect();
    style.left = `${Math.max(MARGIN, Math.min(at.left, clientWidth - width - MARGIN))}px`;
    style.top = `${isBelow ? at.bottom + MARGIN / 2 : at.top - height - MARGIN / 2}px`;
  };
}

function element(name, className, text) {
  const made = document.createElement(name);
  made.className = className;
  if (text !== undefined) made.textContent = text;
  return made;
}

function indexOf(event) {
  const option = event.target.closest?.('[data-index]');
  return option ? Number(option.dataset.index) : null;
}
