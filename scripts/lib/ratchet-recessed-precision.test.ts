import test from "node:test";
import assert from "node:assert/strict";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import {
  RECESSED_PRECISION_RATCHET_ID,
  analyzeRecessedPrecisionFile,
  isPositiveOptInGlassPrelude,
  isRecessedPrecisionWebSource,
  listRecessedPrecisionWebFiles,
  measureRecessedPrecisionRatchet,
} from "./ratchet-recessed-precision.ts";

const repoRoot = NodePath.resolve(NodePath.dirname(fileURLToPath(import.meta.url)), "../..");

test("recessed-precision discovery includes production CSS, lifted TSX, and paper/parts while excluding tests and generated files", () => {
  const discovered = new Set(listRecessedPrecisionWebFiles(repoRoot));
  // Proves CSS, lifted TSX, and paper/parts files ARE scanned.
  assert.ok(discovered.has("apps/web/src/app.css"), "app.css must be scanned");
  assert.ok(discovered.has("apps/web/src/popup/popupPolish.css"), "popupPolish.css must be scanned");
  assert.ok(discovered.has("apps/web/src/timeline/rowVisibility.css"), "rowVisibility.css must be scanned");
  assert.ok(discovered.has("apps/web/src/components/ui/button.tsx"), "lifted ui/button.tsx must be scanned");
  assert.ok(discovered.has("apps/web/src/components/settings/KeybindingsSettings.tsx"), "lifted KeybindingsSettings.tsx must be scanned");
  assert.ok(discovered.has("apps/web/src/components/solar/index.tsx"), "lifted solar/index.tsx must be scanned");
  assert.ok(discovered.has("apps/web/src/paper/parts/2R-1.tsx"), "runtime paper/parts/2R-1.tsx must be scanned");

  assert.equal(isRecessedPrecisionWebSource("apps/web/src/__tests__/recessedPrecisionGate.test.ts"), false);
  assert.equal(isRecessedPrecisionWebSource("apps/web/src/components/solar/solar.generated.ts"), false);
  assert.equal(isRecessedPrecisionWebSource("apps/web/src/types.d.ts"), false);
});

test("recessed-precision ratchet flags INV-02 side stripes in TSX and CSS and ignores JSX apostrophes + comments", () => {
  const tsx = [
    "export function Row() {",
    "  // border-s-2 in a comment is allowed",
    "  return <p>Don't break comment scanning{/* backdrop-blur-sm */}</p>;",
    "}",
    "// backdrop-blur-sm after a JSX apostrophe is still a comment",
    'const a = "border-s-2 border-l-[3px] shadow-[inset_2px_0_0_var(--ring)]";',
    'const b = { borderLeft: "2px solid red" };',
  ].join("\n");
  const tsxFindings = analyzeRecessedPrecisionFile("apps/web/src/sidebar/Row.tsx", tsx);
  assert.equal(tsxFindings.length, 4);
  assert.ok(tsxFindings.every((f) => f.ratchet === RECESSED_PRECISION_RATCHET_ID && f.line >= 6));

  const css = [
    "/* border-inline-start: 2px solid red; */",
    ".bad { border-inline-start: 2px solid var(--ring); border-left-width: 3px; }",
    ".ok { border-left: 1px solid var(--well-rim); }",
  ].join("\n");
  const cssFindings = analyzeRecessedPrecisionFile("apps/web/src/sidebar/row.css", css);
  assert.equal(cssFindings.length, 2);
  assert.ok(cssFindings.every((f) => f.line === 2));
});

test("recessed-precision ratchet rejects negated, false, comma-mixed, and :is/:where-mixed CSS blur bypasses while allowing positive opt-in blocks", () => {
  assert.equal(isPositiveOptInGlassPrelude('html:is([data-appearance-preset="liquid-glass"], [data-liquid-glass]:not([data-liquid-glass="false"]))'), true);
  assert.equal(isPositiveOptInGlassPrelude('html:not([data-appearance-preset="liquid-glass"]) .menu'), false);
  assert.equal(isPositiveOptInGlassPrelude('html[data-liquid-glass="false"] .menu'), false);
  assert.equal(isPositiveOptInGlassPrelude("html[data-liquid-glass] .menu, .default"), false);
  assert.equal(isPositiveOptInGlassPrelude('html:is([data-appearance-preset="liquid-glass"], .light) .menu'), false);
  assert.equal(isPositiveOptInGlassPrelude('html:where([data-liquid-glass="true"], .dark) .menu'), false);

  const tsx = [
    "// removed backdrop-blur-sm",
    'const ok = "backdrop-blur-none";',
    'const bad1 = "backdrop-blur-sm";',
    'const bad2 = "[backdrop-filter:blur(12px)]";',
    'const bad3 = { backdropFilter: "blur(8px)" };',
  ].join("\n");
  const tsxFindings = analyzeRecessedPrecisionFile("apps/web/src/preview/Chip.tsx", tsx);
  assert.deepEqual(
    tsxFindings.map((f) => f.line),
    [3, 4, 5],
  );

  const popupCss = [
    ".default-popup { backdrop-filter: blur(12px); }",
    'html:not([data-appearance-preset="liquid-glass"]) .menu { backdrop-filter: blur(8px); }',
    'html[data-liquid-glass="false"] .menu { backdrop-filter: blur(8px); }',
    "html[data-liquid-glass] .menu, .default { backdrop-filter: blur(8px); }",
    'html:is([data-appearance-preset="liquid-glass"], .light) .menu { backdrop-filter: blur(8px); }',
    'html:where([data-liquid-glass="true"], .dark) .menu { backdrop-filter: blur(8px); }',
    'html:is([data-appearance-preset="liquid-glass"], [data-liquid-glass]:not([data-liquid-glass="false"])) {',
    "  .opt-in { -webkit-backdrop-filter: blur(20px); backdrop-filter: blur(20px); }",
    "}",
  ].join("\n");
  const popupFindings = analyzeRecessedPrecisionFile("apps/web/src/popup/popupPolish.css", popupCss);
  assert.deepEqual(
    popupFindings.map((f) => f.line),
    [1, 2, 3, 4, 5, 6],
  );

  // Even inside a positive opt-in selector, non-glass files cannot add blur.
  const otherCss = 'html[data-appearance-preset="liquid-glass"] { .x { backdrop-filter: blur(10px); } }';
  assert.equal(analyzeRecessedPrecisionFile("apps/web/src/other.css", otherCss).length, 1);
});

