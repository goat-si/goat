import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import ts from "typescript";

const root = process.cwd();
const props = new Set(["label", "message", "detail", "title", "body", "buttons", "checkboxLabel"]);
function scan(dir: string): string[] {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const file = path.join(dir, entry.name);
    if (entry.isDirectory()) return scan(file);
    if (!/\.(?:ts|cts|tsx)$/.test(file) || /\.test\./.test(file) || file.endsWith("desktopText.ts")) return [];
    const source = fs.readFileSync(file, "utf8");
    const sf = ts.createSourceFile(file, source, ts.ScriptTarget.Latest, true);
    const hits: string[] = [];
    const visit = (n: ts.Node) => {
      if (ts.isPropertyAssignment(n) && props.has(n.name.getText(sf)) && (ts.isStringLiteral(n.initializer) || ts.isNoSubstitutionTemplateLiteral(n.initializer)) && /[A-Za-z]{2}/.test(n.initializer.text)) {
        const line = sf.getLineAndCharacterOfPosition(n.getStart(sf)).line + 1;
        hits.push(`${path.relative(root, file)}:${line} ${n.name.getText(sf)} ${n.initializer.text}`);
      }
      ts.forEachChild(n, visit);
    };
    visit(sf);
    return hits;
  });
}
test("desktop user-facing properties come from the catalog", () => {
  const found = scan(path.join(root, "apps/desktop/src"));
  assert.deepEqual(found, [], found.join("\n"));
});
