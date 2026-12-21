import { describe, expect, it } from "vitest";

import {
  analyzeSource,
  evaluateRatchets,
  findUnscopedHasVariants,
  formatRatchetReport,
  isBudgetedFile,
  MAX_FILE_LINES,
  RATCHET_DESCRIPTIONS,
  RATCHET_IDS,
  scanRawEngineCwdInText,
  type RatchetConfig,
  type RatchetFinding,
  type RatchetId,
} from "../../../../scripts/lib/ratchets.ts";
import { LIFT_SPLIT_SEAM_FOLDERS, LIFTED_V1_PACKAGE_FILES, MIGRATED_LIFT_SEAM_FILES } from "../../../../scripts/lib/ratchet-source.ts";

function emptyMeasured(): Record<RatchetId, RatchetFinding[]> {
  return {
    "rust-file-lines-over-1000": [],
    "rust-file-lines-over-5000": [],
    "use-render-phase-calls": [],
    "goat2-host-src-lines": [],
    "crates-without-layer": [],
    "crate-layer-violations": [],
    "rust-unimplemented-macros": [],
    "rust-production-unwrap-expect": [],
    "unwired-stub-placeholders": [],
    "file-lines-over-1000": [],
    "mobile-file-lines-over-1000": [],
    "non-null-assertions": [],
    "casts-to-any": [],
    "react-effect-hooks": [],
    "manual-memo-directives": [],
    "manual-memo-hooks": [],
    "native-title-tooltips": [],
    "raw-resize-observer": [],
    "unscoped-css-has": [],
    "suppression-without-reason": [],
    "raw-engine-cwd-reads": [],
    "production-pre-exec": [],
    "unlocked-spawns-and-pipes": [],
    "windows-visible-child": [],
    "windows-readonly-sync": [],
    "windows-split-paths": [],
    "os-side-effect-apis": [],
    "prompt-budget": [],
    "react-compiler-bailouts": [],
    "react-compiler-unlisted-bailouts": [],
    "host-core-inner-fields": [],
    "host-core-inner-locks": [],
    "host-core-inner-pub-fields": [],
    "host-core-internal-deps": [],
    "host-core-src-lines": [],
    "host-client-lines": [],
    "goat2-client-impure-imports": [],
    "goat2-client-runtime-zone-impure-imports": [],
    "v1-seam-pkg-v1-imports": [],
    "react-effect-hooks-justified": [],
    "hot-map-subscriptions": [],
    "loop-string-concat": [],
    "ime-enter-guard-missing": [],
    "form-ime-submit-guard-missing": [],
    "mobile-unsafe-dynamic-imports": [],
    "frontend-layer-violations": [],
    "frontend-layer-allowlist": [],
    "web-runtime-overrides": [],
    "web-components-dir-files": [],
    "client-runtime-nonshim-prod-files": [],
    "deep-relative-package": [],
    "lifted-v1-package-stale-files": [],
    "core-imports-feature": [],
    "feature-imports-core-internal": [],
    "android-expoview-missing-layout": [],
    "ios-swift-file-lines-over-800": [],
    "android-kotlin-file-lines-over-800": [],
    "android-prod-java-util-base64": [],
    "android-prod-reflection": [],
    "recessed-precision-web-invariants": [],
    "regex-linear-allow-comments": [],
  };
}

function configWith(overrides: Partial<Record<RatchetId, number>>): RatchetConfig {
  const ratchets = {} as Record<RatchetId, { max: number; description: string }>;
  for (const id of RATCHET_IDS) {
    ratchets[id] = {
      max: overrides[id] ?? 0,
      description: RATCHET_DESCRIPTIONS[id],
    };
  }
  return { baselineCommit: "test", ratchets };
}

