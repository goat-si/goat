import assert from "node:assert/strict";
import { chmod, mkdir, mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import type { CommandRunner } from "./release-types.ts";
import {
  type AuthenticodeSignature,
  type SigningPlanInput,
  applySignedFiles,
  evaluateAuthenticode,
  firstPartyWindowsBinaries,
  formatPlanOutputs,
  isSigningEnforced,
  parseAuthenticodeScopes,
  planWindowsSigning,
  rebuildInstaller,
  runCli,
  signingResult,
} from "./windows-signing.ts";

const ORG = "0b7b5e8e-1c2d-4e5f-8a9b-0c1d2e3f4a5b";
const CONFIGURED: SigningPlanInput = {
  enabled: "on", tokenPresent: true, organizationId: ORG, projectSlug: "goat2", policySlug: "release-signing", dryRun: false,
};
const FOUNDATION = "CN=SignPath Foundation, O=SignPath Foundation, L=Lewes, S=Delaware, C=US";
const VALID: AuthenticodeSignature = { status: "Valid", statusMessage: "", signerSubject: FOUNDATION, thumbprint: "AA11", timestamped: true };

/** Answers Get-AuthenticodeSignature by file name; every other command is unexpected. */
function authenticodeRunner(byName: Readonly<Record<string, AuthenticodeSignature | "fail">>, seen: string[] = []): CommandRunner {
  return async (program, _args, options) => {
    const path = options?.env?.["GOAT2_AUTHENTICODE_PATH"];
    if (program !== "pwsh" || path === undefined) throw new Error(`unexpected command ${program}`);
    seen.push(path);
    const name = path.split(/[\\/]/u).at(-1) ?? "";
    const sig = byName[name] ?? { ...VALID, status: "NotSigned", signerSubject: null, thumbprint: null, timestamped: false };
    if (sig === "fail") return { exitCode: 1, stdout: "", stderr: "pwsh crashed" };
    return { exitCode: 0, stdout: JSON.stringify(sig), stderr: "" };
  };
}

describe("planWindowsSigning", () => {
  it("skips unless GOAT2_SIGNPATH_ENABLED is on, the token is set and every variable is well formed", () => {
    assert.deepEqual(
      [planWindowsSigning({ ...CONFIGURED, enabled: "" }).mode, planWindowsSigning({ ...CONFIGURED, enabled: "off" }).mode],
      ["skip", "skip"],
    );
    assert.equal(planWindowsSigning({ ...CONFIGURED, enabled: "" }).level, "info", "signing switched off is not a warning");
    const noToken = planWindowsSigning({ ...CONFIGURED, tokenPresent: false });
    assert.equal(noToken.mode, "skip");
    assert.equal(noToken.level, "warning");
    const missing = planWindowsSigning({ ...CONFIGURED, organizationId: "", policySlug: " " });
    assert.equal(missing.mode, "skip");
    assert.match(missing.message, /SIGNPATH_ORGANIZATION_ID, SIGNPATH_SIGNING_POLICY_SLUG/u);
    for (const bad of [
      { organizationId: "not-a-guid" },
      { projectSlug: "GOAT2" },
      { policySlug: "release-signing\nmode=sign" },
      { policySlug: "-x" },
    ]) {
      const plan = planWindowsSigning({ ...CONFIGURED, ...bad });
      assert.equal(plan.mode, "skip", JSON.stringify(bad));
      assert.equal(plan.level, "warning");
    }
  });

  it("signs with release trust under release-signing and test-signs dry runs only", () => {
    assert.deepEqual(
      [planWindowsSigning(CONFIGURED).mode, planWindowsSigning(CONFIGURED).trust, planWindowsSigning({ ...CONFIGURED, dryRun: true }).trust],
      ["sign", "release", "release"],
    );
    const dry = planWindowsSigning({ ...CONFIGURED, policySlug: "test-signing", dryRun: true });
    assert.deepEqual([dry.mode, dry.policy, dry.trust], ["sign", "test-signing", "test"]);
    const real = planWindowsSigning({ ...CONFIGURED, policySlug: "test-signing", dryRun: false });
    assert.deepEqual([real.mode, real.level], ["skip", "notice"], "a test certificate never reaches a published release");
    assert.equal(formatPlanOutputs(planWindowsSigning(CONFIGURED)), "mode=sign\npolicy=release-signing\ntrust=release\n");
    assert.equal(formatPlanOutputs(real), "mode=skip\npolicy=\ntrust=\n");
  });
});

describe("evaluateAuthenticode", () => {
  it("requires a trusted, timestamped SignPath Foundation signature for release trust", () => {
    assert.deepEqual(evaluateAuthenticode("a.exe", VALID, "release"), []);
    assert.match(evaluateAuthenticode("a.exe", { ...VALID, thumbprint: null, status: "NotSigned" }, "release").join(), /no Authenticode signature/u);
    assert.match(evaluateAuthenticode("a.exe", { ...VALID, signerSubject: "CN=Somebody Else" }, "release").join(), /not SignPath Foundation/u);
    assert.match(evaluateAuthenticode("a.exe", { ...VALID, signerSubject: "CN=Not SignPath Foundation Ltd" }, "release").join(), /not SignPath Foundation/u);
    assert.match(evaluateAuthenticode("a.exe", { ...VALID, timestamped: false }, "release").join(), /no timestamp/u);
    assert.match(evaluateAuthenticode("a.exe", { ...VALID, status: "UnknownError" }, "release").join(), /not trusted/u);
  });

  it("accepts an untrusted test root for test trust but never a broken hash", () => {
    assert.deepEqual(evaluateAuthenticode("a.exe", { ...VALID, status: "UnknownError", signerSubject: "CN=Test" }, "test"), []);
    assert.match(evaluateAuthenticode("a.exe", { ...VALID, status: "HashMismatch" }, "test").join(), /unusable test signature/u);
    assert.match(evaluateAuthenticode("a.exe", { ...VALID, thumbprint: null, status: "NotSigned" }, "test").join(), /no Authenticode signature/u);
  });
});

async function seedSwap(work: string): Promise<{ targets: string[]; signedDir: string }> {
  const binDir = join(work, "bin");
  const signedDir = join(work, "signed");
  await mkdir(binDir, { recursive: true });
  await mkdir(signedDir, { recursive: true });
  const targets = [join(binDir, "goat2-host.exe"), join(binDir, "goat2.exe")];
  for (const t of targets) {
    const name = t.split("/").at(-1) ?? "";
    await writeFile(t, `unsigned ${name}`);
    await writeFile(join(signedDir, name), `signed ${name}`);
  }
  return { targets, signedDir };
}

async function contents(files: readonly string[]): Promise<string[]> {
  return Promise.all(files.map((f) => readFile(f, "utf8")));
}

describe("applySignedFiles", () => {
  it("swaps every signed file in after all of them verify", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-sign-ok-"));
    try {
      const { targets, signedDir } = await seedSwap(work);
      const seen: string[] = [];
      const res = await applySignedFiles(
        { targets, signedDir, submitOutcome: "success", trust: "release" },
        authenticodeRunner({ "goat2-host.exe": VALID, "goat2.exe": VALID }, seen),
      );
      assert.equal(res.signed, true, res.reason);
      assert.deepEqual(await contents(targets), ["signed goat2-host.exe", "signed goat2.exe"]);
      assert.equal(seen.every((p) => p.startsWith(signedDir)), true, "the returned files are verified before any swap");
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("keeps every unsigned original when the request, a returned file or one signature fails", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-sign-keep-"));
    try {
      const { targets, signedDir } = await seedSwap(work);
      const unsigned = ["unsigned goat2-host.exe", "unsigned goat2.exe"];
      const both = authenticodeRunner({ "goat2-host.exe": VALID, "goat2.exe": VALID });
      const cases: [string, () => Promise<{ signed: boolean; reason: string }>, RegExp][] = [
        ["failed request", () => applySignedFiles({ targets, signedDir, submitOutcome: "failure", trust: "release" }, both), /did not complete \(outcome: failure\)/u],
        ["skipped request", () => applySignedFiles({ targets, signedDir, submitOutcome: "", trust: "release" }, both), /outcome: none/u],
        ["one bad signature", () => applySignedFiles({ targets, signedDir, submitOutcome: "success", trust: "release" },
          authenticodeRunner({ "goat2-host.exe": VALID, "goat2.exe": { ...VALID, status: "HashMismatch" } })), /goat2\.exe: signature is not trusted/u],
        ["two signers", () => applySignedFiles({ targets, signedDir, submitOutcome: "success", trust: "release" },
          authenticodeRunner({ "goat2-host.exe": VALID, "goat2.exe": { ...VALID, thumbprint: "BB22" } })), /one signer across 2 files, found 2/u],
        ["verifier crash", () => applySignedFiles({ targets, signedDir, submitOutcome: "success", trust: "release" },
          authenticodeRunner({ "goat2-host.exe": VALID, "goat2.exe": "fail" })), /Get-AuthenticodeSignature failed/u],
      ];
      for (const [label, run, reason] of cases) {
        const res = await run();
        assert.equal(res.signed, false, label);
        assert.match(res.reason, reason, label);
        assert.deepEqual(await contents(targets), unsigned, label);
      }

      await writeFile(join(signedDir, "goat2.exe"), "unsigned goat2.exe");
      const same = await applySignedFiles({ targets, signedDir, submitOutcome: "success", trust: "release" }, both);
      assert.match(same.reason, /byte-identical/u);
      await rm(join(signedDir, "goat2.exe"));
      const gone = await applySignedFiles({ targets, signedDir, submitOutcome: "success", trust: "release" }, both);
      assert.match(gone.reason, /returned no goat2\.exe/u);
      assert.deepEqual(await contents(targets), unsigned);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("restores the files it already swapped when a later swap fails", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-sign-restore-"));
    try {
      const { targets, signedDir } = await seedSwap(work);
      await chmod(targets[1] ?? "", 0o444);
      const res = await applySignedFiles(
        { targets, signedDir, submitOutcome: "success", trust: "release" },
        authenticodeRunner({ "goat2-host.exe": VALID, "goat2.exe": VALID }),
      );
      assert.equal(res.signed, false);
      assert.match(res.reason, /EACCES|permission denied/iu, "the second copy failed after the first was swapped");
      assert.deepEqual(await contents(targets), ["unsigned goat2-host.exe", "unsigned goat2.exe"]);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});

describe("rebuildInstaller", () => {
  it("runs makensis on the kept stage and restores the earlier setup exe when it fails", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-sign-nsis-"));
    try {
      const setupExe = join(work, "GOAT-2-setup.exe");
      const nsiPath = join(work, "installer.nsi");
      await writeFile(setupExe, "installer with unsigned exe");
      await writeFile(nsiPath, `Name "GOAT 2"\nOutFile "${setupExe}"\n`);
      const ok = await rebuildInstaller({ nsiPath, setupExe }, async (program, args) => {
        assert.deepEqual([program, args], ["makensis", [nsiPath]]);
        await writeFile(setupExe, "installer with signed exe");
        return { exitCode: 0, stdout: "", stderr: "" };
      });
      assert.equal(ok.rebuilt, true, ok.reason);
      assert.equal(await readFile(setupExe, "utf8"), "installer with signed exe");

      const failed = await rebuildInstaller({ nsiPath, setupExe }, async () => {
        await writeFile(setupExe, "half-written");
        return { exitCode: 1, stdout: "", stderr: "Error: can't open file" };
      });
      assert.equal(failed.rebuilt, false);
      assert.match(failed.reason, /makensis failed \(exit 1\): Error: can't open file/u);
      assert.equal(await readFile(setupExe, "utf8"), "installer with signed exe");

      let ran = false;
      const elsewhere = await rebuildInstaller({ nsiPath, setupExe: join(work, "other.exe") }, async () => {
        ran = true;
        return { exitCode: 0, stdout: "", stderr: "" };
      });
      assert.equal(elsewhere.rebuilt, false);
      assert.equal(ran, false, "a script that writes another file is never run");
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});

describe("windows-signing CLI", () => {
  it("plan and apply always exit 0 and write their step outputs; verify fails on a problem", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-sign-cli-"));
    try {
      const out = join(work, "github-output");
      const summary = join(work, "summary");
      const lines: string[] = [];
      const io = (env: Record<string, string>, runner: CommandRunner = authenticodeRunner({})) => ({
        env: { GITHUB_OUTPUT: out, GITHUB_STEP_SUMMARY: summary, ...env }, write: (t: string) => lines.push(t), runner,
      });
      assert.equal(await runCli(["plan"], io({})), 0);
      assert.equal(await runCli(["plan"], io({
        GOAT2_SIGNPATH_ENABLED: "on", SIGNPATH_CONFIGURED: "true", SIGNPATH_ORGANIZATION_ID: ORG,
        SIGNPATH_PROJECT_SLUG: "goat2", SIGNPATH_SIGNING_POLICY_SLUG: "test-signing", DRY_RUN: "false",
      })), 0);
      assert.equal(await runCli(["apply", "--target"], io({})), 0);
      assert.equal(await runCli(["rebuild-installer", "--nsi", join(work, "none.nsi"), "--setup-exe", join(work, "none.exe")], io({})), 0);
      assert.equal(
        await readFile(out, "utf8"),
        "mode=skip\npolicy=\ntrust=\nmode=skip\npolicy=\ntrust=\nsigned=false\nrebuilt=false\n",
      );
      assert.match(lines.join(""), /::notice::SIGNPATH_SIGNING_POLICY_SLUG is 'test-signing'/u);
      assert.match(lines.join(""), /::warning::shipping unsigned: --target requires a value/u);
      assert.match(await readFile(summary, "utf8"), /^- shipping unsigned:/mu);

      const exe = join(work, "goat2.exe");
      await writeFile(exe, "x");
      assert.equal(await runCli(["verify", "--trust", "release", "--file", exe], io({}, authenticodeRunner({ "goat2.exe": VALID }))), 0);
      assert.equal(await runCli(["verify", "--trust", "release", "--file", exe], io({})), 1);
      await assert.rejects(() => runCli(["sign"], io({})), /Expected subcommand/u);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("parses Authenticode scopes strictly", () => {
    assert.deepEqual(parseAuthenticodeScopes(""), []);
    assert.deepEqual(parseAuthenticodeScopes("installer, cli,installer"), ["installer", "cli"]);
    assert.throws(() => parseAuthenticodeScopes("cli,msi"), /unknown Authenticode scope 'msi'/u);
  });

  it("stages exactly the first-party executables and refuses a missing one", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-sign-stage-"));
    try {
      const binDir = join(work, "release");
      const out = join(work, "unsigned");
      await mkdir(binDir, { recursive: true });
      const names = firstPartyWindowsBinaries();
      assert.deepEqual(names, ["goat2-host.exe", "goat2.exe", "goat2-acp-mcp-bridge.exe", "goat2-screen-cell.exe", "aside-acp.exe", "goat2-pen.exe", "goat2-pen-rust.exe"]);
      for (const name of [...names, "hc.exe", "goat2-host.pdb"]) await writeFile(join(binDir, name), name);
      await mkdir(out, { recursive: true });
      await writeFile(join(out, "stale.exe"), "left from an earlier attempt");
      const io = { env: {}, write: () => undefined, runner: authenticodeRunner({}) };
      assert.equal(await runCli(["stage", "--bin-dir", binDir, "--out", out], io), 0);
      assert.deepEqual((await readdir(out)).sort(), [...names].sort());
      await rm(join(binDir, "goat2-pen.exe"));
      await assert.rejects(() => runCli(["stage", "--bin-dir", binDir, "--out", out], io), /missing first-party binary .*goat2-pen\.exe/u);
      await writeFile(join(binDir, "goat2-pen.exe"), "goat2-pen.exe");
      await rm(join(binDir, "goat2-pen-rust.exe"));
      await assert.rejects(() => runCli(["stage", "--bin-dir", binDir, "--out", out], io), /missing first-party binary .*goat2-pen-rust\.exe/u);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});

describe("signing result", () => {
  it("counts unsigned parts and blocks enforced dry runs", async () => {
    const lines: string[] = [];
    assert.equal(await runCli(["result"], { env: { GOAT2_SIGNPATH_ENABLED: "on", DRY_RUN: "true", MATRIX_KEY: "win-x64" }, write: (s) => lines.push(s), runner: authenticodeRunner({}) }), 0);
    assert.match(lines.join(""), /::error::/u);
  });

  it("counts the desktop exe only when the installer was rebuilt around it", () => {
    const signed = { SIGNED_BIN: "true", SIGNED_EXE: "true", REBUILT_INSTALLER: "true", SIGNED_SETUP: "true" };
    assert.equal(signingResult(signed).signedCount, 3);
    assert.equal(signingResult({ ...signed, REBUILT_INSTALLER: "false" }).desktopExe, false);
    assert.equal(signingResult({ ...signed, REBUILT_INSTALLER: "false" }).signedCount, 2);
    assert.equal(signingResult({ ...signed, SIGNED_EXE: "" }).signedCount, 2);
    assert.equal(signingResult({}).signedCount, 0);
  });

  it("enforces 3/3 exactly when signing is on and the run is a dry run or GOAT2_SIGNPATH_REQUIRED is on", () => {
    const cases: Array<[string, string, string, boolean]> = [
      ["on", "true", "", true],
      ["on", "false", "", false],
      ["on", "false", "on", true],
      ["on", "", "", true],
      [" on ", "false", " on ", true],
      ["off", "true", "on", false],
      ["", "true", "on", false],
      ["on", "false", "yes", false],
    ];
    for (const [enabled, dryRun, required, enforced] of cases) {
      const label = JSON.stringify({ enabled, dryRun, required });
      assert.equal(isSigningEnforced({ enabled, dryRun, required }), enforced, label);
      const result = signingResult({ GOAT2_SIGNPATH_ENABLED: enabled, DRY_RUN: dryRun, GOAT2_SIGNPATH_REQUIRED: required, SIGNED_BIN: "true" });
      assert.equal(result.blocking, enforced, label);
      assert.equal(signingResult({
        GOAT2_SIGNPATH_ENABLED: enabled, DRY_RUN: dryRun, GOAT2_SIGNPATH_REQUIRED: required,
        SIGNED_BIN: "true", SIGNED_EXE: "true", REBUILT_INSTALLER: "true", SIGNED_SETUP: "true",
      }).blocking, false, label + " fully signed");
    }
  });

  it("writes the outputs and summary, always exits 0, and never echoes a malformed key", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-sign-result-"));
    try {
      const out = join(work, "out");
      const summary = join(work, "summary");
      await writeFile(out, "");
      await writeFile(summary, "");
      const lines: string[] = [];
      const env = {
        GOAT2_SIGNPATH_ENABLED: "on", DRY_RUN: "false", MATRIX_KEY: "win-x64\n::set-output name=x::y", SIGNED_BIN: "true",
        GITHUB_OUTPUT: out, GITHUB_STEP_SUMMARY: summary,
      };
      assert.equal(await runCli(["result"], { env, write: (s) => lines.push(s), runner: authenticodeRunner({}) }), 0);
      assert.equal(await readFile(out, "utf8"), "signed_count=1\nsigned_total=3\nblocking=false\n");
      assert.equal(await readFile(summary, "utf8"), "- signpath_signed_count=1/3 (unknown); unsigned: desktopExe, installer\n");
      assert.match(lines.join(""), /^::warning::signpath_signed_count=1\/3 \(unknown\)/u);
      assert.doesNotMatch(lines.join(""), /set-output/u);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});
