import test from "node:test";
import assert from "node:assert/strict";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import {
  RECESSED_PRECISION_PAPER_ALLOWLIST,
  RECESSED_PRECISION_RATCHET_ID,
  analyzeRecessedPrecisionFile,
  isPositiveOptInGlassPrelude,
  isRecessedPrecisionWebSource,
  listRecessedPrecisionWebFiles,
  measureRecessedPrecisionRatchet,
  stripCssComments,
  stripTsComments,
} from "./ratchet-recessed-precision.ts";

const repoRoot = NodePath.resolve(NodePath.dirname(fileURLToPath(import.meta.url)), "../..");

function checkLines(file: string, source: string[], expected: number[]) {
  const findings = analyzeRecessedPrecisionFile(file, source.join("\n"));
  assert.ok(findings.every((f) => f.ratchet === RECESSED_PRECISION_RATCHET_ID), file);
  assert.deepEqual(findings.map((f) => f.line), expected, file);
}

function checkSingle(file: string, source: string) {
  assert.equal(analyzeRecessedPrecisionFile(file, source).length, 1, file + ": " + source);
}

test("recessed-precision discovery includes production CSS, lifted TSX, and paper/parts while excluding tests and generated files", () => {
  const discovered = new Set(listRecessedPrecisionWebFiles(repoRoot));
  assert.ok(discovered.has("apps/web/src/app.css"), "app.css must be scanned");
  assert.ok(discovered.has("apps/web/src/popup/popupPolish.css"), "popupPolish.css must be scanned");
  assert.ok(discovered.has("apps/web/src/timeline/rowVisibility.css"), "rowVisibility.css must be scanned");
  assert.ok(discovered.has("apps/web/src/components/ui/button.tsx"), "lifted ui/button.tsx must be scanned");
  assert.ok(discovered.has("apps/web/src/components/settings/KeybindingsSettings.tsx"), "lifted KeybindingsSettings.tsx must be scanned");
  assert.ok(discovered.has("apps/web/src/lib/solar/index.tsx"), "lifted solar/index.tsx must be scanned");
  assert.ok(discovered.has("apps/web/src/paper/parts/2R-1.tsx"), "runtime paper/parts/2R-1.tsx must be scanned");

  assert.equal(isRecessedPrecisionWebSource("apps/web/src/__tests__/recessedPrecisionGate.test.ts"), false);
  assert.equal(isRecessedPrecisionWebSource("apps/web/src/lib/solar/solar.generated.ts"), false);
  assert.equal(isRecessedPrecisionWebSource("apps/web/src/types.d.ts"), false);
});

test("recessed-precision ratchet flags INV-02 side stripes in TSX and CSS and ignores JSX apostrophes + comments", () => {
  checkLines("apps/web/src/sidebar/Row.tsx", [
    "export function Row() {",
    "  // border-s-2 in a comment is allowed",
    "  return <p>Don't break comment scanning{/* backdrop-blur-sm */}</p>;",
    "}",
    "// backdrop-blur-sm after a JSX apostrophe is still a comment",
    'const a = "border-s-2 border-l-[3px] shadow-[inset_2px_0_0_var(--ring)]";',
    'const b = { borderLeft: "2px solid red" };',
  ], [6, 6, 7, 6]);
  checkLines("apps/web/src/sidebar/row.css", [
    "/* border-inline-start: 2px solid red; */",
    ".bad { border-inline-start: 2px solid var(--ring); border-left-width: 3px; }",
    ".ok { border-left: 1px solid var(--well-rim); }",
  ], [2, 2]);
});

