#!/usr/bin/env node
// pnpm check:i18n: proves every GOAT 2 web catalog covers GOAT 1's languages with zero missing keys
// (scripts/lib/web-i18n.ts) and that no new hard-coded English reached GOAT 2's UI (scripts/lib/web-i18n-hardcoded.ts).
// pnpm check:ratchets runs the same checks through scripts/lib/web-i18n.test.ts and web-i18n-hardcoded.test.ts.
//   --shrink-hardcoded-baseline  drop baseline entries that are no longer hard-coded (never adds any)
//   --fix-layout                 rewrite apps/web/src/i18n/translations into its canonical layout (scripts/lib/web-i18n-layout.ts):
//                                keys sorted into their domain files, a legacy <locale>.json split, <locale>.ts regenerated;
//                                never changes a key or value, refuses on a duplicate key
//   --compare-ref <git ref>      prove every language's merged catalog equals the one at <ref> (single-file or split), key by key
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";

import {
  WEB_I18N_CATALOGS,
  WEB_I18N_CONFIG,
  checkWebI18n,
  formatWebI18nReport,
  missingLiftedTranslations,
  untranslatableGtStrings,
} from "./lib/web-i18n.ts";
import { type FlatCatalog, compareCatalogs, fixCatalogLayout, readWebCatalog } from "./lib/web-i18n-layout.ts";
import {
  HARDCODED_UI_BASELINE,
  checkHardcodedBaseline,
  formatHardcodedBaseline,
  formatHardcodedUiText,
  hardcodedUiReport,
  readHardcodedBaseline,
} from "./lib/web-i18n-hardcoded.ts";

const repoRoot = NodePath.resolve(NodePath.dirname(fileURLToPath(import.meta.url)), "..");
const catalogsDir = NodePath.join(repoRoot, WEB_I18N_CATALOGS);
const gtConfig = JSON.parse(NodeFS.readFileSync(NodePath.join(repoRoot, WEB_I18N_CONFIG), "utf8")) as {
  defaultLocale: string;
  locales: string[];
};
const allLocales = [gtConfig.defaultLocale, ...gtConfig.locales];

if (process.argv.includes("--fix-layout")) {
  const changed = fixCatalogLayout(catalogsDir, allLocales);
  console.log("catalog layout: " + changed.length + " files written or removed in " + WEB_I18N_CATALOGS);
}

const compareAt = process.argv.indexOf("--compare-ref");
if (compareAt !== -1) {
  const ref = process.argv[compareAt + 1];
  if (!ref) throw new Error("--compare-ref needs a git ref");
  const git = (...args: string[]) => NodeChildProcess.execFileSync("git", args, { cwd: repoRoot, encoding: "utf8", maxBuffer: 1 << 28 });
  const catalogAt = (locale: string): FlatCatalog => {
    const single = WEB_I18N_CATALOGS + "/" + locale + ".json";
    const listed = git("ls-tree", "--name-only", ref, single, WEB_I18N_CATALOGS + "/" + locale + "/").split("\n").filter(Boolean);
    const merged: FlatCatalog = {};
    for (const file of listed.filter((name) => name.endsWith(".json")).sort()) {
      Object.assign(merged, JSON.parse(git("show", ref + ":" + file)) as FlatCatalog);
    }
    return merged;
  };
  let unequal = 0;
  for (const locale of allLocales) {
    const result = compareCatalogs(locale, catalogAt(locale), readWebCatalog(catalogsDir, locale) ?? {});
    const equal = result.missing.length + result.extra.length + result.changed.length === 0 && result.beforeKeys > 0;
    if (!equal) unequal++;
    console.log(
      locale + ": " + ref + " " + result.beforeKeys + " keys, now " + result.afterKeys + " keys, " + result.missing.length + " missing, " +
        result.extra.length + " extra, " + result.changed.length + " changed: " + (equal ? "EQUAL" : "DIFFERENT"),
    );
    for (const key of [...result.missing, ...result.extra, ...result.changed].slice(0, 20)) console.log("  " + key);
  }
  process.exit(unequal === 0 ? 0 : 1);
}

const report = checkWebI18n(repoRoot);
console.log(formatWebI18nReport(report));
const untranslatable = untranslatableGtStrings(repoRoot);
console.log(
  "text sent to gt-react without an entry in the lifted catalog (stays English; capped in scripts/lib/web-i18n.test.ts): " +
    untranslatable.length,
);
for (const entry of untranslatable) console.log("  " + entry.file + ": " + entry.text);
const missingLifted = missingLiftedTranslations(repoRoot, allLocales);
console.log("lifted catalog entries a language lacks: " + missingLifted.length);
for (const line of missingLifted) console.log("  " + line);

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
const failed =
  report.problems.length > 0 || untranslatable.length > 0 || missingLifted.length > 0 || check.added.length > 0 || check.stale.length > 0 ||
  hardcoded.staleKeep.length > 0;
process.exit(failed ? 1 : 0);
