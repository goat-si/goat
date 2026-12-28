#!/usr/bin/env node
// Opt-in Windows Authenticode signing through SignPath Foundation for the GOAT 2 release
// (.github/workflows/goat2-windows-release.yml, job desktop_windows; runbook docs/operations/windows-signpath.md).
// Modeled on lidge-jun/opencodex scripts/ci/windows-signing-plan.sh and apply-signed-windows-artifact.ps1.
//
// A failed signing step never breaks the build itself: plan, apply, rebuild-installer and result always exit 0, and a
// part that is not signed ships unsigned. stage and verify exit 1 on a problem (the workflow's stage step continues on
// error, and a failed stage skips that signing). result then counts what was signed, and the workflow fails an
// enforced leg (a dry run, or GOAT2_SIGNPATH_REQUIRED on) short of 3/3, so a refused request never looks green:
//   plan               Decide once per leg whether to sign (mode=sign|skip, policy, trust) into GITHUB_OUTPUT.
//   apply              Swap SignPath-signed files over the unsigned ones, all or nothing, only after each signed
//                      file passed the Authenticode check; any failure keeps every unsigned original
//                      (signed=true|false into GITHUB_OUTPUT).
//   rebuild-installer  Run makensis again on the kept stage (package-platform-release.ts --windows-stage-dir) after
//                      the desktop exe was signed; a failed rebuild restores the earlier setup exe
//                      (rebuilt=true|false into GITHUB_OUTPUT).
//   stage              Copy the first-party executables (built from this repository) out of --bin-dir for upload.
//   verify             Check Authenticode on files (exit 1 on a problem), e.g. on a downloaded release file.
//   result             Count the signed parts of a leg (binaries set; desktop exe only once the installer was rebuilt
//                      around it; installer) into signed_count, signed_total=3 and blocking=true|false
//                      (signpath_signed_count=N/3 in the step summary).
import { createHash } from "node:crypto";
import { appendFile, copyFile, mkdir, mkdtemp, readFile, rm, stat } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import * as rt from "./release-types.ts";
import type { CommandRunner } from "./release-types.ts";

export type SigningTrust = "release" | "test";
export type SigningLevel = "info" | "notice" | "warning";

export interface SigningPlanInput {
  /** Repository variable GOAT2_SIGNPATH_ENABLED; only "on" signs. */
  readonly enabled: string;
  /** Whether the SIGNPATH_API_TOKEN secret is visible to the run. */
  readonly tokenPresent: boolean;
  readonly organizationId: string;
  readonly projectSlug: string;
  readonly policySlug: string;
  /** prepare's dry_run output: true for goat2-dryrun-v* tags, false for a published release. */
  readonly dryRun: boolean;
}

export interface SigningPlan {
  readonly mode: "sign" | "skip";
  readonly policy: string;
  readonly trust: SigningTrust | "";
  readonly level: SigningLevel;
  readonly message: string;
}

export const RELEASE_SIGNING_POLICY = "release-signing";
const SLUG = /^[a-z0-9][a-z0-9-]*$/u;
const ORGANIZATION_ID = /^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$/u;

function skip(level: SigningLevel, message: string): SigningPlan {
  return { mode: "skip", policy: "", trust: "", level, message };
}

/**
 * The Windows executables built from this repository: the only ones the project certificate may sign. Third-party
 * files in the bundle (hc, Node, cua-driver, ONNX Runtime, conpty, Electron's DLLs) keep their upstream form.
 * goat2-pen.exe is a copy of goat2-pen-rust.exe; SignPath's windows-binaries
 * artifact configuration must name every file here (docs/operations/windows-signpath.md).
 */
export function firstPartyWindowsBinaries(): string[] {
  return [...rt.GOAT2_CLI_BINARIES.map((name) => `${name}.exe`), rt.serverAsideAcpRelPath("windows"), ...rt.serverPenRelPaths("windows")];
}