test("recessed-precision ratchet rejects negated, false, comma-mixed, and :is/:where-mixed CSS blur bypasses while allowing positive opt-in blocks", () => {
  const optIn = 'html:is([data-appearance-preset="liquid-glass"], [data-liquid-glass]:not([data-liquid-glass="false"]))';
  const rejected = [
    'html:not([data-appearance-preset="liquid-glass"]) .menu',
    'html[data-liquid-glass="false"] .menu',
    'html[data-liquid-glass] .menu, .default',
    'html:is([data-appearance-preset="liquid-glass"], .light) .menu',
    'html:where([data-liquid-glass="true"], .dark) .menu',
  ];
  assert.equal(isPositiveOptInGlassPrelude(optIn), true);
  for (const selector of rejected) assert.equal(isPositiveOptInGlassPrelude(selector), false, selector);

  checkLines("apps/web/src/preview/Chip.tsx", [
    "// removed backdrop-blur-sm",
    'const ok = "backdrop-blur-none";',
    'const bad1 = "backdrop-blur-sm";',
    'const bad2 = "[backdrop-filter:blur(12px)]";',
    'const bad3 = { backdropFilter: "blur(8px)" };',
  ], [3, 4, 5]);
  checkLines("apps/web/src/popup/popupPolish.css", [
    ".default-popup { backdrop-filter: blur(12px); }",
    ...rejected.map((selector) => selector + " { backdrop-filter: blur(8px); }"),
    optIn + " {",
    "  .opt-in { -webkit-backdrop-filter: blur(20px); backdrop-filter: blur(20px); }",
    "}",
  ], [1, 2, 3, 4, 5, 6]);

  // Even inside a positive opt-in selector, non-glass files cannot add blur.
  const otherCss = 'html[data-appearance-preset="liquid-glass"] { .x { backdrop-filter: blur(10px); } }';
  checkSingle("apps/web/src/other.css", otherCss);
});

test("recessed-precision ratchet reads the text size of the rail and the bot rows, which have no allowance", () => {
  const rail = "apps/web/src/paper/parts/2R-1.tsx";
  assert.equal(RECESSED_PRECISION_PAPER_ALLOWLIST[rail], undefined);
  checkSingle(rail, "const count = { fontSize: '8.5px', fontWeight: 500 };");
  assert.equal(analyzeRecessedPrecisionFile(rail, NodeFS.readFileSync(NodePath.join(repoRoot, rail), "utf8")).length, 0);
});

test("recessed-precision ratchet flags INV-07 <12px numeric, string, Tailwind, and embedded CSS literals while allowing fontSize: 0", () => {
  checkLines("apps/web/src/composer/Bar.tsx", [
    "const hidden = { fontSize: 0 };",
    'const ok = { fontSize: 12, fontSizeStr: "12px" };',
    'const badClass = "text-[11px] text-[11.5px]";',
    "const badInline = { fontSize: 11 };",
    "const badStr = { fontSize: '11px' };",
    "const embedded = `.x { font-size: 11px !important; }`;",
  ], [3, 3, 4, 5, 6]);
  checkLines("apps/web/src/mux/mux.css", [".a { font-size: 11.5px; }", ".b { font-size: 12px; }"], [1]);
});

