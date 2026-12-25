// The build marks the contracts package's top-level initializers as pure (vite-plugin-pure-contracts.ts), so a schema
// nothing reads is left out of the bundle. That is safe only while making one changes nothing else.
import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { parseAst } from "vite";
import { describe, expect, it } from "vitest";
import { markPureInitializers } from "../../vite-plugin-pure-contracts.ts";

const mark = (code: string) => markPureInitializers(code, parseAst(code));
const CONTRACTS = fileURLToPath(new URL("../../../../packages/contracts/src/", import.meta.url));

describe("markPureInitializers", () => {
  it("wraps a calling initializer on its own lines", () => {
    expect(mark("export const A = Schema.Struct({\n  b: 1,\n});\nconst B = [f()], c = 2;")).toBe(
      "export const A = /* @__PURE__ */ (() => (Schema.Struct({\n  b: 1,\n})))();\nconst B = /* @__PURE__ */ (() => ([f()]))(), c = 2;",
    );
  });

  it("leaves everything else as written", () => {
    const code = "let a = f();\nconst b = 1, g = () => f(), { d } = f();\nfor (const x of y) m.set(x, f(x));\nfunction h() { const k = f(); }\nclass C extends f() {}";
    expect(mark(code)).toBe(code);
  });
});

/** What an initializer does to something else when it runs: an assignment, or a change to an object it is given. */
function changes(value: unknown): string[] {
  if (Array.isArray(value)) return value.flatMap(changes);
  if (typeof value !== "object" || value === null) return [];
  const node = value as { readonly type?: string; readonly callee?: { readonly object?: { readonly name?: string }; readonly property?: { readonly name?: string } }; readonly arguments?: ReadonlyArray<{ readonly type: string }> };
  if (node.type === "ArrowFunctionExpression" || node.type === "FunctionExpression") return [];
  const found = Object.values(node).flatMap(changes);
  if (node.type === "AssignmentExpression" || node.type === "UpdateExpression") found.push(node.type);
  const method = node.callee?.property?.name ?? "";
  const given = node.arguments?.[0]?.type === "Identifier";
  if (node.type === "CallExpression" && node.callee?.object?.name === "Object" && /^(?:assign|define)/.test(method) && given) found.push("Object." + method);
  if (node.type === "CallExpression" && /^(?:set|push|unshift|splice)$/.test(method)) found.push(method);
  return found;
}

describe("the contracts package", () => {
  it("has no initializer that changes something else, but one that extends the private codec beside it", () => {
    const found: string[] = [];
    for (const file of readdirSync(CONTRACTS, { recursive: true, encoding: "utf8" })) {
      if (!file.endsWith(".ts") || file.endsWith(".test.ts")) continue;
      for (const node of parseAst(readFileSync(CONTRACTS + file, "utf8"), { lang: "ts" }).body) {
        const declaration = node.type === "ExportNamedDeclaration" ? node.declaration : node;
        if (declaration?.type === "VariableDeclaration") found.push(...changes(declaration).map((change) => file + ": " + change));
      }
    }
    // ServerSettingsPatchCodec is read nowhere but in that call, so the two are kept or dropped together.
    expect(found).toEqual(["settings.ts: Object.assign"]);
  });

  it("has no top-level statement but the loops that fill its agent surface maps", () => {
    const statements: string[] = [];
    for (const file of readdirSync(CONTRACTS, { recursive: true, encoding: "utf8" })) {
      if (!file.endsWith(".ts") || file.endsWith(".test.ts")) continue;
      const source = readFileSync(CONTRACTS + file, "utf8");
      for (const node of parseAst(source, { lang: "ts" }).body) {
        const declaration = node.type === "ExportNamedDeclaration" ? node.declaration : node;
        if (declaration === null || /^(?:Import|Export|TS|Class|Function)/.test(declaration.type)) continue;
        if (declaration.type === "VariableDeclaration" && declaration.kind === "const") continue;
        statements.push(`${file}: ${declaration.type}`);
      }
    }
    expect(statements.sort()).toEqual([
      "agentSurface/names.ts: ForOfStatement", "agentSurface/names.ts: ForOfStatement",
      "agentSurface/resolve.ts: ForOfStatement", "agentSurface/resolve.ts: ForOfStatement",
    ]);
  });
});
