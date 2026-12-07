#!/usr/bin/env node
// P5-16: generate the MCP catalog's derived allowlists and check the hand-kept lists (scripts/lib/mcp-catalog-codegen.ts).
//
//   node scripts/mcp-catalog-codegen.ts            check: exit 1 on any drift or invalid catalog input (CI, check:ratchets)
//   node scripts/mcp-catalog-codegen.ts --check    the same
//   node scripts/mcp-catalog-codegen.ts --write    rewrite the generated regions; refuses while any input is invalid
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";

import { CATALOG_DIR, inputPaths, runCodegen } from "./lib/mcp-catalog-codegen.ts";

const repoRoot = NodePath.resolve(NodePath.dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const unknown = args.filter((a) => a !== "--check" && a !== "--write");
if (unknown.length > 0 || (args.includes("--check") && args.includes("--write"))) {
  console.error("usage: node scripts/mcp-catalog-codegen.ts [--check | --write]");
  process.exit(2);
}
const mode = args.includes("--write") ? "write" : "check";

const tree = new Map<string, string>();
for (const rel of inputPaths(NodeFS.readdirSync(NodePath.join(repoRoot, CATALOG_DIR)).sort())) {
  const abs = NodePath.join(repoRoot, rel);
  if (NodeFS.existsSync(abs)) tree.set(rel, NodeFS.readFileSync(abs, "utf8"));
}

const result = runCodegen(tree, mode);
for (const [rel, text] of result.writes) {
  NodeFS.writeFileSync(NodePath.join(repoRoot, rel), text);
  console.log("mcp-catalog-codegen: rewrote " + rel);
}
if (result.problems.length > 0) {
  console.error("mcp-catalog-codegen: " + result.problems.length + " problem(s):");
  for (const p of result.problems) console.error("  - " + p);
  process.exit(1);
}
const state = result.writes.size > 0 ? "regenerated, now in sync" : "in sync";
console.log("mcp-catalog-codegen: " + state + " (catalog, generated allowlists, SOURCES, MCP_CATALOG_GROUPS)");