/** Copies the first-party executables from binDir into an emptied outDir (the artifact SignPath signs). */
export async function stageFirstPartyBinaries(binDir: string, outDir: string): Promise<string[]> {
  const names = firstPartyWindowsBinaries();
  await rm(outDir, { recursive: true, force: true });
  await mkdir(outDir, { recursive: true });
  for (const name of names) {
    const src = join(resolve(binDir), name === rt.serverPenRelPath("windows") ? rt.serverPenRustRelPath("windows") : name);
    if (!(await isRegularFile(src))) throw new Error(`missing first-party binary ${src}`);
    await copyFile(src, join(outDir, name));
  }
  return names;
}

/**
 * The signing decision. Never throws: anything short of a complete, well-formed configuration ships the unsigned
 * files exactly as before, with a warning when someone switched signing on but left it incomplete.
 */
export function planWindowsSigning(input: SigningPlanInput): SigningPlan {
  if (input.enabled.trim() !== "on") {
    return skip("info", "SignPath signing is off (repository variable GOAT2_SIGNPATH_ENABLED is not 'on'); Windows files stay unsigned.");
  }
  if (!input.tokenPresent) {
    return skip("warning", "GOAT2_SIGNPATH_ENABLED is on but the SIGNPATH_API_TOKEN secret is not set; Windows files stay unsigned.");
  }
  const missing = (
    [
      ["SIGNPATH_ORGANIZATION_ID", input.organizationId],
      ["SIGNPATH_PROJECT_SLUG", input.projectSlug],
      ["SIGNPATH_SIGNING_POLICY_SLUG", input.policySlug],
    ] as const
  ).filter(([, value]) => value.trim() === "").map(([name]) => name);
  if (missing.length > 0) {
    return skip("warning", `SignPath is on but repository variables are missing: ${missing.join(", ")}; Windows files stay unsigned.`);
  }
  // These values reach a GitHub Actions output and the SignPath API: anything malformed could forge an output line.
  if (!ORGANIZATION_ID.test(input.organizationId)) {
    return skip("warning", "SIGNPATH_ORGANIZATION_ID is not a GUID; Windows files stay unsigned.");
  }
  if (!SLUG.test(input.projectSlug)) {
    return skip("warning", "SIGNPATH_PROJECT_SLUG is not a lowercase slug; Windows files stay unsigned.");
  }
  if (!SLUG.test(input.policySlug)) {
    return skip("warning", "SIGNPATH_SIGNING_POLICY_SLUG is not a lowercase slug; Windows files stay unsigned.");
  }
  if (input.policySlug === RELEASE_SIGNING_POLICY) {
    return {
      mode: "sign", policy: input.policySlug, trust: "release", level: "info",
      message: "Signing Windows files with the release-signing policy; each request waits for approval in app.signpath.io.",
    };
  }
  if (input.dryRun) {
    return {
      mode: "sign", policy: input.policySlug, trust: "test", level: "info",
      message: `Signing Windows files with the ${input.policySlug} policy (test certificate) for this dry run.`,
    };
  }
  return skip(
    "notice",
    `SIGNPATH_SIGNING_POLICY_SLUG is '${input.policySlug}', not release-signing; a test certificate never ships, so this release's Windows files stay unsigned.`,
  );
}

export function planInputFromEnv(env: Readonly<Record<string, string | undefined>>): SigningPlanInput {
  return {
    enabled: env["GOAT2_SIGNPATH_ENABLED"] ?? "",
    tokenPresent: env["SIGNPATH_CONFIGURED"] === "true",
    organizationId: env["SIGNPATH_ORGANIZATION_ID"] ?? "",
    projectSlug: env["SIGNPATH_PROJECT_SLUG"] ?? "",
    policySlug: env["SIGNPATH_SIGNING_POLICY_SLUG"] ?? "",
    dryRun: (env["DRY_RUN"] ?? "true") !== "false",
  };
}

export function formatPlanOutputs(plan: SigningPlan): string {
  return `mode=${plan.mode}\npolicy=${plan.policy}\ntrust=${plan.trust}\n`;
}

export interface AuthenticodeSignature {
  readonly status: string;
  readonly statusMessage: string;
  readonly signerSubject: string | null;
  readonly thumbprint: string | null;
  readonly timestamped: boolean;
}

