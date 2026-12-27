// What a reader sees, as lines of text: one line for each block. The two
// functions give the same lines for the same view, from the document of the
// editor and from the HTML of the renderer of Kairos.

import { docOf } from '../../src/document.js';
import { createEditor } from '../../src/editor.js';

export async function shownByEditor(markdown) {
  const element = document.body.appendChild(document.createElement('div'));
  const { handle, editor } = await createEditor(element, { markdown });
  const { content = [] } = editor.action(docOf).toJSON();
  await handle.destroy();
  element.remove();
  return content.flatMap((node) => linesOfNode(node));
}

export function shownByRenderer(html) {
  // A parsed document loads no image and runs no script.
  const { body } = new DOMParser().parseFromString(html, 'text/html');
  return linesOfElements(body);
}

const indent = (lines) => lines.map((line) => `  ${line}`);
const tidy = (text) => text.replace(/[ \t\n]+/g, ' ').replace(/⏎ /g, '⏎').trim();
const itemName = (kind, checked) => (checked == null ? kind : `${kind} [${checked ? 'x' : ' '}]`);
const imageOf = (src, alt, title) => `![${alt || ''}](${src}${title ? ` "${title}"` : ''})`;
const linkOf = (text, href, title) => `[${text}](${href}${title ? ` "${title}"` : ''})`;
const codeLines = (language, text) =>
  [`code ${language}`.trim(), ...indent(text.replace(/\n$/, '').split('\n').map((line) => `|${line}`))];

// ---- the editor ---------------------------------------------------------

const MARKS = { strong: 'b', emphasis: 'i', strike_through: 's', inlineCode: 'code' };

function linesOfNode(node, at = 0, parent = null) {
  const { type, attrs = {}, content = [] } = node;
  const inner = () => indent(content.flatMap((child, index) => linesOfNode(child, index, node)));
  switch (type) {
    case 'paragraph': {
      const text = tidy(textOfNodes(content));
      return text ? [`p ${text}`] : [];
    }
    case 'heading': return [`h${attrs.level} ${tidy(textOfNodes(content))}`.trim()];
    case 'code_block': return codeLines(attrs.language || '', content.map(({ text }) => text).join(''));
    case 'hr': return ['rule'];
    case 'blockquote': return ['quote', ...inner()];
    case 'bullet_list': return ['bullets', ...inner()];
    case 'ordered_list': return [`numbers from ${attrs.order ?? 1}`, ...inner()];
    case 'list_item': return [itemName('item', attrs.checked), ...inner()];
    case 'table': return ['table', ...inner()];
    case 'table_header_row':
    case 'table_row':
      return [`row ${content.map((cell) => {
        const text = tidy((cell.content ?? []).map((child) => textOfNodes(child.content ?? [])).join(' '));
        return `${cell.type === 'table_header' ? 'head ' : ''}${cell.attrs.alignment || 'left'}: ${text}`;
      }).join(' | ')}`];
    case 'footnote_definition': return [`footnote ${attrs.label}`, ...inner()];
    case 'html': return [`p ${tidy(attrs.value)}`];
    default: return [`? ${type} ${at} ${parent?.type}`];
  }
}

function textOfNodes(nodes) {
  // A link can hold more than one node, so equal neighbours become one.
  const runs = [];
  for (const node of nodes) {
    const link = node.marks?.find(({ type }) => type === 'link');
    const marks = (node.marks ?? []).filter(({ type }) => type !== 'link').map(({ type }) => MARKS[type] ?? type).sort();
    const key = link ? JSON.stringify([link.attrs.href, link.attrs.title]) : null;
    const text = plainOfNode(node);
    if (key && runs.at(-1)?.key === key) runs.at(-1).parts.push([marks, text]);
    else runs.push({ key, link, parts: [[marks, text]] });
  }
  return runs.map(({ link, parts }) => {
    const text = marked(parts);
    return link ? linkOf(text, link.attrs.href, link.attrs.title) : text;
  }).join('');
}

function plainOfNode({ type, attrs = {}, text }) {
  switch (type) {
    case 'text': return text;
    case 'hardbreak': return attrs.isInline ? ' ' : '⏎';
    case 'image': return imageOf(attrs.src, attrs.alt, attrs.title);
    case 'html': return attrs.value;
    case 'footnote_reference': return `[^${attrs.label}]`;
    default: return `?${type}?`;
  }
}

