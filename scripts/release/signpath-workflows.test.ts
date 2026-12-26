// Workflow structure of the GOAT 2 release while SignPath signs the Windows files: goat2-release.yml drops the
// Windows legs and goat2-windows-release.yml (GitHub-hosted only) builds and signs them (docs/operations/windows-signpath.md).
import * as NodeAssert from "node:assert/strict";
import * as NodeChild from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeTest from "node:test";
import * as NodeURL from "node:url";

// SignPath Foundation signs only when every job of the workflow run that submits the request ran on a GitHub-hosted
// runner ("For OSS projects: All jobs of the GitHub workflow leading up to the signing request were executed on
// GitHub-hosted agents", docs.signpath.io/trusted-build-systems/github). Release run 48600638482 had every Windows
// request refused, and goat2-release.yml keeps self-hosted jobs (macOS on mac-studio, Linux on lidge), so with signing
// on the Windows legs are built and signed in a run of goat2-windows-release.yml of their own.
// These helpers evaluate the workflows' own if/runs-on/env expressions (the small subset they use).
type ReleaseVars = { LIDGE_RUNNERS: string; GOAT2_SIGNPATH_ENABLED: string; GOAT2_WINDOWS_HOSTED_XBUILD?: string };
type MatrixLeg = Record<string, string | boolean>;
type ExpressionContext = {
  vars: ReleaseVars;
  matrix?: MatrixLeg;
  outputs?: Record<string, string>;
  results?: Record<string, string>;
  env?: Record<string, string>;
  runnerEnvironment?: string;
};

const RELEASE_YML_URL = new URL("../../.github/workflows/goat2-release.yml", import.meta.url);
const WINDOWS_YML_URL = new URL("../../.github/workflows/goat2-windows-release.yml", import.meta.url);
const SIGNPATH_SUBMIT_ACTION = "signpath/github-action-submit-signing-request@a2c5b60d9c75f073142b653c354b632eedce097b";

const CI_YML_URL = new URL("../../.github/workflows/ci.yml", import.meta.url);
// A cross-build leg is one job (part all) or two parallel ones (part host: goat2-host; part aux: the other three).
const XBUILD_PART_SETS = [["all"], ["host", "aux"]];
const CLI_BINARIES = ["goat2-host", "goat2", "goat2-acp-mcp-bridge", "goat2-screen-cell"];
// Swatinem/rust-cache v2.9.3 hashes the env vars with these prefixes (and every installed toolchain) into its key.
const RUST_CACHE_ENV_PREFIXES = ["CARGO", "CC", "CFLAGS", "CXX", "CMAKE", "RUST"];

/** A job's own env: block (not a step's). */
function jobEnv(block: string): Map<string, string> {
  const env = new Map<string, string>();
  const body = /\n    env:\n((?:      .*\n)+)/.exec(block)?.[1] ?? "";
  for (const line of body.split("\n")) {
    const entry = /^      ([A-Z0-9_]+): (.*)$/.exec(line);
    if (entry) env.set(entry[1] as string, entry[2] as string);
  }
  return env;
}

function stepUses(step: string): string {
  return /\n        uses: (\S+)/.exec(step)?.[1] ?? "";
}

/** A step's with: inputs, in order. */
function stepWith(step: string): Map<string, string> {
  const inputs = new Map<string, string>();
  const start = step.indexOf("\n        with:\n");
  if (start < 0) return inputs;
  for (const line of step.slice(start + "\n        with:\n".length).split("\n")) {
    const entry = /^          ([a-z-]+): (.*)$/.exec(line);
    if (!entry) break;
    inputs.set(entry[1] as string, entry[2] as string);
  }
  return inputs;
}

/** A step's run: | script, unindented. */
function stepScript(step: string): string {
  const run = /\n        run: \|\n((?:          .*\n?|\n)+)$/.exec(step + "\n")?.[1];
  NodeAssert.ok(run, "missing run block");
  return run.split("\n").map((line) => line.replace(/^          /, "")).join("\n");
}

function workflowJobs(yml: string): Map<string, string> {
  const jobs = yml.slice(yml.indexOf("\njobs:\n"));
  const blocks = new Map<string, string>();
  for (const block of jobs.split(/\n(?=  [a-z0-9_-]+:\n)/).slice(1)) {
    const id = /^  ([a-z0-9_-]+):\n/.exec(block)?.[1];
    if (id) blocks.set(id, block);
  }
  return blocks;
}

function releaseJobBlock(yml: string, id: string): string {
  const block = workflowJobs(yml).get(id);
  NodeAssert.ok(block, "workflow has no job " + id);
  return block;
}

