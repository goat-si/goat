// goat2-windows-release.yml job pen_windows: goat2-pen-rust.exe is built beside the Windows legs and handed to them
// (docs/operations/windows-signpath.md "The Rust Pen job").
import * as NodeAssert from "node:assert/strict";
import * as NodeChild from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeTest from "node:test";

import {
  evalWorkflowExpression,
  jobEnv,
  jobField,
  jobSteps,
  matrixInclude,
  type MatrixLeg,
  RELEASE_YML_URL,
  releaseJobBlock,
  RUST_CACHE_ENV_PREFIXES,
  stepScript,
  stepWith,
  WINDOWS_YML_URL,
  workflowJobs,
} from "./release-workflow-yaml.ts";

const HAS_JQ = NodeChild.spawnSync("jq", ["--version"]).status === 0;
const HAS_SHA256SUM = NodeChild.spawnSync("sha256sum", ["--version"]).status === 0;

// goat2-pen-rust.exe is built by pen_windows beside the leg that packages and signs it (22 to 37 minutes off the longest
// job of a release). These two tests fail when it goes back in front of signing by default, or when the leg takes a
// binary that is not this run's build of this commit, tag, version and target.
const PEN_STEP = "Build Rust Pen 2 node (goat2-pen-rust)";

NodeTest.test("goat2-windows-release.yml: goat2-pen-rust builds beside the native host build, never after it by default", () => {
  const jobs = workflowJobs(NodeFS.readFileSync(WINDOWS_YML_URL, "utf8"));
  const releaseLeg = jobSteps(releaseJobBlock(NodeFS.readFileSync(RELEASE_YML_URL, "utf8"), "desktop_other"));
  const pen = jobs.get("pen_windows") ?? "";
  const desktop = jobs.get("desktop_windows") ?? "";
  const penSteps = jobSteps(pen);
  const legSteps = jobSteps(desktop);

  // Exactly one place builds it for every setting: this job, the leg's serial step (the way back) or the cross-build.
  for (const hosted of ["on", "off", ""]) {
    for (const parallel of ["on", "off", ""]) {
      const vars = { LIDGE_RUNNERS: "on", GOAT2_SIGNPATH_ENABLED: "on", GOAT2_WINDOWS_HOSTED_XBUILD: hosted, GOAT2_WINDOWS_PARALLEL_PEN: parallel };
      const label = JSON.stringify(vars);
      const inJob = evalWorkflowExpression(jobField(pen, "    ", "if"), { vars }, true) === true;
      const inXbuild = evalWorkflowExpression(jobField(jobs.get("host_xbuild") ?? "", "    ", "if"), { vars }, true) === true;
      const env = Object.fromEntries(["HOST_PREBUILT", "PEN_PREBUILT"].map((name) => [name, String(evalWorkflowExpression(jobField(desktop, "      ", name), { vars }))]));
      const inLeg = evalWorkflowExpression(jobField(legSteps.get(PEN_STEP) ?? "", "        ", "if"), { vars, env }, true) === true;
      NodeAssert.equal(inJob, hosted === "off" && parallel !== "off", label);
      NodeAssert.equal(inLeg, hosted === "off" && parallel === "off", label + ": the serial step runs only when it is asked for");
      NodeAssert.equal([inJob, inXbuild, inLeg].filter(Boolean).length, 1, label);
      NodeAssert.equal(env["PEN_PREBUILT"], String(inJob), label);
      for (const name of ["Wait for goat2-pen-rust from its own job", "Download goat2-pen-rust from its own job", "Check and take over goat2-pen-rust"]) {
        NodeAssert.equal(evalWorkflowExpression(jobField(legSteps.get(name) ?? "", "        ", "if"), { vars, env }, true), inJob, name + " " + label);
      }
    }
  }
  // Nothing else in the leg compiles it, and no job-level needs puts one build in front of the other.
  NodeAssert.deepEqual([...legSteps].filter(([, text]) => /build-pen-rust\.sh|goat2-pen-cli/.test(text)).map(([name]) => name), [PEN_STEP]);
  NodeAssert.equal(jobField(pen, "    ", "needs"), "[prepare]");
  NodeAssert.doesNotMatch(jobField(desktop, "    ", "needs"), /pen_windows/);
  // The leg collects it after its own host build and before the first thing that reads the set of first-party binaries.
  const names = [...legSteps.keys()];
  const order = ["Build Rust host binaries", "Wait for goat2-pen-rust from its own job", "Download goat2-pen-rust from its own job", "Check and take over goat2-pen-rust",
    "Check the host binary sizes", "Stage first-party Windows binaries for signing", "Package platform desktop and server release"].map((name) => names.indexOf(name));
  NodeAssert.ok(order[0]! >= 0 && order.every((at, i) => i === 0 || at > order[i - 1]!), order.join(" "));
  for (const name of names.filter((name) => /goat2-pen-rust/.test(name))) NodeAssert.doesNotMatch(legSteps.get(name) ?? "", /continue-on-error/, name);

  // The same build as the serial step: runner and target per leg, toolchain, path remap, LTO, script and arguments.
  const legKey = (leg: MatrixLeg) => [leg.key, leg.rust_target, leg.runner];
  NodeAssert.deepEqual(matrixInclude(pen).map(legKey), matrixInclude(desktop).map(legKey));
  NodeAssert.equal(jobField(pen, "    ", "runs-on"), jobField(desktop, "    ", "runs-on"));
  const hashed = (block: string) => [...jobEnv(block)].filter(([name]) => RUST_CACHE_ENV_PREFIXES.some((prefix) => name.startsWith(prefix)));
  NodeAssert.deepEqual(hashed(pen), hashed(desktop));
  for (const name of ["SHA", "TAG", "VERSION", "CHANNEL"]) NodeAssert.equal(jobEnv(pen).get(name), jobEnv(desktop).get(name), name);
  const unconditional = (step: string | undefined) => (step ?? "").replace(/\n        if: .+/, "");
  for (const name of ["Exclude build paths from Windows Defender", "Checkout tagged commit", "Setup Rust 1.95", "Keep build paths out of Rust binaries", "Choose the release LTO for this channel"]) {
    NodeAssert.equal(penSteps.get(name), unconditional(legSteps.get(name)), name);
  }
  const buildArgs = (script: string, builder: string) => {
    const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-pen-args-"));
    try {
      NodeFS.mkdirSync(NodePath.join(dir, "scripts", "release"), { recursive: true });
      NodeFS.writeFileSync(NodePath.join(dir, "scripts", "release", "build-pen-rust.sh"), "printf '%s\\n' \"$@\"\n");
      const env = { PATH: process.env["PATH"] ?? "", PLATFORM: "windows", RUST_TARGET: "x86_64-pc-windows-msvc", VERSION: "1.2.3" };
      const result = NodeChild.spawnSync("bash", ["-c", script], { cwd: dir, env, encoding: "utf8" });
      NodeAssert.equal(result.status, 0, result.stderr);
      NodeAssert.match(result.stdout, new RegExp("--builder\\n" + builder + "\\n"));
      return result.stdout;
    } finally {
      NodeFS.rmSync(dir, { recursive: true, force: true });
    }
  };
  NodeAssert.equal(buildArgs(stepScript(penSteps.get(PEN_STEP) ?? ""), "cargo"), buildArgs(stepScript(legSteps.get(PEN_STEP) ?? ""), "cargo"));
  // The leg's step may differ from desktop_other's in its condition only (SHARED_STEP_EXCEPTIONS).
  NodeAssert.equal(stepScript(legSteps.get(PEN_STEP) ?? ""), stepScript(releaseLeg.get(PEN_STEP) ?? ""));
  // Cold on every channel, so stable needs no condition, and the warm job's cache keys stay the leg's alone.
  NodeAssert.doesNotMatch(pen, /rust-cache|actions\/cache/);

  NodeAssert.equal(jobField(pen, "    ", "name"), "Build Rust Pen ${{ matrix.key }}");
  NodeAssert.equal(jobField(legSteps.get("Wait for goat2-pen-rust from its own job") ?? "", "          ", "PEN_JOB"), jobField(pen, "    ", "name"));
  const upload = stepWith(penSteps.get("Upload goat2-pen-rust") ?? "");
  const download = stepWith(legSteps.get("Download goat2-pen-rust from its own job") ?? "");
  NodeAssert.equal(upload.get("name"), download.get("name"));
  NodeAssert.deepEqual([...download.keys()], ["name", "path"], "from this run only: no run-id, repository or pattern");
  NodeAssert.ok(Number(jobField(desktop, "      ", "PEN_WAIT_MINUTES")) >= Number(jobField(pen, "    ", "timeout-minutes")) + 5);
});

