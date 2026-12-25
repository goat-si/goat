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

describe("the contracts package", () => {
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
