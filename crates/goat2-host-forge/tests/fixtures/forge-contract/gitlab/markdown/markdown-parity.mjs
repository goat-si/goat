// Regenerate with: node --import ./apps/forge-helper/test/support/v1Hooks.ts crates/goat2-host-forge/tests/fixtures/forge-contract/gitlab/markdown/markdown-parity.mjs
import { writeFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
import { resolve } from 'node:path';
const { markdownTextLines } = await import(pathToFileURL(resolve('apps/forge-helper/src/markdown-text-lines.ts')));
const inputs = [
  '', 'HOLD', 'HOLD now', 'HOLDING', 'hold', '# HOLD', '### **HOLD** please',
  'title\n=====','HOLD\n-----', '> HOLD', '> > **HOLD**', '- HOLD', '1. HOLD',
  '- one\n  - HOLD', 'before\nHOLD', 'before  \nHOLD', 'before\\\nHOLD',
  '`HOLD` now', '`` HOLD ``', '[HOLD](https://example.test)', '![HOLD](x)',
  '<span>HOLD</span>', '<!-- HOLD -->', '<div>\nHOLD\n</div>',
  '```\nHOLD\n```', '~~~js\nHOLD\n~~~', '    HOLD',
  '[^a]: HOLD\n\n[^a]', 'HOLD [^a]', '*HOLD*', '__HOLD__', '~~HOLD~~',
  'a | b\n--- | ---\nHOLD | no', 'a | b\n--- | ---\nno | HOLD',
  '> ```\n> HOLD\n> ```', '- ```\n  HOLD\n  ```', '***\nHOLD',
  '[HOLD][ref]\n\n[ref]: https://example.test', '<https://example.test/HOLD>',
  '&HOLD;', 'HOLD&nbsp;please', '\\HOLD', '# HOLD #', 'HOLD\n\nrest',
  '    - HOLD', '>     HOLD', 'paragraph\n    HOLD', '- item\n    HOLD', '- item\n\n      HOLD',
  '![x](a_(b))HOLD', '<!-- comment -->HOLD', '\u0048OLD', '**H**OLD', 'H&#x4F;LD',
  '# Hello\n    HOLD', '---\n    HOLD', '> text\n>     HOLD', '> - item\n>   - HOLD',
  '![x][ref]HOLD\n\n[ref]: https://example.test', '[^a]HOLD\n\n[^a]: note', 'H&#79;LD', 'H&#x4f;LD',
  '![x](img)HOLD', '~~HOLD~~!', '<b></b>HOLD', 'HOLD\nnext',
];
const output=inputs.map(input=>({input,lines:markdownTextLines(input)}));
writeFileSync(new URL('./markdown-parity.json',import.meta.url),JSON.stringify(output,null,2)+'\n');
