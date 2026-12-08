// Checks the helper's v1 wiring without installed third-party packages. The helper runs the GOAT 1 source-control
// code from the workspace packages under packages/v1 (pinned by scripts/v1-lift.py and scripts/v1-lift.d/forge_helper.txt),
// so it keeps no copy of its own; this script fails if one comes back, keeps tsconfig.v1.json's paths equal to
// src/v1Aliases.ts (--write-paths regenerates them) and checks that every alias names an existing file in packages/v1 or
// the web lift. Test-only modules and unmapped @goat/ imports in the production bundle fail the Vite build (vite.config.ts).
import { existsSync, readFileSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { v1Aliases, v1TypeScriptPaths } from "../src/v1Aliases.ts";

const helper = fileURLToPath(new URL("..", import.meta.url));
const repo = path.resolve(helper, "../..");
const errors: string[] = [];

if (existsSync(path.join(helper, "v1"))) errors.push("apps/forge-helper/v1 exists: the helper uses packages/v1 and keeps no copy");

const configPath = path.join(helper, "tsconfig.v1.json");
const config = JSON.parse(readFileSync(configPath, "utf8")) as { compilerOptions: { paths: Record<string, string[]> } };
if (process.argv.includes("--write-paths")) {
  config.compilerOptions.paths = v1TypeScriptPaths();
  writeFileSync(configPath, `${JSON.stringify(config, null, 2)}\n`);
}
if (JSON.stringify(config.compilerOptions.paths) !== JSON.stringify(v1TypeScriptPaths())) {
  errors.push("tsconfig.v1.json paths differ from src/v1Aliases.ts (run: node scripts/check-v1.ts --write-paths)");
}

const roots = [path.join(repo, "packages/v1"), path.join(repo, "apps/web/src/v1")].map((root) => `${root}${path.sep}`);
for (const [name, target] of Object.entries(v1Aliases)) {
  const file = path.resolve(helper, target);
  if (!name.startsWith("@goat/") || name.includes("*")) errors.push(`Invalid alias name: ${name}`);
  else if (!roots.some((root) => file.startsWith(root))) errors.push(`Alias outside packages/v1 and apps/web/src/v1: ${name} -> ${target}`);
  else if (!existsSync(file) || !statSync(file).isFile()) errors.push(`Missing alias target: ${name} -> ${target}`);
}

if (errors.length) {
  for (const error of errors) console.error(`check-v1: ${error}`);
  console.error(`check-v1: ${errors.length} error(s)`);
  process.exitCode = 1;
} else {
  console.log(`check-v1: OK; ${Object.keys(v1Aliases).length} aliases into packages/v1 and apps/web/src/v1, no helper copy`);
}