// Each run of text with its marks in one order: `<b,i>text</>`.
function marked(parts) {
  const runs = [];
  for (const [marks, text] of parts) {
    const key = marks.join(',');
    if (runs.at(-1)?.key === key) runs.at(-1).text += text;
    else runs.push({ key, text });
  }
  return runs.map(({ key, text }) => (key && text.trim() ? `<${key}>${text}</>` : text)).join('');
}

// ---- the renderer -------------------------------------------------------

const TAGS = { STRONG: 'b', EM: 'i', DEL: 's', CODE: 'code' };
const INLINE = new Set(['STRONG', 'EM', 'DEL', 'CODE', 'A', 'IMG', 'BR', 'SUP', 'INPUT', 'SPAN']);

function linesOfElements(parent) {
  const lines = [];
  let loose = [];
  // The text of a tight item, and escaped HTML, has no <p>.
  const flush = () => {
    const text = tidy(textOfElements(loose));
    if (text) lines.push(`p ${text}`);
    loose = [];
  };
  for (const node of parent.childNodes) {
    if (node.nodeType === Node.TEXT_NODE || INLINE.has(node.tagName)) {
      if (node.tagName !== 'INPUT') loose.push(node);
      continue;
    }
    flush();
    lines.push(...linesOfElement(node));
  }
  flush();
  return lines;
}

function linesOfElement(element) {
  const inner = () => indent(linesOfElements(element));
  const name = element.tagName;
  if (/^H[1-6]$/.test(name)) return [`h${name[1]} ${tidy(textOfElements(element.childNodes))}`.trim()];
  switch (name) {
    case 'P': {
      const text = tidy(textOfElements(element.childNodes));
      return text ? [`p ${text}`] : [];
    }
    case 'PRE': {
      const code = element.querySelector('code');
      const special = ['mermaid', 'gherkin'].find((kind) => element.classList.contains(`kairos-${kind}`));
      return codeLines(special ?? code?.className.replace('language-', '') ?? '', element.textContent);
    }
    case 'HR': return ['rule'];
    case 'BLOCKQUOTE': return ['quote', ...inner()];
    case 'UL': return ['bullets', ...inner()];
    case 'OL': return [`numbers from ${element.getAttribute('start') ?? 1}`, ...inner()];
    case 'LI': {
      const box = element.querySelector(':scope > input, :scope > p > input');
      return [itemName('item', box ? box.hasAttribute('checked') : null), ...inner()];
    }
    case 'TABLE': return ['table', ...indent([...element.querySelectorAll('tr')].map(rowLine))];
    case 'DIV': {
      if (!element.classList.contains('footnote-definition')) break;
      element.querySelector('.footnote-definition-label').remove();
      return [`footnote ${element.id}`, ...inner()];
    }
  }
  return [`? ${name}`];
}

const rowLine = (row) => `row ${[...row.children].map((cell) =>
  `${cell.tagName === 'TH' ? 'head ' : ''}${cell.style.textAlign || 'left'}: ${tidy(textOfElements(cell.childNodes))}`).join(' | ')}`;

function textOfElements(nodes) {
  return marked([...nodes].flatMap((node) => partsOfElement(node, [])));
}

function partsOfElement(node, marks) {
  if (node.nodeType === Node.TEXT_NODE) return [[marks, node.data]];
  const inner = (own) => [...node.childNodes].flatMap((child) => partsOfElement(child, own));
  if (TAGS[node.tagName]) return inner([...marks, TAGS[node.tagName]].sort());
  switch (node.tagName) {
    case 'BR': return [[marks, '⏎']];
    case 'IMG': return [[marks, imageOf(node.getAttribute('src'), node.getAttribute('alt'), node.title)]];
    case 'INPUT': return [];
    case 'A':
      if (node.classList.contains('kairos-note-link')) return [];
      return [[[], linkOf(marked(inner(marks)), node.getAttribute('href'), node.title)]];
    case 'SUP': return [[marks, `[^${node.textContent}]`]];
    default: return inner(marks);
  }
}
