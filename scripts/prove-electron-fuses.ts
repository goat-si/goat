#!/usr/bin/env node
// Runtime proof of GOAT 2's Electron fuse policy on a real Electron binary (macOS). The unit tests in
// scripts/verify-electron-fuses.test.ts check the fuse wire and the ASAR integrity metadata; this script checks what
// the binary actually does with them: it builds small throwaway apps from one Electron.app, flips the fuses with the
// same config the Dev/Nightly/Stable build uses (apps/desktop/scripts/electron-fuses-config.ts), ad-hoc signs them and
// runs them.
//
// Cases (each one a fresh copy of Electron.app):
//   release-app            release policy (all 7 fuses as shipped, RunAsNode off), intact app.asar: the app starts.
//   release-helper         release policy, ELECTRON_RUN_AS_NODE=1 <exe> helper.js: the binary ignores the variable and
//                          starts the app instead, so nothing can borrow the signed app as a Node runtime. Bundled
//                          helpers start on the Node the app ships (Forge Track A; verifyHelperRuntimes).
//   release-audit          the post-sign fuse audit (scripts/release/audit-electron-fuses.ts) reads 7/7 from the release
//                          copy's Electron Framework, and codesign --verify --strict accepts the (ad-hoc) signature over
//                          those bytes: the fuses were flipped before signing, as the release build does.
//   tampered-header        release policy, app.asar replaced after Info.plist was stamped: refused at start.
//   tampered-payload       release policy, file bytes in app.asar changed under an intact header: refused on read.
//   loose-app-folder       release policy, Resources/app folder and no app.asar: the folder is not loaded.
//   node-options           release policy, NODE_OPTIONS=--require <file>: the file is not loaded.
//   inspect-flag           release policy, --inspect=0: no inspector opens.
//   control-run-as-node    every other fuse as released but RunAsNode on (the pre-Forge policy): the same helper launch
//                          runs as Node, so release-helper passes because of the fuse.
//   control-*              the same attacks on a copy whose fuses were never flipped succeed (injected code runs, the
//                          inspector opens, a swapped app.asar runs), so the cases above fail without the fuses; the
//                          audit refuses that copy (control-audit).
//
// Usage: node scripts/prove-electron-fuses.ts --electron-app <Electron.app> --work <scratch dir> [--json]
// The work folder is deleted and recreated. Exit 0 when every case behaves as expected, 1 otherwise.
import { execFileSync, spawnSync } from "node:child_process";
import { closeSync, cpSync, existsSync, mkdirSync, openSync, readFileSync, renameSync, rmSync, writeFileSync, writeSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { applyElectronFuses } from "../apps/desktop/scripts/set-electron-fuses.ts";
import { packDirectoryToAsar, readAsarHeader, stampAsarIntegrityPlist } from "../apps/desktop/scripts/pack-app-asar.ts";
import { auditElectronFuses, type FuseAuditReport } from "./release/audit-electron-fuses.ts";

export const APP_MARK = "GOAT2_PROOF_APP_MODE";
export const NODE_MARK = "GOAT2_PROOF_NODE_MODE";
export const TAMPER_MARK = "GOAT2_PROOF_TAMPERED";
export const INJECT_MARK = "GOAT2_PROOF_INJECTED";

export interface ProofRun {
  readonly status: number | null;
  readonly signal: string | null;
  readonly stdout: string;
  readonly stderr: string;
  readonly timedOut: boolean;
  /** The binary could not be started at all (never counts as a refusal). */
  readonly spawnError?: string;
}

export interface ProofCase {
  readonly name: string;
  readonly expectation: string;
  readonly ok: boolean;
  readonly observed: string;
}

type Expect = (run: ProofRun) => { readonly ok: boolean; readonly observed: string };

const mainSource = (mark: string): string =>
  'const { app } = require("electron");\n' +
  "process.stdout.write(" + JSON.stringify(mark + "\n") + ", () => app.exit(0));\n";

function describeRun(run: ProofRun): string {
  if (run.spawnError !== undefined) return "spawn failed: " + run.spawnError;
  const marks = [APP_MARK, NODE_MARK, TAMPER_MARK, INJECT_MARK].filter((m) => run.stdout.includes(m));
  const exit = run.timedOut ? "timed out" : run.signal !== null ? "signal " + run.signal : "exit " + String(run.status);
  const inspector = /Debugger listening/u.test(run.stderr) ? ", inspector opened" : "";
  return exit + ", markers [" + marks.join(", ") + "]" + inspector;
}

/** Pure classification of one run, exported for tests. */
export const EXPECTATIONS = {
  appStarts: {
    text: "app.asar main runs (" + APP_MARK + "), exit 0",
    check: ((r) => ({ ok: !r.timedOut && r.status === 0 && r.stdout.includes(APP_MARK), observed: describeRun(r) })) as Expect,
  },
  nodeMode: {
    text: "runs as Node (" + NODE_MARK + "), never the app",
    check: ((r) => ({
      ok: !r.timedOut && r.status === 0 && r.stdout.includes(NODE_MARK) && !r.stdout.includes(APP_MARK),
      observed: describeRun(r),
    })) as Expect,
  },
  notNodeMode: {
    text: "ELECTRON_RUN_AS_NODE ignored: no " + NODE_MARK + ", the app starts instead",
    check: ((r) => ({
      ok: !r.timedOut && !r.stdout.includes(NODE_MARK) && r.stdout.includes(APP_MARK),
      observed: describeRun(r),
    })) as Expect,
  },
  refused: {
    text: "refused: the binary started, no app code ran (" + TAMPER_MARK + " absent), non-zero exit or signal",
    check: ((r) => ({
      ok:
        r.spawnError === undefined &&
        !r.timedOut &&
        !r.stdout.includes(TAMPER_MARK) &&
        !r.stdout.includes(APP_MARK) &&
        ((r.status !== null && r.status !== 0) || r.signal !== null),
      observed: describeRun(r),
    })) as Expect,
  },
  notInjected: {
    text: "app runs, injected code does not (" + INJECT_MARK + " absent), no inspector",
    check: ((r) => ({
      ok: !r.timedOut && r.stdout.includes(APP_MARK) && !r.stdout.includes(INJECT_MARK) && !/Debugger listening/u.test(r.stderr),
      observed: describeRun(r),
    })) as Expect,
  },
  injected: {
    text: "control: injected code runs (" + INJECT_MARK + ")",
    check: ((r) => ({ ok: r.stdout.includes(INJECT_MARK), observed: describeRun(r) })) as Expect,
  },
  inspectorOpens: {
    text: "control: the inspector opens (Debugger listening)",
    check: ((r) => ({ ok: /Debugger listening/u.test(r.stderr), observed: describeRun(r) })) as Expect,
  },
  tamperRuns: {
    text: "control: the swapped app.asar runs (" + TAMPER_MARK + ")",
    check: ((r) => ({ ok: r.stdout.includes(TAMPER_MARK), observed: describeRun(r) })) as Expect,
  },
} as const;

function run(exe: string, args: readonly string[], extraEnv: Record<string, string>, cwd: string): ProofRun {
  // A minimal environment: nothing of the caller's (a GOAT host's variables, ELECTRON_RUN_AS_NODE) reaches the probe.
  const env: Record<string, string> = { PATH: "/usr/bin:/bin", HOME: process.env.HOME ?? cwd, ...extraEnv };
  const res = spawnSync(exe, [...args], { cwd, env, encoding: "utf8", timeout: 30_000, killSignal: "SIGKILL" });
  const timedOut = res.error !== undefined && (res.error as NodeJS.ErrnoException).code === "ETIMEDOUT";
  const spawnError = res.error !== undefined && !timedOut ? res.error.message : undefined;
  return {
    status: res.status,
    signal: res.signal,
    stdout: res.stdout ?? "",
    stderr: res.stderr ?? "",
    timedOut,
    ...(spawnError !== undefined ? { spawnError } : {}),
  };
}

async function makeApp(
  electronApp: string,
  work: string,
  name: string,
  options: { readonly runAsNode: boolean; readonly mark?: string; readonly asar?: boolean; readonly fuses?: boolean },
): Promise<{ readonly exe: string; readonly resources: string }> {
  const app = join(work, name + ".app");
  execFileSync("/usr/bin/ditto", [electronApp, app]);
  const resources = join(app, "Contents", "Resources");
  rmSync(join(resources, "default_app.asar"), { force: true });
  const info = join(app, "Contents", "Info.plist");
  execFileSync("/usr/bin/plutil", ["-replace", "LSUIElement", "-bool", "true", info]);
  const src = join(work, name + "-src");
  mkdirSync(src, { recursive: true });
  writeFileSync(join(src, "package.json"), JSON.stringify({ name: "goat2-fuse-proof", main: "main.js" }));
  writeFileSync(join(src, "main.js"), mainSource(options.mark ?? APP_MARK));
  if (options.asar === false) {
    cpSync(src, join(resources, "app"), { recursive: true });
  } else {
    const packed = packDirectoryToAsar(src, join(resources, "app.asar"));
    stampAsarIntegrityPlist(info, "Resources/app.asar", packed.headerHash);
  }
  if (options.fuses !== false) await applyElectronFuses(app, { allowDevInspect: false, runAsNode: options.runAsNode });
  execFileSync("/usr/bin/codesign", ["--force", "--deep", "--sign", "-", app], { stdio: "ignore" });
  return { exe: join(app, "Contents", "MacOS", "Electron"), resources };
}

/** Rewrites the bytes of main.js inside app.asar in place, keeping the header (and its hash) intact. */
function tamperPayload(asarPath: string): void {
  const { header } = readAsarHeader(asarPath);
  const main = header.files["main.js"];
  if (main === undefined || !("size" in main) || main.offset === undefined) throw new Error("main.js missing from the proof archive");
  const archive = readFileSync(asarPath);
  const payloadBytes = Object.values(header.files).reduce((sum, f) => sum + ("size" in f ? f.size : 0), 0);
  const at = archive.length - payloadBytes + Number(main.offset);
  const fresh = Buffer.from(mainSource(TAMPER_MARK));
  if (fresh.length > main.size) throw new Error("tampered main.js does not fit");
  const patch = Buffer.concat([fresh, Buffer.alloc(main.size - fresh.length, 0x20)]);
  const fd = openSync(asarPath, "r+");
  try {
    writeSync(fd, patch, 0, patch.length, at);
  } finally {
    closeSync(fd);
  }
}

export async function proveElectronFuses(electronApp: string, workDir: string): Promise<readonly ProofCase[]> {
  const work = resolve(workDir);
  rmSync(work, { recursive: true, force: true });
  mkdirSync(work, { recursive: true });
  const helper = join(work, "helper.js");
  writeFileSync(helper, "process.stdout.write(" + JSON.stringify(NODE_MARK + " ") + " + process.versions.node + " + JSON.stringify("\n") + ");\n");
  const inject = join(work, "inject.js");
  writeFileSync(inject, "process.stdout.write(" + JSON.stringify(INJECT_MARK + "\n") + ");\n");
  const cases: ProofCase[] = [];
  const record = (name: string, kind: keyof typeof EXPECTATIONS, r: ProofRun): void => {
    const e = EXPECTATIONS[kind];
    const { ok, observed } = e.check(r);
    cases.push({ name, expectation: e.text, ok, observed });
  };

  const audited = (name: string, expectation: string, report: FuseAuditReport, ok: boolean): void => {
    cases.push({ name, expectation, ok, observed: "fuses " + report.passed + "/" + report.total + ", " + report.wires + " wire(s)" + (report.issues.length > 0 ? ": " + report.issues.join("; ") : "") });
  };

  const release = await makeApp(electronApp, work, "release", { runAsNode: false });
  record("release-app", "appStarts", run(release.exe, [], {}, work));
  record("release-helper", "notNodeMode", run(release.exe, [helper], { ELECTRON_RUN_AS_NODE: "1" }, work));
  record("node-options", "notInjected", run(release.exe, [], { NODE_OPTIONS: "--require " + inject }, work));
  record("inspect-flag", "notInjected", run(release.exe, ["--inspect=0"], {}, work));
  const releaseAudit = await auditElectronFuses({ platform: "mac", appPath: join(work, "release.app"), requireSigned: false });
  const framework = join(work, "release.app", "Contents", "Frameworks", "Electron Framework.framework");
  const verified = spawnSync("/usr/bin/codesign", ["--verify", "--strict", framework], { encoding: "utf8" });
  audited(
    "release-audit",
    "audit reads 7/7 from the framework and codesign --verify --strict accepts its signature",
    releaseAudit,
    releaseAudit.ok && releaseAudit.passed === 7 && verified.status === 0,
  );

  const runAsNodeOn = await makeApp(electronApp, work, "control-run-as-node", { runAsNode: true });
  record("control-run-as-node", "nodeMode", run(runAsNodeOn.exe, [helper], { ELECTRON_RUN_AS_NODE: "1" }, work));

  const swapAsar = (resources: string, tag: string): void => {
    const swapSrc = join(work, tag + "-swap");
    mkdirSync(swapSrc, { recursive: true });
    writeFileSync(join(swapSrc, "package.json"), JSON.stringify({ name: "goat2-fuse-proof", main: "main.js" }));
    writeFileSync(join(swapSrc, "main.js"), mainSource(TAMPER_MARK));
    packDirectoryToAsar(swapSrc, join(work, tag + ".asar"));
    renameSync(join(work, tag + ".asar"), join(resources, "app.asar"));
  };
  const header = await makeApp(electronApp, work, "tampered-header", { runAsNode: true });
  swapAsar(header.resources, "tampered-header");
  record("tampered-header", "refused", run(header.exe, [], {}, work));

  const payload = await makeApp(electronApp, work, "tampered-payload", { runAsNode: true });
  tamperPayload(join(payload.resources, "app.asar"));
  record("tampered-payload", "refused", run(payload.exe, [], {}, work));

  const loose = await makeApp(electronApp, work, "loose-app-folder", { runAsNode: true, mark: TAMPER_MARK, asar: false });
  record("loose-app-folder", "refused", run(loose.exe, [], {}, work));

  const control = await makeApp(electronApp, work, "control", { runAsNode: true, fuses: false });
  const controlAudit = await auditElectronFuses({ platform: "mac", appPath: join(work, "control.app"), requireSigned: false });
  audited("control-audit", "the audit refuses the unflipped copy", controlAudit, !controlAudit.ok && controlAudit.passed < 7);
  record("control-node-options", "injected", run(control.exe, [], { NODE_OPTIONS: "--require " + inject }, work));
  record("control-inspect", "inspectorOpens", run(control.exe, ["--inspect=0"], {}, work));
  swapAsar(control.resources, "control");
  record("control-tampered", "tamperRuns", run(control.exe, [], {}, work));
  const controlPayload = await makeApp(electronApp, work, "control-payload", { runAsNode: true, fuses: false });
  tamperPayload(join(controlPayload.resources, "app.asar"));
  record("control-tampered-payload", "tamperRuns", run(controlPayload.exe, [], {}, work));
  const controlLoose = await makeApp(electronApp, work, "control-loose", { runAsNode: true, mark: TAMPER_MARK, asar: false, fuses: false });
  record("control-loose-app-folder", "tamperRuns", run(controlLoose.exe, [], {}, work));
  return cases;
}

function isMainModule(): boolean {
  const entry = process.argv[1];
  return entry !== undefined && resolve(entry) === fileURLToPath(import.meta.url);
}

if (isMainModule()) {
  const args = process.argv.slice(2);
  const value = (flag: string): string | undefined => {
    const i = args.indexOf(flag);
    return i >= 0 ? args[i + 1] : undefined;
  };
  const electronApp = value("--electron-app");
  const work = value("--work");
  if (process.platform !== "darwin" || electronApp === undefined || work === undefined || !existsSync(electronApp)) {
    console.error("usage (macOS): prove-electron-fuses.ts --electron-app <Electron.app> --work <scratch dir> [--json]");
    process.exit(2);
  }
  const cases = await proveElectronFuses(electronApp, work);
  if (args.includes("--json")) console.log(JSON.stringify(cases, null, 2));
  else for (const c of cases) console.log((c.ok ? "[PASS] " : "[FAIL] ") + c.name.padEnd(18) + " " + c.observed + "  (expected: " + c.expectation + ")");
  process.exit(cases.every((c) => c.ok) ? 0 : 1);
}
