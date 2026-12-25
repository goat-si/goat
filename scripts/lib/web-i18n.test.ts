import test from "node:test";
import assert from "node:assert/strict";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import {
  checkWebI18n,
  compareCatalog,
  missingLiftedTranslations,
  referencedKeys,
  runtimeLocales,
  untranslatableGtStrings,
  untranslatableGtText,
} from "./web-i18n.ts";
import { readWebCatalog } from "./web-i18n-layout.ts";

const repoRoot = NodePath.resolve(NodePath.dirname(fileURLToPath(import.meta.url)), "../..");

test("a catalog missing a key, with an empty value, other placeholders or an extra key is reported", () => {
  const en = { "a.one": "One {count}", "a.two": "Two", "a.three": "Three" };
  assert.deepEqual(compareCatalog("de", en, { "a.one": "Eins {count}", "a.two": "Zwei", "a.three": "Drei" }), []);
  assert.deepEqual(compareCatalog("de", en, { "a.one": "Eins {n}", "a.two": " ", "a.four": "Vier" }), [
    "placeholders de a.one: {count} in en, {n} here",
    "empty de a.two",
    "missing de a.three",
    "extra de a.four (not in en)",
  ]);
  assert.match(compareCatalog("ja", en, null)[0] ?? "", /^no catalog for ja/);
});

test("a language's grammatical form of the machine word counts as the machine word, nothing else does", () => {
  const en = { "m.one": "Not found on this {machineNoun}", "m.two": "Run this {machineNoun} on {machine}" };
  assert.deepEqual(compareCatalog("ko", en, { "m.one": "이 {machineSubj} 없어요", "m.two": "{machine}에서 이 {machineObj} 실행" }), []);
  assert.deepEqual(compareCatalog("ko", en, { "m.one": "없어요", "m.two": "이 {machineObj} 실행" }), [
    "placeholders ko m.one: {machineNoun} in en, {} here",
    "placeholders ko m.two: {machine,machineNoun} in en, {machineNoun} here",
  ]);
});

test("runtime locales and referenced keys are read from source", () => {
  assert.deepEqual(
    runtimeLocales('export const SUPPORTED_WEB_LOCALES: readonly WebLocale[] = ["en", "de", "pt-BR"];'),
    ["en", "de", "pt-BR"],
  );
  const source = [
    'import { useWebT, webT } from "../i18n/index.ts";',
    'const a = webT("nav.inbox");',
    'const b = t("settings.nav.searchPlaceholder", { x: 1 });',
    'const c = { labelKey: "settings.section.general" };',
    'const d = gt("Cancel");',
    'const e = t("Open the thread.");',
    'const f = obj.t("not.this");',
  ].join("\n");
  const file = "apps/web/src/settings/Page.tsx";
  assert.deepEqual(referencedKeys(file, source), ["nav.inbox", "settings.nav.searchPlaceholder", "settings.section.general"]);
  const seam = 'import { useWebT } from "../i18n/index.ts";\nconst a = t("nav.inbox");';
  assert.deepEqual(referencedKeys("apps/web/src/preview/Card.tsx", seam), ["nav.inbox"]);
  // v1's own runtime (src/i18n/initializeI18n.ts) and the seam's V1I18n (src/i18n.tsx) are other catalogs.
  assert.deepEqual(referencedKeys("apps/web/src/X.tsx", 'import { V1I18n } from "./i18n";\nt("nav.inbox");'), []);
  assert.deepEqual(referencedKeys(file, 'const a = webT("nav.inbox");'), []);
  // Single-quoted imports and keys (apps/web/src/agents/AgentDetail.tsx style) and backtick keys count too.
  const single = "import { webT } from '../i18n/index.ts';\nconst a = webT('agents.detail.title');\nconst b = t(`nav.inbox`);\nconst c = t(`nav.${x}`);";
  assert.deepEqual(referencedKeys(file, single), ["agents.detail.title", "nav.inbox"]);
});

test("the GOAT 2 web catalogs cover GOAT 1's 9 languages with zero missing keys", () => {
  const report = checkWebI18n(repoRoot);
  assert.deepEqual(report.locales, ["en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"]);
  assert.ok(report.keyCount > 0);
  assert.deepEqual(report.problems, []);
});

// Text sent to GOAT 1's gt-react that GOAT 1's catalog lacks stays English in every language. The cap only
// goes down: lower it when you move such text to the GOAT 2 catalog, never raise it.
const UNTRANSLATABLE_GT_CEILING = 0;
test("gt-react text GOAT 1's catalog cannot translate is found in every quote and element form", () => {
  const known = new Set(["Refresh", "Can't connect", "Remove {name}"]);
  const source = [
    String.raw`gt("Refresh"); gt('Can\'t connect'); msg("Remove {name}");`,
    "gt('Keep awake'); msg(`Storage cleanup`); gt(`Saved ${count}`);",
    "<T>Refresh</T> <T>Open the folder</T> <T>Open <b>the</b> folder</T> <T>Hi {name}</T>",
    'gt("x"); webT("settings.lead.general");',
    'gt ("Spaced call"); <T id="x">With props</T>',
  ].join("\n");
  assert.deepEqual(untranslatableGtText(source, known), [
    "Keep awake",
    "Storage cleanup",
    "Saved ${count}",
    "Spaced call",
    "Open the folder",
    "Open <b>the</b> folder",
    "Hi {name}",
    "With props",
  ]);
});

test("text sent to gt-react without a GOAT 1 translation only shrinks, in lifted and seam files alike", () => {
  const found = untranslatableGtStrings(repoRoot);
  assert.ok(
    found.length <= UNTRANSLATABLE_GT_CEILING,
    found.length + " > " + UNTRANSLATABLE_GT_CEILING + "; move the new text to the GOAT 2 catalog (webT):\n" +
      found.map((entry) => entry.file + ": " + entry.text).join("\n"),
  );
});

test("the lifted catalogs cover GOAT 1's 9 languages with zero missing entries", () => {
  assert.deepEqual(missingLiftedTranslations(repoRoot, ["en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"]), []);
});

// The owner's Korean uses one word per concept across the catalog (lane goat2_ts_p6_i18n_sweep): \uD504\uB85C\uBC14\uC774\uB354 for
// provider (Settings > Providers) and \uBD84\uAE30 for fork (\"\uBD84\uAE30\uD558\uB294 \uC911\u2026\"); a second word for the same thing reads as two features.
test("the Korean catalog keeps one word per concept (provider, fork)", () => {
  const ko = readWebCatalog(NodePath.join(repoRoot, "apps/web/src/i18n/translations"), "ko") ?? {};
  const offenders = Object.entries(ko).filter(([, value]) => /\uC81C\uACF5\uC5C5\uCCB4|\uD3EC\uD06C/.test(value)).map(([key, value]) => key + ": " + value);
  assert.deepEqual(offenders, []);
});
