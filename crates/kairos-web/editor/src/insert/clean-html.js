// Turns the HTML of a web page or a word processor into plain HTML that the
// editor reads as clean Markdown: only structure, no styles.

const DROP = 'script,style,meta,link,title,noscript,template,iframe,object,embed,svg,canvas,video,audio,button,select,textarea,head';
const BLOCKS = new Set([
  'P', 'H1', 'H2', 'H3', 'H4', 'H5', 'H6', 'UL', 'OL', 'LI', 'PRE', 'BLOCKQUOTE', 'HR',
  'TABLE', 'THEAD', 'TBODY', 'TFOOT', 'TR', 'TH', 'TD',
]);
const INLINE = { B: 'strong', STRONG: 'strong', I: 'em', EM: 'em', CITE: 'em', DEL: 'del', S: 'del', STRIKE: 'del', CODE: 'code', TT: 'code', KBD: 'code', SAMP: 'code' };
const BLOCK_PARENTS = 'div,section,article,main,header,footer,aside,nav,figure,figcaption,address,dl,dt,dd,details,summary,center,form,fieldset,body';
const MOST_COLUMNS = 100;

/** The clean HTML. It is empty when nothing is left. */
export function cleanHtml(html) {
  // This document runs no script and loads no image.
  const { body } = new DOMParser().parseFromString(html, 'text/html');
  removeComments(body);
  for (const element of body.querySelectorAll(DROP)) element.remove();
  for (const element of body.querySelectorAll('*')) if (isHidden(element)) element.remove();
  listsOfWord(body);
  body.querySelectorAll('pre').forEach(keepCode);
  body.querySelectorAll('table').forEach(cleanTable);
  body.querySelectorAll('li').forEach(readCheckbox);
  const clean = document.implementation.createHTMLDocument('').body;
  copyChildren(body, clean);
  tidy(clean);
  return clean.innerHTML;
}

/** Whether HTML only wraps lines of text, as a terminal or a text editor gives it. */
export function isOnlyLines(html) {
  const { body } = new DOMParser().parseFromString(cleanHtml(html), 'text/html');
  return !body.querySelector('*:not(p):not(br)');
}

const styleOf = (element) => (element.getAttribute('style') ?? '').toLowerCase().replace(/\s/g, '');
const isHidden = (element) =>
  /display:none|visibility:hidden|mso-hide:all/.test(styleOf(element)) || element.hidden || element.getAttribute('aria-hidden') === 'true';

function removeComments(root) {
  const walker = root.ownerDocument.createTreeWalker(root, NodeFilter.SHOW_COMMENT);
  const comments = [];
  while (walker.nextNode()) comments.push(walker.currentNode);
  comments.forEach((comment) => comment.remove());
}

// ---- What each element becomes ----------------------------------------

function copyChildren(from, to) {
  for (const child of from.childNodes) copy(child, to);
}

function copy(node, to) {
  if (node.nodeType === Node.TEXT_NODE) {
    to.append(to.closest('pre') ? node.data : node.data.replace(/[ \s]+/g, ' ').replace(/[​﻿­]/g, ''));
    return;
  }
  if (node.nodeType !== Node.ELEMENT_NODE) return;
  const name = node.tagName;
  if (name === 'BR') to.append(make('br'));
  else if (name === 'IMG') copyImage(node, to);
  else if (name === 'A') copyInto(linkOf(node), node, to);
  else if (BLOCKS.has(name)) copyBlock(node, to);
  else if (node.matches(BLOCK_PARENTS)) copyInto(isInline(node) ? make('p') : null, node, to);
  else copyInto(markOf(node), node, to);
}

/** Copy what is in `node` into the new elements, the outer one first. */
function copyInto(made, node, to) {
  let inside = to;
  for (const element of [made].flat().filter(Boolean)) {
    // Bold in bold, and bold in a heading, say nothing more.
    const isKnown = inside.closest(element.tagName) || (element.tagName === 'STRONG' && inside.closest('h1,h2,h3,h4,h5,h6,th'));
    if (isKnown && element.tagName !== 'P') continue;
    inside.append(element);
    inside = element;
  }
  copyChildren(node, inside);
}

function copyBlock(node, to) {
  const block = make(node.tagName.toLowerCase());
  for (const name of ['data-item-type', 'data-checked', 'data-language']) {
    if (node.hasAttribute(name)) block.setAttribute(name, node.getAttribute(name));
  }
  if (node.tagName === 'OL' && Number(node.getAttribute('start')) > 1) block.setAttribute('start', node.getAttribute('start'));
  if (node.tagName === 'TD' || node.tagName === 'TH') {
    const align = node.getAttribute('align') || /text-align:(left|center|right)/.exec(styleOf(node))?.[1];
    if (['center', 'right'].includes(align)) block.setAttribute('style', `text-align: ${align}`);
  }
  to.append(block);
  if (node.tagName !== 'HR') copyChildren(node, block);
}

