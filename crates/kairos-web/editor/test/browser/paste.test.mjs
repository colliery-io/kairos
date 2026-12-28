// What a paste puts in the Markdown (KAIROS-T-0905). The HTML is what real
// programs put on the clipboard, with other words.

import assert from 'node:assert/strict';
import { after, before, describe, test } from 'node:test';

import { openPage } from './chromium.mjs';

let page;
let errors;
let close;
const requests = [];
before(async () => {
  ({ page, errors, close } = await openPage('src/index.js', 'KairosEditor'));
  page.on('request', (request) => requests.push(request.url()));
});
after(() => close());

const EMPTY = '* a_b\n\nHERE\n\n+ c\n';

/** Open a text, select HERE, and paste. */
async function paste(data, { stored = EMPTY, shift = false } = {}) {
  errors.length = 0;
  await page.evaluate(async (markdown) => {
    await window.handle?.destroy();
    window.handle = await KairosEditor.mount(document.getElementById('editor'), { markdown });
  }, stored);
  await page.locator('.ProseMirror').focus();
  // ProseMirror puts its own selection back 20 ms after the first focus. A
  // selection that a script sets in that time can go, so set it until it stays.
  const selected = await page.evaluate(async () => {
    for (let turn = 0; turn < 50; turn += 1) {
      const walker = document.createTreeWalker(document.querySelector('.ProseMirror'), NodeFilter.SHOW_TEXT);
      while (!walker.nextNode().data?.includes('HERE'));
      const { currentNode: node } = walker;
      const at = node.data.indexOf('HERE');
      getSelection().setBaseAndExtent(node, at, node, at + 4);
      await new Promise((resolve) => setTimeout(resolve, 60));
      if (getSelection().toString() === 'HERE') return true;
    }
    return false;
  });
  assert.ok(selected, 'the editor did not take the selection');
  if (shift) await page.keyboard.down('Shift');
  await page.evaluate((given) => {
    const clipboardData = new DataTransfer();
    for (const [type, text] of Object.entries(given)) clipboardData.setData(type, text);
    document.activeElement.dispatchEvent(new ClipboardEvent('paste', { clipboardData, bubbles: true, cancelable: true }));
  }, data);
  if (shift) await page.keyboard.up('Shift');
  const { text, sure, reason } = await page.evaluate(() => window.handle.get());
  assert.deepEqual(errors, []);
  assert.equal(sure, true, `${reason}: ${text}`);
  const [start, end] = EMPTY.split('HERE');
  if (stored !== EMPTY) return text;
  assert.ok(text.startsWith(start) && text.endsWith(end), text);
  return text.slice(start.length, text.length - end.length);
}
const html = (text, more) => paste({ 'text/html': text, 'text/plain': 'x' }, more);

