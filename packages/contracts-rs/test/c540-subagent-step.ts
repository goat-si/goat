import type { SubagentStep } from '../src/index.js';

const step: SubagentStep = { kind: 'input', error: true };
// @ts-expect-error only true is a valid error flag
const invalid: SubagentStep = { kind: 'input', error: false };
void [step, invalid];
