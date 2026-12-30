import { describe, expect, it } from "vitest";
import { checkBlockedEvaluateExpression } from "../src/index.ts";
import patterns from "./evaluateGuardPatterns.json" with { type: "json" };
import sinks from "./evaluateGuardSinks.json" with { type: "json" };

// The Rust guard runs the same files (crates/goat2-host-screen/src/screen/tabs/cookie_guard/sinks_tests.rs).
const cases = { blocked: [...sinks.blocked, ...patterns.blocked], allowed: [...sinks.allowed, ...patterns.allowed] };
describe("evaluate guard: enumeration, untracked hosts, destructuring, containers, workers and script text", () => {
  it("refuses every indirect way to a guarded value or to unchecked code", () => {
    expect(cases.blocked.filter((expr) => !checkBlockedEvaluateExpression(expr).blocked)).toEqual([]);
  });

  it("keeps ordinary reflection, elements, HTML and methods named eval allowed", () => {
    expect(cases.allowed.filter((expr) => checkBlockedEvaluateExpression(expr).blocked)).toEqual([]);
  });

  it("says which rule refused, so the expression can be changed", () => {
    const reason = (expr: string) => (checkBlockedEvaluateExpression(expr) as { reason?: string }).reason ?? "";
    expect(reason("document.createElement(tag)")).toContain("computed tag name");
    expect(reason("document.cookie")).toContain("cookies");
  });

  it("stays linear on repeated and nested sinks", () => {
    const shapes = [
      "Object.entries(".repeat(4_000) + "x" + ")".repeat(4_000),
      "Object.create(".repeat(4_000) + "x" + ")".repeat(4_000),
      "{...".repeat(8_000) + "x" + "}".repeat(8_000),
      "({" + "eval(){},".repeat(6_000) + "})",
      "({" + "a(){},eval(){},".repeat(12_000) + "})",
      "Object.values(" + "a||".repeat(12_000) + "b)",
      "x='<" + "on".repeat(30_000) + "'",
      "x='<" + " on".repeat(20_000) + "'",
      "a.innerHTML='';".repeat(4_000),
      "a.eval('b');".repeat(4_000),
      "({[k]:".repeat(8_000) + "x",
      "const a=document;".repeat(8_000) + "(({[k]:s})=>s)(1)",
      "[{[k]:s}]=".repeat(6_000) + "x",
    ];
    for (const expr of shapes) {
      const started = performance.now();
      checkBlockedEvaluateExpression(expr);
      const took = performance.now() - started;
      expect(took, expr.slice(0, 40) + ": " + Math.round(took) + "ms").toBeLessThan(3000);
    }
  }, 60_000);
});