const isInline = (node) => !node.querySelector(`${BLOCK_PARENTS},${[...BLOCKS].join()}`);

// A word processor writes bold as a style.
function markOf(node) {
  const style = styleOf(node);
  const marks = new Set();
  const own = INLINE[node.tagName];
  const weight = [...style.matchAll(/(?:^|;)font-weight:(\w+)/g)].at(-1)?.[1];
  const isBold = weight ? weight === 'bold' || weight === 'bolder' || Number(weight) >= 600 : own === 'strong';
  if (isBold) marks.add('strong');
  if (/(?:^|;)font-style:italic/.test(style) || (own === 'em' && !/(?:^|;)font-style:normal/.test(style))) marks.add('em');
  if (/text-decoration[^;]*line-through/.test(style) || own === 'del') marks.add('del');
  if (own === 'code') marks.add('code');
  return [...marks].map((name) => make(name));
}

function linkOf(node) {
  const marks = markOf(node);
  const href = addressOf(node.getAttribute('href') ?? '');
  if (!href || !(node.textContent.trim() || node.querySelector('img'))) return marks;
  const link = make('a');
  link.setAttribute('href', href);
  return [...marks, link];
}

function addressOf(href) {
  let address = href.trim();
  try {
    const url = new URL(address);
    // The word processor of Google sends each link through its own page.
    if (/(^|\.)google\.com$/.test(url.hostname) && url.pathname === '/url' && url.searchParams.has('q')) address = url.searchParams.get('q');
    if (!/^(https?|mailto):/i.test(address)) return null;
  } catch {
    // A path of this Kairos. Another page has another start of its paths.
    if (!/^\/(items|teams|boards)\//.test(address)) return null;
  }
  return address;
}

function copyImage(node, to) {
  const src = (node.getAttribute('src') ?? '').trim();
  if (!/^(https?:\/\/|\/images\/)/i.test(src)) return;
  const sizes = ['width', 'height'].map((name) =>
    parseFloat(node.getAttribute(name) ?? new RegExp(`(?:^|;)${name}:([\\d.]+)px`).exec(styleOf(node))?.[1] ?? 'NaN'));
  // An image that nobody can see tells its owner who opened the page.
  if (sizes.some((size) => size <= 3)) return;
  const image = make('img');
  image.setAttribute('src', src);
  image.setAttribute('alt', (node.getAttribute('alt') ?? '').replace(/\s+/g, ' ').trim());
  to.append(image);
}

const make = (name) => document.implementation.createHTMLDocument('').createElement(name);

// ---- Code, checkboxes and tables ----------------------------------------

function keepCode(pre) {
  for (const line of pre.querySelectorAll('br')) line.replaceWith('\n');
  for (const line of pre.querySelectorAll('div,p')) if (line.nextSibling) line.append('\n');
  const names = [pre, ...pre.querySelectorAll('code'), pre.parentElement].map((element) => element?.className ?? '').join(' ');
  const language = pre.dataset.language || /(?:^|\s)(?:language|lang|highlight-source)-([\w+#.-]+)/.exec(names)?.[1];
  pre.textContent = pre.textContent.replace(/ /g, ' ').replace(/\r\n?/g, '\n').replace(/\n$/, '');
  if (language && language !== 'none') pre.dataset.language = language;
}

function readCheckbox(item) {
  const box = [...item.querySelectorAll('input[type=checkbox]')].find((input) => input.closest('li') === item);
  const role = item.getAttribute('role') === 'checkbox' ? item.getAttribute('aria-checked') : null;
  if (!box && role === null) return;
  item.dataset.itemType = 'task';
  item.dataset.checked = String(box ? box.hasAttribute('checked') : role === 'true');
  box?.remove();
}

function cleanTable(table) {
  const rows = [...table.rows].filter((row) => row.closest('table') === table);
  const isLayout = table.getAttribute('role') === 'presentation' || table.querySelector('table') || rows.every((row) => row.cells.length < 2);
  if (isLayout) {
    const blocks = rows.flatMap((row) => [...row.cells]).map((cell) => {
      const block = make('div');
      block.append(...cell.childNodes);
      return block;
    });
    table.replaceWith(...blocks);
    return;
  }
  const grid = gridOf(rows).filter((cells) => cells.some((cell) => cell?.textContent.trim() || cell?.querySelector('img')));
  const width = grid.reduce((most, cells) => Math.max(most, cells.findLastIndex((cell) => cell?.textContent.trim()) + 1), 1);
  const body = make('tbody');
  grid.forEach((cells, at) => {
    const row = body.appendChild(make('tr'));
    for (let column = 0; column < width; column++) {
      const cell = row.appendChild(make(at === 0 ? 'th' : 'td'));
      const old = cells[column];
      if (!old) continue;
      for (const name of ['align', 'style']) if (old.hasAttribute(name)) cell.setAttribute(name, old.getAttribute(name));
      flatten(old);
      cell.append(...old.childNodes);
    }
  });
  const caption = table.caption?.textContent.trim();
  if (caption) table.before(Object.assign(make('p'), { textContent: caption }));
  table.replaceChildren(...(grid.length ? [body] : []));
}

// Markdown has no merged cells: the text is in the first cell, and the others
// are empty.
function gridOf(rows) {
  const grid = rows.map(() => []);
  rows.forEach((row, y) => {
    let x = 0;
    for (const cell of row.cells) {
      while (grid[y][x] !== undefined) x++;
      const [across, down] = [Math.min(cell.colSpan, MOST_COLUMNS), Math.min(cell.rowSpan, rows.length - y)];
      for (let dy = 0; dy < down; dy++) for (let dx = 0; dx < across; dx++) grid[y + dy][x + dx] = dx || dy ? null : cell;
      x += across;
    }
  });
  return grid;
}

// A cell has one line of text.
function flatten(cell) {
  for (const line of cell.querySelectorAll('br')) line.replaceWith(' ');
  const blocks = `${BLOCK_PARENTS},${[...BLOCKS].join()}`;
  for (let block = cell.querySelector(blocks); block; block = cell.querySelector(blocks)) block.replaceWith(' ', ...block.childNodes, ' ');
}

// ---- The lists of Word ------------------------------------------------------

// Word writes an item as a paragraph with "mso-list:l0 level2 lfo1", and its
// bullet or number as text in a span with "mso-list:Ignore".
function listsOfWord(body) {
  const levelOf = (element) => Number(/mso-list:[^;]*level(\d+)/.exec(styleOf(element))?.[1] ?? 0);
  for (const first of body.querySelectorAll('p,h1,h2,h3,h4,h5,h6,div')) {
    if (!first.isConnected || !levelOf(first)) continue;
    const items = [];
    for (let next = first; next && levelOf(next); next = next.nextElementSibling) items.push(next);
    const place = document.createComment('');
    first.before(place);
    const open = []; // the open lists: `{ level, list }`
    let root = null;
    for (const item of items) {
      const level = levelOf(item);
      const marker = [...item.querySelectorAll('span')].find((span) => /mso-list:ignore/.test(styleOf(span)));
      const name = /^\(?(\d+|[a-z]|[ivx]+)[.)]/i.test(marker?.textContent.trim() ?? '') ? 'ol' : 'ul';
      marker?.remove();
      while (open.length > 1 && open.at(-1).level > level) open.pop();
      if (!open.length || open.at(-1).level < level) {
        const list = make(name);
        if (open.length) (open.at(-1).list.lastElementChild ?? open.at(-1).list).append(list);
        else root = list;
        open.push({ level, list });
      }
      const entry = open.at(-1).list.appendChild(make('li'));
      entry.append(...item.childNodes);
      item.remove();
    }
    place.replaceWith(root);
  }
}

// ---- The last pass --------------------------------------------------------------

function tidy(root) {
  // A list in a list, not in an item: some editors write it so.
  for (const list of root.querySelectorAll('ul > ul, ul > ol, ol > ul, ol > ol')) list.previousElementSibling?.append(list);
  for (const mark of [...root.querySelectorAll('strong,em,del,code,a')].reverse()) tidyMark(mark);
  for (const line of [...root.querySelectorAll('br')]) {
    // Two line breaks are a new paragraph; one at an end is nothing.
    const parent = line.parentElement;
    if (!parent) continue;
    if (parent === root) line.replaceWith(make('p'));
  }
  for (const block of [...root.querySelectorAll('p,h1,h2,h3,h4,h5,h6,blockquote,li,ul,ol,table,pre')].reverse()) {
    trimBreaks(block);
    if (!block.textContent.trim() && !block.querySelector('img,hr')) block.remove();
  }
}

// A space at the end of a bold word goes after the mark: Markdown cannot say it.
function tidyMark(mark) {
  if (!mark.textContent.trim() && !mark.querySelector('img')) {
    mark.replaceWith(...mark.childNodes);
    return;
  }
  const [first, last] = [mark.firstChild, mark.lastChild];
  if (last.nodeType === Node.TEXT_NODE && /\s$/.test(last.data)) {
    last.data = last.data.trimEnd();
    mark.after(' ');
  }
  if (first.nodeType === Node.TEXT_NODE && /^\s/.test(first.data)) {
    first.data = first.data.trimStart();
    mark.before(' ');
  }
}

function trimBreaks(block) {
  const isBlank = (node) => node && (node.nodeName === 'BR' || (node.nodeType === Node.TEXT_NODE && !node.data.trim()));
  if (block.tagName === 'PRE' || ![...block.childNodes].some((node) => node.nodeName === 'BR')) return;
  while (isBlank(block.lastChild)) block.lastChild.remove();
  while (isBlank(block.firstChild)) block.firstChild.remove();
}