describe('a paste of HTML', () => {
  test('from a web page', async () => {
    const result = await html(`<html><head><style>p{color:red}</style></head><body><!--StartFragment-->
      <div class="a" style="font:12px x"><h2 id="q" style="color:red"><strong>A plan</strong></h2>
      <p style="margin:0">One&nbsp;<b>bold </b>word, <i>soft</i><span style="color:blue">, </span><a href="https://example.com/a?b=1" onclick="x()" target="_blank">a <em>link</em></a><span></span>.</p>
      <script>window.bad = 1</script><div><div>In a div</div></div>
      <ul class="x"><li><p>one</p></li><li>two<ul><li>deep</li></ul></li></ul>
      <ol start="3"><li>three</li></ol>
      <p>&nbsp;</p><p><br></p><hr>
      <blockquote><p>said</p></blockquote>
      <pre class="highlight language-rust"><code><span class="k">let</span> a = 1;<br>  b();</code></pre>
      <p><a href="javascript:bad()">not a link</a> <a href="/other">nor this</a> <button>Copy</button></p>
      </div><!--EndFragment--></body></html>`);
    assert.equal(result, [
      '## A plan', 'One **bold** word, *soft*, [a *link*](https://example.com/a?b=1).', 'In a div',
      '- one\n- two\n  - deep', '3. three', '***', '> said', '```rust\nlet a = 1;\n  b();\n```', 'not a link nor this',
    ].join('\n\n'));
    assert.equal(await page.evaluate(() => window.bad), undefined);
  });

  test('images: only the ones that a person sees, and no request for a tracker', async () => {
    requests.length = 0;
    const result = await html(`<p>See <img src="https://example.com/p.png" alt="A picture" width="300">
      <img src="https://example.com/t.gif" width="1" height="1"><img src="https://example.com/u.gif" style="width:0px">
      <img src="data:image/png;base64,AAAA" alt="data"><img src="file:///C:/x.png"><img src="cid:1"> it.</p>`);
    assert.equal(result, 'See ![A picture](https://example.com/p.png) it.');
    assert.deepEqual(requests.filter((url) => /\.gif/.test(url)), []);
  });

  test('from Word', async () => {
    const item = (level, marker, text) => `<p class=MsoListParagraph style='text-indent:-.25in;mso-list:l0 level${level} lfo1'>
      <![if !supportLists]><span style='font-family:Symbol'><span style='mso-list:Ignore'>${marker}<span style='font:7.0pt "Times New Roman"'>&nbsp;&nbsp; </span></span></span><![endif]>${text}<o:p></o:p></p>`;
    const result = await html(`<html xmlns:o="urn:schemas-microsoft-com:office:office"><head><meta name=Generator content="Microsoft Word 15">
      <!--[if gte mso 9]><xml><o:x/></xml><![endif]--><style><!-- p.MsoNormal {margin:0in;} --></style></head><body lang=EN-US>
      <h1>The <span style='color:#2F5496'>report</span><o:p></o:p></h1>
      <p class=MsoNormal><b style='mso-bidi-font-weight:normal'>Bold</b> and <span style='font-weight:bold'>heavy</span><o:p>&nbsp;</o:p></p>
      ${item(1, '·', 'first')}${item(2, 'o', 'below')}${item(1, '·', 'second')}
      <p class=MsoNormal><o:p>&nbsp;</o:p></p>
      ${item(1, '1.', 'step')}${item(1, '2.', 'next')}
      <table class=MsoTableGrid border=1><tr><td><p class=MsoNormal>Name<o:p></o:p></p></td><td><p class=MsoNormal align=right style='text-align:right'>Days</p></td></tr>
      <tr><td><p class=MsoNormal>Robin</p></td><td><p class=MsoNormal>3</p><p class=MsoNormal>or 4</p></td></tr></table></body></html>`);
    assert.equal(result, [
      '# The report', '**Bold** and **heavy**', '- first\n  - below\n- second', '1. step\n2. next',
      '| Name  | Days   |\n| ----- | ------ |\n| Robin | 3 or 4 |',
    ].join('\n\n'));
  });

  test('from Google Docs', async () => {
    const span = (text, style = '') => `<span style="font-size:11pt;font-weight:400;font-style:normal;${style}">${text}</span>`;
    const result = await html(`<meta charset='utf-8'><b style="font-weight:normal;" id="docs-internal-guid-1">
      <h2 dir="ltr">${span('A title', 'font-weight:700')}</h2><p dir="ltr">${span('Plain ')}${span('bold', 'font-weight:700')}${span(' and ')}${span('soft', 'font-style:italic')}
      <a href="https://www.google.com/url?q=https://example.com/x&amp;sa=D">${span('link', 'color:#1155cc')}</a></p><br>
      <ul><li dir="ltr" aria-level="1"><p role="presentation">${span('one')}</p></li><ul><li aria-level="2"><p>${span('deep')}</p></li></ul></ul>
      <ul><li role="checkbox" aria-checked="true"><img src="data:image/png;base64,AA" alt="checked"><p style="display:inline-block">${span('done')}</p></li></ul>
      <div dir="ltr"><table><colgroup><col></colgroup><tbody><tr><td><p>${span('a')}</p></td><td><p>${span('b')}</p></td></tr><tr><td><p>${span('1')}</p></td><td><p>${span('2')}</p></td></tr></tbody></table></div></b>`);
    assert.equal(result, [
      '## A title', 'Plain **bold** and *soft* [link](https://example.com/x)', '- one\n  - deep', '* [x] done', '| a | b |\n| - | - |\n| 1 | 2 |',
    ].join('\n\n'));
  });

  test('cells of a spreadsheet', async () => {
    const excel = `<html xmlns:x="urn:schemas-microsoft-com:office:excel"><head><style><!--td{mso-number-format:General;}--></style></head><body>
      <table border=0 cellpadding=0 width=192><col width=64 span=3><tr height=20><td height=20 class=xl65>Part</td><td align=right>Days</td><td></td></tr>
      <tr><td>Server | web</td><td align=right>3</td><td></td></tr><tr><td colspan=2>all_of it</td><td></td></tr><tr><td></td><td></td><td></td></tr></table></body></html>`;
    assert.equal(
      await paste({ 'text/html': excel, 'text/plain': 'Part\tDays' }),
      '| Part          | Days |\n| ------------- | ---: |\n| Server \\| web |    3 |\n| all_of it     |      |',
    );
    const sheets = '<google-sheets-html-origin><style>td{}</style><table><tbody><tr><td data-sheets-value="{}">A</td><td>B</td></tr><tr><td>1</td><td>2</td></tr></tbody></table></google-sheets-html-origin>';
    assert.equal(await html(sheets), '| A | B |\n| - | - |\n| 1 | 2 |');
    const one = '<table><tr><td>Only one</td></tr></table>';
    assert.equal(await html(one), 'Only one');
  });

  test('a table with merged cells, and one that only makes a layout', async () => {
    assert.equal(
      await html('<table><tr><th rowspan="2">a</th><th>b</th></tr><tr><td>c</td></tr><tr><td colspan="9999999">d</td></tr></table>'),
      '| a | b |\n| - | - |\n|   | c |\n| d |   |',
    );
    assert.equal(await html('<table role="presentation"><tr><td><p>left</p></td><td><h3>right</h3></td></tr></table>'), 'left\n\n### right');
  });

  test('in a paragraph, a word joins the text', async () => {
    assert.equal(await html('<span style="color:red">one <b>word</b></span>', { stored: 'Say HERE now, *a* _b_.\n' }), 'Say one **word** now, *a* _b_.\n');
  });

  test('a heading and a list after words of a paragraph stay what they are', async () => {
    const stored = 'Say HERE\n\n_b_\n';
    assert.equal(await html('<h2>One</h2><p>two</p>', { stored }), 'Say\n\n## One\n\ntwo\n\n_b_\n');
    assert.equal(await html('<ul><li>one</li><li>two</li></ul>', { stored }), 'Say\n\n- one\n- two\n\n_b_\n');
    assert.equal(await html('<p>one</p><p>two</p>', { stored }), 'Say one\n\ntwo\n\n_b_\n');
    assert.equal(await html('<h2>One</h2>', { stored }), 'Say One\n\n_b_\n');
  });

  test('in a cell, the blocks become one line, and the other cells stay', async () => {
    const stored = 'x_y\n\n|a|b|\n|-|-|\n|HERE|2|\n';
    assert.equal(await html('<h2>One</h2><ul><li>two</li><li><b>three</b></li></ul>', { stored }), stored.replace('HERE', 'One two **three**'));
    assert.equal(await paste({ 'text/plain': 'one\ntwo' }, { stored }), stored.replace('HERE', 'one two'));
  });

  test('cells in a cell', async () => {
    const stored = '|a|b|\n|-|-|\n|HERE|2|\n';
    const result = await html('<table><tr><td>1</td><td>2</td></tr><tr><td>3</td><td>4</td></tr></table>', { stored });
    assert.equal(result, '|a|b|\n|-|-|\n|1|2|\n| 3 | 4 |\n');
  });

  test('a copy of the editor keeps all that it has', async () => {
    await page.evaluate(async () => {
      await window.handle?.destroy();
      window.handle = await KairosEditor.mount(document.getElementById('editor'), {
        markdown: '1. [x] one ![p](/p.png "t")\n\n```js meta\na\n```\n\n| a |\n| :-: |\n| [l](/x) |\n',
      });
    });
    await page.locator('.ProseMirror').click();
    const copied = await page.evaluate(() => {
      const clipboardData = new DataTransfer();
      const range = document.createRange();
      range.selectNodeContents(document.querySelector('.ProseMirror'));
      getSelection().removeAllRanges();
      getSelection().addRange(range);
      return new Promise((resolve) => setTimeout(() => {
        document.activeElement.dispatchEvent(new ClipboardEvent('copy', { clipboardData, bubbles: true, cancelable: true }));
        resolve({ 'text/html': clipboardData.getData('text/html'), 'text/plain': clipboardData.getData('text/plain') });
      }, 100));
    });
    assert.match(copied['text/html'], /data-kairos-copy/);
    const result = await paste(copied);
    for (const part of ['1. [x] one ![p](/p.png "t")', '```js meta\na\n```', '[l](/x)']) assert.ok(result.includes(part), result);
  });
});

