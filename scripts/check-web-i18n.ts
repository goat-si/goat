#!/usr/bin/env node
// pnpm check:i18n: proves every GOAT 2 web catalog covers GOAT 1's languages with zero missing keys
// (scripts/lib/web-i18n.ts). pnpm check:ratchets runs the same check through scripts/lib/web-i18n.test.ts.
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";

import { checkWebI18n, formatWebI18nReport } from "./lib/web-i18n.ts";

const repoRoot = NodePath.resolve(NodePath.dirname(fileURLToPath(import.meta.url)), "..");
const report = checkWebI18n(repoRoot);
console.log(formatWebI18nReport(report));
process.exit(report.problems.length === 0 ? 0 : 1);
