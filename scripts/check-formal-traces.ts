#!/usr/bin/env node
// Checks NDJSON traces of the state kernels against a second implementation of their rules (formal/README.md).
//
//   node scripts/check-formal-traces.ts formal/traces/positive/*.ndjson
//
// Exit 0: every trace follows the rules. Exit 1: a step breaks one, printed as <file>:<line>: <invariant>: <detail>.
// Exit 2: a file is missing, empty or not a trace.
import * as NodeFS from "node:fs";
import { checkTrace, parseTrace } from "./formal-traces/check.ts";

const files = process.argv.slice(2);
if (files.length === 0) {
  console.error("usage: node scripts/check-formal-traces.ts <trace.ndjson>...");
  process.exit(2);
}
let broken = false;
for (const file of files) {
  try {
    const events = parseTrace(NodeFS.readFileSync(file, "utf8"));
    const violation = checkTrace(events);
    if (violation === undefined) {
      console.log(`${file}: ${events.length} lines ok`);
    } else {
      console.error(`${file}:${violation.line}: ${violation.invariant}: ${violation.detail}`);
      broken = true;
    }
  } catch (error) {
    console.error(`${file}: ${error instanceof Error ? error.message : String(error)}`);
    process.exit(2);
  }
}
process.exitCode = broken ? 1 : 0;
