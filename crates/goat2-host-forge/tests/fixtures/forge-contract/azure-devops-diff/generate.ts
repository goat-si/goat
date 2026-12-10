// Differential corpus for the native Azure DevOps diff renderer: runs the real v1
// azureDevOpsFilePatch (jsdiff 8.0.3) over generated file pairs and writes inputs and outputs.
// Run from a checkout with node_modules installed:
//   node crates/goat2-host-forge/tests/fixtures/forge-contract/azure-devops-diff/generate.ts <repo-root>
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const root = process.argv[2] ?? process.cwd();
const { azureDevOpsFilePatch } = await import(pathToFileURL(join(root, "packages/v1/source-control-azure-devops/src/server/azureDevOpsDiff.ts")).href);

let seed = 20261211;
const random = () => { seed = (seed * 1103515245 + 12345) % 2147483648; return seed / 2147483648; };
const pick = <T,>(items: readonly T[]): T => items[Math.floor(random() * items.length)] as T;
const words = ["alpha", "beta", "gamma", "delta", "", "  indented", "x", "}", "{", "return 1;", "é ü", "tab\there"];
const text = (lines: number, ending: string): string => {
  const out: string[] = [];
  for (let i = 0; i < lines; i++) out.push(pick(words));
  const body = out.join(ending);
  return random() < 0.8 && lines > 0 ? body + ending : body;
};
const mutate = (source: string): string => {
  const lines = source.split("\n");
  const edits = 1 + Math.floor(random() * 6);
  for (let i = 0; i < edits; i++) {
    const at = Math.floor(random() * (lines.length + 1));
    const roll = random();
    if (roll < 0.33) lines.splice(at, 1);
    else if (roll < 0.66) lines.splice(at, 0, pick(words));
    else lines[at] = pick(words);
  }
  return lines.join("\n");
};
const kinds = ["change", "change", "change", "new", "deleted", "rename-pure", "rename-changed"] as const;
const cases: unknown[] = [];
for (let i = 0; i < 400; i++) {
  const kind = pick(kinds);
  const ending = random() < 0.1 ? "\r\n" : "\n";
  const size = Math.floor(random() * (i % 10 === 0 ? 120 : 25));
  let oldContents = kind === "new" ? "" : text(size, ending);
  let newContents = kind === "deleted" ? "" : kind === "new" ? text(size + 1, ending) : mutate(oldContents);
  if (i % 37 === 0) newContents = oldContents;
  if (i % 53 === 0) { oldContents = "a\n".repeat(3000); newContents = "b\n".repeat(3000); }
  const path = i % 41 === 0 ? "dir/new\tname.txt" : "dir/file.txt";
  const change = { path, oldPath: kind.startsWith("rename") ? "dir/old name.txt" : path, changeKind: kind, objectId: null, originalObjectId: null };
  const texts = { oldContents, newContents, binary: i % 61 === 0 };
  const patch = azureDevOpsFilePatch({ change, texts });
  cases.push({ change, texts, patch });
}
writeFileSync(join(import.meta.dirname, "file-patch-corpus.json"), JSON.stringify(cases, null, 1) + "\n");
console.log(`wrote ${cases.length} cases`);