test("recessed-precision TS prefilter still flags comment-split tokens and keeps comment-only mentions ignored", () => {
  const split = [
    "const a = { fontSize /* ok */ : 10 };",
    'const b = { borderLeft /* ok */ : "2px solid red" };',
    'const c = { backdropFilter /* ok */ : "blur(4px)" };',
    "const d = { fontSize // ok",
    "  : 11 };",
  ].join("\n");
  assert.deepEqual(
    analyzeRecessedPrecisionFile("apps/web/src/composer/Split.tsx", split).map((f) => [f.line, f.detail]),
    [
      [2, "INV-02 inline borderLeft 2-4px stripe: borderLeft : \"2px"],
      [3, "INV-06 inline backdropFilter blur: backdropFilter : \"blur("],
      [1, "INV-07 inline numeric fontSize < 12: fontSize : 10"],
      [4, "INV-07 inline numeric fontSize < 12: fontSize : 11"],
    ],
  );

  // One file per TS pattern, each holding a single prefilter anchor, so dropping any anchor fails here.
  for (const source of [
    'const a = "border-l-2";',
    'const a = { borderLeft /* x */ : "2px solid red" };',
    'const a = "shadow-[inset_2px_0_0_red]";',
    'const a = "backdrop-blur-sm";',
    'const a = "[backdrop-filter:blur(2px)]";',
    'const a = { backdropFilter /* x */ : "blur(2px)" };',
    'const a = { WebkitBackdropFilter: "blur(2px)" };',
    'const a = "text-[10px]";',
    "const a = { fontSize /* x */ : 10 };",
    "const a = {\n  fontSize:\n    /* x */ 10,\n};",
    "const a = { fontSize: 10 /* x */, b: 1 };",
    "const a = { fontSize: 10 // x\n};",
    "const a = { fontSize: '10px' };",
    "const a = { fontSize /* x */ : '10px' };",
    "const a = `.x { font-size: 9px }`;",
  ]) {
    checkSingle("apps/web/src/a/A.tsx", source);
  }
  checkSingle("apps/web/src/lib/solar/index.tsx", 'import * as solar from "./solar.generated";\nexport const g = solar.ghost;');
  checkSingle("apps/web/src/components/ui/button.tsx", 'const c = "will-change-transform";');
  checkSingle("apps/web/src/components/ui/input.tsx", 'const c = "transition-shadow";');
  checkSingle("apps/web/src/components/ui/input.tsx", 'const c = "transition-[box-shadow]";');

  const commentOnly = [
    "// border-l-2",
    '/* borderLeft: "2px" fontSize: 10 text-[10px] backdrop-blur-sm will-change transition-shadow */',
    "export const x = <p>{/* font-size: 9px */}ok</p>;",
  ].join("\n");
  assert.deepEqual(analyzeRecessedPrecisionFile("apps/web/src/components/ui/Comment.tsx", commentOnly), []);
  assert.deepEqual(analyzeRecessedPrecisionFile("apps/web/src/sidebar/Plain.tsx", "export const y = <p>{value}</p>;\n"), []);
});

test("recessed-precision comment strippers return comment-free text unchanged and still blank empty JSX expression trivia", () => {
  const plain = "export const a = <p>{ }</p>;\nconst b = 'x';\n";
  assert.equal(stripTsComments(plain, "apps/web/src/a.tsx"), plain);
  assert.equal(stripCssComments(".a { color: red; }\n"), ".a { color: red; }\n");
  // An empty JsxExpression is blanked wholesale, so non-space trivia inside it changes even without comments.
  assert.equal(stripTsComments("const a = <p>{\t}</p>;", "apps/web/src/a.tsx"), "const a = <p>{ }</p>;");
  assert.equal(stripTsComments("const a = <p>{\r\n}</p>;", "apps/web/src/a.tsx"), "const a = <p>{ \n}</p>;");
  assert.equal(stripTsComments("const a = 1; // c\nconst b = 2;", "apps/web/src/a.ts"), "const a = 1;     \nconst b = 2;");
});

test("recessed-precision ratchet flags INV-09 forbidden solar.* bindings (dot and bracket) in any solar.generated consumer", () => {
  const source = [
    'import * as solar from "./solar.generated";',
    "// replaces solar.ghost and solar.command",
    "export const a = solar.ghost;",
    'export const b = solar["command"];',
    "export const c = solar.stars;",
    "export const ok = solar.folder;",
  ];
  checkLines("apps/web/src/lib/solar/index.tsx", source, [3, 4, 5]);
  checkLines("apps/web/src/lib/solar/nodes.ts", source, [3, 4, 5]);
});

test("recessed-precision ratchet flags INV-10 will-change, multiline CSS box-shadow/all transitions, UI shadow transitions, and missing rowVisibility.css", () => {
  const ui = (file: string, token: string) => checkSingle("apps/web/src/components/ui/" + file, 'const c = "' + token + '";');
  ui("button.tsx", "will-change-transform");
  ui("dialog-styles.ts", "will-change-transform");
  ui("input-group.tsx", "transition-shadow");
  ui("calendar.tsx", "transition-[border-radius,box-shadow]");

  checkLines("apps/web/src/bot-home/botHome.css", [
    ".a {",
    "  transition:",
    "    background-color 120ms ease,",
    "    box-shadow 120ms ease;",
    "}",
    ".b { transition: all 120ms ease; }",
    ".c { transition: background-color 90ms ease-out; }",
  ], [2, 6]);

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
