import { describe, expect, it } from "vitest";
import { checkBlockedEvaluateExpression } from "../src/index.ts";
import cases from "./evaluateGuardSinks.json" with { type: "json" };

// The Rust guard runs the same file (crates/goat2-host-screen/src/screen/tabs/cookie_guard/sinks_tests.rs).
describe("evaluate guard: enumeration, untracked hosts, script text and methods named eval", () => {
  it("refuses every indirect way to a guarded value or to unchecked code", () => {
    expect(cases.blocked.filter((expr) => !checkBlockedEvaluateExpression(expr).blocked)).toEqual([]);
  });

  it("keeps ordinary reflection, elements, HTML and methods named eval allowed", () => {
    expect(cases.allowed.filter((expr) => checkBlockedEvaluateExpression(expr).blocked)).toEqual([]);
  });

  it("stays linear on repeated and nested sinks", () => {
    const shapes = [
      "Object.entries(".repeat(4_000) + "x" + ")".repeat(4_000),
      "Object.create(".repeat(4_000) + "x" + ")".repeat(4_000),
      "{...".repeat(8_000) + "x" + "}".repeat(8_000),
      "({" + "eval(){},".repeat(6_000) + "})",
      "x='<" + "on".repeat(30_000) + "'",
      "x='<" + " on".repeat(20_000) + "'",
      "a.innerHTML='';".repeat(4_000),
      "a.eval('b');".repeat(4_000),
    ];
    for (const expr of shapes) {
      const started = performance.now();
      checkBlockedEvaluateExpression(expr);
      const took = performance.now() - started;
      expect(took, expr.slice(0, 40) + ": " + Math.round(took) + "ms").toBeLessThan(3000);
    }
  }, 60_000);
});
