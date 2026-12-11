import test from "node:test";
import assert from "node:assert/strict";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import {
  HARDCODED_UI_KEEP,
  checkHardcodedBaseline,
  findHardcodedUiText,
  formatHardcodedUiText,
  hardcodedUiReport,
  isHardcodedUiScope,
  readHardcodedBaseline,
} from "./web-i18n-hardcoded.ts";

const repoRoot = NodePath.resolve(NodePath.dirname(fileURLToPath(import.meta.url)), "../..");

test("hard-coded UI text is found in JSX text, visible attributes, rendered literals and toasts", () => {
  const source = [
    'import { useWebT } from "../i18n/index.ts";',
    "export function A({ busy, n }: { busy: boolean; n: number }) {",
    "  const t = useWebT();",
    "  toastManager.add({ type: 'error', title: 'Could not save', description: busy ? 'Busy' : t('x.y') });",
    "  return (",
    '    <div aria-label="Panel tabs" title={busy ? "Saving" : "Save"} className="flex gap-2" data-x="Not visible">',
    "      Open the file",
    "      <T>Kept by GOAT 1</T>",
    "      {busy ? \"Working…\" : t(\"x.idle\")}",
    "      {`${n} more`}",
    "      {n > 1 && \"many\"}",
    '      <input placeholder="Search files..." />',
    '      <Button label={t("x.ok")} title={gt("Refresh")}>·</Button>',
    "      {cn(\"text-sm\", busy && \"opacity-50\")}",
    "    </div>",
    "  );",
    "}",
  ].join("\n");
  const found = findHardcodedUiText("apps/web/src/x/A.tsx", source).map((item) => item.kind + " " + item.text);
  assert.deepEqual(found, [
    "toast:title Could not save",
    "toast:description Busy",
    "aria-label Panel tabs",
    "title Saving",
    "title Save",
    "text Open the file",
    "child Working…",
    "child {} more",
    "child many",
    "placeholder Search files...",
  ]);
});

test("the gate covers GOAT 2 UI code and skips lifted GOAT 1 files, bots, catalogs and tests", () => {
  assert.equal(isHardcodedUiScope("apps/web/src/threads/ThreadMode.tsx"), true);
  assert.equal(isHardcodedUiScope("apps/web/src/v1/seam/goat2/usage/TokensCostView.tsx"), true);
  assert.equal(isHardcodedUiScope("packages/provider-icons/src/ProviderChip.tsx"), true);
  assert.equal(isHardcodedUiScope("apps/web/src/v1/components/ChatView.tsx"), false);
  // The seam modules CommandPalette.tsx and MessagesTimeline.logic.ts (adapted GOAT 1 lifts) were split into
  // (LIFT_SPLIT_FOLDERS).
  assert.equal(isHardcodedUiScope("apps/web/src/v1/seam/goat2/palette/command-palette/OpenCommandPaletteDialog.tsx"), false);
  assert.equal(isHardcodedUiScope("apps/web/src/v1/seam/goat2/timeline/messages-timeline/deriveRows.ts"), false);
  assert.equal(isHardcodedUiScope("apps/web/src/v1/seam/goat2/palette/V1CommandPalette.tsx"), true);
  assert.equal(isHardcodedUiScope("apps/web/src/bot-home/BotHome.tsx"), false);
  assert.equal(isHardcodedUiScope("apps/web/src/i18n/index.ts"), false);
  assert.equal(isHardcodedUiScope("apps/web/src/threads/ThreadMode.test.tsx"), false);
  assert.equal(isHardcodedUiScope("packages/v1/client-runtime/src/x.tsx"), false);
});

test("the baseline only shrinks: new text and stale entries both fail", () => {
  const item = (file: string, text: string) => ({ file, line: 1, kind: "text", text });
  const baseline = { "a.tsx": ["Save", "Save", "Cancel"], "b.tsx": ["Gone"] };
  const check = checkHardcodedBaseline([item("a.tsx", "Save"), item("a.tsx", "Open"), item("a.tsx", "Cancel")], baseline);
  assert.deepEqual(check.added.map((entry) => entry.text), ["Open"]);
  assert.deepEqual(check.stale, [
    { file: "a.tsx", text: "Save" },
    { file: "b.tsx", text: "Gone" },
  ]);
  assert.deepEqual(check.shrunk, { "a.tsx": ["Save", "Cancel"] });
  assert.equal(check.remaining, 2);
});

test("every text kept English on purpose says why and still exists", () => {
  for (const entry of HARDCODED_UI_KEEP) assert.ok(entry.reason.trim().length > 10, entry.file + ": " + entry.text);
  assert.deepEqual(hardcodedUiReport(repoRoot).staleKeep, []);
});

test("no new hard-coded English in GOAT 2's UI (text goes to apps/web/src/i18n/translations through webT)", () => {
  const check = checkHardcodedBaseline(hardcodedUiReport(repoRoot).found, readHardcodedBaseline(repoRoot));
  assert.equal(
    check.added.length,
    0,
    "hard-coded UI text; add a key to apps/web/src/i18n/translations/*.json (all 9 languages) and use webT/useWebT:\n" +
      formatHardcodedUiText(check.added),
  );
  assert.deepEqual(
    check.stale,
    [],
    "these texts are no longer hard-coded; run node scripts/check-web-i18n.ts --shrink-hardcoded-baseline",
  );
});

test("rendered identifiers resolve only visible constant strings and templates", () => {
  const source = [
    'const moduleLabel = "Module label";',
    'const templateLabel = `Count ${count} items`;',
    'function A({ count }: { count: number }) {',
    '  const label = "New visible text";',
    '  const translated = t("some.key");',
    '  return <><button>{label}</button><span title={moduleLabel}>{templateLabel}</span><i>{translated}</i></>;',
    '}',
    'function B(label: string) { return <button>{label}</button>; }',
    'function C() { let moduleLabel = "Not a const"; return <button>{moduleLabel}</button>; }',
  ].join("\n");
  assert.deepEqual(findHardcodedUiText("apps/web/src/x/A.tsx", source).map((entry) => entry.text), [
    "New visible text", "Module label", "Count {} items",
  ]);
});

test("a loop binding shadows an outer constant without producing false positives", () => {
  const source = 'const label = "Outside value"; function A() { for (const label of values) { return <b>{label}</b>; } return <b>{label}</b>; }';
  assert.deepEqual(findHardcodedUiText("apps/web/src/x/A.tsx", source).map((item) => item.text), ["Outside value"]);
});

test("styles and scripts are not rendered text", () => {
  const source = 'const css = "body { color: red }"; const script = "console.log(secret)"; function A() { return <><style>{css}</style><script>{script}</script></>; }';
  assert.deepEqual(findHardcodedUiText("apps/web/src/x/A.tsx", source), []);
});