// Built-in PowerShell cmdlet; the path comes through the environment, never the command text.
export const AUTHENTICODE_PS = [
  "$ErrorActionPreference = 'Stop'",
  "$s = Get-AuthenticodeSignature -LiteralPath $env:GOAT2_AUTHENTICODE_PATH",
  "$c = $s.SignerCertificate",
  "[pscustomobject]@{ status = [string]$s.Status; statusMessage = [string]$s.StatusMessage;" +
    " signerSubject = $(if ($c) { $c.Subject } else { $null }); thumbprint = $(if ($c) { $c.Thumbprint } else { $null });" +
    " timestamped = [bool]$s.TimeStamperCertificate } | ConvertTo-Json -Compress",
].join("; ");

export async function readAuthenticodeSignature(filePath: string, runner: CommandRunner): Promise<AuthenticodeSignature> {
  const res = await runner("pwsh", ["-NoProfile", "-NonInteractive", "-Command", AUTHENTICODE_PS], {
    env: { GOAT2_AUTHENTICODE_PATH: filePath },
  });
  if (res.exitCode !== 0) {
    throw new Error(`${basename(filePath)}: Get-AuthenticodeSignature failed (exit ${res.exitCode}): ${(res.stderr || res.stdout).trim()}`);
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(res.stdout.trim());
  } catch {
    throw new Error(`${basename(filePath)}: Get-AuthenticodeSignature printed no JSON`);
  }
  const o = (typeof parsed === "object" && parsed !== null ? parsed : {}) as Record<string, unknown>;
  const str = (v: unknown): string | null => (typeof v === "string" && v.length > 0 ? v : null);
  return {
    status: str(o["status"]) ?? "Unknown",
    statusMessage: str(o["statusMessage"]) ?? "",
    signerSubject: str(o["signerSubject"]),
    thumbprint: str(o["thumbprint"]),
    timestamped: o["timestamped"] === true,
  };
}

// A test-signing signature chains to a self-signed root the runner does not trust; its hash must still match.
const TEST_TRUST_STATUSES = new Set(["Valid", "UnknownError", "NotTrusted"]);
const SIGNPATH_FOUNDATION_SUBJECT = /(?:^|,\s*)CN="?SignPath Foundation"?(?:,|$)/u;

/** Problems with one file's signature under the given trust (empty when it passes). */
export function evaluateAuthenticode(label: string, sig: AuthenticodeSignature, trust: SigningTrust): string[] {
  if (sig.thumbprint === null) return [`${label}: no Authenticode signature (status ${sig.status})`];
  const problems: string[] = [];
  if (trust === "release") {
    if (sig.status !== "Valid") {
      problems.push(`${label}: signature is not trusted (status ${sig.status}${sig.statusMessage ? `: ${sig.statusMessage}` : ""})`);
    }
    if (!SIGNPATH_FOUNDATION_SUBJECT.test(sig.signerSubject ?? "")) {
      problems.push(`${label}: signed by '${sig.signerSubject ?? ""}', not SignPath Foundation`);
    }
    if (!sig.timestamped) problems.push(`${label}: signature has no timestamp, so it expires with the certificate`);
  } else if (!TEST_TRUST_STATUSES.has(sig.status)) {
    problems.push(`${label}: unusable test signature (status ${sig.status})`);
  }
  return problems;
}

/** Checks every file, and that one certificate signed all of them (a second signer means a foreign signature). */
export async function verifyAuthenticodeFiles(
  files: readonly string[],
  trust: SigningTrust,
  runner: CommandRunner,
): Promise<{ readonly problems: string[]; readonly checks: string[] }> {
  const problems: string[] = [];
  const checks: string[] = [];
  const thumbprints = new Set<string>();
  for (const file of files) {
    const label = basename(file);
    let sig: AuthenticodeSignature;
    try {
      sig = await readAuthenticodeSignature(file, runner);
    } catch (error) {
      problems.push(error instanceof Error ? error.message : String(error));
      continue;
    }
    const issues = evaluateAuthenticode(label, sig, trust);
    problems.push(...issues);
    if (sig.thumbprint !== null) thumbprints.add(sig.thumbprint.toUpperCase());
    if (issues.length === 0) checks.push(`${label}: Authenticode ${trust} signature (${sig.status})`);
  }
  if (thumbprints.size > 1) problems.push(`expected one signer across ${files.length} files, found ${thumbprints.size}`);
  return { problems, checks };
}

