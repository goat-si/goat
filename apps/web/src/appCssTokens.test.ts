import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';

const css = readFileSync(new URL('./app.css', import.meta.url), 'utf8');
const tokens = ['danger-text', 'status-ready', 'status-info', 'status-warn', 'status-idle', 'status-live', 'focus-ring'];

describe('theme signal tokens', () => {
  it.each(['html.dark', 'html[data-high-contrast="true"]', 'html.dark[data-high-contrast="true"]'])(
    '%s defines each signal for its theme', (selector) => {
      const block = css.split(`${selector} {`)[1]?.split('}')[0] ?? '';
      for (const token of tokens) {
        expect(block, `${selector} --goat2-${token}`).toMatch(new RegExp(`--goat2-${token}:`));
      }
    },
  );
});