test("recessed-precision ratchet flags INV-07 <12px numeric, string, Tailwind, and embedded CSS literals while allowing fontSize: 0", () => {
  const tsx = [
    "const hidden = { fontSize: 0 };",
    'const ok = { fontSize: 12, fontSizeStr: "12px" };',
    'const badClass = "text-[11px] text-[11.5px]";',
    "const badInline = { fontSize: 11 };",
    "const badStr = { fontSize: '11px' };",
    "const embedded = `.x { font-size: 11px !important; }`;",
  ].join("\n");
  const tsxFindings = analyzeRecessedPrecisionFile("apps/web/src/composer/Bar.tsx", tsx);
  assert.deepEqual(
    tsxFindings.map((f) => f.line),
    [3, 3, 4, 5, 6],
  );

  const css = ".a { font-size: 11.5px; }\n.b { font-size: 12px; }";
  const cssFindings = analyzeRecessedPrecisionFile("apps/web/src/mux/mux.css", css);
  assert.deepEqual(
    cssFindings.map((f) => f.line),
    [1],
  );
});

test("recessed-precision ratchet flags INV-09 forbidden solar.* bindings (dot and bracket) in any solar.generated consumer", () => {
  const source = [
    'import * as solar from "./solar.generated";',
    "// replaces solar.ghost and solar.command",
    "export const a = solar.ghost;",
    'export const b = solar["command"];',
    "export const c = solar.stars;",
    "export const ok = solar.folder;",
  ].join("\n");
  for (const file of ["apps/web/src/components/solar/index.tsx", "apps/web/src/components/solar/nodes.ts"]) {
    const findings = analyzeRecessedPrecisionFile(file, source);
    assert.deepEqual(
      findings.map((f) => f.line),
      [3, 4, 5],
      file,
    );
  }
});

test("recessed-precision ratchet flags INV-10 will-change, multiline CSS box-shadow/all transitions, UI shadow transitions, and missing rowVisibility.css", () => {
  assert.equal(
    analyzeRecessedPrecisionFile("apps/web/src/components/ui/button.tsx", 'const c = "will-change-transform";').length,
    1,
  );
  assert.equal(
    analyzeRecessedPrecisionFile("apps/web/src/components/ui/dialog-styles.ts", 'const c = "will-change-transform";').length,
    1,
  );
  assert.equal(
    analyzeRecessedPrecisionFile("apps/web/src/components/ui/input-group.tsx", 'const c = "transition-shadow";').length,
    1,
  );
  assert.equal(
    analyzeRecessedPrecisionFile("apps/web/src/components/ui/calendar.tsx", 'const c = "transition-[border-radius,box-shadow]";').length,
    1,
  );

  const multilineCss = [
    ".a {",
    "  transition:",
    "    background-color 120ms ease,",
    "    box-shadow 120ms ease;",
    "}",
    ".b { transition: all 120ms ease; }",
    ".c { transition: background-color 90ms ease-out; }",
  ].join("\n");
  const cssFindings = analyzeRecessedPrecisionFile("apps/web/src/bot-home/botHome.css", multilineCss);
  assert.deepEqual(
    cssFindings.map((f) => f.line),
    [2, 6],
  );

  // Missing rowVisibility.css or stripped content-visibility: auto must fail.
  const tmpDir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-rp-ratchet-"));
  try {
    const missingFindings = measureRecessedPrecisionRatchet(tmpDir, []);
    assert.equal(missingFindings.length, 1);
    assert.match(missingFindings[0]!.detail, /missing/);

    const rowVisFull = NodePath.join(tmpDir, "apps/web/src/timeline/rowVisibility.css");
    NodeFS.mkdirSync(NodePath.dirname(rowVisFull), { recursive: true });
    NodeFS.writeFileSync(rowVisFull, ".messages-timeline-row-frame { contain-intrinsic-block-size: auto 90px; }\n");
    const brokenFindings = measureRecessedPrecisionRatchet(tmpDir, ["apps/web/src/timeline/rowVisibility.css"]);
    assert.equal(brokenFindings.length, 1);
    assert.match(brokenFindings[0]!.detail, /content-visibility: auto/);
  } finally {
    NodeFS.rmSync(tmpDir, { recursive: true, force: true });
  }
});
