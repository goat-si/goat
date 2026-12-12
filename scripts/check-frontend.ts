#!/usr/bin/env node
// pnpm check:frontend: the frontend lattice layer check (scripts/check-frontend-layers.py) run with the Python
// scripts/check-layers.py uses, so stock Windows installs work too. Arguments pass through, e.g.
//   pnpm check:frontend                         full scan
//   pnpm check:frontend --changed origin/goat2  also fail when the allowlist, layer config or exemption lists grew
//   pnpm check:frontend --prune                 drop allowlist entries a fix made stale
import * as NodeChildProcess from "node:child_process";
import { fileURLToPath } from "node:url";
import { layersPython } from "./lib/layers-python.ts";

const checker = fileURLToPath(new URL("./check-frontend-layers.py", import.meta.url));
const run = NodeChildProcess.spawnSync(layersPython(), [checker, ...process.argv.slice(2)], { stdio: "inherit" });
if (run.error) console.error(`check:frontend: could not run Python for scripts/check-frontend-layers.py: ${run.error.message}`);
process.exit(run.status ?? 1);