NodeTest.test("goat2-pen-rust handover: the leg takes only this run's build of this commit, tag, version and target", { skip: HAS_JQ && HAS_SHA256SUM ? false : "jq or sha256sum is not installed" }, () => {
  const jobs = workflowJobs(NodeFS.readFileSync(WINDOWS_YML_URL, "utf8"));
  const record = stepScript(jobSteps(jobs.get("pen_windows") ?? "").get("Record and bundle goat2-pen-rust") ?? "");
  const legSteps = jobSteps(jobs.get("desktop_windows") ?? "");
  const take = stepScript(legSteps.get("Check and take over goat2-pen-rust") ?? "");
  const wait = stepScript(legSteps.get("Wait for goat2-pen-rust from its own job") ?? "");
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-pen-handover-"));
  try {
    const stubs = NodePath.join(dir, "stubs");
    NodeFS.mkdirSync(stubs);
    const stub = (name: string, line: string) => NodeFS.writeFileSync(NodePath.join(stubs, name), "#!/usr/bin/env bash\n" + line + "\n", { mode: 0o755 });
    stub("git", "echo \"$STUB_HEAD\"");
    stub("gh", "cat \"$STUB_JOBS_JSON\"");
    stub("sleep", "exit 0");
    const sha = "a".repeat(40);
    const target = "x86_64-pc-windows-msvc";
    const base = {
      PATH: stubs + ":" + (process.env["PATH"] ?? ""), SHA: sha, TAG: "goat2-v1.2.3", VERSION: "1.2.3", RUST_TARGET: target,
      GITHUB_RUN_ID: "77", MATRIX_KEY: "win-x64", STUB_HEAD: sha,
    };
    const run = (script: string, cwd: string, env: Record<string, string>) =>
      NodeChild.spawnSync("bash", ["-c", script], { cwd, env: { ...base, RUNNER_TEMP: NodePath.join(cwd, "_temp"), ...env }, encoding: "utf8" });
    /** Runs the build job's record step, lets change alter the artifact, then runs the leg's check with env. */
    const handover = (options: { record?: Record<string, string>; leg?: Record<string, string>; says?: string; change?: (artifact: string) => void } = {}) => {
      const ws = NodeFS.mkdtempSync(NodePath.join(dir, "ws-"));
      const binDir = NodePath.join(ws, "target", target, "release");
      NodeFS.mkdirSync(binDir, { recursive: true });
      const built = "#!/bin/sh\necho 'pen " + (options.says ?? "1.2.3") + "'\n";
      NodeFS.writeFileSync(NodePath.join(binDir, "goat2-pen-rust.exe"), built, { mode: 0o755 });
      const recorded = run(record, ws, options.record ?? {});
      if (recorded.status !== 0) return { status: recorded.status, output: recorded.stdout + recorded.stderr, taken: false };
      // The leg starts without the binary; actions/download-artifact drops the executable bit.
      NodeFS.rmSync(binDir, { recursive: true });
      const artifact = NodePath.join(ws, "_temp", "pen-bin");
      NodeFS.chmodSync(NodePath.join(artifact, "goat2-pen-rust.exe"), 0o644);
      options.change?.(artifact);
      const taken = run(take, ws, options.leg ?? {});
      const out = NodePath.join(binDir, "goat2-pen-rust.exe");
      return { status: taken.status, output: taken.stdout + taken.stderr, taken: NodeFS.existsSync(out) && NodeFS.readFileSync(out, "utf8") === built };
    };
    const good = handover();
    NodeAssert.equal(good.status, 0, good.output);
    NodeAssert.ok(good.taken);
    // A rerun of the leg alone is another attempt of the same run.
    NodeAssert.equal(handover({ leg: { GITHUB_RUN_ATTEMPT: "2" } }).status, 0);
    // Git Bash marks a binary file in SHA256SUMS with "*".
    NodeAssert.equal(handover({ change: (a) => NodeFS.writeFileSync(NodePath.join(a, "SHA256SUMS"), NodeFS.readFileSync(NodePath.join(a, "SHA256SUMS"), "utf8").replace("  ", " *")) }).status, 0);

    const refused: Array<[string, Parameters<typeof handover>[0], RegExp]> = [
      ["the build job checked out another commit", { record: { STUB_HEAD: "b".repeat(40) } }, /checked out b{40}, expected a{40}/],
      ["another commit", { leg: { SHA: "b".repeat(40) } }, /was built for/],
      ["another tag", { leg: { TAG: "goat2-dryrun-v1.2.3" } }, /was built for/],
      ["another version", { leg: { VERSION: "1.2.4" } }, /was built for/],
      ["another target", { leg: { RUST_TARGET: "aarch64-pc-windows-msvc" } }, /was built for/],
      ["another run", { leg: { GITHUB_RUN_ID: "78" } }, /was built for/],
      ["an unstamped binary", { says: "dev" }, /printed 'pen dev', expected 'pen 1\.2\.3'/],
      ["a changed binary", { change: (a) => NodeFS.appendFileSync(NodePath.join(a, "goat2-pen-rust.exe"), "#") }, /does not match its recorded SHA-256/],
      ["an empty checksum file", { change: (a) => NodeFS.writeFileSync(NodePath.join(a, "SHA256SUMS"), "") }, /does not match its recorded SHA-256/],
      ["no binary", { change: (a) => NodeFS.rmSync(NodePath.join(a, "goat2-pen-rust.exe")) }, /unexpected goat2-pen-rust artifact/],
      ["no build record", { change: (a) => NodeFS.rmSync(NodePath.join(a, "BUILD-INFO")) }, /unexpected goat2-pen-rust artifact/],
      ["an extra file", { change: (a) => NodeFS.writeFileSync(NodePath.join(a, "goat2-host.exe"), "MZ") }, /unexpected goat2-pen-rust artifact/],
    ];
    for (const [label, options, message] of refused) {
      const result = handover(options);
      NodeAssert.notEqual(result.status, 0, label);
      NodeAssert.match(result.output, message, label);
      if (label !== "an unstamped binary") NodeAssert.ok(!result.taken, label + " never reaches the signing folder");
    }

    const waitFor = (states: Array<[string, string, string]>, minutes = "1") => {
      const file = NodePath.join(dir, "jobs.json");
      NodeFS.writeFileSync(file, JSON.stringify({ jobs: states.map(([name, status, conclusion]) => ({ name, status, conclusion })) }));
      return run(wait, dir, { STUB_JOBS_JSON: file, PEN_JOB: "Build Rust Pen win-x64", PEN_WAIT_MINUTES: minutes, GITHUB_REPOSITORY: "goat-si/goat" });
    };
    NodeAssert.equal(waitFor([["Build Rust Pen win-arm64", "completed", "failure"], ["Build Rust Pen win-x64", "completed", "success"]]).status, 0);
    for (const conclusion of ["failure", "cancelled", "skipped", "timed_out"]) {
      const ended = waitFor([["Build Rust Pen win-x64", "completed", conclusion]]);
      NodeAssert.equal(ended.status, 1, conclusion);
      NodeAssert.match(ended.stdout, /GOAT2_WINDOWS_PARALLEL_PEN=off/);
    }
    NodeAssert.equal(waitFor([["Build Rust Pen win-x64", "in_progress", ""]], "0").status, 1, "a job that never finishes");
    NodeAssert.equal(waitFor([], "0").status, 1, "a job that never started");
  } finally {
    NodeFS.rmSync(dir, { recursive: true, force: true });
  }
});