async function sha256File(filePath: string): Promise<string> {
  return createHash("sha256").update(await readFile(filePath)).digest("hex");
}

async function isRegularFile(filePath: string): Promise<boolean> {
  try {
    return (await stat(filePath)).isFile();
  } catch {
    return false;
  }
}

export interface ApplySignedOptions {
  /** Files in place (unsigned); SignPath returns each one under the same name at the root of signedDir. */
  readonly targets: readonly string[];
  readonly signedDir: string;
  /** steps.<id>.outcome of the SignPath step; anything but "success" keeps the originals. */
  readonly submitOutcome: string;
  readonly trust: SigningTrust;
}

export interface ApplySignedResult {
  readonly signed: boolean;
  readonly reason: string;
}

/**
 * Swaps the signed files in only after every one of them was returned, differs from the unsigned bytes and passes
 * the Authenticode check. A failure during the swap restores every original. Never throws.
 */
export async function applySignedFiles(
  options: ApplySignedOptions,
  runner: CommandRunner = rt.defaultCommandRunner,
): Promise<ApplySignedResult> {
  const targets = options.targets.map((t) => resolve(t));
  const backups = new Map<string, string>();
  const swapped: string[] = [];
  let backupDir: string | undefined;
  try {
    if (options.submitOutcome !== "success") {
      throw new Error(`the SignPath signing request did not complete (outcome: ${options.submitOutcome || "none"})`);
    }
    if (targets.length === 0) throw new Error("no files to sign");
    const names = targets.map((t) => basename(t).toLowerCase());
    if (new Set(names).size !== names.length) throw new Error("two targets share a file name; SignPath returns files flat");
    const signedFiles: string[] = [];
    for (const target of targets) {
      if (!(await isRegularFile(target))) throw new Error(`${basename(target)} is not in place`);
      const signed = join(resolve(options.signedDir), basename(target));
      if (!(await isRegularFile(signed))) throw new Error(`SignPath returned no ${basename(target)} at the artifact root`);
      if ((await sha256File(signed)) === (await sha256File(target))) {
        throw new Error(`the ${basename(target)} SignPath returned is byte-identical to the unsigned one`);
      }
      signedFiles.push(signed);
    }
    const verdict = await verifyAuthenticodeFiles(signedFiles, options.trust, runner);
    if (verdict.problems.length > 0) throw new Error(verdict.problems.join("; "));

    backupDir = await mkdtemp(join(tmpdir(), "goat2-unsigned-"));
    for (const [i, target] of targets.entries()) {
      const backup = join(backupDir, String(i));
      await copyFile(target, backup);
      backups.set(target, backup);
    }
    for (const [i, target] of targets.entries()) {
      const signed = signedFiles[i] ?? "";
      swapped.push(target);
      await copyFile(signed, target);
      if ((await sha256File(target)) !== (await sha256File(signed))) throw new Error(`${basename(target)} did not copy intact`);
    }
    return { signed: true, reason: `${targets.map((t) => basename(t)).join(", ")} Authenticode-signed (${options.trust} trust)` };
  } catch (error) {
    const reason = error instanceof Error ? error.message : String(error);
    const restoreProblems: string[] = [];
    for (const target of swapped) {
      const backup = backups.get(target);
      try {
        if (backup !== undefined) await copyFile(backup, target);
      } catch (restoreError) {
        restoreProblems.push(`${basename(target)}: ${restoreError instanceof Error ? restoreError.message : String(restoreError)}`);
      }
    }
    return { signed: false, reason: restoreProblems.length > 0 ? `${reason}; restoring failed: ${restoreProblems.join("; ")}` : reason };
  } finally {
    if (backupDir !== undefined) await rm(backupDir, { recursive: true, force: true });
  }
}

export interface RebuildInstallerOptions {
  /** installer.nsi in the kept stage (package-platform-release.ts --windows-stage-dir). */
  readonly nsiPath: string;
  /** The setup exe that script writes (its OutFile); restored when the rebuild fails. */
  readonly setupExe: string;
}

