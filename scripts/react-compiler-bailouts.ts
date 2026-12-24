#!/usr/bin/env node
// React Compiler bailout audit (scripts/lib/react-compiler-bailouts.ts): runs the compiler apps/web ships with and prints
// every component or hook it leaves uncompiled, as file:line function (reasons).
//
//   node scripts/react-compiler-bailouts.ts                     every apps/web/src production file
//   node scripts/react-compiler-bailouts.ts <file>...           only these files ("CLEAN" when none bails)
//   node scripts/react-compiler-bailouts.ts --json              machine-readable output
// pnpm check:ratchets enforces the react-compiler-bailouts ceiling and the scripts/react-compiler-bailouts.json allowlist.
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import { listAppFiles, measureAppBailouts, formatBailout } from "./lib/react-compiler-bailouts.ts";

const repoRoot = NodePath.resolve(fileURLToPath(new URL(".", import.meta.url)), "..");
const args = process.argv.slice(2);
const json = args.includes("--json");
const named = args.filter((arg) => !arg.startsWith("--"));
const files = named.length > 0 ? named.map((file) => NodePath.relative(repoRoot, NodePath.resolve(file))) : listAppFiles(repoRoot, "apps/web/src");
const started = Date.now();
const bailouts = measureAppBailouts(repoRoot, files);
if (json) {
  console.log(JSON.stringify(bailouts, null, 2));
} else {
  for (const bailout of bailouts) console.log(bailout.file + ":" + bailout.line + " " + formatBailout(bailout));
  if (named.length > 0 && bailouts.length === 0) console.log("CLEAN");
  console.error(bailouts.length + " bailout(s) in " + files.length + " file(s), " + (Date.now() - started) + " ms");
}
