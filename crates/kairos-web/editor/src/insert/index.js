// What a person can insert: the "/" menu, "@", images and a paste.

import { editorViewOptionsCtx, schemaCtx } from '@milkdown/kit/core';
import { Plugin } from '@milkdown/kit/prose/state';
import { $prose } from '@milkdown/kit/utils';

import { mentionSource } from './mentions.js';
import { copySerializer, handlePaste, transformPasted, transformPastedHTML } from './paste.js';
import { slashSource } from './slash.js';
import { suggestions } from './suggest.js';
import { templateReader } from './template.js';
import { imageUploads, isUpload } from './uploads.js';

/**
 * Add the parts to an editor that is not created yet.
 *
 * @param {object} services  see `mount` in `index.js`
 * @param {(text: string) => void} addSnippet  a Markdown text that goes in as it is
 */
export function addInserts(editor, services, addSnippet) {
  let uploads;
  let lists;
  // The view asks its own handlers before those of the plugins.
  editor.config((ctx) => {
    uploads = imageUploads(ctx, services);
    lists = suggestions([
      slashSource(ctx, { template: templateReader(services), addSnippet }),
      ...(services.request ? [mentionSource(services)] : []),
    ]);
    ctx.update(editorViewOptionsCtx, (before) => ({
      ...before,
      handleTextInput: lists.handleTextInput,
      handleKeyDown: lists.handleKeyDown,
      transformPastedHTML,
      handlePaste: (view, event, _, isPlain) => {
        const files = filesOf(event.clipboardData);
        if (files.length && isUpload(event.clipboardData)) {
          if (!view.state.selection.empty) view.dispatch(view.state.tr.deleteSelection());
          uploads.add(view, files, view.state.selection.from);
          return true;
        }
        return handlePaste(ctx, view, event, isPlain);
      },
    }));
  });
  editor.use([
    $prose(() => lists.plugin),
    $prose(() => uploads.plugin),
    $prose((ctx) => new Plugin({
      props: {
        transformPasted,
        clipboardSerializer: copySerializer(ctx.get(schemaCtx)),
        handleDOMEvents: {
          // The browser opens a dropped file in the place of the page.
          dragover: (_, event) => {
            if (event.dataTransfer?.types.includes('Files')) event.preventDefault();
            return false;
          },
          drop: (view, event) => {
            const files = filesOf(event.dataTransfer);
            // A drag inside the editor is a move, also of an image.
            if (view.dragging || !files.length) return false;
            event.preventDefault();
            const at = view.posAtCoords({ left: event.clientX, top: event.clientY });
            uploads.add(view, files, at?.pos ?? view.state.selection.from);
            return true;
          },
        },
      },
    })),
  ]);
}

const filesOf = (data) => [...(data?.files ?? [])];