/** Rebuilds the NSIS installer from the kept stage. Never throws; a failure leaves the earlier setup exe in place. */
export async function rebuildInstaller(
  options: RebuildInstallerOptions,
  runner: CommandRunner = rt.defaultCommandRunner,
): Promise<{ readonly rebuilt: boolean; readonly reason: string }> {
  const setupExe = resolve(options.setupExe);
  let backupDir: string | undefined;
  try {
    const nsiPath = resolve(options.nsiPath);
    const nsi = await readFile(nsiPath, "utf8");
    const outFile = /^\s*OutFile "([^"]+)"/mu.exec(nsi)?.[1];
    if (outFile === undefined || resolve(outFile) !== setupExe) {
      throw new Error(`${basename(nsiPath)} does not write ${basename(setupExe)}`);
    }
    if (!(await isRegularFile(setupExe))) throw new Error(`${basename(setupExe)} is not in place`);
    backupDir = await mkdtemp(join(tmpdir(), "goat2-setup-"));
    const backup = join(backupDir, "setup.exe");
    await copyFile(setupExe, backup);
    const res = await runner("makensis", [nsiPath]);
    if (res.exitCode !== 0 || !(await isRegularFile(setupExe))) {
      await copyFile(backup, setupExe);
      const tail = (res.stderr || res.stdout).trim().split(/\r?\n/u).slice(-3).join(" ");
      throw new Error(`makensis failed (exit ${res.exitCode})${tail ? `: ${tail}` : ""}`);
    }
    return { rebuilt: true, reason: `${basename(setupExe)} rebuilt from the signed desktop exe` };
  } catch (error) {
    return { rebuilt: false, reason: error instanceof Error ? error.message : String(error) };
  } finally {
    if (backupDir !== undefined) await rm(backupDir, { recursive: true, force: true });
  }
}

/** Files verify-release-artifacts checks with --expect-authenticode (each scope only after its swap reported signed). */
export const AUTHENTICODE_SCOPES = ["cli", "desktop-exe", "installer"] as const;
export type AuthenticodeScope = (typeof AUTHENTICODE_SCOPES)[number];

export function parseAuthenticodeScopes(raw: string): AuthenticodeScope[] {
  const out: AuthenticodeScope[] = [];
  for (const part of raw.split(",").map((s) => s.trim()).filter((s) => s.length > 0)) {
    const scope = AUTHENTICODE_SCOPES.find((s) => s === part);
    if (scope === undefined) throw new Error(`unknown Authenticode scope '${part}' (expected ${AUTHENTICODE_SCOPES.join(", ")})`);
    if (!out.includes(scope)) out.push(scope);
  }
  return out;
}

/**
 * What verify-release-artifacts platform checks: each listed scope must carry a valid signature for this trust. With
 * no expectation nothing is checked, so an unsigned build verifies exactly as before.
 */
export interface AuthenticodeExpectation {
  readonly trust: SigningTrust;
  readonly scopes: readonly AuthenticodeScope[];
}

/** Checks one scope's files when the expectation lists it, recording problems and checks under the label. */
export async function checkAuthenticodeScope(params: {
  readonly expected: AuthenticodeExpectation | undefined;
  readonly scope: AuthenticodeScope;
  readonly label: string;
  readonly files: readonly string[];
  readonly runner: CommandRunner;
  readonly problems: string[];
  readonly checks: string[];
}): Promise<void> {
  const expected = params.expected;
  if (expected === undefined || !expected.scopes.includes(params.scope)) return;
  const verdict = await verifyAuthenticodeFiles(params.files, expected.trust, params.runner);
  params.problems.push(...verdict.problems.map((p) => `${params.label}: ${p}`));
  params.checks.push(...verdict.checks.map((c) => `${params.label}: ${c}`));
}

export function parseTrust(raw: string): SigningTrust {
  if (raw !== "release" && raw !== "test") throw new Error(`trust must be release or test, got: ${raw}`);
  return raw;
}

