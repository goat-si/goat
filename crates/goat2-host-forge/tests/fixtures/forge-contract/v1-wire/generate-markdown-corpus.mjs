// Generate the reference with the same parser and options as the forge helper.
// Run from the repository root after pnpm install --frozen-lockfile:
// node crates/goat2-host-forge/tests/fixtures/forge-contract/v1-wire/generate-markdown-corpus.mjs
import { writeFile } from 'node:fs/promises';
import { markdownTextLines } from '../../../../../../apps/forge-helper/src/markdown-text-lines.ts';

const samples = [
  '', 'HOLD: blocked', 'hold: waiting\nsecond line', '# HOLD: heading #', 'HOLD: title\n===',
  'HOLD: title\n---', '> HOLD: quoted', '- HOLD: item\n  continuation', '1. HOLD: item\n\n   more',
  '```js\nHOLD: hidden\n```\nHOLD: visible', '~~~\nHOLD: hidden\n~~~~', '    HOLD: indented',
  '<!-- HOLD: hidden -->\n\nHOLD: visible', '<div>\nHOLD: hidden\n</div>\n\nHOLD: visible',
  '---\nHOLD: visible', '[ref]: https://example.com\n\n[HOLD: link][ref]',
  '| a | b |\n| --- | --- |\n| HOLD: hidden | x |',
  '**HOLD:** blocked', '*HOLD:* blocked', '~~HOLD:~~ blocked', '[HOLD: link](https://example.com)',
  '![HOLD: image](https://example.com/a.png)', '<https://example.com>', '<span>HOLD:</span> blocked',
  '`HOLD:` blocked', '`` HOLD: ` code ``', 'HOLD:\\*literal\\*', 'HOLD: &amp; &#x41; &copy;',
  'HOLD: first  \nsecond', 'HOLD: first\\\nsecond', 'HOLD: first\nsecond',
  '[^note]: HOLD: footnote\n\nHOLD: text[^note]', 'HOLD: [missing reference][none]',
  'HOLD: ![alt][missing]', '#not a heading', '## HOLD: **nested** ##',
  '- > HOLD: nested\n  > continuation', '> HOLD: quoted\nlazy continuation',
  'HOLD: a\n\n    code\n\nHOLD: b', '<script>\nHOLD: hidden\n</script>\nHOLD: after',
  'HOLD: &notanentity; &#0; &#x80;', 'HOLD: a\r\nb', '\u00a0HOLD: space\u00a0',
  'HOLD: [![image](x)](y)', 'HOLD: <i title="x">text</i>', 'HOLD: a\t b',
  'HOLD: [link](<https://example.com/a b> "title")', 'a\n---\nb',
];
const wrappers = [
  (s) => s,
  (s) => `before\n\n${s}\n\nafter`,
  (s) => s.split('\n').map((line) => `> ${line}`).join('\n'),
  (s) => `- ${s.replaceAll('\n', '\n  ')}`,
  (s) => `1. ${s.replaceAll('\n', '\n   ')}`,
  (s) => `> - ${s.replaceAll('\n', '\n>   ')}`,
  (s) => `\`\`\`\n${s}\n\`\`\``,
  (s) => `<!--\n${s}\n-->`,
  (s) => `${s}\n\nHOLD: tail`,
];
const unique = [...new Set(samples.flatMap((sample) => wrappers.map((wrap) => wrap(sample))))];
const corpus = unique.map((input) => ({ input, expected: markdownTextLines(input) }));
await writeFile(new URL('./markdown-lines.json', import.meta.url), `${JSON.stringify(corpus, null, 2)}\n`);
console.log(`Generated ${corpus.length} helper results`);
