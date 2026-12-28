// Images that a person pastes or drops. While an upload runs, a mark shows its
// place. The mark is not a part of the text, so no save and no draft has it.

import { parserCtx } from '@milkdown/kit/core';
import { Plugin, PluginKey } from '@milkdown/kit/prose/state';
import { Decoration, DecorationSet } from '@milkdown/kit/prose/view';

// The limit of the server (`kairos_core::image_type::MAX_IMAGE_BYTES`).
const MOST_BYTES = 512 * 1024;
const TOO_LARGE = 'The image is larger than 512 KB. Make the image smaller, then add it again.';
const NO_IMAGES = 'This text takes no image files.';

/**
 * Whether a paste is an upload of its files. A spreadsheet puts the text, its
 * HTML and a picture of it on the clipboard: that is a paste of text.
 */
export function isUpload(data) {
  return data.files.length > 0 && !(data.getData('text/plain') && data.getData('text/html'));
}

/**
 * `upload(file)` gives the Markdown of the image, or rejects with the reason.
 * `onUploads({ running, refused, started })` tells the page what runs, what
 * failed, and that a new paste or drop started.
 */
export function imageUploads(ctx, { upload, onUploads }) {
  const key = new PluginKey('kairos-uploads');
  let running = 0;
  let nextId = 0;
  let isAlive = true;
  const tell = (refused = [], started = false) => isAlive && onUploads?.({ running, refused, started });

  const plugin = new Plugin({
    key,
    state: {
      init: () => DecorationSet.empty,
      apply(tr, marks) {
        const next = marks.map(tr.mapping, tr.doc);
        const { add, remove } = tr.getMeta(key) ?? {};
        if (add) return next.add(tr.doc, [Decoration.widget(add.pos, () => markOf(add.name), { id: add.id, side: 1 })]);
        if (remove !== undefined) return next.remove(find(next, remove));
        return next;
      },
    },
    props: { decorations: (state) => key.getState(state) },
    view: () => ({ destroy: () => { isAlive = false; } }),
  });

  /** Upload the files, and put the images at `pos` in their order. */
  async function add(view, files, pos) {
    if (!upload) return tell([NO_IMAGES], true);
    const refused = files.filter(({ size }) => size > MOST_BYTES).map(({ name }) => `${name}: ${TOO_LARGE}`);
    const queue = files.filter(({ size }) => size <= MOST_BYTES).map((file) => ({ file, id: ++nextId }));
    for (const { file, id } of queue) view.dispatch(view.state.tr.setMeta(key, { add: { id, pos, name: file.name } }));
    running += queue.length;
    tell(refused, true);
    for (const { file, id } of queue) {
      let markdown = null;
      const reasons = [];
      try {
        markdown = await upload(file);
      } catch (reason) {
        reasons.push(`${file.name}: ${reason}`);
      }
      running--;
      if (!isAlive) return undefined;
      finish(view, id, markdown);
      tell(reasons);
    }
    return undefined;
  }

  // With no mark, the person deleted the place of the image.
  function finish(view, id, markdown) {
    const [mark] = find(key.getState(view.state), id);
    const { tr } = view.state;
    if (mark && markdown) {
      const content = ctx.get(parserCtx)(markdown).firstChild?.content;
      const $at = tr.doc.resolve(mark.from);
      // In a bold text the image is bold too: the text stays one bold text.
      const nodes = [];
      content?.forEach((node) => nodes.push(node.mark($at.marks())));
      if (nodes.length && !$at.parent.type.spec.code) tr.insert(mark.from, nodes);
      else tr.insertText(markdown, mark.from);
    }
    view.dispatch(tr.setMeta(key, { remove: id }));
  }

  return { plugin, add };
}

const find = (marks, id) => marks.find(undefined, undefined, (spec) => spec.id === id);

function markOf(name) {
  const mark = document.createElement('span');
  mark.className = 'kairos-upload';
  mark.textContent = `Uploading ${name}…`;
  return mark;
}
