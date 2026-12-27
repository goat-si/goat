#!/usr/bin/env node
// Writes the desktop app's build-info.json (read by apps/desktop/src/main.ts readBuildInfo) for every packager:
// scripts/build-dev-app.sh (macOS Dev, Nightly, Stable) and scripts/release/package-platform-release.ts (Linux,
// Windows). Besides the fields the app already reads it records hostVersion: the version the bundled goat2-host
// reports, checked against that binary before it is written, so the app can tell whether a running host is the one
// it ships.
//
// The host's version rule (crates/goat2-host/src/server.rs version()): GOAT2_BUILD_VERSION when a build stamped it
// (the release tag), else the goat2-host crate version plus the first 12 characters of GOAT2_BUILD_COMMIT, else the
// crate version alone. The check either runs `goat2-host version` (native builds) or, for a cross-compiled binary
// that cannot run here, requires the stamp the rule depends on inside the binary's bytes.
//
//   node apps/desktop/scripts/write-build-info.ts --out <dir>/build-info.json --sha <40 hex> --branch <name>
//     --dirty true|false --built-at <ISO time> --inspect true|false --channel dev|nightly|stable
//     --host-binary <path> [--build-version <stamp>] [--verify exec|scan] [--repo-root <dir>]
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

/** The fields of build-info.json, in the order they are written. */
export interface BuildInfo {
  /** First 12 characters of sha (v1 DesktopAppIdentity COMMIT_HASH_DISPLAY_LENGTH). */
  readonly commit: string;
  readonly sha: string;
  readonly branch: string;
  readonly dirty: boolean;
  readonly builtAt: string;
  /** The build kept the Node inspector (GOAT2_DEV_INSPECT=1). */
  readonly inspect: boolean;
  readonly channel: string;
  /** What the bundled goat2-host prints for `goat2-host version`. */
  readonly hostVersion: string;
}

export interface HostVersionInput {
  /** GOAT2_BUILD_VERSION the host was built with; empty or undefined when unset. */
  readonly buildVersion?: string | undefined;
  /** GOAT2_BUILD_COMMIT the host was built with (the full SHA). */
  readonly buildCommit: string;
  /** goat2-host's Cargo.toml version (CARGO_PKG_VERSION). */
  readonly crateVersion: string;
}

export type HostVerifyMode = "exec" | "scan";

const SHA_RE = /^[0-9a-f]{40}$/;
const CHANNELS = new Set(["dev", "nightly", "stable"]);

/** The version goat2-host reports for these build inputs (mirrors crates/goat2-host/src/server.rs version()). */
export function expectedHostVersion(input: HostVersionInput): string {
  if (input.buildVersion !== undefined && input.buildVersion !== "") return input.buildVersion;
  if (input.buildCommit !== "") return `${input.crateVersion}+${input.buildCommit.slice(0, 12)}`;
  return input.crateVersion;
}

/** goat2-host's crate version from crates/goat2-host/Cargo.toml (a literal `version = "x"`, not inherited). */
export function readHostCrateVersion(repoRoot: string): string {
  const manifest = readFileSync(join(repoRoot, "crates", "goat2-host", "Cargo.toml"), "utf8");
  const pkg = /^\[package\]\s*$([\s\S]*?)(?=^\[|(?![\s\S]))/m.exec(manifest)?.[1] ?? "";
  const version = /^version\s*=\s*"([^"]+)"\s*$/m.exec(pkg)?.[1];
  if (version === undefined) throw new Error("crates/goat2-host/Cargo.toml: no literal [package] version");
  return version;
}

/** Parses `goat2-host version` output: one JSON object `{"version": "<non-empty string>"}`. */
export function parseHostVersionOutput(stdout: string): string {
  let parsed: unknown;
  try {
    parsed = JSON.parse(stdout.trim());
  } catch {
    throw new Error(`goat2-host version printed no JSON: ${JSON.stringify(stdout.slice(0, 200))}`);
  }
  const version = (parsed as { version?: unknown } | null)?.version;
  if (typeof version !== "string" || version === "") {
    throw new Error(`goat2-host version printed no version: ${JSON.stringify(stdout.slice(0, 200))}`);
  }
  return version;
}

