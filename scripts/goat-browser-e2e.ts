#!/usr/bin/env node
// GOAT browser E2E runner (2026-12-09): runs the light/dark x desktop/mobile matrix (apps/web/e2e/matrix/matrix.ts) with
// Playwright against the vite fake host (#4794 demo presets) or, with --base-url, a live isolated scratch host, and
// writes one machine-readable verdict.json plus a screenshot per cell into a fixed evidence folder, ready for
// scripts/pr-evidence-upload.sh. --goat-cell prints the same matrix as a goat_screen_run cell for GOAT's own browser.
//
//   node scripts/goat-browser-e2e.ts                         fake host, every demo scene
//   node scripts/goat-browser-e2e.ts --scene demo-fleet-rows
//   node scripts/goat-browser-e2e.ts --base-url http://127.0.0.1:4310/   a live scratch host (never a live ~/.goat2 host)
//   node scripts/goat-browser-e2e.ts --goat-cell --base-url URL [--scene ID]   print the goat_screen_run cell (demo
//                                                            scenes by default; --scene picks any, live-home included)
//   node scripts/goat-browser-e2e.ts --list                  list scenes
//   --out DIR  evidence folder (default ~/.cache/goat2/scratch/goat-browser-e2e/latest, emptied at the start of a run)
import { spawnSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { goatCell, MATRIX_SCENES, matrixCells, matrixVerdict, type CellResult } from "../apps/web/e2e/matrix/matrix.ts";

export interface RunnerOptions {
  readonly baseUrl?: string;
  readonly scenes: ReadonlyArray<string>;
  readonly out: string;
  readonly goatCell: boolean;
  readonly list: boolean;
}

export function parseArgs(argv: ReadonlyArray<string>, home: string = os.homedir()): RunnerOptions {
  let baseUrl: string | undefined;
  const scenes: string[] = [];
  let out = path.join(home, ".cache", "goat2", "scratch", "goat-browser-e2e", "latest");
  let printCell = false;
  let list = false;
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i] as string;
    const value = () => {
      const next = argv[++i];
      if (next === undefined || next.startsWith("--")) throw new Error(arg + " needs a value");
      return next;
    };
    if (arg === "--base-url") baseUrl = value();
    else if (arg === "--scene") scenes.push(...value().split(",").map((s) => s.trim()).filter(Boolean));
    else if (arg === "--out") out = path.resolve(value());
    else if (arg === "--goat-cell") printCell = true;
    else if (arg === "--list") list = true;
    else throw new Error("unknown argument " + arg + " (see the header of scripts/goat-browser-e2e.ts)");
  }
  if (baseUrl !== undefined) {
    const parsed = new URL(baseUrl);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") throw new Error("--base-url must be http(s)");
  }
  return { ...(baseUrl !== undefined ? { baseUrl } : {}), scenes, out, goatCell: printCell, list };
}

/** The child environment: no host identity of the GOAT app this may run inside (AGENTS.md "Scrub before you spawn"). */
export function runnerEnv(parent: NodeJS.ProcessEnv, extra: Record<string, string>): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = {};
  for (const [key, value] of Object.entries(parent)) {
    if (/^(GOAT2_|GOAT_|T3CODE_|T3_ACP_MCP_)/.test(key) && key !== "GOAT2_WEB_PORT" && key !== "GOAT2_PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH") continue;
    if (key === "ELECTRON_RUN_AS_NODE") continue;
    env[key] = value;
  }
  return { ...env, ...extra };
}

export function readCellResults(dir: string): CellResult[] {
  const cells = path.join(dir, "cells");
  if (!fs.existsSync(cells)) return [];
  return fs
    .readdirSync(cells)
    .filter((name) => name.endsWith(".json"))
    .map((name) => JSON.parse(fs.readFileSync(path.join(cells, name), "utf8")) as CellResult);
}

function main(): number {
  const options = parseArgs(process.argv.slice(2));
  if (options.list) {
    for (const scene of MATRIX_SCENES) console.log(scene.id.padEnd(18) + (scene.fakeOnly ? "fake  " : "live  ") + scene.description);
    return 0;
  }
  const live = options.baseUrl !== undefined;
  const cells = matrixCells({ live, scenes: options.scenes });
  if (options.goatCell) {
    if (options.baseUrl === undefined) throw new Error("--goat-cell needs --base-url (the address GOAT's browser opens: the vite dev server for demo scenes, a scratch host for live-home)");
    // Named scenes of either kind; by default the demo scenes (the usual target is a vite dev server).
    process.stdout.write(goatCell(matrixCells({ live: options.scenes.length > 0 ? "any" : false, scenes: options.scenes }), options.baseUrl));
    return 0;
  }
  if (cells.length === 0) throw new Error("no matrix cells for these options");
  fs.rmSync(options.out, { recursive: true, force: true });
  fs.mkdirSync(options.out, { recursive: true });
  const webDir = path.join(import.meta.dirname, "..", "apps", "web");
  const run = spawnSync("pnpm", ["exec", "playwright", "test", "e2e/goat-browser-matrix.spec.ts", "--reporter=line"], {
    cwd: webDir,
    stdio: "inherit",
    env: runnerEnv(process.env, {
      GOAT2_E2E_EVIDENCE_DIR: options.out,
      GOAT2_E2E_SCENES: options.scenes.join(","),
      ...(options.baseUrl !== undefined ? { GOAT2_E2E_BASE_URL: options.baseUrl } : {}),
    }),
  });
  const verdict = matrixVerdict({
    mode: live ? "live" : "fake",
    baseUrl: options.baseUrl ?? "http://localhost/",
    expected: cells.map((cell) => cell.id),
    results: readCellResults(options.out),
    finishedAt: new Date().toISOString(),
  });
  const verdictPath = path.join(options.out, "verdict.json");
  fs.writeFileSync(verdictPath, JSON.stringify(verdict, null, 2) + "\n");
  console.log("goat-browser-e2e: " + (verdict.pass ? "PASS" : "FAIL") + " " + verdict.passed + "/" + verdict.total + " cells, verdict " + verdictPath);
  for (const cell of verdict.cells.filter((c) => !c.pass)) console.log("  FAIL " + cell.id + ": " + cell.problems.join("; "));
  for (const id of verdict.missing) console.log("  MISSING " + id + " (no result written)");
  console.log("Evidence: scripts/pr-evidence-upload.sh <pr-number> " + path.join(options.out, "<cell>.png"));
  return verdict.pass && run.status === 0 ? 0 : 1;
}

if (import.meta.main) {
  try {
    process.exitCode = main();
  } catch (error) {
    console.error("goat-browser-e2e: " + (error instanceof Error ? error.message : String(error)));
    process.exitCode = 2;
  }
}
