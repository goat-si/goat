// The fold.rs oracle's command line (driven by oracle/run.sh, run with node; not part of the package build):
//   emit <count>    seeded traces for fold_oracle.rs, one JSON object per line
//   digest <commit> fold_oracle.rs output on stdin -> foldOracleDigests.json on stdout
import type { Fold } from "@goat2/contracts-rs";
import { ORACLE_STEPS, oracleLines, traceDigest, type OracleDigests } from "../src/testing/foldOracle.ts";

async function readStdin(): Promise<string> {
  const chunks: Buffer[] = [];
  for await (const chunk of process.stdin) chunks.push(chunk as Buffer);
  return Buffer.concat(chunks).toString("utf8");
}

async function main(argv: ReadonlyArray<string>): Promise<void> {
  const [mode, arg] = argv;
  if (mode === "emit") {
    const count = Number(arg ?? "5000");
    for (let seed = 1; seed <= count; seed++) {
      process.stdout.write(JSON.stringify({ seed, lines: oracleLines(seed) }) + "\n");
    }
    return;
  }
  if (mode === "digest") {
    const digests: string[] = [];
    for (const row of (await readStdin()).split("\n")) {
      if (row.trim() === "") continue;
      const result = JSON.parse(row) as { seed: number; folds?: Fold[]; error?: string };
      if (result.error !== undefined || result.folds === undefined) {
        throw new Error(`fold.rs could not replay seed ${result.seed}: ${result.error ?? "no folds"}`);
      }
      if (result.seed !== digests.length + 1) throw new Error(`seed ${result.seed} out of order`);
      digests.push(traceDigest(result.folds));
    }
    const out: OracleDigests = { foldRsCommit: arg ?? "", steps: ORACLE_STEPS, digests };
    process.stdout.write(JSON.stringify(out, null, 0) + "\n");
    return;
  }
  throw new Error("usage: cli.ts emit <count> | digest <commit>");
}

await main(process.argv.slice(2));