/** Runs `<hostBinary> version` with no inherited host identity (only PATH, so no GOAT2_* reaches it). */
export function runHostVersion(hostBinary: string): string {
  const stdout = execFileSync(hostBinary, ["version"], {
    encoding: "utf8",
    env: { PATH: process.env.PATH ?? "" },
    timeout: 30_000,
    windowsHide: true,
  });
  return parseHostVersionOutput(stdout);
}

/** Node's platform and CPU names of an ELF, PE or Mach-O (64-bit, one architecture) header, or null. */
export function executableTarget(header: Buffer): { readonly platform: string; readonly arch: string } | null {
  const target = (platform: string, arch: string | undefined) => (arch === undefined ? null : { platform, arch });
  if (header.length >= 20 && header.readUInt32BE(0) === 0x7f454c46) {
    return target("linux", new Map([[62, "x64"], [183, "arm64"]]).get(header.readUInt16LE(18)));
  }
  if (header.length >= 8 && header.readUInt32LE(0) === 0xfeedfacf) {
    return target("darwin", new Map([[0x01000007, "x64"], [0x0100000c, "arm64"]]).get(header.readUInt32LE(4)));
  }
  if (header.length >= 64 && header.toString("latin1", 0, 2) === "MZ") {
    const pe = header.readUInt32LE(60);
    if (pe + 6 > header.length || header.readUInt32BE(pe) !== 0x50450000) return null;
    return target("win32", new Map([[0x8664, "x64"], [0xaa64, "arm64"]]).get(header.readUInt16LE(pe + 4)));
  }
  return null;
}

/**
 * The bundled host's version, verified against the binary. `exec` runs it and requires its answer to equal the
 * expected version. `scan` is for a binary that may be built for another platform: one built for this machine is run
 * all the same, and only a foreign one must hold the stamp the version is made of (GOAT2_BUILD_VERSION, else the full
 * GOAT2_BUILD_COMMIT). The bytes alone cannot refuse an x64 binary: the compiler may write a stamp as short as
 * `goat2-v0.1.0` into two instructions, and then it is nowhere in one piece. Throws on any mismatch.
 */
export function resolveHostVersion(
  hostBinary: string,
  input: HostVersionInput,
  mode: HostVerifyMode,
  run: (binary: string) => string = runHostVersion,
  machine: { readonly platform: string; readonly arch: string } = process,
): string {
  const expected = expectedHostVersion(input);
  const binary = mode === "scan" ? readFileSync(hostBinary) : undefined;
  const built = binary === undefined ? null : executableTarget(binary);
  if (binary === undefined || (built?.platform === machine.platform && built.arch === machine.arch)) {
    const reported = run(hostBinary);
    if (reported !== expected) {
      throw new Error(`${hostBinary} reports version ${reported}, but this build stamps ${expected}`);
    }
    return reported;
  }
  const stamp = input.buildVersion !== undefined && input.buildVersion !== "" ? input.buildVersion : input.buildCommit;
  if (stamp === "") throw new Error("scan needs GOAT2_BUILD_VERSION or GOAT2_BUILD_COMMIT: nothing to look for");
  if (!binary.includes(Buffer.from(stamp, "utf8"))) {
    throw new Error(`${hostBinary} does not contain the build stamp ${stamp}: it was built with other inputs`);
  }
  return expected;
}

/** Checks every field; the app parses this file with no validation of its own. */
export function validateBuildInfo(info: BuildInfo): BuildInfo {
  if (!SHA_RE.test(info.sha)) throw new Error(`sha must be 40 lowercase hex characters, got ${info.sha}`);
  if (info.commit !== info.sha.slice(0, 12)) throw new Error(`commit must be the first 12 characters of sha`);
  if (info.branch === "") throw new Error("branch is empty");
  if (Number.isNaN(Date.parse(info.builtAt))) throw new Error(`builtAt is not a date: ${info.builtAt}`);
  if (!CHANNELS.has(info.channel)) throw new Error(`channel must be dev, nightly or stable, got ${info.channel}`);
  if (info.hostVersion === "") throw new Error("hostVersion is empty");
  return info;
}