function matrixInclude(block: string): MatrixLeg[] {
  const lines = block.slice(block.indexOf("\n        include:\n") + 1).split("\n").slice(1);
  const legs: MatrixLeg[] = [];
  for (const line of lines) {
    if (/^\s*#/.test(line) || line.trim() === "") continue;
    const entry = /^          (- |  )([a-z_]+): (.*)$/.exec(line);
    if (!entry) break;
    if (entry[1] === "- ") legs.push({});
    const raw = (entry[3] ?? "").trim();
    const value = raw === "true" ? true : raw === "false" ? false : raw.replace(/^"(.*)"$/, "$1");
    (legs[legs.length - 1] as MatrixLeg)[entry[2] as string] = value;
  }
  NodeAssert.ok(legs.length > 0, "no matrix include list");
  return legs;
}

function evalWorkflowExpression(
  source: string,
  context: ExpressionContext,
  // An if: is always an expression, with or without the ${{ }} wrapper.
  isCondition = false,
): unknown {
  const expression = /^\$\{\{ (.+) \}\}$/.exec(source.trim())?.[1] ?? (isCondition ? source.trim() : undefined);
  if (expression === undefined) {
    // A literal: a YAML flow list of labels, or a plain string.
    const list = /^\[(.*)\]$/.exec(source.trim())?.[1];
    return list === undefined ? source.trim() : list.split(",").map((item) => item.trim());
  }
  const js = expression
    .replace(/!cancelled\(\)/g, "true")
    .replace(/fromJSON\(/g, "JSON.parse(")
    .replace(/ == /g, " === ")
    .replace(/ != /g, " !== ")
    .replace(/\bneeds\.prepare\.outputs\.([a-z_]+)/g, (_, name: string) => JSON.stringify(context.outputs?.[name] ?? ""))
    .replace(/\bneeds\.([a-z_]+)\.result\b/g, (_, job: string) => JSON.stringify(context.results?.[job] ?? "success"))
    .replace(/\bvars\.([A-Z0-9_]+)/g, (_, name: string) => JSON.stringify((context.vars as Record<string, string>)[name] ?? ""))
    .replace(/\bmatrix\.([a-z_]+)/g, (_, name: string) => JSON.stringify(context.matrix?.[name] ?? ""))
    .replace(/\brunner\.environment\b/g, () => JSON.stringify(context.runnerEnvironment ?? "github-hosted"))
    .replace(/\benv\.([A-Z0-9_]+)/g, (_, name: string) => JSON.stringify(context.env?.[name] ?? ""));
  NodeAssert.doesNotMatch(js, /\b(?:env|github|secrets|steps|runner|inputs|needs)\./, "unsupported context in " + source);
  return new Function("return (" + js + ");")();
}

function jobField(block: string, indent: string, field: string): string {
  const value = new RegExp("\\n" + indent + field + ": (.+)\\n").exec(block)?.[1];
  NodeAssert.ok(value, "missing " + field);
  return value;
}

/** The steps of a job by name: each step's text from its "- name:" line, without the comments that follow it. */
function jobSteps(block: string): Map<string, string> {
  const steps = new Map<string, string>();
  const body = block.slice(block.indexOf("\n    steps:\n") + "\n    steps:\n".length);
  for (const chunk of body.split(/\n(?=      - name: )/)) {
    const name = /^      - name: (.+)$/m.exec(chunk)?.[1];
    if (!name || !chunk.startsWith("      - name: ")) continue;
    const lines = chunk.split("\n");
    while (lines.length > 0 && /^\s*(#.*)?$/.test(lines[lines.length - 1] ?? "")) lines.pop();
    NodeAssert.ok(!steps.has(name), "duplicate step name " + name);
    steps.set(name, lines.join("\n"));
  }
  return steps;
}

const GITHUB_HOSTED_LABELS = new Set(["ubuntu-24.04", "ubuntu-24.04-arm", "windows-2025", "windows-11-arm"]);
const LIDGE_LABELS = ["self-hosted", "linux", "x64", "lidge"];

function isGithubHosted(runsOn: unknown): boolean {
  return typeof runsOn === "string" && GITHUB_HOSTED_LABELS.has(runsOn);
}

const RELEASE_VAR_SETTINGS: ReleaseVars[] = ["on", "off", ""].flatMap((lidge) =>
  ["on", "off", ""].map((signpath) => ({ LIDGE_RUNNERS: lidge, GOAT2_SIGNPATH_ENABLED: signpath })),
);

/** Runs prepare's "Choose this run's build legs" step with jq, as the hosted runner does, and returns its outputs. */
function chooseReleaseLegs(releaseYml: string, signpathEnabled: string): Record<string, string> {
  const step = jobSteps(releaseJobBlock(releaseYml, "prepare")).get("Choose this run's build legs");
  NodeAssert.ok(step, "prepare has no step \"Choose this run's build legs\"");
  const env: Record<string, string> = {};
  for (const name of ["DESKTOP_OTHER_LEGS", "HOST_XBUILD_LEGS"]) {
    const folded = new RegExp("\\n          " + name + ": >-\\n((?:            .*\\n?)+)").exec(step + "\n")?.[1];
    NodeAssert.ok(folded, "missing folded JSON env " + name);
    env[name] = folded.split("\n").map((line) => line.trim()).filter(Boolean).join(" ");
    JSON.parse(env[name] as string);
  }
  NodeAssert.match(step, /\n          GOAT2_SIGNPATH_ENABLED: \$\{\{ vars\.GOAT2_SIGNPATH_ENABLED \}\}\n/);
  const run = /\n        run: \|\n((?:          .*\n?|\n)+)$/.exec(step + "\n")?.[1];
  NodeAssert.ok(run, "missing run block");
  const script = run.split("\n").map((line) => line.replace(/^          /, "")).join("\n");
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-release-legs-"));
  try {
    const outFile = NodePath.join(dir, "out");
    NodeFS.writeFileSync(outFile, "");
    const result = NodeChild.spawnSync("bash", ["-c", script], {
      env: { PATH: process.env["PATH"] ?? "", GITHUB_OUTPUT: outFile, GOAT2_SIGNPATH_ENABLED: signpathEnabled, ...env },
      encoding: "utf8",
    });
    NodeAssert.equal(result.status, 0, result.stderr);
    const outputs: Record<string, string> = {};
    for (const line of NodeFS.readFileSync(outFile, "utf8").split("\n").filter(Boolean)) {
      const eq = line.indexOf("=");
      outputs[line.slice(0, eq)] = line.slice(eq + 1);
    }
    return outputs;
  } finally {
    NodeFS.rmSync(dir, { recursive: true, force: true });
  }
}

const HAS_JQ = NodeChild.spawnSync("jq", ["--version"]).status === 0;

NodeTest.test("goat2-release.yml: the Windows legs leave this run exactly when SignPath is on", { skip: HAS_JQ ? false : "jq is not installed" }, () => {
  const releaseYml = NodeFS.readFileSync(RELEASE_YML_URL, "utf8");
  const prepare = releaseJobBlock(releaseYml, "prepare");
  const xbuild = releaseJobBlock(releaseYml, "host_xbuild");
  const desktop = releaseJobBlock(releaseYml, "desktop_other");
  const windows = releaseJobBlock(releaseYml, "windows_signpath");
  NodeAssert.equal(jobField(prepare, "    ", "runs-on"), "ubuntu-24.04");
  for (const output of ["windows_route", "desktop_other_legs", "host_xbuild_legs"]) {
    NodeAssert.match(prepare, new RegExp("\\n      " + output + ": \\$\\{\\{ steps\\.legs\\.outputs\\." + output + " \\}\\}\\n"));
  }
  NodeAssert.match(desktop, /\n        include: \$\{\{ fromJSON\(needs\.prepare\.outputs\.desktop_other_legs\) \}\}\n/);
  NodeAssert.match(xbuild, /\n        include: \$\{\{ fromJSON\(needs\.prepare\.outputs\.host_xbuild_legs\) \}\}\n/);
  NodeAssert.match(jobField(desktop, "    ", "needs"), /^\[prepare, third_party_notices\]$/, "desktop_other may need only hosted jobs");
  NodeAssert.equal(jobField(releaseJobBlock(releaseYml, "third_party_notices"), "    ", "runs-on"), "ubuntu-24.04");
  // The leg waits for each part of its cross-build by job name ("$XBUILD_JOB (<part>)"); the names must line up.
  NodeAssert.equal(jobField(xbuild, "    ", "name"), "Cross-build host ${{ matrix.key }} (${{ matrix.part }})");
  NodeAssert.equal(jobField(desktop, "          ", "XBUILD_JOB"), "Cross-build host ${{ matrix.key }}");
  NodeAssert.equal(jobField(desktop, "      ", "XBUILD_PARTS"), "${{ matrix.xbuild_parts }}");
  NodeAssert.match(jobSteps(desktop).get("Wait for the cross-built host binaries") ?? "", /\n\s+job="\$XBUILD_JOB \(\$part\)"\n/);

  for (const vars of RELEASE_VAR_SETTINGS) {
    const label = JSON.stringify(vars);
    const outputs = chooseReleaseLegs(releaseYml, vars.GOAT2_SIGNPATH_ENABLED);
    const signing = vars.GOAT2_SIGNPATH_ENABLED === "on";
    NodeAssert.equal(outputs["windows_route"], signing ? "windows-run" : "release-run", label);
    const desktopLegs = JSON.parse(outputs["desktop_other_legs"] ?? "") as MatrixLeg[];
    const xbuildLegs = JSON.parse(outputs["host_xbuild_legs"] ?? "") as MatrixLeg[];
    const windowsKeys = desktopLegs.filter((leg) => leg.platform === "windows").map((leg) => leg.key);
    NodeAssert.deepEqual(windowsKeys, signing ? [] : ["win-x64", "win-arm64"], label);
    NodeAssert.deepEqual(desktopLegs.filter((leg) => leg.platform === "linux").map((leg) => leg.key), ["linux-x64", "linux-arm64"], label);
    NodeAssert.ok(!xbuildLegs.some((leg) => leg.platform === "windows") || !signing, "no Windows cross-build in this run while signing " + label);
    NodeAssert.ok(xbuildLegs.some((leg) => leg.key === "linux-arm64"), label);

    const context = { vars, outputs };
    NodeAssert.equal(evalWorkflowExpression(jobField(windows, "    ", "if"), context, true), signing, "windows_signpath runs exactly when signing " + label);
    const xbuildScheduled = evalWorkflowExpression(jobField(xbuild, "    ", "if"), context, true) === true;
    for (const leg of desktopLegs) {
      const key = String(leg.key);
      const prebuilt = evalWorkflowExpression(jobField(desktop, "      ", "HOST_PREBUILT"), { vars, matrix: leg });
      const xbuildLeg = xbuildLegs.find((candidate) => candidate.key === key);
      // Never wait for a cross-build that is not scheduled, and never cross-build a leg that then builds natively.
      NodeAssert.equal(prebuilt === "true", xbuildScheduled && xbuildLeg !== undefined, key + " " + label);
      const desktopRunsOn = evalWorkflowExpression(jobField(desktop, "    ", "runs-on"), { vars, matrix: leg });
      if (leg.platform === "windows") NodeAssert.ok(isGithubHosted(desktopRunsOn), key + " desktop leg must be GitHub-hosted " + label);
      if (prebuilt !== "true" || !xbuildLeg) continue;
      // The leg waits for and unpacks exactly the parts its cross-build is split into.
      const parts = xbuildLegs.filter((candidate) => candidate.key === key);
      NodeAssert.deepEqual(String(leg.xbuild_parts ?? "").split(" ").filter(Boolean), parts.map((part) => String(part.part)), key + " " + label);
      NodeAssert.ok(XBUILD_PART_SETS.some((set) => set.join(" ") === parts.map((part) => part.part).join(" ")), key + " " + label);
      for (const part of parts) {
        const xbuildRunsOn = evalWorkflowExpression(jobField(xbuild, "    ", "runs-on"), { vars, matrix: part });
        NodeAssert.deepEqual(xbuildRunsOn, LIDGE_LABELS, key + " cross-build runs on lidge in the release run " + label);
        const xbuildTimeout = Number(evalWorkflowExpression(jobField(xbuild, "    ", "timeout-minutes"), { vars, matrix: part }));
        const waitMinutes = Number(evalWorkflowExpression(jobField(desktop, "      ", "XBUILD_WAIT_MINUTES"), { vars, matrix: leg }));
        NodeAssert.ok(xbuildTimeout > 0 && waitMinutes >= xbuildTimeout, key + " waits " + waitMinutes + " min for a " + xbuildTimeout + "-min cross-build " + label);
      }
    }
  }
});

NodeTest.test("goat2-release.yml cannot submit SignPath requests: its run has self-hosted jobs", () => {
  const releaseYml = NodeFS.readFileSync(RELEASE_YML_URL, "utf8");
  NodeAssert.doesNotMatch(releaseYml, /signpath\/github-action-submit-signing-request/iu);
  NodeAssert.doesNotMatch(releaseYml, /SIGNPATH_API_TOKEN/u);
  NodeAssert.doesNotMatch(releaseYml, /windows-signing\.ts/u);
  NodeAssert.doesNotMatch(releaseYml, /--windows-stage-dir/u);
  // And it does have them: the reason for the separate run.
  NodeAssert.match(releaseJobBlock(releaseYml, "desktop_mac"), /\n    runs-on: \[self-hosted, macOS, ARM64, goat, mac-studio\]\n/);
});

NodeTest.test("promoted Nightly verifier invocations use Node and Windows binds the promoted tag into check-parent", () => {
  const releaseYml = NodeFS.readFileSync(RELEASE_YML_URL, "utf8");
  const windowsYml = NodeFS.readFileSync(WINDOWS_YML_URL, "utf8");
  const calls = [...`${releaseYml}\n${windowsYml}`.matchAll(/verify_args=\(scripts\/release\/verify-nightly-release\.ts[\s\S]*?node "\$\{verify_args\[@\]\}"/g)];
  NodeAssert.equal(calls.length, 3);
  NodeAssert.doesNotMatch(`${releaseYml}\n${windowsYml}`, /\n\s+"\$\{verify_args\[@\]\}"/);
  const prepare = workflowJobs(windowsYml).get("prepare") ?? "";
  const check = jobSteps(prepare).get("Check the requesting release run") ?? "";
  NodeAssert.match(check, /PROMOTED_NIGHTLY_TAG: \$\{\{ steps\.request\.outputs\.promoted_nightly_tag \}\}/);
});

NodeTest.test("goat2-windows-release.yml: dispatch-only, and every job runs on a GitHub-hosted runner", () => {
  const windowsYml = NodeFS.readFileSync(WINDOWS_YML_URL, "utf8");
  NodeAssert.doesNotMatch(windowsYml, /self-hosted|lidge|mac-studio/iu, "no self-hosted runner, label or step anywhere in the file");
  const on = windowsYml.slice(windowsYml.indexOf("\non:\n") + 1, windowsYml.indexOf("\npermissions:\n"));
  NodeAssert.match(on, /^on:\n  workflow_dispatch:\n    inputs:\n/);
  NodeAssert.deepEqual([...on.matchAll(/^  ([a-z_]+):$/gmu)].map((m) => m[1]), ["workflow_dispatch"], "workflow_dispatch is the only trigger (no push, pull_request or workflow_call)");
  const inputs = [...on.matchAll(/\n      ([a-z_]+):\n/g)].map((m) => m[1]);
  NodeAssert.deepEqual(inputs, ["sha", "tag", "version", "channel", "dry_run", "parent_run_id", "request_id", "nightly_tag"]);
  NodeAssert.match(windowsYml, /\npermissions:\n  contents: read\n\njobs:\n/);
  NodeAssert.match(windowsYml, /\nrun-name: GOAT 2 Windows \$\{\{ inputs\.tag \}\} \[\$\{\{ inputs\.request_id \}\}\]\n/);
  NodeAssert.doesNotMatch(windowsYml, /: write\b/u, "no job of the signing run gets a write permission");

  const jobs = workflowJobs(windowsYml);
  NodeAssert.deepEqual([...jobs.keys()], ["prepare", "third_party_notices", "host_xbuild", "desktop_windows"]);
  NodeAssert.match(jobField(jobs.get("prepare") ?? "", "    ", "if"), /^github\.repository == 'goat-si\/goat'$/);
  for (const [id, block] of jobs) {
    const runsOn = jobField(block, "    ", "runs-on");
    const legs = block.includes("\n        include:\n") ? matrixInclude(block) : [{}];
    for (const leg of legs) {
      for (const hosted of ["on", "off", ""]) {
        const vars = { LIDGE_RUNNERS: "on", GOAT2_SIGNPATH_ENABLED: "on", GOAT2_WINDOWS_HOSTED_XBUILD: hosted };
        NodeAssert.ok(isGithubHosted(evalWorkflowExpression(runsOn, { vars, matrix: leg })), id + " " + JSON.stringify(leg) + " must run on a GitHub-hosted runner");
      }
    }
    // Every job's run-time steps come from this repository at the dispatched commit or from pinned actions.
    for (const uses of block.matchAll(/\n\s+uses: (\S+)/g)) NodeAssert.match(uses[1] ?? "", /^(?:\.\/|[\w.-]+\/[\w.-]+(?:\/[\w.-]+)*@[0-9a-f]{40}$)/, id + " " + uses[1]);
  }
  const xbuild = jobs.get("host_xbuild") ?? "";
  const desktop = jobs.get("desktop_windows") ?? "";
  NodeAssert.equal(jobField(xbuild, "    ", "runs-on"), "ubuntu-24.04");
  // Two parallel cross-build jobs per target, part host (goat2-host.exe) and part aux (the other three); each leg waits
  // for both.
  NodeAssert.deepEqual(matrixInclude(xbuild).map((leg) => [leg.key, leg.part]), [["win-x64", "host"], ["win-x64", "aux"], ["win-arm64", "host"], ["win-arm64", "aux"]]);
  NodeAssert.deepEqual(matrixInclude(desktop).map((leg) => [leg.key, leg.runner, leg.xbuild_parts]), [["win-x64", "windows-2025", "host aux"], ["win-arm64", "windows-11-arm", "host aux"]]);
  NodeAssert.match(jobField(desktop, "    ", "needs"), /^\[prepare, third_party_notices\]$/);
  NodeAssert.equal(jobField(jobs.get("third_party_notices") ?? "", "    ", "runs-on"), "ubuntu-24.04");
  NodeAssert.equal(jobField(xbuild, "    ", "name"), "Cross-build host ${{ matrix.key }} (${{ matrix.part }})");
  NodeAssert.equal(jobField(desktop, "          ", "XBUILD_JOB"), "Cross-build host ${{ matrix.key }}");
  NodeAssert.equal(jobField(desktop, "      ", "XBUILD_PARTS"), "${{ matrix.xbuild_parts }}");
  for (const hosted of ["on", "off", ""]) {
    const vars = { LIDGE_RUNNERS: "", GOAT2_SIGNPATH_ENABLED: "on", GOAT2_WINDOWS_HOSTED_XBUILD: hosted };
    const scheduled = evalWorkflowExpression(jobField(xbuild, "    ", "if"), { vars }, true) === true;
    NodeAssert.equal(scheduled, hosted !== "off");
    for (const leg of matrixInclude(desktop)) {
      NodeAssert.equal(evalWorkflowExpression(jobField(desktop, "      ", "HOST_PREBUILT"), { vars, matrix: leg }) === "true", scheduled, hosted);
    }
  }

  // The three SignPath requests, each pinned, and the evidence after them: count, handoff, uploads, then the gate.
  const steps = [...jobSteps(desktop).entries()];
  const names = steps.map(([name]) => name);
  const submits = steps.filter(([, text]) => text.includes("uses: " + SIGNPATH_SUBMIT_ACTION));
  NodeAssert.deepEqual(submits.map(([, text]) => /artifact-configuration-slug: (\S+)/.exec(text)?.[1]), ["windows-binaries", "windows-desktop-exe", "windows-installer"]);
  for (const [, text] of submits) NodeAssert.match(text, /\n          api-token: \$\{\{ secrets\.SIGNPATH_API_TOKEN \}\}\n/);
  NodeAssert.equal((windowsYml.match(/SIGNPATH_API_TOKEN/g) ?? []).length, 4, "the token reaches the three submit steps and the plan's presence check only");
  const tail = names.slice(names.indexOf("Verify platform desktop and server release"));
  NodeAssert.deepEqual(tail, [
    "Verify platform desktop and server release",
    "Count the SignPath signatures",
    "Write the Windows handoff manifest",
    "Upload platform release assets",
    "Upload platform verification reports",
    "Upload the Windows handoff manifest",
    "Audit Electron fuses 7/7 on the signed desktop exe",
    "Fail when SignPath did not sign every part",
  ]);
  // Post-sign fuse audit: after the uploads (evidence kept), on the exe SignPath returned, enforced exactly when
  // windows-signing.ts isSigningEnforced says so (GOAT2_SIGNPATH_ENABLED, GOAT2_SIGNPATH_REQUIRED, DRY_RUN).
  const fuseAudit = jobSteps(desktop).get("Audit Electron fuses 7/7 on the signed desktop exe") ?? "";
  NodeAssert.match(fuseAudit, /\n        if: steps\.signpath_plan\.outputs\.mode == 'sign'\n/);
  NodeAssert.doesNotMatch(fuseAudit, /continue-on-error/);
  NodeAssert.match(fuseAudit, /\n          GOAT2_SIGNPATH_ENABLED: \$\{\{ vars\.GOAT2_SIGNPATH_ENABLED \}\}\n/);
  NodeAssert.match(fuseAudit, /\n          GOAT2_SIGNPATH_REQUIRED: \$\{\{ vars\.GOAT2_SIGNPATH_REQUIRED \}\}\n/);
  NodeAssert.match(fuseAudit, /audit-electron-fuses\.ts --platform windows --app "\$RUNNER_TEMP\/ws\/app\/\$APP_EXE" \\\n\s+--signing-from-env --trust "\$SIGNPATH_TRUST"/);
  NodeAssert.match(fuseAudit, /\n          exit "\$status"$/);
  NodeAssert.match(String(jobField(desktop, "      ", "DRY_RUN")), /needs\.prepare\.outputs\.dry_run/, "DRY_RUN reaches every step from the job");
  const gate = jobSteps(desktop).get("Fail when SignPath did not sign every part") ?? "";
  NodeAssert.match(gate, /\n        if: steps\.signpath_result\.outputs\.blocking == 'true'\n/);
  NodeAssert.doesNotMatch(gate, /continue-on-error/);
  const result = jobSteps(desktop).get("Count the SignPath signatures") ?? "";
  NodeAssert.match(result, /\n        id: signpath_result\n/);
  NodeAssert.match(result, /node scripts\/release\/windows-signing\.ts result/);
  NodeAssert.match(result, /\n          GOAT2_SIGNPATH_REQUIRED: \$\{\{ vars\.GOAT2_SIGNPATH_REQUIRED \}\}\n/);
});

// The Windows legs exist twice (release run with signing off, Windows run with it on). Shared steps must not drift:
// a step whose name both jobs use carries the same text, except the few that differ for a stated reason.
const SHARED_STEP_EXCEPTIONS = new Map<string, string>([
  ["Checkout tagged commit", "desktop_other fetches full history on linux-x64 for ancestral release-tag upgrade checks; desktop_windows only builds Windows legs"],
  ["Package platform desktop and server release", "the Windows run keeps the NSIS stage for signing (--windows-stage-dir)"],
  ["Verify platform desktop and server release", "the Windows run checks Authenticode on the parts SignPath signed"],
]);

NodeTest.test("goat2-windows-release.yml: shared steps stay identical to goat2-release.yml's", () => {
  const releaseJobs = workflowJobs(NodeFS.readFileSync(RELEASE_YML_URL, "utf8"));
  const windowsJobs = workflowJobs(NodeFS.readFileSync(WINDOWS_YML_URL, "utf8"));
  const pairs: Array<[string, string, string[]]> = [
    ["desktop_other", "desktop_windows", [
      "Checkout tagged commit", "Choose the release LTO for this channel", "Install workspace dependencies", "Build Rust host binaries", "Build Pen 2 node (goat2-pen)",
      "Build web, desktop, and stage helpers", "Fetch server runtime", "Fetch pinned cua-driver",
      "Wait for the cross-built host binaries", "Download the cross-built host binaries", "Unpack the cross-built host binaries",
      "Probe the staged speech engine", "Upload platform release assets", "Upload platform verification reports",
    ]],
    ["host_xbuild", "host_xbuild", [
      "Checkout tagged commit", "Install pinned cargo-xwin and the LLVM tools path", "Windows target flags (static CRT, clang-cl prefix maps)",
      "Compile aarch64 Windows C with the clang driver", "Choose the release LTO for this channel", "Build Rust host binaries", "Upload the build timings",
      "Check and bundle the host binaries", "Upload the host binaries",
    ]],
  ];
  for (const [releaseId, windowsId, required] of pairs) {
    const releaseSteps = jobSteps(releaseJobs.get(releaseId) ?? "");
    const windowsSteps = jobSteps(windowsJobs.get(windowsId) ?? "");
    for (const name of required) {
      NodeAssert.ok(releaseSteps.has(name) && windowsSteps.has(name), releaseId + "/" + windowsId + " both need step " + name);
    }
    for (const [name, text] of windowsSteps) {
      const counterpart = releaseSteps.get(name);
      if (counterpart === undefined || (releaseId === "desktop_other" && SHARED_STEP_EXCEPTIONS.has(name))) continue;
      NodeAssert.equal(text, counterpart, windowsId + " step \"" + name + "\" drifted from " + releaseId);
    }
  }
  for (const name of SHARED_STEP_EXCEPTIONS.keys()) {
    NodeAssert.ok(jobSteps(releaseJobs.get("desktop_other") ?? "").has(name) && jobSteps(windowsJobs.get("desktop_windows") ?? "").has(name), name);
  }
});

NodeTest.test("hosted Windows waits cover the cross-build, signing and parent handoff", () => {
  const jobs = workflowJobs(NodeFS.readFileSync(WINDOWS_YML_URL, "utf8"));
  const desktop = jobs.get("desktop_windows") ?? "";
  const parent = releaseJobBlock(NodeFS.readFileSync(RELEASE_YML_URL, "utf8"), "windows_signpath");
  const timeout = (job: string) => Number(jobField(job, "    ", "timeout-minutes"));
  const build = timeout(jobs.get("host_xbuild") ?? "");
  const wait = Number(jobField(desktop, "      ", "XBUILD_WAIT_MINUTES"));
  const signing = [...jobSteps(desktop).values()]
    .filter((step) => step.includes("uses: " + SIGNPATH_SUBMIT_ACTION))
    .reduce((sum, step) => sum + Number(jobField(step, "        ", "timeout-minutes")), 0);
  const poll = jobSteps(parent).get("Wait for the Windows run") ?? "";
  const parentWait = Number(/deadline=\$\(\(SECONDS \+ (\d+) \* 60\)\)/u.exec(poll)?.[1]);
  NodeAssert.equal(build, 110);
  NodeAssert.ok(wait >= build + 5, "allow for runner startup and polling");
  NodeAssert.ok(timeout(desktop) >= wait + signing + 45, "leave time for setup, packaging and uploads");
  NodeAssert.ok(parentWait > timeout(jobs.get("prepare") ?? "") + timeout(desktop), "allow for child queueing");
  NodeAssert.ok(timeout(parent) > parentWait, "allow for dispatch and handoff");
});

NodeTest.test("goat2-release.yml: windows_signpath dispatches, checks and hands the Windows run to assemble", () => {
  const releaseYml = NodeFS.readFileSync(RELEASE_YML_URL, "utf8");
  const windows = releaseJobBlock(releaseYml, "windows_signpath");
  const assemble = releaseJobBlock(releaseYml, "assemble");
  NodeAssert.equal(jobField(windows, "    ", "runs-on"), "ubuntu-24.04");
  NodeAssert.match(jobField(windows, "    ", "needs"), /^\[prepare\]$/);
  NodeAssert.match(windows, /\n    permissions:\n      contents: read\n(?:      #.*\n)*      actions: write\n    outputs:\n/);
  NodeAssert.match(windows, /\n      signpath_signed_count: \$\{\{ steps\.count\.outputs\.signpath_signed_count \}\}\n/);
  NodeAssert.ok(Number(jobField(windows, "    ", "timeout-minutes")) <= 360, "within a hosted job's 6-hour limit");
  const steps = jobSteps(windows);
  const dispatch = steps.get("Dispatch the GitHub-hosted Windows run") ?? "";
  NodeAssert.match(dispatch, /return_run_details: true/);
  NodeAssert.match(dispatch, /actions\/workflows\/goat2-windows-release\.yml\/dispatches/);
  NodeAssert.match(steps.get("Choose the Windows run's ref") ?? "", /node scripts\/release\/windows-handoff\.ts dispatch-ref/);
  NodeAssert.match(steps.get("Check the Windows run") ?? "", /node scripts\/release\/windows-handoff\.ts check-child/);
  NodeAssert.match(steps.get("Verify the Windows handoff manifests") ?? "", /node scripts\/release\/windows-handoff\.ts verify/);
  NodeAssert.match(steps.get("Count the SignPath signatures") ?? "", /node scripts\/release\/windows-handoff\.ts count/);
  NodeAssert.match(steps.get("Fail when SignPath did not sign all six parts") ?? "", /\n        if: steps\.count\.outputs\.blocking == 'true'\n/);
  NodeAssert.match(steps.get("Cancel the Windows run") ?? "", /\n        if: \$\{\{ !success\(\) && steps\.dispatch\.outputs\.run_id != '' \}\}\n/);
  for (const key of ["win-x64", "win-arm64"]) {
    for (const kind of ["assets", "reports", "handoff"]) {
      const download = [...steps.values()].find((text) => text.includes("\n          name: " + key + "-" + kind + "\n") && text.includes("download-artifact"));
      NodeAssert.ok(download, "downloads " + key + "-" + kind);
      NodeAssert.match(download, /\n          run-id: \$\{\{ steps\.dispatch\.outputs\.run_id \}\}(?:\n|$)/);
      NodeAssert.match(download, /\n          github-token: \$\{\{ github\.token \}\}(?:\n|$)/);
    }
    for (const kind of ["assets", "reports"]) {
      NodeAssert.ok([...steps.values()].some((text) => text.includes("upload-artifact") && text.includes("\n          name: " + key + "-" + kind + "\n")), "hands " + key + "-" + kind + " to assemble");
    }
  }
  // The gate runs before the hand-over: a refused dry run never offers Windows files to assemble.
  const names = [...steps.keys()];
  NodeAssert.ok(names.indexOf("Fail when SignPath did not sign all six parts") < names.findIndex((name) => name.startsWith("Hand ")), names.join(" | "));

  NodeAssert.match(jobField(assemble, "    ", "needs"), /\bwindows_signpath\b/);
  const condition = jobField(assemble, "    ", "if");
  // A plain YAML scalar cannot start with "!" (a tag), so the condition is wrapped in ${{ }}.
  NodeAssert.match(condition, /^\$\{\{ !cancelled\(\) && /);
  const vars = { LIDGE_RUNNERS: "on", GOAT2_SIGNPATH_ENABLED: "on" };
  const cases: Array<[string, string, Record<string, string>, boolean]> = [
    ["windows-run", "success", {}, true],
    ["windows-run", "skipped", {}, false],
    ["windows-run", "failure", {}, false],
    ["windows-run", "cancelled", {}, false],
    ["release-run", "skipped", {}, true],
    ["release-run", "success", {}, true],
    ["release-run", "skipped", { desktop_other: "failure" }, false],
    ["windows-run", "success", { desktop_mac: "failure" }, false],
    ["windows-run", "success", { verify_linux_old_distro: "skipped" }, false],
  ];
  for (const [route, result, others, expected] of cases) {
    const value = evalWorkflowExpression(condition, { vars, outputs: { windows_route: route }, results: { windows_signpath: result, ...others } }, true);
    NodeAssert.equal(value, expected, route + " windows_signpath=" + result + " " + JSON.stringify(others));
  }
});

NodeTest.test("the Windows run signs only what a waiting goat2-release.yml run asked for (request record, live parent job)", () => {
  const releaseYml = NodeFS.readFileSync(RELEASE_YML_URL, "utf8");
  const windowsYml = NodeFS.readFileSync(WINDOWS_YML_URL, "utf8");
  const signpathJob = releaseJobBlock(releaseYml, "windows_signpath");
  // The child looks for the parent's job by this name (scripts/release/windows-handoff.ts WINDOWS_SIGNPATH_JOB_NAME).
  const handoffSource = NodeFS.readFileSync(new URL("./windows-handoff.ts", import.meta.url), "utf8");
  const jobName = /export const WINDOWS_SIGNPATH_JOB_NAME = "([^"]+)";/.exec(handoffSource)?.[1];
  NodeAssert.equal(jobField(signpathJob, "    ", "name"), jobName);

  const parentSteps = [...jobSteps(signpathJob).keys()];
  const record = parentSteps.indexOf("Record the Windows signing request");
  const upload = parentSteps.indexOf("Upload the Windows signing request");
  const dispatch = parentSteps.indexOf("Dispatch the GitHub-hosted Windows run");
  NodeAssert.ok(record >= 0 && record < upload && upload < dispatch, parentSteps.join(" | "));
  const uploadStep = jobSteps(signpathJob).get("Upload the Windows signing request") ?? "";
  NodeAssert.match(uploadStep, /\n          name: windows-signing-request-\$\{\{ github\.run_id \}\}-\$\{\{ github\.run_attempt \}\}\n/);
  NodeAssert.match(signpathJob, /\n      REQUEST_ID: \$\{\{ github\.run_id \}\}-\$\{\{ github\.run_attempt \}\}\n/);

  const prepare = workflowJobs(windowsYml).get("prepare") ?? "";
  const prepareSteps = jobSteps(prepare);
  const download = prepareSteps.get("Download the release run's signing request") ?? "";
  NodeAssert.match(download, /\n          name: windows-signing-request-\$\{\{ steps\.request\.outputs\.request_id \}\}\n/);
  NodeAssert.match(download, /\n          run-id: \$\{\{ steps\.request\.outputs\.parent_run_id \}\}\n/);
  const check = prepareSteps.get("Check the requesting release run") ?? "";
  NodeAssert.match(check, /check-parent --run-json "\$RUNNER_TEMP\/parent-run\.json" \\\n\s+--jobs-json "\$RUNNER_TEMP\/parent-jobs\.json" --request-json "\$RUNNER_TEMP\/request\/windows-signing-request\.json"/);
  NodeAssert.match(check, /PROMOTED_NIGHTLY_TAG: \$\{\{ steps\.request\.outputs\.promoted_nightly_tag \}\}/);
  const prepareNames = [...prepareSteps.keys()];
  NodeAssert.ok(prepareNames.indexOf("Check the request") < prepareNames.indexOf("Download the release run's signing request"));

  // Each leg asks SignPath only while the parent still waits.
  const legNames = [...jobSteps(workflowJobs(windowsYml).get("desktop_windows") ?? "").keys()];
  const recheck = legNames.indexOf("Check the release run still waits for this build");
  NodeAssert.ok(recheck >= 0 && recheck < legNames.indexOf("Plan Windows signing"), legNames.join(" | "));
  // And again before each later request: between two SignPath submissions there is a fresh re-check.
  const legSteps = [...jobSteps(workflowJobs(windowsYml).get("desktop_windows") ?? "").entries()];
  let lastCheck = -1;
  let lastSubmit = -1;
  legSteps.forEach(([name, text], index) => {
    if (name.startsWith("Check the release run still waits")) lastCheck = index;
    if (text.includes("uses: " + SIGNPATH_SUBMIT_ACTION)) {
      NodeAssert.ok(lastCheck > lastSubmit, name + " needs a re-check of the release run after the previous request");
      lastSubmit = index;
    }
  });

  // A failed Windows run is counted before this job fails; a leg may be missing only then.
  const steps = jobSteps(signpathJob);
  NodeAssert.match(steps.get("Check the Windows run") ?? "", /\n        id: check\n/);
  for (const [name, text] of steps) {
    if (name.startsWith("Download Windows ")) NodeAssert.match(text, /\n        continue-on-error: \$\{\{ steps\.check\.outputs\.conclusion != 'success' \}\}\n/, name);
    else NodeAssert.doesNotMatch(text, /continue-on-error/, name);
  }
  NodeAssert.match(steps.get("Count the SignPath signatures") ?? "", /elif \[ "\$CHILD_CONCLUSION" != "success" \]; then\n\s+legs\+=\(--missing "\$key"\)/);
  NodeAssert.match(steps.get("Fail when the Windows run failed") ?? "", /\n        if: steps\.check\.outputs\.conclusion != 'success'\n/);
  const names = [...steps.keys()];
  NodeAssert.ok(names.indexOf("Count the SignPath signatures") < names.indexOf("Fail when the Windows run failed"));
  NodeAssert.ok(names.indexOf("Fail when the Windows run failed") < names.findIndex((name) => name.startsWith("Hand ")));
});

// The Windows release cross-build cache: ci.yml warm-windows-xbuild-cache saves it on goat2 (a tag run restores only
// caches of the default branch), host_xbuild restores it on nightly with the same key, and stable restores nothing.
NodeTest.test("Windows cross-build cache: ci.yml warms it on goat2 with the release key, nightly restores it, stable builds cold", () => {
  const ciYml = NodeFS.readFileSync(CI_YML_URL, "utf8");
  const windowsYml = NodeFS.readFileSync(WINDOWS_YML_URL, "utf8");
  const releaseYml = NodeFS.readFileSync(RELEASE_YML_URL, "utf8");
  const warmer = workflowJobs(ciYml).get("warm-windows-xbuild-cache") ?? "";
  const xbuild = workflowJobs(windowsYml).get("host_xbuild") ?? "";
  NodeAssert.ok(warmer, "ci.yml has job warm-windows-xbuild-cache");
  NodeAssert.equal(jobField(warmer, "    ", "runs-on"), "ubuntu-24.04");
  NodeAssert.match(jobField(warmer, "    ", "if"), /github\.event_name == 'workflow_dispatch' && inputs\.lane == 'warm-hosted-cache' && github\.ref == 'refs\/heads\/goat2' \}\}$/);
  for (const yml of [ciYml, windowsYml]) NodeAssert.doesNotMatch(yml, /\nenv:\n/, "no workflow-level env reaches the cache key");

  // The same targets, flags and C driver; one warm job per target builds part all (the dependencies of both parts).
  const target = (leg: MatrixLeg) => JSON.stringify([leg.key, leg.platform, leg.rust_target, leg.xwin_args, leg.c_driver ?? ""]);
  NodeAssert.deepEqual(matrixInclude(warmer).map(target), [...new Set(matrixInclude(xbuild).map(target))]);
  NodeAssert.deepEqual(matrixInclude(warmer).map((leg) => leg.part), ["all", "all"]);

  // The same hashed env and the same steps, in order, between checkout and the cache (and the same build command).
  const hashed = (block: string) => [...jobEnv(block)].filter(([name]) => RUST_CACHE_ENV_PREFIXES.some((prefix) => name.startsWith(prefix)));
  NodeAssert.deepEqual(hashed(warmer), hashed(xbuild));
  NodeAssert.deepEqual(hashed(xbuild).map(([name]) => name), ["RUST_TARGET", "CARGO_INCREMENTAL"]);
  NodeAssert.equal(jobEnv(warmer).get("CHANNEL"), "nightly");
  NodeAssert.equal(jobEnv(xbuild).get("CHANNEL"), "${{ needs.prepare.outputs.channel }}");
  const releaseSteps = [...jobSteps(xbuild)];
  const warmSteps = [...jobSteps(warmer)];
  const releaseCache = releaseSteps.findIndex(([name]) => name === "Restore the Rust build cache");
  const warmCache = warmSteps.findIndex(([name]) => name === "Warm the Rust build cache");
  NodeAssert.ok(releaseCache > 1 && warmCache > 1);
  NodeAssert.deepEqual(warmSteps.slice(1, warmCache), releaseSteps.slice(1, releaseCache), "steps between checkout and the cache");
  for (const name of ["Remove toolchains other than the pinned 1.95", "Choose the release LTO for this channel"]) {
    NodeAssert.ok(releaseSteps.slice(1, releaseCache).some(([step]) => step === name), name + " runs before the cache step");
  }
  const normalizeOptionalXwinArgs = (text: string) => text.replaceAll('${xwin_args[@]+"${xwin_args[@]}"}', '"${xwin_args[@]}"');
  NodeAssert.equal(
    normalizeOptionalXwinArgs(jobSteps(warmer).get("Build Rust host binaries") ?? ""),
    normalizeOptionalXwinArgs(jobSteps(xbuild).get("Build Rust host binaries") ?? ""),
  );

  const releaseRust = releaseSteps[releaseCache]?.[1] ?? "";
  const warmRust = warmSteps[warmCache]?.[1] ?? "";
  NodeAssert.match(stepUses(releaseRust), /^Swatinem\/rust-cache@[0-9a-f]{40}$/);
  NodeAssert.equal(stepUses(warmRust), stepUses(releaseRust));
  const releaseWith = stepWith(releaseRust);
  const warmWith = stepWith(warmRust);
  NodeAssert.equal(releaseWith.get("save-if"), "false", "a release run never saves");
  NodeAssert.equal(warmWith.get("save-if"), "${{ github.ref == 'refs/heads/goat2' }}");
  releaseWith.delete("save-if");
  warmWith.delete("save-if");
  NodeAssert.deepEqual([...warmWith], [...releaseWith]);
  NodeAssert.deepEqual([...releaseWith], [["shared-key", "goat2-release-xbuild-v2-${{ matrix.key }}-nightly"], ["add-job-id-key", "false"], ["cache-bin", "false"]]);

  const releaseXwin = jobSteps(xbuild).get("Restore the MSVC CRT and Windows SDK") ?? "";
  const warmXwin = jobSteps(warmer).get("Warm the MSVC CRT and Windows SDK") ?? "";
  NodeAssert.match(stepUses(releaseXwin), /^actions\/cache\/restore@[0-9a-f]{40}$/, "a release run restores and never saves");
  NodeAssert.match(stepUses(warmXwin), /^actions\/cache@[0-9a-f]{40}$/);
  NodeAssert.equal(stepUses(releaseXwin).split("@")[1], stepUses(warmXwin).split("@")[1]);
  // Only XWIN_CACHE_DIR/xwin (CRT, SDK and the DONE mark): cargo-xwin 0.24.2 fails on a restored clang-cl symlink whose
  // target moved, and the key is the release cross-build's own (setup-cargo-xwin writes xwin-cache-v0.24.2-*).
  NodeAssert.deepEqual([...stepWith(releaseXwin)], [["path", "${{ runner.temp }}/xwin-cache/xwin"], ["key", "goat2-release-xwin-v0.24.2-${{ matrix.rust_target }}"]]);
  const githubDir = new URL("../../.github/", import.meta.url);
  const keyUsers = (NodeFS.readdirSync(githubDir, { recursive: true }) as string[])
    .filter((name) => /\.ya?ml$/.test(name) && NodeFS.readFileSync(new URL(name, githubDir), "utf8").includes("goat2-release-xwin-"))
    .map((name) => name.split(NodePath.sep).join("/")).sort();
  NodeAssert.deepEqual(keyUsers, ["workflows/ci.yml", "workflows/goat2-windows-release.yml"], "no other job writes or reads the release CRT/SDK cache");
  NodeAssert.deepEqual([...stepWith(warmXwin)], [...stepWith(releaseXwin)]);
  NodeAssert.match(jobSteps(xbuild).get("Install pinned cargo-xwin and the LLVM tools path") ?? "", /\n\s+echo "XWIN_CACHE_DIR=\$RUNNER_TEMP\/xwin-cache" >> "\$GITHUB_ENV"\n/);
  const releaseNames = releaseSteps.map(([name]) => name);
  NodeAssert.ok(releaseNames.indexOf("Install pinned cargo-xwin and the LLVM tools path") < releaseNames.indexOf("Restore the MSVC CRT and Windows SDK"));
  NodeAssert.ok(releaseNames.indexOf("Restore the MSVC CRT and Windows SDK") < releaseNames.indexOf("Build Rust host binaries"));

  // Nightly restores both; stable, and any other channel, restores nothing.
  const vars = { LIDGE_RUNNERS: "", GOAT2_SIGNPATH_ENABLED: "on" };
  for (const channel of ["nightly", "stable", ""]) {
    for (const step of [releaseRust, releaseXwin]) {
      NodeAssert.equal(evalWorkflowExpression(jobField(step, "        ", "if"), { vars, outputs: { channel } }, true), channel === "nightly", channel);
    }
  }
  // A Windows leg that builds natively (GOAT2_WINDOWS_HOSTED_XBUILD off) restores nothing on stable either; Linux keeps its cache.
  for (const [yml, jobId] of [[releaseYml, "desktop_other"], [windowsYml, "desktop_windows"]] as const) {
    const step = jobSteps(releaseJobBlock(yml, jobId)).get("Restore the Rust build cache") ?? "";
    for (const platform of ["windows", "linux"]) {
      for (const channel of ["nightly", "stable"]) {
        const env = { HOST_PREBUILT: "false", CHANNEL: channel };
        const restored = evalWorkflowExpression(jobField(step, "        ", "if"), { vars, matrix: { platform }, env }, true);
        NodeAssert.equal(restored, channel === "nightly" || platform !== "windows", jobId + " " + platform + " " + channel);
      }
    }
  }
});

// The native Windows release cache: ci.yml warm-windows-native-cache saves it on goat2 on windows-2025 / windows-11-arm
// with the exact Swatinem/rust-cache key that desktop_windows (goat2-windows-release.yml) and desktop_other
// (goat2-release.yml) restore when GOAT2_WINDOWS_HOSTED_XBUILD=off on nightly.
NodeTest.test("Windows native release cache: ci.yml warms it on goat2 with the exact desktop_windows key", () => {
  const ciYml = NodeFS.readFileSync(CI_YML_URL, "utf8");
  const windowsYml = NodeFS.readFileSync(WINDOWS_YML_URL, "utf8");
  const releaseYml = NodeFS.readFileSync(RELEASE_YML_URL, "utf8");
  const warmer = workflowJobs(ciYml).get("warm-windows-native-cache") ?? "";
  const desktop = workflowJobs(windowsYml).get("desktop_windows") ?? "";
  const desktopOther = workflowJobs(releaseYml).get("desktop_other") ?? "";
  NodeAssert.ok(warmer, "ci.yml has job warm-windows-native-cache");
  NodeAssert.match(ciYml, /\n        options: \[[^\]]*\bwarm-windows-native-cache\b[^\]]*\]\n/, "workflow_dispatch lane options include warm-windows-native-cache");
  NodeAssert.equal(jobField(warmer, "    ", "runs-on"), "${{ matrix.runner }}");
  NodeAssert.match(
    jobField(warmer, "    ", "if"),
    /github\.event_name == 'workflow_dispatch' && \(inputs\.lane == 'warm-hosted-cache' \|\| inputs\.lane == 'warm-windows-native-cache'\) && github\.ref == 'refs\/heads\/goat2' \}\}$/,
  );

  // Exact same native Windows matrix legs (key, platform, rust_target, runner) as desktop_windows.
  const legKey = (leg: MatrixLeg) => JSON.stringify([leg.key, leg.platform, leg.rust_target, leg.runner]);
  NodeAssert.deepEqual(matrixInclude(warmer).map(legKey), matrixInclude(desktop).map(legKey));
  NodeAssert.deepEqual(
    matrixInclude(warmer).map((leg) => [leg.key, leg.rust_target, leg.runner]),
    [
      ["win-x64", "x86_64-pc-windows-msvc", "windows-2025"],
      ["win-arm64", "aarch64-pc-windows-msvc", "windows-11-arm"],
    ],
  );

  // Exact same Swatinem/rust-cache hashed env vars (only RUST_TARGET; no extra CARGO*/RUST* vars).
  const hashed = (block: string) => [...jobEnv(block)].filter(([name]) => RUST_CACHE_ENV_PREFIXES.some((prefix) => name.startsWith(prefix)));
  NodeAssert.deepEqual(hashed(warmer), hashed(desktop));
  NodeAssert.deepEqual(hashed(warmer).map(([name]) => name), ["RUST_TARGET"]);
  NodeAssert.equal(jobEnv(warmer).get("CHANNEL"), "nightly");
  NodeAssert.equal(jobEnv(desktop).get("CHANNEL"), "${{ needs.prepare.outputs.channel }}");

  // Pre-cache steps match desktop_windows in order and behavior so the toolchain, RUSTFLAGS and LTO key identically.
  const warmSteps = jobSteps(warmer);
  const desktopSteps = jobSteps(desktop);
  const warmNames = [...warmSteps.keys()];
  const desktopNames = [...desktopSteps.keys()];
  const warmCacheIdx = warmNames.indexOf("Warm the Rust build cache");
  const desktopCacheIdx = desktopNames.indexOf("Restore the Rust build cache");
  NodeAssert.ok(warmCacheIdx > 0 && desktopCacheIdx > 0);
  const preCacheOrder = [
    "Exclude build paths from Windows Defender",
    "Setup Rust 1.95",
    "Keep build paths out of Rust binaries",
    "Choose the release LTO for this channel",
    "Remove toolchains other than the pinned 1.95",
  ];
  let prevWarm = -1;
  let prevDesktop = -1;
  for (const name of preCacheOrder) {
    const wi = warmNames.indexOf(name);
    const di = desktopNames.indexOf(name);
    NodeAssert.ok(wi > prevWarm && wi < warmCacheIdx, `warmer step ${name} before cache`);
    NodeAssert.ok(di > prevDesktop && di < desktopCacheIdx, `desktop_windows step ${name} before cache`);
    prevWarm = wi;
    prevDesktop = di;
  }
  NodeAssert.equal(stepScript(warmSteps.get("Exclude build paths from Windows Defender") ?? ""), stepScript(desktopSteps.get("Exclude build paths from Windows Defender") ?? ""));
  NodeAssert.equal(stepUses(warmSteps.get("Setup Rust 1.95") ?? ""), stepUses(desktopSteps.get("Setup Rust 1.95") ?? ""));
  NodeAssert.deepEqual([...stepWith(warmSteps.get("Setup Rust 1.95") ?? "")], [...stepWith(desktopSteps.get("Setup Rust 1.95") ?? "")]);
  NodeAssert.equal(
    jobField((warmSteps.get("Keep build paths out of Rust binaries") ?? "") + "\n", "        ", "run"),
    jobField((desktopSteps.get("Keep build paths out of Rust binaries") ?? "") + "\n", "        ", "run"),
  );
  NodeAssert.equal(stepScript(warmSteps.get("Choose the release LTO for this channel") ?? ""), stepScript(desktopSteps.get("Choose the release LTO for this channel") ?? ""));
  NodeAssert.equal(
    jobField((warmSteps.get("Remove toolchains other than the pinned 1.95") ?? "") + "\n", "        ", "run"),
    jobField((desktopSteps.get("Remove toolchains other than the pinned 1.95") ?? "") + "\n", "        ", "run"),
  );

  // Exact same pinned Swatinem/rust-cache action and with: inputs across warmer, desktop_windows and desktop_other.
  const warmCache = warmSteps.get("Warm the Rust build cache") ?? "";
  const desktopCache = desktopSteps.get("Restore the Rust build cache") ?? "";
  const otherCache = jobSteps(desktopOther).get("Restore the Rust build cache") ?? "";
  NodeAssert.match(stepUses(desktopCache), /^Swatinem\/rust-cache@[0-9a-f]{40}$/);
  NodeAssert.equal(stepUses(warmCache), stepUses(desktopCache));
  NodeAssert.equal(stepUses(otherCache), stepUses(desktopCache));
  const expectedWith: Array<[string, string]> = [
    ["shared-key", "goat2-release-v2-${{ matrix.key }}"],
    ["add-job-id-key", "false"],
    ["cache-bin", "false"],
    ["save-if", "${{ github.ref == 'refs/heads/goat2' }}"],
  ];
  NodeAssert.deepEqual([...stepWith(warmCache)], expectedWith);
  NodeAssert.deepEqual([...stepWith(desktopCache)], expectedWith);
  NodeAssert.deepEqual([...stepWith(otherCache)], expectedWith);

  // Build steps run after cache and build host binaries + goat2-pen-rust.exe.
  const hostIdx = warmNames.indexOf("Build Rust host binaries");
  const penIdx = warmNames.indexOf("Build Rust Pen 2 node (goat2-pen-rust)");
  NodeAssert.ok(hostIdx > warmCacheIdx && penIdx > hostIdx);
  const hostBuild = warmSteps.get("Build Rust host binaries") ?? "";
  NodeAssert.match(hostBuild, /cargo build --release --locked/);
  NodeAssert.match(hostBuild, /--features goat2-host\/semantic-onnx-dynamic/);
  NodeAssert.match(hostBuild, /-p goat2-acp-mcp-bridge/);
  NodeAssert.match(hostBuild, /-p goat2-screen-cell/);
  NodeAssert.match(warmSteps.get("Build Rust Pen 2 node (goat2-pen-rust)") ?? "", /scripts\/release\/build-pen-rust\.sh.*--target "\$RUST_TARGET".*goat2-pen-rust\.exe/s);
});

NodeTest.test("windows-release-cache-refresh.yml runs exactly while nightly Windows legs build natively", { skip: HAS_JQ ? false : "jq is not installed" }, () => {
  const releaseYml = NodeFS.readFileSync(RELEASE_YML_URL, "utf8");
  const refresh = releaseJobBlock(NodeFS.readFileSync(new URL("../../.github/workflows/windows-release-cache-refresh.yml", import.meta.url), "utf8"), "refresh");
  const repositoryGuard = "github.repository == 'goat-si/goat' && ";
  const condition = jobField(refresh, "    ", "if");
  NodeAssert.ok(condition.includes(repositoryGuard));
  const windowsRun = releaseJobBlock(NodeFS.readFileSync(WINDOWS_YML_URL, "utf8"), "desktop_windows");
  const releaseRun = releaseJobBlock(releaseYml, "desktop_other");
  const seen = new Set<boolean>();
  for (const settings of RELEASE_VAR_SETTINGS) {
    for (const hosted of ["on", "off", ""]) {
      const vars = { ...settings, GOAT2_WINDOWS_HOSTED_XBUILD: hosted };
      const inReleaseRun = (JSON.parse(chooseReleaseLegs(releaseYml, vars.GOAT2_SIGNPATH_ENABLED)["desktop_other_legs"] ?? "") as MatrixLeg[])
        .filter((leg) => leg.platform === "windows");
      const [job, legs] = inReleaseRun.length > 0 ? [releaseRun, inReleaseRun] : [windowsRun, matrixInclude(windowsRun)];
      const native = legs.some((leg) => evalWorkflowExpression(jobField(job, "      ", "HOST_PREBUILT"), { vars, matrix: leg }) !== "true");
      NodeAssert.equal(evalWorkflowExpression(condition.replace(repositoryGuard, ""), { vars }), native, JSON.stringify(vars));
      seen.add(native);
    }
  }
  NodeAssert.equal(seen.size, 2, "both routes were exercised");
});

NodeTest.test("nightly builds with CARGO_PROFILE_RELEASE_LTO=false; stable keeps Cargo.toml's lto = \"thin\"", () => {
  NodeAssert.match(NodeFS.readFileSync(new URL("../../Cargo.toml", import.meta.url), "utf8"), /\n\[profile\.release\]\nlto = "thin"\n/);
  const ciYml = NodeFS.readFileSync(CI_YML_URL, "utf8");
  const windowsYml = NodeFS.readFileSync(WINDOWS_YML_URL, "utf8");
  const releaseYml = NodeFS.readFileSync(RELEASE_YML_URL, "utf8");
  const jobs: Array<[string, string, string]> = [
    [windowsYml, "host_xbuild", "Build Rust host binaries"],
    [releaseYml, "host_xbuild", "Build Rust host binaries"],
    [ciYml, "warm-windows-xbuild-cache", "Build Rust host binaries"],
    [ciYml, "warm-windows-native-cache", "Warm the Rust build cache"],
    [windowsYml, "desktop_windows", "Restore the Rust build cache"],
    [releaseYml, "desktop_other", "Restore the Rust build cache"],
  ];
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-release-lto-"));
  try {
    for (const [yml, jobId, later] of jobs) {
      const names = [...jobSteps(releaseJobBlock(yml, jobId)).keys()];
      const lto = names.indexOf("Choose the release LTO for this channel");
      NodeAssert.ok(lto >= 0 && lto < names.indexOf(later) && lto < names.indexOf("Build Rust host binaries"), jobId + ": " + names.join(" | "));
      const step = jobSteps(releaseJobBlock(yml, jobId)).get("Choose the release LTO for this channel") ?? "";
      for (const channel of ["nightly", "stable", ""]) {
        const envFile = NodePath.join(dir, "env");
        NodeFS.writeFileSync(envFile, "");
        const result = NodeChild.spawnSync("bash", ["-c", stepScript(step)], { env: { PATH: process.env["PATH"] ?? "", CHANNEL: channel, GITHUB_ENV: envFile }, encoding: "utf8" });
        NodeAssert.equal(result.status, 0, result.stderr);
        NodeAssert.equal(NodeFS.readFileSync(envFile, "utf8"), channel === "nightly" ? "CARGO_PROFILE_RELEASE_LTO=false\n" : "", jobId + " " + channel);
      }
    }
  } finally {
    NodeFS.rmSync(dir, { recursive: true, force: true });
  }
  // Nothing else sets the release LTO: outside comments, two mentions per LTO step (the env line and its log line).
  const ltoSteps = (yml: string) => [...workflowJobs(yml).values()].filter((block) => jobSteps(block).has("Choose the release LTO for this channel")).length;
  for (const yml of [ciYml, windowsYml, releaseYml]) {
    NodeAssert.doesNotMatch(yml, /CARGO_PROFILE_RELEASE_LTO:/);
    const code = yml.split("\n").filter((line) => !/^\s*#/.test(line)).join("\n");
    NodeAssert.equal((code.match(/CARGO_PROFILE_RELEASE_LTO/g) ?? []).length, 2 * ltoSteps(yml));
  }
});

const HAS_SHA256SUM = NodeChild.spawnSync("sha256sum", ["--version"]).status === 0;

NodeTest.test("split cross-build: each part builds and checks its binaries; the leg waits for and unpacks exactly its parts", { skip: HAS_JQ && HAS_SHA256SUM ? false : "jq or sha256sum is not installed" }, () => {
  const windowsJobs = workflowJobs(NodeFS.readFileSync(WINDOWS_YML_URL, "utf8"));
  const xbuildSteps = jobSteps(windowsJobs.get("host_xbuild") ?? "");
  const legSteps = jobSteps(windowsJobs.get("desktop_windows") ?? "");
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-xbuild-parts-"));
  try {
    const stubs = NodePath.join(dir, "stubs");
    NodeFS.mkdirSync(stubs);
    const stub = (name: string, lines: string[]) => NodeFS.writeFileSync(NodePath.join(stubs, name), ["#!/usr/bin/env bash", ...lines, ""].join("\n"), { mode: 0o755 });
    // The Rust Pen 2 node's build (scripts/release/build-pen-rust.sh) also names the version it stamps, and writes its
    // binary (a script that prints that version) where cargo would.
    stub("cargo", [
      "case \" $* \" in",
      "  *' --bin goat2-pen-rust '*)",
      "    printf '%s [GOAT2_PEN_VERSION=%s]\\n' \"$*\" \"$GOAT2_PEN_VERSION\" >> \"$CARGO_LOG\"",
      "    triple=; prev=; for a in \"$@\"; do [ \"$prev\" != --target ] || triple=${a%.2.28}; prev=$a; done",
      "    exe=; case $triple in *-windows-msvc) exe=.exe ;; esac",
      "    mkdir -p \"target/$triple/release\" && printf '#!/bin/sh\\necho \"pen %s\"\\n' \"$GOAT2_PEN_VERSION\" > \"target/$triple/release/goat2-pen-rust$exe\" ;;",
      "  *) printf '%s\\n' \"$*\" >> \"$CARGO_LOG\" ;;",
      "esac",
    ]);
    stub("file", ["echo 'PE32+ executable (console) x86-64, for MS Windows'"]);
    // Every binary imports KERNEL32.dll; the one named in STUB_DYNAMIC_CRT also imports vcruntime140.dll.
    stub("llvm-readobj", [
      "case \"$1\" in",
      "  --coff-imports) echo '  Name: KERNEL32.dll'; [ \"$(basename \"$2\")\" != \"${STUB_DYNAMIC_CRT:-}\" ] || echo '  Name: vcruntime140.dll' ;;",
      "  --coff-resources) echo '  Type: MANIFEST (ID 24)' ;;",
      "esac",
    ]);
    stub("gh", ["cat \"$STUB_JOBS_JSON\""]);
    const PATH = stubs + ":" + (process.env["PATH"] ?? "");
    const run = (step: string, env: Record<string, string>, cwd: string) =>
      NodeChild.spawnSync("bash", ["-c", stepScript(step)], { cwd, env: { PATH, ...env }, encoding: "utf8" });
    // The step runs scripts/release/build-pen-rust.sh from the checkout root.
    NodeFS.mkdirSync(NodePath.join(dir, "scripts", "release"), { recursive: true });
    NodeFS.copyFileSync(new URL("./build-pen-rust.sh", import.meta.url), NodePath.join(dir, "scripts", "release", "build-pen-rust.sh"));
    NodeFS.mkdirSync(NodePath.join(dir, "crates", "goat2-pen-cli"), { recursive: true });
    NodeFS.writeFileSync(NodePath.join(dir, "crates", "goat2-pen-cli", "Cargo.toml"), "");

    // Build: part host is goat2-host alone, part aux the other three, part all (linux-arm64) the four as before; aux and
    // all then build goat2-pen-rust in a cargo invocation of its own, stamped with the release version.
    const build = xbuildSteps.get("Build Rust host binaries") ?? "";
    const cargoArgs = (platform: string, part: string) => {
      const log = NodePath.join(dir, "cargo-" + platform + "-" + part + ".log");
      const rustTarget = platform === "windows" ? "aarch64-pc-windows-msvc" : "aarch64-unknown-linux-gnu";
      const result = run(build, { CARGO_LOG: log, PLATFORM: platform, XBUILD_PART: part, RUST_TARGET: rustTarget, XWIN_ARGS: "", XBUILD_C_DRIVER: "clang", TAG: "goat2-v1.2.3", VERSION: "1.2.3", SHA: "0".repeat(40) }, dir);
      NodeAssert.equal(result.status, 0, result.stdout + result.stderr);
      return NodeFS.readFileSync(log, "utf8").trim();
    };
    const features = "--features goat2-host/semantic-onnx-dynamic";
    const penRust = (target: string) => "\n" + target + " -p goat2-pen-cli --bin goat2-pen-rust [GOAT2_PEN_VERSION=1.2.3]";
    NodeAssert.equal(cargoArgs("windows", "host"), "xwin build --release --locked --timings --target aarch64-pc-windows-msvc -p goat2-host --bin goat2-host " + features);
    NodeAssert.equal(cargoArgs("windows", "aux"), "xwin build --release --locked --timings --target aarch64-pc-windows-msvc -p goat2-host --bin goat2 " + features +
      " -p goat2-acp-mcp-bridge --bin goat2-acp-mcp-bridge -p goat2-screen-cell --bin goat2-screen-cell" +
      penRust("xwin build --release --locked --target aarch64-pc-windows-msvc"));
    NodeAssert.ok(NodeFS.existsSync(NodePath.join(dir, "target", "aarch64-pc-windows-msvc", "release", "goat2-pen-rust.exe")));
    NodeAssert.equal(cargoArgs("linux", "all"), "zigbuild --release --locked --timings --target aarch64-unknown-linux-gnu.2.28 -p goat2-host " + features + " -p goat2-acp-mcp-bridge -p goat2-screen-cell -p goat2-sandbox" +
      penRust("zigbuild --release --locked --target aarch64-unknown-linux-gnu.2.28"));
    NodeAssert.ok(NodeFS.existsSync(NodePath.join(dir, "target", "aarch64-unknown-linux-gnu", "release", "goat2-pen-rust")));
    // The sandbox launcher goes with Linux aux and all; no Windows build above names it.
    NodeAssert.ok(cargoArgs("linux", "aux").includes(" -p goat2-screen-cell --bin goat2-screen-cell -p goat2-sandbox --bin goat2-sandbox-exec\n"));
    NodeAssert.doesNotMatch(cargoArgs("linux", "host"), /goat2-sandbox/);
    NodeAssert.notEqual(run(build, { CARGO_LOG: "/dev/null", PLATFORM: "windows", XBUILD_PART: "both", RUST_TARGET: "x", TAG: "t", SHA: "s" }, dir).status, 0, "an unknown part fails");

    // Check and bundle: every binary of the part gets the path, static-CRT checks; goat2-host.exe its manifest check.
    const check = xbuildSteps.get("Check and bundle the host binaries") ?? "";
    const target = "x86_64-pc-windows-msvc";
    const checkPart = (part: string, change: { omit?: string; noManifest?: boolean; leak?: string; dynamicCrt?: string } = {}) => {
      const ws = NodeFS.mkdtempSync(NodePath.join(dir, "ws-"));
      const temp = NodePath.join(ws, "_temp");
      NodeFS.mkdirSync(NodePath.join(ws, "crates", "goat2-host"), { recursive: true });
      NodeFS.writeFileSync(NodePath.join(ws, "crates", "goat2-host", "windows.manifest"), "<assembly/>");
      const binDir = NodePath.join(ws, "target", target, "release");
      NodeFS.mkdirSync(binDir, { recursive: true });
      for (const name of [...CLI_BINARIES, "goat2-pen-rust"]) {
        if (name === change.omit) continue;
        let content = "MZ " + name;
        if (name === "goat2-host" && !change.noManifest) content += " consoleAllocationPolicy";
        if (name === change.leak) content += " " + temp + "/xbuild-tools";
        NodeFS.writeFileSync(NodePath.join(binDir, name + ".exe"), content);
      }
      const env = {
        PLATFORM: "windows", XBUILD_PART: part, RUST_TARGET: target, GITHUB_WORKSPACE: ws, RUNNER_TEMP: temp,
        HOME: NodePath.join(dir, "home"), CARGO_HOME: NodePath.join(dir, "cargo-home"), STUB_DYNAMIC_CRT: change.dynamicCrt ? change.dynamicCrt + ".exe" : "",
      };
      return { result: run(check, env, ws), out: NodePath.join(temp, "host-bin") };
    };
    const bundles = new Map<string, string>();
    for (const [part, expected] of [["host", ["goat2-host.exe"]], ["aux", ["goat2.exe", "goat2-acp-mcp-bridge.exe", "goat2-screen-cell.exe", "goat2-pen-rust.exe"]], ["all", [...CLI_BINARIES, "goat2-pen-rust"].map((name) => name + ".exe")]] as const) {
      const { result, out } = checkPart(part);
      NodeAssert.equal(result.status, 0, result.stdout + result.stderr);
      NodeAssert.deepEqual(NodeChild.execFileSync("tar", ["-tf", NodePath.join(out, "host-bin.tar")], { encoding: "utf8" }).trim().split("\n"), [...expected]);
      for (const name of expected) NodeAssert.ok(result.stdout.includes(name + " imports: KERNEL32.dll"), part + " checks the imports of " + name);
      NodeAssert.equal(result.stdout.includes("goat2-host.exe: embedded application manifest present"), expected.some((name) => name === "goat2-host.exe"), part);
      bundles.set(part, out);
    }
    NodeAssert.equal(checkPart("host", { noManifest: true }).result.status, 1, "goat2-host.exe without its application manifest");
    NodeAssert.equal(checkPart("aux", { omit: "goat2-screen-cell" }).result.status, 1, "a binary of the part was not built");
    NodeAssert.equal(checkPart("aux", { omit: "goat2-pen-rust" }).result.status, 1, "goat2-pen-rust.exe was not built");
    NodeAssert.equal(checkPart("aux", { leak: "goat2" }).result.status, 1, "an absolute build path in goat2.exe");
    NodeAssert.equal(checkPart("aux", { leak: "goat2-pen-rust" }).result.status, 1, "an absolute build path in goat2-pen-rust.exe");
    NodeAssert.equal(checkPart("host", { dynamicCrt: "goat2-host" }).result.status, 1, "goat2-host.exe imports the dynamic CRT");
    NodeAssert.equal(checkPart("aux", { dynamicCrt: "goat2-acp-mcp-bridge" }).result.status, 1, "goat2-acp-mcp-bridge.exe imports the dynamic CRT");
    NodeAssert.equal(checkPart("aux", { dynamicCrt: "goat2-pen-rust" }).result.status, 1, "goat2-pen-rust.exe imports the dynamic CRT");

    // Linux: the same check and unpack steps also want the sandbox launcher.
    const linuxTarget = "aarch64-unknown-linux-gnu";
    const linuxPart = (names: readonly string[]) => {
      const ws = NodeFS.mkdtempSync(NodePath.join(dir, "linux-"));
      const temp = NodePath.join(ws, "_temp");
      const binDir = NodePath.join(ws, "target", linuxTarget, "release");
      NodeFS.mkdirSync(binDir, { recursive: true });
      for (const name of names) NodeFS.writeFileSync(NodePath.join(binDir, name), "ELF " + name);
      const result = run(check, {
        PLATFORM: "linux", XBUILD_PART: "all", RUST_TARGET: linuxTarget, GITHUB_WORKSPACE: ws, RUNNER_TEMP: temp,
        HOME: NodePath.join(dir, "home"), CARGO_HOME: NodePath.join(dir, "cargo-home"),
      }, ws);
      return { result, out: NodePath.join(temp, "host-bin") };
    };
    const linuxBins = [...CLI_BINARIES, "goat2-pen-rust", "goat2-sandbox-exec"];
    const linuxAll = linuxPart(linuxBins);
    NodeAssert.equal(linuxAll.result.status, 0, linuxAll.result.stdout + linuxAll.result.stderr);
    NodeAssert.deepEqual(NodeChild.execFileSync("tar", ["-tf", NodePath.join(linuxAll.out, "host-bin.tar")], { encoding: "utf8" }).trim().split("\n"), linuxBins);
    const linuxMissing = linuxPart(linuxBins.slice(0, -1)).result;
    NodeAssert.equal(linuxMissing.status, 1);
    NodeAssert.match(linuxMissing.stdout, /goat2-sandbox-exec was not built/);

    // Wait: both parts must finish; a failed part fails the leg.
    const wait = legSteps.get("Wait for the cross-built host binaries") ?? "";
    const waitFor = (jobs: Array<[string, string, string]>) => {
      const file = NodePath.join(dir, "jobs.json");
      NodeFS.writeFileSync(file, JSON.stringify({ jobs: jobs.map(([name, status, conclusion]) => ({ name, status, conclusion })) }));
      return run(wait, {
        STUB_JOBS_JSON: file, XBUILD_JOB: "Cross-build host win-x64", XBUILD_PARTS: "host aux", XBUILD_WAIT_MINUTES: "1",
        MATRIX_KEY: "win-x64", XBUILD_NATIVE_HINT: "hint", GITHUB_REPOSITORY: "goat-si/goat", GITHUB_RUN_ID: "1",
      }, dir);
    };
    const finished = waitFor([["Cross-build host win-x64 (host)", "completed", "success"], ["Cross-build host win-x64 (aux)", "completed", "success"], ["Cross-build host win-arm64 (aux)", "completed", "failure"]]);
    NodeAssert.equal(finished.status, 0, finished.stdout + finished.stderr);
    NodeAssert.match(finished.stdout, /Cross-build host win-x64 \(host\) finished\nCross-build host win-x64 \(aux\) finished\n/);
    const failed = waitFor([["Cross-build host win-x64 (host)", "completed", "success"], ["Cross-build host win-x64 (aux)", "completed", "failure"]]);
    NodeAssert.equal(failed.status, 1);
    NodeAssert.match(failed.stdout, /::error::Cross-build host win-x64 \(aux\) ended as completed\/failure/);

    // Unpack: exactly the leg's parts, each checksum-verified, together holding all four binaries and goat2-pen-rust.
    const unpack = legSteps.get("Unpack the cross-built host binaries") ?? "";
    const unpackParts = (parts: string, artifacts: Record<string, string>, corrupt = "") => {
      const ws = NodeFS.mkdtempSync(NodePath.join(dir, "leg-"));
      const temp = NodePath.join(ws, "_temp");
      for (const [artifact, from] of Object.entries(artifacts)) {
        const to = NodePath.join(temp, "host-bin", artifact);
        NodeFS.mkdirSync(to, { recursive: true });
        NodeFS.copyFileSync(NodePath.join(from, "host-bin.tar"), NodePath.join(to, "host-bin.tar"));
        const sums = NodeFS.readFileSync(NodePath.join(from, "SHA256SUMS"), "utf8");
        NodeFS.writeFileSync(NodePath.join(to, "SHA256SUMS"), artifact === corrupt ? sums.replace(/^[0-9a-f]{8}/gm, "00000000") : sums);
      }
      const result = run(unpack, { PLATFORM: "windows", RUST_TARGET: target, RUNNER_TEMP: temp, MATRIX_KEY: "win-x64", XBUILD_PARTS: parts }, ws);
      return { result, binDir: NodePath.join(ws, "target", target, "release") };
    };
    const host = bundles.get("host") ?? "";
    const aux = bundles.get("aux") ?? "";
    const both = { "win-x64-host-bin-host": host, "win-x64-host-bin-aux": aux };
    const unpacked = unpackParts("host aux", both);
    NodeAssert.equal(unpacked.result.status, 0, unpacked.result.stdout + unpacked.result.stderr);
    NodeAssert.deepEqual(NodeFS.readdirSync(unpacked.binDir).sort(), [...CLI_BINARIES, "goat2-pen-rust"].map((name) => name + ".exe").sort());
    NodeAssert.equal(unpackParts("host aux", { "win-x64-host-bin-host": host }).result.status, 1, "a missing part");
    for (const [names, status] of [[linuxBins, 0], [linuxBins.slice(0, -1), 1]] as const) {
      const ws = NodeFS.mkdtempSync(NodePath.join(dir, "linux-leg-"));
      const part = NodePath.join(ws, "_temp", "host-bin", "linux-arm64-host-bin-all");
      NodeFS.mkdirSync(part, { recursive: true });
      const from = NodeFS.mkdtempSync(NodePath.join(dir, "linux-bins-"));
      for (const name of names) NodeFS.writeFileSync(NodePath.join(from, name), "ELF " + name);
      NodeChild.execFileSync("tar", ["-cf", NodePath.join(part, "host-bin.tar"), "-C", from, ...names]);
      NodeFS.writeFileSync(NodePath.join(part, "SHA256SUMS"), NodeChild.execFileSync("sha256sum", [...names], { cwd: from }));
      const result = run(unpack, { PLATFORM: "linux", RUST_TARGET: linuxTarget, RUNNER_TEMP: NodePath.join(ws, "_temp"), MATRIX_KEY: "linux-arm64", XBUILD_PARTS: "all" }, ws);
      NodeAssert.equal(result.status, status, result.stdout + result.stderr);
      if (status === 1) NodeAssert.match(result.stdout, /no cross-built goat2-sandbox-exec for linux-arm64/);
    }
    NodeAssert.equal(unpackParts("host aux", { ...both, "win-x64-host-bin-all": aux }).result.status, 1, "an artifact of no part of this leg");
    NodeAssert.equal(unpackParts("host", { "win-x64-host-bin-host": host }).result.status, 1, "parts that do not hold all four binaries");
    NodeAssert.notEqual(unpackParts("host aux", both, "win-x64-host-bin-aux").result.status, 0, "a checksum mismatch");
  } finally {
    NodeFS.rmSync(dir, { recursive: true, force: true });
  }
});

const ACTIONLINT = NodeChild.spawnSync("actionlint", ["-version"]).status === 0;

NodeTest.test("actionlint reports nothing on the release workflows and ci.yml", { skip: ACTIONLINT ? false : "actionlint is not installed" }, () => {
  const result = NodeChild.spawnSync("actionlint", [RELEASE_YML_URL, WINDOWS_YML_URL, CI_YML_URL].map((url) => NodeURL.fileURLToPath(url)), {
    cwd: NodeURL.fileURLToPath(new URL("../..", import.meta.url)),
    encoding: "utf8",
  });
  NodeAssert.equal(result.status, 0, result.stdout + result.stderr);
  NodeAssert.equal(result.stdout.trim(), "");
});
