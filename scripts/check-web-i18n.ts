#!/usr/bin/env node
// pnpm check:i18n: proves every GOAT 2 web catalog covers GOAT 1's languages with zero missing keys
// (scripts/lib/web-i18n.ts) and that no new hard-coded English reached GOAT 2's UI (scripts/lib/web-i18n-hardcoded.ts).
// pnpm check:ratchets runs the same checks through scripts/lib/web-i18n.test.ts and web-i18n-hardcoded.test.ts.
//   --shrink-hardcoded-baseline  drop baseline entries that are no longer hard-coded (never adds any)
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";

import { checkWebI18n, formatWebI18nReport, untranslatableGtStrings } from "./lib/web-i18n.ts";
import {
  HARDCODED_UI_BASELINE,
  checkHardcodedBaseline,
  formatHardcodedBaseline,
  formatHardcodedUiText,
  hardcodedUiReport,
  readHardcodedBaseline,
} from "./lib/web-i18n-hardcoded.ts";

const repoRoot = NodePath.resolve(NodePath.dirname(fileURLToPath(import.meta.url)), "..");
const report = checkWebI18n(repoRoot);
console.log(formatWebI18nReport(report));
const untranslatable = untranslatableGtStrings(repoRoot);
console.log(
  "GOAT 2 seam text sent to gt-react without a GOAT 1 translation (stays English; capped in scripts/lib/web-i18n.test.ts): " +
    untranslatable.length,
);

const hardcoded = hardcodedUiReport(repoRoot);
let baseline = readHardcodedBaseline(repoRoot);
let check = checkHardcodedBaseline(hardcoded.found, baseline);
if (process.argv.includes("--shrink-hardcoded-baseline") && check.stale.length > 0) {
  NodeFS.writeFileSync(NodePath.join(repoRoot, HARDCODED_UI_BASELINE), formatHardcodedBaseline(check.shrunk));
  console.log("dropped " + check.stale.length + " translated texts from " + HARDCODED_UI_BASELINE);
  baseline = check.shrunk;
  check = checkHardcodedBaseline(hardcoded.found, baseline);
}
console.log(
  "hard-coded UI text: " + check.remaining + " left in " + HARDCODED_UI_BASELINE + ", " + check.added.length + " new, " +
    check.stale.length + " stale, " + hardcoded.staleKeep.length + " stale keep entries",
);
if (check.added.length > 0) {
  console.log("new hard-coded UI text (add catalog keys in all 9 languages and use webT/useWebT):\n" + formatHardcodedUiText(check.added));
}
if (check.stale.length > 0) {
  console.log("no longer hard-coded (run with --shrink-hardcoded-baseline):\n" + check.stale.map((e) => e.file + " " + JSON.stringify(e.text)).join("\n"));
}
const failed = report.problems.length > 0 || check.added.length > 0 || check.stale.length > 0 || hardcoded.staleKeep.length > 0;
process.exit(failed ? 1 : 0);