export function serializeBuildInfo(info: BuildInfo): string {
  const v = validateBuildInfo(info);
  const ordered = {
    commit: v.commit,
    sha: v.sha,
    branch: v.branch,
    dirty: v.dirty,
    builtAt: v.builtAt,
    inspect: v.inspect,
    channel: v.channel,
    hostVersion: v.hostVersion,
    desktopHostCompatibility: readFileSync(new URL("../../../crates/goat2-host-kit/src/desktop-host-compatibility.txt", import.meta.url), "utf8").trim(),
  };
  return `${JSON.stringify(ordered, null, 2)}\n`;
}

export function writeBuildInfo(file: string, info: BuildInfo): void {
  writeFileSync(file, serializeBuildInfo(info), "utf8");
}

function parseBool(flag: string, value: string): boolean {
  if (value === "true") return true;
  if (value === "false") return false;
  throw new Error(`${flag} must be true or false, got ${value}`);
}

export interface WriteBuildInfoArgs {
  readonly out: string;
  readonly sha: string;
  readonly branch: string;
  readonly dirty: boolean;
  readonly builtAt: string;
  readonly inspect: boolean;
  readonly channel: string;
  readonly hostBinary: string;
  readonly buildVersion: string;
  readonly verify: HostVerifyMode;
  readonly repoRoot: string;
}

export function parseWriteBuildInfoArgs(argv: readonly string[], defaultRepoRoot: string): WriteBuildInfoArgs {
  const values = new Map<string, string>();
  const known = new Set([
    "--out", "--sha", "--branch", "--dirty", "--built-at", "--inspect", "--channel",
    "--host-binary", "--build-version", "--verify", "--repo-root",
  ]);
  for (let i = 0; i < argv.length; i += 1) {
    const flag = argv[i] ?? "";
    if (!known.has(flag)) throw new Error(`unknown option ${flag}`);
    const value = argv[i + 1];
    // --build-version may be empty (a Dev build leaves GOAT2_BUILD_VERSION unset).
    if (value === undefined || value.startsWith("--")) throw new Error(`${flag} needs a value`);
    values.set(flag, value);
    i += 1;
  }
  const need = (flag: string): string => {
    const v = values.get(flag);
    if (v === undefined || v === "") throw new Error(`missing ${flag}`);
    return v;
  };
  const verify = values.get("--verify") ?? "exec";
  if (verify !== "exec" && verify !== "scan") throw new Error(`--verify must be exec or scan, got ${verify}`);
  return {
    out: need("--out"),
    sha: need("--sha"),
    branch: need("--branch"),
    dirty: parseBool("--dirty", need("--dirty")),
    builtAt: need("--built-at"),
    inspect: parseBool("--inspect", need("--inspect")),
    channel: need("--channel"),
    hostBinary: need("--host-binary"),
    buildVersion: values.get("--build-version") ?? "",
    verify,
    repoRoot: resolve(values.get("--repo-root") ?? defaultRepoRoot),
  };
}

/** Resolves hostVersion from the binary, then writes the file. Returns what it wrote. */
export function writeBuildInfoFromArgs(args: WriteBuildInfoArgs, run?: (binary: string) => string): BuildInfo {
  const hostVersion = resolveHostVersion(
    args.hostBinary,
    { buildVersion: args.buildVersion, buildCommit: args.sha, crateVersion: readHostCrateVersion(args.repoRoot) },
    args.verify,
    run,
  );
  const info: BuildInfo = {
    commit: args.sha.slice(0, 12),
    sha: args.sha,
    branch: args.branch,
    dirty: args.dirty,
    builtAt: args.builtAt,
    inspect: args.inspect,
    channel: args.channel,
    hostVersion,
  };
  writeBuildInfo(args.out, info);
  return info;
}

if (process.argv[1] !== undefined && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
    const info = writeBuildInfoFromArgs(parseWriteBuildInfoArgs(process.argv.slice(2), repoRoot));
    process.stdout.write(`build-info.json: hostVersion ${info.hostVersion}\n`);
  } catch (error) {
    process.stderr.write(`write-build-info: ${error instanceof Error ? error.message : String(error)}\n`);
    process.exit(1);
  }
}
