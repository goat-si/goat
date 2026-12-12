// Every deferred surface whose chunk error goes to the route boundary owns that reload guard by name (deferredSurface.ts
// `reloadGuard`, P14-5 Gap 1). Two surfaces with one name would let one rendering clear the other's guard, so each name is a
// string literal used once in the app's sources.
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";
import { expect, it } from "vitest";

const srcDir = path.dirname(fileURLToPath(import.meta.url));

it("every reloadGuard in apps/web/src is a string literal, used by one surface", () => {
  const places = new Map<string, string[]>();
  const problems: string[] = [];
  const files = readdirSync(srcDir, { recursive: true, encoding: "utf8" }).filter((file) => /\.tsx?$/.test(file) && !/\.test\.tsx?$/.test(file));
  for (const file of files) {
    const text = readFileSync(path.join(srcDir, file), "utf8");
    if (!text.includes("reloadGuard")) continue;
    const source = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, file.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS);
    const visit = (node: ts.Node): void => {
      const where = () => `${file}:${source.getLineAndCharacterOfPosition(node.getStart(source)).line + 1}`;
      if (ts.isShorthandPropertyAssignment(node) && node.name.text === "reloadGuard") problems.push(`${where()}: not a string literal`);
      if (ts.isPropertyAssignment(node) && ts.isIdentifier(node.name) && node.name.text === "reloadGuard") {
        if (ts.isStringLiteral(node.initializer)) places.set(node.initializer.text, [...(places.get(node.initializer.text) ?? []), where()]);
        else problems.push(`${where()}: not a string literal`);
      }
      ts.forEachChild(node, visit);
    };
    visit(source);
  }
  for (const [name, where] of places) if (where.length > 1) problems.push(`${name} is used by ${where.join(", ")}`);
  expect(problems).toEqual([]);
  // The workspace routes, the Fleet, Inbox and Settings sections, the stage rail and the orchestration board (14 today).
  expect(places.size).toBeGreaterThanOrEqual(14);
});