export interface CliIo {
  readonly env: Readonly<Record<string, string | undefined>>;
  readonly write: (text: string) => void;
  readonly runner: CommandRunner;
}

async function writeOutputs(io: CliIo, lines: string): Promise<void> {
  const out = io.env["GITHUB_OUTPUT"];
  if (out) await appendFile(out, lines);
}

async function writeSummary(io: CliIo, line: string): Promise<void> {
  const summary = io.env["GITHUB_STEP_SUMMARY"];
  if (summary) await appendFile(summary, `- ${line}\n`);
}

function annotate(level: SigningLevel, message: string): string {
  return level === "info" ? message : `::${level}::${message}`;
}

function parseCliArgs(
  argv: readonly string[],
  valueFlags: readonly string[],
  listFlags: readonly string[],
): { readonly values: Map<string, string>; readonly lists: Map<string, string[]> } {
  const values = new Map<string, string>();
  const lists = new Map<string, string[]>();
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i] ?? "";
    if (!valueFlags.includes(arg) && !listFlags.includes(arg)) throw new Error(`Unknown option: ${arg}`);
    const value = argv[++i];
    if (value === undefined || value.startsWith("--")) throw new Error(`${arg} requires a value`);
    if (listFlags.includes(arg)) lists.set(arg, [...(lists.get(arg) ?? []), value]);
    else values.set(arg, value);
  }
  return { values, lists };
}

/**
 * Whether a Windows build must be fully signed: signing is on and the run is a dry run (the evidence run for SignPath)
 * or GOAT2_SIGNPATH_REQUIRED is on. A published release without it ships unsigned parts with a warning.
 */
export function isSigningEnforced(policy: { readonly enabled: string; readonly required: string; readonly dryRun: string }): boolean {
  return policy.enabled.trim() === "on" && (policy.dryRun !== "false" || policy.required.trim() === "on");
}

/** isSigningEnforced read from a step's environment: GOAT2_SIGNPATH_ENABLED, GOAT2_SIGNPATH_REQUIRED and DRY_RUN. */
export function signingRequiredFromEnv(env: Readonly<Record<string, string | undefined>>): boolean {
  return isSigningEnforced({
    enabled: env["GOAT2_SIGNPATH_ENABLED"] ?? "",
    required: env["GOAT2_SIGNPATH_REQUIRED"] ?? "",
    dryRun: env["DRY_RUN"] ?? "",
  });
}

export interface SigningResult {
  readonly binaries: boolean;
  /** Counted only when the installer was rebuilt around the signed exe: otherwise the shipped installer holds the unsigned one. */
  readonly desktopExe: boolean;
  readonly installer: boolean;
  readonly signedCount: number;
  readonly total: 3;
  readonly enforced: boolean;
  readonly blocking: boolean;
}

/** What a leg's signing steps reported (their outputs, passed as env), counted. */
export function signingResult(env: Readonly<Record<string, string | undefined>>): SigningResult {
  const binaries = env["SIGNED_BIN"] === "true";
  const desktopExe = env["SIGNED_EXE"] === "true" && env["REBUILT_INSTALLER"] === "true";
  const installer = env["SIGNED_SETUP"] === "true";
  const signedCount = [binaries, desktopExe, installer].filter(Boolean).length;
  const enforced = isSigningEnforced({
    enabled: env["GOAT2_SIGNPATH_ENABLED"] ?? "",
    required: env["GOAT2_SIGNPATH_REQUIRED"] ?? "",
    dryRun: env["DRY_RUN"] ?? "",
  });
  return { binaries, desktopExe, installer, signedCount, total: 3, enforced, blocking: enforced && signedCount < 3 };
}

