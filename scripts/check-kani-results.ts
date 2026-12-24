#!/usr/bin/env node
// Fails unless a Kani run proved every harness of goat2-state-kernels and reached every cover line.
//
//   cargo kani -p goat2-state-kernels --output-format terse > kani.log; node scripts/check-kani-results.ts kani.log
import * as NodeFS from "node:fs";
import * as NodeURL from "node:url";
import { kaniProblems, kaniSources } from "./formal-traces/kani.ts";

const [log] = process.argv.slice(2);
if (log === undefined) {
  console.error("usage: node scripts/check-kani-results.ts <kani.log>");
  process.exit(2);
}
const proofs = NodeURL.fileURLToPath(new URL("../crates/goat2-state-kernels/src/proofs/", import.meta.url));
const files = NodeFS.readdirSync(proofs).map((file) => NodeFS.readFileSync(`${proofs}/${file}`, "utf8"));
const sources = kaniSources(files);
const problems = kaniProblems(NodeFS.readFileSync(log, "utf8"), sources);
for (const problem of problems) console.error(`kani: ${problem}`);
if (problems.length === 0) console.log(`kani: ${sources.harnesses.length} harnesses proved, ${sources.covers} cover lines reached`);
process.exitCode = problems.length === 0 ? 0 : 1;
