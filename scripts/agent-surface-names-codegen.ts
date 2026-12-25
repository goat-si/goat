#!/usr/bin/env node
// Writes packages/contracts/src/agentSurface/names.gen.ts, the names clients resolve goat_call paths with
// (agentSurface/names.ts), from the full registry. names.test.ts fails when the file is stale.
//
//   node scripts/agent-surface-names-codegen.ts          check
//   node scripts/agent-surface-names-codegen.ts --write  write
import * as NodeFS from "node:fs";
import { fileURLToPath } from "node:url";

import { renderAgentSurfaceNames } from "../packages/contracts/src/agentSurface/namesCodegen.ts";

const target = fileURLToPath(new URL("../packages/contracts/src/agentSurface/names.gen.ts", import.meta.url));
const expected = renderAgentSurfaceNames();
const current = NodeFS.existsSync(target) ? NodeFS.readFileSync(target, "utf8") : "";
if (process.argv.includes("--write")) {
  if (current !== expected) NodeFS.writeFileSync(target, expected);
} else if (current !== expected) {
  console.error("packages/contracts/src/agentSurface/names.gen.ts is stale: node scripts/agent-surface-names-codegen.ts --write");
  process.exitCode = 1;
}