export async function runCli(argv: readonly string[], io: CliIo): Promise<number> {
  const [command, ...rest] = argv;
  if (command === "result") {
    const result = signingResult(io.env);
    const key = /^win-(x64|arm64)$/u.test(io.env["MATRIX_KEY"] ?? "") ? io.env["MATRIX_KEY"] : "unknown";
    const unsigned = (["binaries", "desktopExe", "installer"] as const).filter((part) => !result[part]);
    const line = `signpath_signed_count=${result.signedCount}/3 (${key}); unsigned: ${unsigned.join(", ") || "none"}`;
    await writeOutputs(io, `signed_count=${result.signedCount}\nsigned_total=3\nblocking=${result.blocking}\n`);
    await writeSummary(io, line);
    if (result.blocking) io.write(`::error::${line}\n`);
    else if ((io.env["GOAT2_SIGNPATH_ENABLED"] ?? "").trim() === "on" && unsigned.length > 0) io.write(`::warning::${line}\n`);
    return 0;
  }
  if (command === "plan") {
    let plan: SigningPlan;
    try {
      plan = planWindowsSigning(planInputFromEnv(io.env));
    } catch (error) {
      plan = skip("warning", `signing plan failed (${error instanceof Error ? error.message : String(error)}); Windows files stay unsigned.`);
    }
    io.write(`${annotate(plan.level, plan.message)}\n`);
    await writeOutputs(io, formatPlanOutputs(plan));
    return 0;
  }
  if (command === "apply") {
    let result: ApplySignedResult;
    try {
      const args = parseCliArgs(rest, ["--signed-dir", "--outcome", "--trust"], ["--target"]);
      result = await applySignedFiles(
        {
          targets: args.lists.get("--target") ?? [],
          signedDir: args.values.get("--signed-dir") ?? "",
          submitOutcome: args.values.get("--outcome") ?? "",
          trust: parseTrust(args.values.get("--trust") ?? ""),
        },
        io.runner,
      );
    } catch (error) {
      result = { signed: false, reason: error instanceof Error ? error.message : String(error) };
    }
    const line = result.signed ? result.reason : `shipping unsigned: ${result.reason}`;
    io.write(`${result.signed ? line : annotate("warning", line)}\n`);
    await writeSummary(io, line);
    await writeOutputs(io, `signed=${result.signed}\n`);
    return 0;
  }
  if (command === "rebuild-installer") {
    let result: { readonly rebuilt: boolean; readonly reason: string };
    try {
      const args = parseCliArgs(rest, ["--nsi", "--setup-exe"], []);
      result = await rebuildInstaller({ nsiPath: args.values.get("--nsi") ?? "", setupExe: args.values.get("--setup-exe") ?? "" }, io.runner);
    } catch (error) {
      result = { rebuilt: false, reason: error instanceof Error ? error.message : String(error) };
    }
    const line = result.rebuilt ? result.reason : `installer keeps the unsigned desktop exe: ${result.reason}`;
    io.write(`${result.rebuilt ? line : annotate("warning", line)}\n`);
    await writeSummary(io, line);
    await writeOutputs(io, `rebuilt=${result.rebuilt}\n`);
    return 0;
  }
  if (command === "stage") {
    const args = parseCliArgs(rest, ["--bin-dir", "--out"], []);
    const names = await stageFirstPartyBinaries(args.values.get("--bin-dir") ?? "", args.values.get("--out") ?? "");
    io.write(`staged for signing: ${names.join(", ")}\n`);
    return 0;
  }
  if (command === "verify") {
    const args = parseCliArgs(rest, ["--trust"], ["--file"]);
    const files = args.lists.get("--file") ?? [];
    if (files.length === 0) throw new Error("verify needs at least one --file");
    const verdict = await verifyAuthenticodeFiles(files, parseTrust(args.values.get("--trust") ?? ""), io.runner);
    for (const check of verdict.checks) io.write(`ok: ${check}\n`);
    for (const problem of verdict.problems) io.write(`FAILED: ${problem}\n`);
    return verdict.problems.length === 0 ? 0 : 1;
  }
  throw new Error(`Expected subcommand plan, stage, apply, rebuild-installer or verify, got: ${String(command ?? "")}`);
}

if (rt.isMainModule(import.meta.url)) {
  try {
    process.exitCode = await runCli(process.argv.slice(2), {
      env: process.env,
      write: (text) => process.stdout.write(text),
      runner: rt.defaultCommandRunner,
    });
  } catch (error) {
    process.stderr.write(`windows-signing: ${error instanceof Error ? error.message : String(error)}\n`);
    process.exitCode = 1;
  }
}