describe('a paste of text', () => {
  const MARKDOWN = '## Plan\n\nA *soft* `code`.\n\n- one\n- [x] two\n\n| a | b |\n| - | - |\n| 1 | 2 |';
  test('Markdown becomes formatted text', async () => {
    assert.equal((await paste({ 'text/plain': MARKDOWN })).replace(/^\* /gm, '- '), MARKDOWN);
  });
  test('also with the HTML of a terminal around it', async () => {
    const lines = MARKDOWN.split('\n').map((line) => `<div><span style="color:#fff">${line || '<br>'}</span></div>`).join('');
    assert.equal((await paste({ 'text/plain': MARKDOWN, 'text/html': `<meta charset="utf-8"><div style="font-family:Menlo">${lines}</div>` })).replace(/^\* /gm, '- '), MARKDOWN);
  });
  test('words with a space at an end keep it', async () => {
    assert.equal(await paste({ 'text/plain': ' and 1. more ' }, { stored: 'aHEREb *c*\n' }), 'a and 1. more b *c*\n');
  });
  test('with Shift it stays as it is', async () => {
    const plain = '## Not *a* title\nnext_one line\n\n- no list';
    const result = await paste({ 'text/plain': plain, 'text/html': '<b>x</b>' }, { shift: true });
    assert.equal(result, '\\## Not \\*a\\* title\nnext_one line\n\n\\- no list');
  });
  test('from a code editor it is a block of code', async () => {
    const code = 'fn a() {\n    # b_c;\n}';
    const vscode = {
      'text/plain': code,
      'text/html': '<div style="font-family:Menlo"><div><span>fn a() {</span></div></div>',
      'vscode-editor-data': '{"version":1,"mode":"rust"}',
    };
    assert.equal(await paste(vscode), `\`\`\`rust\n${code}\n\`\`\``);
    const jetbrains = { 'text/plain': code, 'text/html': `<html><body><pre style="font-family:'JetBrains Mono'"><span>fn</span> a() {<br>    # b_c;<br>}</pre></body></html>` };
    assert.equal(await paste(jetbrains), `\`\`\`\n${code}\n\`\`\``);
  });
  test('in a block of code it stays as it is', async () => {
    const stored = '~~~\nHERE\n~~~\n';
    assert.equal(await paste({ 'text/plain': '# a\n\n* b', 'text/html': '<h1>a</h1>' }, { stored }), '~~~\n# a\n\n* b\n~~~\n');
  });
  test('a mention in pasted text keeps its name', async () => {
    assert.equal(await paste({ 'text/plain': 'Ask @robin_x.' }), 'Ask @robin_x.');
  });
});