describe("ratchets scope & AST analyzer", () => {
  it("scopes to GOAT 2 authored TS/JS trees and skips verbatim v1 lifts & generated files", () => {
    expect(isBudgetedFile("apps/web/src/App.tsx")).toBe(true);
    expect(isBudgetedFile("apps/web/src/surfaces.ts")).toBe(true);
    expect(isBudgetedFile("apps/desktop/src/main.ts")).toBe(true);
    expect(isBudgetedFile("packages/runtime-stamp/src/index.ts")).toBe(true);
    expect(isBudgetedFile("scripts/check-ratchets.ts")).toBe(true);

    expect(isBudgetedFile("apps/web/src/components/chat/MessagesTimeline.tsx")).toBe(false);
    // The lifted GOAT 1 package files (formerly packages/v1/<pkg>) frozen in scripts/lifted-v1-package-files.json stay
    // outside the budget; a new or split file in those packages is budgeted.
    for (const pkg of ["contracts", "shared", "client-runtime", "pen-protocol"]) {
      const listed = [...LIFTED_V1_PACKAGE_FILES].find((file) => file.startsWith(`packages/${pkg}/`));
      expect(listed).toBeDefined();
      expect(isBudgetedFile(listed ?? "")).toBe(false);
      expect(isBudgetedFile(`packages/${pkg}/src/p13NewSplitFile.ts`)).toBe(true);
    }
    expect(isBudgetedFile("packages/contracts-rs/src/generated/index.ts")).toBe(false);
    expect(isBudgetedFile("apps/mobile/src/App.tsx")).toBe(false);
    expect(isBudgetedFile("apps/web/src/env.d.ts")).toBe(false);
  });

  it("skips only the seam modules and split folders listed as adapted GOAT 1 lifts", () => {
    expect(isBudgetedFile("apps/web/src/device/stream.ts")).toBe(false);
    expect(isBudgetedFile("apps/web/src/lib/atomCommands.ts")).toBe(true);
    expect(isBudgetedFile("apps/web/src/lib/themePalettes.ts")).toBe(true);
    for (const file of MIGRATED_LIFT_SEAM_FILES) expect(isBudgetedFile(file)).toBe(false);
    expect([...LIFT_SPLIT_SEAM_FOLDERS]).toEqual(["apps/web/src/timeline/messages-timeline/"]);
    expect(isBudgetedFile("apps/web/src/timeline/messages-timeline/deriveRows.ts")).toBe(false);
    // The palette split body stays in the code budget (only the i18n gate skips it).
    expect(isBudgetedFile("apps/web/src/palette/command-palette/OpenCommandPaletteDialog.tsx")).toBe(true);
  });

  it("detects code-budget violations and respects test-file exemptions", () => {
    const prod = analyzeSource(
      "apps/web/src/sample.ts",
      [
        "export function demo(x: string | null) {",
        "  const a = x!;",
        "  const b = a as any;",
        "  const c = a as (any);",
        "  return [a, b, c];",
        "}",
      ].join("\n"),
    );
    expect(prod.map((f) => f.ratchet)).toEqual([
      "non-null-assertions",
      "casts-to-any",
      "casts-to-any",
    ]);

    // Test files allow `!` but still forbid `as any`.
    const testFindings = analyzeSource(
      "apps/web/src/sample.test.ts",
      "export const v = (null as string | null)!; export const bad = v as any;\n",
    );
    expect(testFindings.map((f) => f.ratchet)).toEqual(["casts-to-any"]);

    const longSource = `${"export const x = 1;\n".repeat(MAX_FILE_LINES + 1)}`;
    expect(analyzeSource("packages/contracts/src/big.ts", longSource).map((f) => f.ratchet)).toEqual(
      ["file-lines-over-1000"],
    );
  });

  it("detects web React/DOM ratchets and respects reasoned effect suppressions and accessible titles", () => {
    const source = [
      'import React, { useCallback, useEffect, useMemo } from "react";',
      "export function Demo() {",
      '  "use no memo";',
      "  useEffect(() => {}, []);",
      "  // ratchet-allow react-effect-hooks -- synchronizes external listener",
      "  React.useEffect(() => {}, []);",
      "  const v = useMemo(() => 1, []);",
      "  const cb = useCallback(() => v, [v]);",
      "  new ResizeObserver(() => {});",
      '  return <div title="bad" className="[&_:has(input)]:bg-red"><iframe title="embedded" /></div>;',
      "}",
    ].join("\n");

    const findings = analyzeSource("apps/web/src/Demo.tsx", source);
    expect(findings.map((f) => f.ratchet)).toEqual([
      "manual-memo-directives",
      "react-effect-hooks",
      "react-effect-hooks-justified",
      "manual-memo-hooks",
      "manual-memo-hooks",
      "raw-resize-observer",
      "native-title-tooltips",
      "unscoped-css-has",
    ]);
  });

  it("counts a native title spread onto an intrinsic tag, not a title prop on a component or an accessible-name tag", () => {
    const source = [
      "export function Demo({ title, extra }: { title?: string; extra: object }) {",
      "  return <>",
      "    <button {...(title === undefined ? {} : { title })} />",
      '    <div {...{ "aria-label": "x", title: "bad" }} />',
      '    <span {...{ role: "note", ...(title && { title }) }} />',
      '    <iframe {...{ title: "embedded" }} />',
      "    <div {...extra} />",
      '    <Card {...{ title: "heading" }} />',
      '    <div {...{ onClick: () => log({ title: "x" }), data: { title: "nested" } }} />',
      "  </>;",
      "}",
    ].join("\n");

    const findings = analyzeSource("apps/web/src/Demo.tsx", source).filter((f) => f.ratchet === "native-title-tooltips");
    expect(findings.map((f) => [f.line, f.detail])).toEqual([
      [3, "<button {...{ title }}>"],
      [4, "<div {...{ title }}>"],
      [5, "<span {...{ title }}>"],
    ]);
  });

  it("requires reasons on lint and TypeScript suppressions without false positives on strings, templates, or JSX text", () => {
    const source = [
      "// @ts-ignore",
      "const a = 1;",
      "// @ts-expect-error deliberate narrowing test",
      "const b = 2;",
      "// Explains why the disable below is needed.",
      "// eslint-disable-next-line no-console",
      "const c = 3;",
      "// eslint-disable-next-line no-console",
      "const d = 4;",
      'const literal = "// @ts-ignore";',
      "const interpolated = `prefix ${a} // @ts-ignore`;",
      "// @ts-ignore",
      "const afterTemplate = interpolated;",
      "const tplLiteral = `// @ts-ignore`;",
      "export function El() {",
      "  return <div> // @ts-ignore\n    {a} // @ts-ignore\n    {/* @ts-ignore */}\n  </div>;",
      "}",
      "export { a, b, c, d, literal, afterTemplate, tplLiteral };",
    ].join("\n");

    const findings = analyzeSource("packages/contracts/src/suppressions.tsx", source);
    expect(findings.map((f) => ({ ratchet: f.ratchet, line: f.line }))).toEqual([
      { ratchet: "suppression-without-reason", line: 1 },
      { ratchet: "suppression-without-reason", line: 8 },
      { ratchet: "suppression-without-reason", line: 12 },
      { ratchet: "suppression-without-reason", line: 18 },
    ]);
  });

  it("matches anchored vs unanchored Tailwind :has() selectors", () => {
    expect(findUnscopedHasVariants("[&_:has(input)]:opacity-100")).toEqual(["[&_:has(input)]"]);
    expect(findUnscopedHasVariants("[html:has(.dark)_&]:opacity-100")).toEqual([
      "[html:has(.dark)_&]",
    ]);
    expect(findUnscopedHasVariants("[:has(input)]:opacity-100")).toEqual([]);
    expect(findUnscopedHasVariants("[&:has(input)]:opacity-100")).toEqual([]);
    expect(findUnscopedHasVariants("[&+[data-x]:has(input)]:opacity-100")).toEqual([]);
  });

  it("evaluates pass, lowerable, and fail states against ceilings and formats current / max", () => {
    const measured = emptyMeasured();
    measured["casts-to-any"].push(
      { ratchet: "casts-to-any", file: "apps/web/src/a.ts", line: 3, detail: "cast to any" },
      { ratchet: "casts-to-any", file: "apps/web/src/b.ts", line: 4, detail: "cast to any" },
    );
    measured["raw-resize-observer"].push({
      ratchet: "raw-resize-observer",
      file: "apps/web/src/c.ts",
      line: 9,
      detail: "new ResizeObserver(...)",
    });

    const evals = evaluateRatchets(
      measured,
      configWith({
        "casts-to-any": 1,
        "raw-resize-observer": 2,
      }),
    );
    const byId = Object.fromEntries(evals.map((item) => [item.id, item]));
    expect(byId["casts-to-any"]?.status).toBe("fail");
    expect(byId["raw-resize-observer"]?.status).toBe("lowerable");
    expect(byId["file-lines-over-1000"]?.status).toBe("pass");

    const report = formatRatchetReport(evals, 42);
    expect(report).toContain("[FAIL     ] casts-to-any");
    expect(report).toContain("2 / 1");
    expect(report).toContain("[LOWERABLE] raw-resize-observer");
    expect(report).toContain("1 / 2");
    expect(report).toContain("apps/web/src/a.ts:3");
  });

  it("flags raw engine.cwd reads outside the allowlist, enforces allowlist caps, and ignores comments and cfg(test) modules", () => {
    const hostFindings = scanRawEngineCwdInText(
      "crates/goat2-host/src/mcp/new_reader.rs",
      [
        "#[cfg(test)]",
        "mod external_tests;",
        "// card.engine.cwd in a comment is ignored",
        "/* card.engine.cwd in a block comment is ignored */",
        "#[cfg(test)]",
        "mod helper_tests {",
        "    fn ok(card: &ThreadCard) -> &str { &card.engine.cwd }",
        "}",
        "#[cfg(not(test))]",
        "mod prod_only {",
        "    pub fn prod_bad(card: &ThreadCard) -> &str { &card.engine.cwd }",
        "}",
        "pub fn bad(card: &ThreadCard) -> &str {",
        "    &card.engine.cwd",
        "}",
      ].join("\n"),
    );
    expect(hostFindings).toHaveLength(2);
    expect(hostFindings.map((f) => f.line)).toEqual([11, 14]);
    expect(hostFindings[0]?.ratchet).toBe("raw-engine-cwd-reads");

    const webFindings = scanRawEngineCwdInText(
      "apps/web/src/newPanel.ts",
      [
        "// card.engine.cwd in comment",
        "export const read = (card: { engine: { cwd: string } }) => card.engine.cwd;",
      ].join("\n"),
    );
    expect(webFindings).toHaveLength(1);
    expect(webFindings[0]?.line).toBe(2);

    // Allowlisted file within cap passes; exceeding cap fails only on extra occurrences.
    const withinCap = scanRawEngineCwdInText(
      "apps/web/src/host/threadCwd.ts",
      "export const cwd = card.engine.cwd;\n",
    );
    expect(withinCap).toEqual([]);

    const overCap = scanRawEngineCwdInText(
      "apps/web/src/host/threadCwd.ts",
      ["export const a = card.engine.cwd;", "export const b = other.engine.cwd;"].join("\n"),
    );
    expect(overCap).toHaveLength(1);
    expect(overCap[0]?.line).toBe(2);
    expect(overCap[0]?.detail).toContain("exceeds allowlist cap 1");
  });
});
