import { execFile } from "node:child_process";
import { createHash, createPrivateKey, createPublicKey, sign, verify } from "node:crypto";
import { realpathSync } from "node:fs";
import { lstat, open, readdir, readlink, realpath } from "node:fs/promises";
import { basename, dirname, isAbsolute, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const GOAT2_RELEASES_REPO = "goat-si/goat2-releases";
export const GOAT2_SOURCE_REPO = "goat-si/goat";
export const GOAT2_APPLE_TEAM_ID = "U9ATA49N28";
export const DEFAULT_ED25519_SIGNING_KEY_ENV = "GOAT2_RELEASE_ED25519_PRIVATE_KEY";
export { LINUX_MAX_GLIBC_VERSION, LINUX_MAX_GLIBC_VERSION_STRING, LINUX_MAX_GLIBCXX_VERSION, LINUX_MAX_GLIBCXX_VERSION_STRING, LINUX_MAX_CXXABI_VERSION, LINUX_MAX_CXXABI_VERSION_STRING, MACOS_MAX_MINOS_VERSION, MACOS_MAX_MINOS_VERSION_STRING, MACOS_SERVER_NODE_MAX_MINOS_VERSION, MACOS_SERVER_NODE_MAX_MINOS_VERSION_STRING, WINDOWS_RUST_FORBIDDEN_HARD_IMPORTS, WINDOWS_ORT_FORBIDDEN_HARD_IMPORTS } from "./verify-abi-floor.ts";
export { GOAT2_LINUX_CUA_ENTRIES, GOAT2_WINDOWS_CUA_ENTRIES, parseIncludeLinuxCuaEnv, serverCuaDriverBinaries, serverCuaDriverEntries, serverHcRelPath, serverNodeRelPath, serverOrtRelPath, SPEECH_ENGINE_DIR, speechEngineEntries, speechEngineForTarget, speechEngineLibrary, LEGACY_SPEECH_HELPER_ENTRIES, LEGACY_BROWSER_HELPER_ENTRIES, LEGACY_FORGE_HELPER_ENTRIES, legacyUpdateCompatEntries, type CuaDriverBundleOptions } from "./server-archive-layout.ts";
import { serverCuaDriverEntries, serverNodeRelPath, serverOrtRelPath, speechEngineEntries, type CuaDriverBundleOptions } from "./server-archive-layout.ts";

export const GOAT2_CLI_BINARIES = [
  "goat2-host",
  "goat2",
  "goat2-acp-mcp-bridge",
  "goat2-screen-cell",
] as const;
export const GOAT2_PEN_BINARY = "goat2-pen";
/**
 * The Rust Pen 2 node (Phase 4a-2, docs/design/devlog/2026-12-19-pen-rust-phase4a-2-packaging.md): built by
 * scripts/release/build-pen-rust.sh with the release version stamped, shipped beside goat2-pen in every bundle. goat2-host
 * runs it only when GOAT_PEN_IMPL=rust or the Labs switch selects Rust (crates/goat2-mesh/src/pen/impl_select.rs); Go
 * goat2-pen stays the default.
 */
export const GOAT2_PEN_RUST_BINARY = "goat2-pen-rust";
/** Both Pen 2 nodes a release bundle ships beside goat2-host: Go goat2-pen (the default) and Rust goat2-pen-rust. */
export const GOAT2_PEN_BINARIES = [GOAT2_PEN_BINARY, GOAT2_PEN_RUST_BINARY] as const;

// Server core archive (goat2-host-<platform>-<arch>.{tar.gz,zip}): binaries, the Pen 2 node (goat2-pen, release channel,
// built from pen/ by scripts/release/build-pen.sh), helpers, pinned Node, hc, ORT (Linux/Win), and release public key.
export const GOAT2_SERVER_HELPERS = [] as const;
export type ServerHelper = (typeof GOAT2_SERVER_HELPERS)[number];

/** The Node helpers a target ships (every target ships all of them). */
export function serverHelpersForTarget(_platform: ReleasePlatform, _arch: CrossArch): readonly ServerHelper[] {
  return GOAT2_SERVER_HELPERS;
}

export interface PinnedDownload {
  readonly url: string;
  readonly sha256: string;
}

/** Node for the server helpers: the repo's engines.node, from https://nodejs.org/dist/v26.12.1/SHASUMS256.txt. */
export const GOAT2_SERVER_NODE_VERSION = "26.12.1";
export const GOAT2_SERVER_NODE_PINS: Readonly<Record<TargetKey, PinnedDownload>> = {
  "mac-arm64": { url: "https://nodejs.org/dist/v26.12.1/node-v26.12.1-darwin-arm64.tar.gz", sha256: "1901d539912c02afa10d1cc126943a8855a7eedebe830119463470db5e6c59e8" },
  "linux-x64": { url: "https://nodejs.org/dist/v26.12.1/node-v26.12.1-linux-x64.tar.gz", sha256: "0fd1eb7770598f52a21995edf6ed35fc690400fa437c2386af329519e9143132" },
  "linux-arm64": { url: "https://nodejs.org/dist/v26.12.1/node-v26.12.1-linux-arm64.tar.gz", sha256: "a6c01af459dd8972ab3fb08ee5da81244d26ba8c4944a62d5bbba8c597ae154f" },
  "win-x64": { url: "https://nodejs.org/dist/v26.12.1/node-v26.12.1-win-x64.zip", sha256: "b3efd5c70cba3308ed46e7e699a9b8aac075bbc6b027fcb39c84c31acc25e2b4" },
  "win-arm64": { url: "https://nodejs.org/dist/v26.12.1/node-v26.12.1-win-arm64.zip", sha256: "34567581ee63967b37afb6b7a0cc63a2d550a43d5d838adb75982d7e356f2e2c" },
};

/** herdr-core `hc` (https://releases.herdr.dev/core/0.1.22/manifest.json); must equal goat2-host-terminal HC_PINNED_VERSION. Windows ships x64 hc.exe + conpty/ (runs natively on x64 and under Windows 11 ARM64 emulation). */
export const GOAT2_HC_VERSION = "0.1.22";
const GOAT2_HC_WIN_X64_PIN: PinnedDownload = { url: "https://releases.herdr.dev/core/0.1.22/herdr-core-windows-x86_64.zip", sha256: "37cae9d6c522e205efcdb55a42d354285f41b8cbb4c6e60fb505b73b151966c9" };
export const GOAT2_HC_PINS: Readonly<Record<TargetKey, PinnedDownload>> = {
  "mac-arm64": { url: "https://releases.herdr.dev/core/0.1.22/herdr-core-macos-aarch64.tar.gz", sha256: "90798daadefa8d126b90ef0bcdbe9c7dda9c6cfbf011a247065ab5da348f350e" },
  "linux-x64": { url: "https://releases.herdr.dev/core/0.1.22/herdr-core-linux-x86_64.tar.gz", sha256: "3054ec3992ce80c5715d721caa9dcefa6056721d15dc113f4750afce763ba5df" },
  "linux-arm64": { url: "https://releases.herdr.dev/core/0.1.22/herdr-core-linux-aarch64.tar.gz", sha256: "98757985245d45f8d73dd85e68b139b7f167c28488bb89edd9834c3f5a5cf4cf" },
  "win-x64": GOAT2_HC_WIN_X64_PIN,
  "win-arm64": GOAT2_HC_WIN_X64_PIN,
};

/** Official Microsoft.ML.OnnxRuntime NuGet package (manylinux_2_28 Linux GLIBC 2.28 / GLIBCXX 3.4.22, Microsoft-signed CPU Windows DLL without DirectML). */
export const GOAT2_ORT_VERSION = "1.31.1";
export const GOAT2_ORT_NUGET_PIN: PinnedDownload = {
  url: "https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/1.31.1/microsoft.ml.onnxruntime.1.31.1.nupkg",
  sha256: "6871ccbc97f3d5bdb4095a1dcec33aa78d56f6ed8de5980ef5fa1d9f2e7c679a",
};

/** The Pen 2 node beside goat2-host in a server archive (goat2-host finds it there before PATH). */
export function serverPenRelPath(platform: ReleasePlatform): string { return platform === "windows" ? `${GOAT2_PEN_BINARY}.exe` : GOAT2_PEN_BINARY; }
/** The Rust Pen 2 node beside goat2-host in a server archive and a desktop bundle's bin folder. */
export function serverPenRustRelPath(platform: ReleasePlatform): string { return platform === "windows" ? `${GOAT2_PEN_RUST_BINARY}.exe` : GOAT2_PEN_RUST_BINARY; }
/** Both Pen 2 nodes ([GOAT2_PEN_BINARIES]) as file names for `platform`, Go first. */
export function serverPenRelPaths(platform: ReleasePlatform): readonly string[] { return [serverPenRelPath(platform), serverPenRustRelPath(platform)]; }

/** Every path (relative to the archive root folder) a server archive must hold. Packager, verifier, Rust updater and installers share this exact list. */
export function requiredServerArchiveEntries(platform: ReleasePlatform, arch: "x64" | "arm64", cuaOptions?: CuaDriverBundleOptions): readonly string[] {
  const exe = platform === "windows" ? ".exe" : "";
  const ortRel = serverOrtRelPath(platform);
  const entries: string[] = [
    ...GOAT2_CLI_BINARIES.map((name) => `${name}${exe}`),
    serverPenRelPath(platform),
    ...(ortRel !== null ? [ortRel] : []),
    "LICENSE", "NOTICE", "runtime-manifest.json", "release-public-key.pem",
    serverNodeRelPath(platform), "node/LICENSE",
  ];
  for (const helper of serverHelpersForTarget(platform, arch)) {
    entries.push(`${helper}/package.json`, `${helper}/dist/main.js`, `${helper}/node_modules/`);
  }
  if (platform === "windows") {
    entries.push("hc.exe", "conpty/conpty.dll", "conpty/x64/OpenConsole.exe", "herdr-core/LICENSE", "herdr-core/THIRD-PARTY-NOTICES/");
  } else {
    entries.push("hc", "herdr-core/LICENSE", "herdr-core/THIRD-PARTY-NOTICES");
  }
  entries.push(...serverCuaDriverEntries(platform, cuaOptions));
  entries.push(...speechEngineEntries(platform, arch));
  return entries;
}

/**
 * What a server archive built by this release must hold: [requiredServerArchiveEntries] plus the Rust Pen 2 node. The
 * packagers and the release verifier check this list. The installers and the host updater keep checking
 * [requiredServerArchiveEntries] only, so an archive from before goat2-pen-rust shipped still installs and rolls back;
 * they copy the whole archive folder, so goat2-pen-rust lands beside goat2-host all the same.
 */
export function releaseServerArchiveEntries(platform: ReleasePlatform, arch: "x64" | "arm64", cuaOptions?: CuaDriverBundleOptions): readonly string[] {
  return [...requiredServerArchiveEntries(platform, arch, cuaOptions), serverPenRustRelPath(platform)];
}

export type ReleaseChannel = "nightly" | "stable";
export type FeedChannel = "nightly" | "latest";
export type ReleasePlatform = "darwin" | "linux" | "windows";
export type CrossPlatform = "linux" | "windows";
export type CrossArch = "x64" | "arm64";
export type TargetKey = "mac-arm64" | "linux-x64" | "linux-arm64" | "win-x64" | "win-arm64";

export const ALL_TARGET_KEYS: readonly TargetKey[] = [
  "mac-arm64",
  "linux-x64",
  "linux-arm64",
  "win-x64",
  "win-arm64",
] as const;

export function feedChannelForReleaseChannel(channel: ReleaseChannel): FeedChannel {
  return channel === "nightly" ? "nightly" : "latest";
}

export function feedFileName(channel: ReleaseChannel): string {
  return `${feedChannelForReleaseChannel(channel)}.json`;
}

export function hostFeedFileName(channel: ReleaseChannel): string {
  return `host-${feedChannelForReleaseChannel(channel)}.json`;
}

export function expectedDesktopBundleId(channel: ReleaseChannel): string {
  const ch = validateReleaseChannel(channel);
  return ch === "nightly" ? "si.goat.goat2.nightly" : "si.goat.goat2";
}

export function expectedCuHelperBundleId(channel: ReleaseChannel): string {
  const ch = validateReleaseChannel(channel);
  return ch === "nightly"
    ? "si.goat.goat2.nightly.computer-use"
    : "si.goat.goat2.computer-use";
}

export function validateCrossPlatform(platform: string): CrossPlatform {
  if (platform !== "linux" && platform !== "windows") {
    throw new Error(`Invalid cross-platform target (expected linux or windows): ${JSON.stringify(platform)}`);
  }
  return platform;
}

export function validateCrossArch(arch: string): CrossArch {
  if (arch !== "x64" && arch !== "arm64") {
    throw new Error(`Invalid architecture (expected x64 or arm64): ${JSON.stringify(arch)}`);
  }
  return arch;
}

export function targetKeyFor(platform: CrossPlatform, arch: CrossArch): Exclude<TargetKey, "mac-arm64"> {
  const p = validateCrossPlatform(platform);
  const a = validateCrossArch(arch);
  return p === "linux" ? `linux-${a}` : `win-${a}`;
}

export function desktopFeedPlatformKey(platform: ReleasePlatform, arch: string): string {
  if (!SAFE_SEGMENT_RE.test(arch)) {
    throw new Error(`Invalid arch: ${JSON.stringify(arch)}`);
  }
  return platform === "windows" ? `win32-${arch}` : `${platform}-${arch}`;
}

export function hostFeedPlatformKey(platform: ReleasePlatform, arch: string): string {
  if (!SAFE_SEGMENT_RE.test(arch)) {
    throw new Error(`Invalid arch: ${JSON.stringify(arch)}`);
  }
  return `${platform}-${arch}`;
}

export function verifyReportFileName(targetKey: TargetKey): string {
  return `verify-${targetKey}.json`;
}

const FULL_SHA_RE = /^[0-9a-f]{40}$/u;
const SHORT_SHA_RE = /^[0-9a-f]{12}$/u;
const SHA256_HEX_RE = /^[0-9a-f]{64}$/u;
const TEAM_ID_RE = /^[A-Z0-9]{10}$/u;
const SAFE_SEGMENT_RE = /^[a-z0-9]+$/u;
const SAFE_FILENAME_RE = /^[A-Za-z0-9._-]+$/u;

const STABLE_VERSION_RE = /^(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)$/u;
const NIGHTLY_VERSION_RE =
  /^(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)-nightly\.(?:(?<date>[0-9]{8})\.)?(?<seq>0|[1-9][0-9]*)$/u;

export interface ParsedReleaseTag {
  readonly dryRun: boolean;
  readonly channel: ReleaseChannel;
  readonly version: string;
  readonly tag: string;
  readonly releaseTag: string;
}

function isValidCalendarDate(yyyymmdd: string): boolean {
  const year = Number(yyyymmdd.slice(0, 4));
  const month = Number(yyyymmdd.slice(4, 6));
  const day = Number(yyyymmdd.slice(6, 8));
  if (year < 2000 || month < 1 || month > 12 || day < 1 || day > 31) {
    return false;
  }
  const probe = new Date(Date.UTC(year, month - 1, day));
  return (
    probe.getUTCFullYear() === year &&
    probe.getUTCMonth() === month - 1 &&
    probe.getUTCDate() === day
  );
}

export function isValidReleaseVersion(version: string, channel: ReleaseChannel): boolean {
  if (channel === "stable") {
    return STABLE_VERSION_RE.test(version);
  }
  const match = NIGHTLY_VERSION_RE.exec(version);
  if (match === null) {
    return false;
  }
  const dateGroup = match.groups?.["date"];
  if (dateGroup !== undefined && !isValidCalendarDate(dateGroup)) {
    return false;
  }
  return true;
}

export function validateReleaseChannel(channel: string): ReleaseChannel {
  if (channel !== "nightly" && channel !== "stable") {
    throw new Error(`Invalid GOAT 2 release channel: ${JSON.stringify(channel)}`);
  }
  return channel;
}

export function validateVersionForChannel(version: string, channel: ReleaseChannel): string {
  const validChannel = validateReleaseChannel(channel);
  if (!isValidReleaseVersion(version, validChannel)) {
    throw new Error(`Invalid ${validChannel} release version: ${JSON.stringify(version)}`);
  }
  return version;
}

export function parseReleaseTag(tag: string): ParsedReleaseTag {
  let dryRun = false;
  let version = "";
  if (tag.startsWith("goat2-dryrun-v")) {
    dryRun = true;
    version = tag.slice("goat2-dryrun-v".length);
  } else if (tag.startsWith("goat2-v")) {
    version = tag.slice("goat2-v".length);
  } else {
    throw new Error(`Invalid GOAT 2 release tag: ${JSON.stringify(tag)}`);
  }

  let channel: ReleaseChannel;
  if (isValidReleaseVersion(version, "stable")) {
    channel = "stable";
  } else if (isValidReleaseVersion(version, "nightly")) {
    channel = "nightly";
  } else {
    throw new Error(`Invalid GOAT 2 release tag version: ${JSON.stringify(tag)}`);
  }

  return {
    dryRun,
    channel,
    version,
    tag,
    releaseTag: `goat2-v${version}`,
  };
}

export function validateFullSha(sha: string): string {
  if (!FULL_SHA_RE.test(sha)) {
    throw new Error(`Invalid full git SHA (expected 40 lowercase hex chars): ${JSON.stringify(sha)}`);
  }
  return sha;
}

export function validateShortSha(shortSha: string): string {
  if (!SHORT_SHA_RE.test(shortSha)) {
    throw new Error(
      `Invalid short git SHA (expected 12 lowercase hex chars): ${JSON.stringify(shortSha)}`,
    );
  }
  return shortSha;
}

export function shortShaOf(sha: string): string {
  return validateShortSha(validateFullSha(sha).slice(0, 12));
}

export function validateAppleTeamId(teamId: string): string {
  if (!TEAM_ID_RE.test(teamId)) {
    throw new Error(`Invalid Apple Team ID (expected 10 uppercase alphanumeric chars): ${JSON.stringify(teamId)}`);
  }
  return teamId;
}

export function formatReleaseName(channel: ReleaseChannel, version: string, sha: string): string {
  validateVersionForChannel(version, channel);
  const sha12 = FULL_SHA_RE.test(sha) ? shortShaOf(sha) : validateShortSha(sha);
  return channel === "nightly"
    ? `GOAT 2 Nightly ${version} (${sha12})`
    : `GOAT 2 ${version} (${sha12})`;
}

export function desktopPackageFileName(channel: ReleaseChannel, version: string, shortSha: string, platform: ReleasePlatform, arch: string): string {
  const ch = validateReleaseChannel(channel);
  const ver = validateVersionForChannel(version, ch);
  const sha12 = validateShortSha(shortSha);
  if (platform === "darwin") {
    if (arch !== "arm64") throw new Error(`Unsupported darwin desktop arch (expected arm64): ${JSON.stringify(arch)}`);
    return `GOAT-2-${ch}-${ver}-${sha12}-darwin-arm64.dmg`;
  }
  const validArch = validateCrossArch(arch);
  if (platform === "linux") return `GOAT-2-${ch}-${ver}-${sha12}-linux-${validArch}.tar.gz`;
  if (platform === "windows") return `GOAT-2-${ch}-${ver}-${sha12}-win-${validArch}-setup.exe`;
  throw new Error(`Unsupported desktop platform: ${String(platform)}`);
}

export function macDmgFileName(channel: ReleaseChannel, version: string, shortSha: string): string {
  return desktopPackageFileName(channel, version, shortSha, "darwin", "arm64");
}

export function macZipFileName(channel: ReleaseChannel, version: string, shortSha: string): string {
  const ch = validateReleaseChannel(channel);
  return `GOAT-2-${ch}-${validateVersionForChannel(version, ch)}-${validateShortSha(shortSha)}-darwin-arm64.zip`;
}

export function cliArchiveStem(platform: string, arch: string): string {
  if (!SAFE_SEGMENT_RE.test(platform) || !SAFE_SEGMENT_RE.test(arch)) {
    throw new Error(`Invalid CLI archive platform/arch: ${platform}/${arch}`);
  }
  return `goat2-host-${platform}-${arch}`;
}

export function cliArchiveFileName(platform: string, arch: string): string {
  const stem = cliArchiveStem(platform, arch);
  return platform === "windows" ? `${stem}.zip` : `${stem}.tar.gz`;
}

export function releaseManifestFileName(channel: ReleaseChannel, version: string, shortSha: string): string {
  const ch = validateReleaseChannel(channel);
  return `goat2-release-manifest-${ch}-${validateVersionForChannel(version, ch)}-${validateShortSha(shortSha)}.json`;
}

export interface FileHashResult {
  readonly size: number;
  readonly sha256: string;
  readonly sha512: string;
  readonly sha512Base64: string;
}

export interface AssetDigest {
  readonly name: string;
  readonly size: number;
  readonly sha256: string;
  readonly sha512: string;
}

export interface MacVerifyInput {
  readonly name: string;
  readonly size: number;
  readonly sha256: string;
}

export interface MacVerifyReport {
  readonly schemaVersion: 1;
  readonly mode: "mac";
  readonly platform: "darwin";
  readonly arch: "arm64";
  readonly version: string;
  readonly channel: ReleaseChannel;
  readonly sha: string;
  readonly shortSha: string;
  readonly team: string;
  readonly requireSigning: boolean;
  readonly notarized: boolean;
  readonly stapled: boolean;
  readonly bundledPublicKeySha256?: string | null;
  readonly ok: boolean;
  readonly inputs: readonly MacVerifyInput[];
  readonly checks: readonly string[];
  readonly problems: readonly string[];
  readonly verifiedAt: string;
}

export interface PlatformVerifyReport {
  readonly schemaVersion: 1;
  readonly mode: "platform";
  readonly key: Exclude<TargetKey, "mac-arm64">;
  readonly platform: CrossPlatform;
  readonly arch: CrossArch;
  readonly version: string;
  readonly channel: ReleaseChannel;
  readonly sha: string;
  readonly shortSha: string;
  readonly bundledPublicKeySha256?: string | null;
  readonly ok: boolean;
  readonly inputs: readonly MacVerifyInput[];
  readonly checks: readonly string[];
  readonly problems: readonly string[];
  readonly verifiedAt: string;
}

export interface RuntimeManifest {
  readonly schemaVersion: 1;
  readonly version: string;
  readonly channel: ReleaseChannel;
  readonly commit: string;
  readonly platform: string;
  readonly arch: string;
  readonly binaries: readonly string[];
}

export interface ReleaseManifest {
  readonly schemaVersion: 1;
  readonly version: string;
  readonly channel: ReleaseChannel;
  readonly tag: string;
  readonly commit: string;
  readonly shortSha: string;
  readonly releaseName: string;
  readonly builtAt: string;
  readonly promotedFromTag?: string;
  readonly promotedFromVersion?: string;
  readonly desktop: {
    readonly teamId: string;
    readonly notarized: boolean;
    readonly stapled: boolean;
  };
  readonly assets: readonly AssetDigest[];
}

export interface UpdateFeedArtifact {
  readonly url: string;
  readonly sha256: string;
  readonly sha512: string;
  readonly size: number;
  readonly fileName: string;
  readonly signature?: string;
  readonly signatureAlgorithm?: "ed25519";
  /** Optional minimum OS version (e.g. "13.5") required to install this platform artifact. */
  readonly minOs?: string;
  readonly minimumSystemVersion?: string;
}

export interface UpdateFeedManifest {
  readonly version: string;
  readonly releaseDate: string;
  readonly releaseName: string;
  readonly releaseNotes: string;
  readonly platforms: Readonly<Record<string, UpdateFeedArtifact>>;
  /** The feed channel (`latest` or `nightly`): packaged Desktop builds refuse a feed of another channel. */
  readonly channel?: FeedChannel;
  /** Strictly increasing positive integer per release so Desktop clients refuse replayed older signed feeds. */
  readonly serial?: number;
  /** Optional top-level minimum OS version floor (artifact-level `minOs` takes precedence). */
  readonly minOs?: string;
  readonly minimumSystemVersion?: string;
  /** Past this time Desktop refuses the feed, so an old signed feed cannot be replayed forever (issue #4762). */
  readonly expiresAt?: string;
  /** Ed25519 over desktop-feed.ts canonicalDesktopFeedPayload of every other field; packaged Desktop builds require it. */
  readonly manifestSignature?: string;
  readonly manifestSignatureAlgorithm?: "ed25519";
}

export interface HostReleaseFeedArchive {
  readonly fileName: string;
  readonly url: string;
  readonly sha256: string;
  readonly size: number;
}

export interface HostReleaseFeed {
  readonly schemaVersion: 1;
  readonly tag: string;
  readonly version: string;
  readonly channel: ReleaseChannel;
  readonly commit: string;
  readonly shortSha: string;
  readonly sha256sumsUrl: string;
  readonly archives: Readonly<Record<string, HostReleaseFeedArchive>>;
}

export interface Sha256SumEntry {
  readonly name: string;
  readonly sha256: string;
}

export function validateSafeAssetFileName(name: string): string {
  if (
    name.length === 0 ||
    name === "." ||
    name === ".." ||
    name.includes("/") ||
    name.includes("\\") ||
    name.includes("..") ||
    name.includes("\0") ||
    basename(name) !== name ||
    !SAFE_FILENAME_RE.test(name)
  ) {
    throw new Error(`Unsafe release asset filename: ${JSON.stringify(name)}`);
  }
  return name;
}

export function validateSha256Hex(sha256: string): string {
  if (!SHA256_HEX_RE.test(sha256)) {
    throw new Error(`Invalid SHA-256 hex digest: ${JSON.stringify(sha256)}`);
  }
  return sha256;
}

export async function hashFile(filePath: string): Promise<FileHashResult> {
  const handle = await open(filePath, "r");
  const h256 = createHash("sha256");
  const h512 = createHash("sha512");
  const buf = Buffer.allocUnsafe(65_536);
  let size = 0;
  try {
    for (;;) {
      const { bytesRead } = await handle.read(buf, 0, buf.length, null);
      if (bytesRead === 0) break;
      const slice = buf.subarray(0, bytesRead);
      h256.update(slice);
      h512.update(slice);
      size += bytesRead;
    }
  } finally {
    await handle.close();
  }
  const sha512Bytes = h512.digest();
  return {
    size,
    sha256: h256.digest("hex"),
    sha512: sha512Bytes.toString("hex"),
    sha512Base64: sha512Bytes.toString("base64"),
  };
}

export function normalizePem(raw: string): string {
  const trimmed = raw.trim();
  return trimmed.includes("\\n") && !trimmed.includes("\n")
    ? trimmed.replace(/\\n/gu, "\n")
    : trimmed;
}

export function signEd25519Base64(data: Uint8Array, rawPrivateKeyPem: string): string {
  const key = createPrivateKey(normalizePem(rawPrivateKeyPem));
  if (key.asymmetricKeyType !== "ed25519") {
    throw new Error(`Expected Ed25519 private key, got ${String(key.asymmetricKeyType)}`);
  }
  return sign(null, data, key).toString("base64");
}

export function deriveEd25519PublicKeyPem(privateKeyRaw: string): string {
  const privateKey = createPrivateKey(normalizePem(privateKeyRaw));
  if (privateKey.asymmetricKeyType !== "ed25519") {
    throw new Error(`Expected Ed25519 private key, got ${String(privateKey.asymmetricKeyType)}`);
  }
  return createPublicKey(privateKey).export({ type: "spki", format: "pem" }).toString().trim();
}

export function normalizeEd25519PublicKeyPem(publicKeyRaw: string): string {
  const key = createPublicKey(normalizePem(publicKeyRaw));
  if (key.asymmetricKeyType !== "ed25519") {
    throw new Error(`Expected Ed25519 public key, got ${String(key.asymmetricKeyType)}`);
  }
  return key.export({ type: "spki", format: "pem" }).toString().trim();
}

export function verifyEd25519Base64(
  data: Uint8Array,
  signatureBase64: string,
  publicKeyPem: string,
): boolean {
  const key = createPublicKey(normalizePem(publicKeyPem));
  if (key.asymmetricKeyType !== "ed25519") {
    throw new Error(`Expected Ed25519 public key, got ${String(key.asymmetricKeyType)}`);
  }
  const trimmed = signatureBase64.trim();
  if (trimmed.length === 0) return false;
  const sigBytes = Buffer.from(trimmed, "base64");
  if (sigBytes.length !== 64) return false;
  return verify(null, data, key, sigBytes);
}

export function formatSha256Sums(entries: readonly Sha256SumEntry[]): string {
  const seen = new Set<string>();
  const validated: Sha256SumEntry[] = [];
  for (const entry of entries) {
    const name = validateSafeAssetFileName(entry.name);
    const sha256 = validateSha256Hex(entry.sha256);
    if (seen.has(name)) {
      throw new Error(`Duplicate SHA256SUMS entry: ${name}`);
    }
    seen.add(name);
    validated.push({ name, sha256 });
  }
  validated.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  return validated.map((entry) => `${entry.sha256}  ${entry.name}\n`).join("");
}

export function parseSha256Sums(content: string): Sha256SumEntry[] {
  const normalized = content.replace(/\r\n/gu, "\n");
  if (normalized.trim().length === 0) {
    return [];
  }
  const lines = normalized.endsWith("\n")
    ? normalized.slice(0, -1).split("\n")
    : normalized.split("\n");
  const seen = new Set<string>();
  const entries: Sha256SumEntry[] = [];
  for (let idx = 0; idx < lines.length; idx += 1) {
    const line = lines[idx] ?? "";
    const match = /^([0-9a-f]{64})  ([^\s/\\]+)$/u.exec(line);
    if (match === null) {
      throw new Error(`Invalid SHA256SUMS line ${idx + 1}: ${JSON.stringify(line)}`);
    }
    const sha256 = validateSha256Hex(match[1] ?? "");
    const name = validateSafeAssetFileName(match[2] ?? "");
    if (seen.has(name)) {
      throw new Error(`Duplicate SHA256SUMS entry: ${name}`);
    }
    seen.add(name);
    entries.push({ name, sha256 });
  }
  return entries;
}

export interface CommandOptions {
  readonly cwd?: string;
  readonly env?: Readonly<Record<string, string | undefined>>;
  readonly timeoutMs?: number;
  readonly maxBuffer?: number;
}

export interface CommandResult {
  readonly exitCode: number;
  readonly stdout: string;
  readonly stderr: string;
}

export type CommandRunner = (
  program: string,
  args: readonly string[],
  options?: CommandOptions,
) => Promise<CommandResult>;

const DEFAULT_MAX_BUFFER = 32 * 1024 * 1024;

export const defaultCommandRunner: CommandRunner = (program, args, options) =>
  new Promise((resolvePromise) => {
    const env = options?.env ? { ...process.env, ...options.env } : process.env;
    execFile(
      program,
      [...args],
      {
        cwd: options?.cwd,
        env,
        timeout: options?.timeoutMs,
        maxBuffer: options?.maxBuffer ?? DEFAULT_MAX_BUFFER,
        encoding: "utf8",
      },
      (error, stdout, stderr) => {
        if (error === null) {
          resolvePromise({ exitCode: 0, stdout, stderr });
          return;
        }
        const errWithCode = error as NodeJS.ErrnoException & { code?: number | string };
        const exitCode = typeof errWithCode.code === "number" ? errWithCode.code : 1;
        resolvePromise({
          exitCode,
          stdout,
          stderr: stderr || error.message,
        });
      },
    );
  });

export async function requireCommand(
  runner: CommandRunner,
  program: string,
  args: readonly string[],
  options?: CommandOptions,
): Promise<CommandResult> {
  const result = await runner(program, args, options);
  if (result.exitCode !== 0) {
    const detail = (result.stderr || result.stdout).trim();
    throw new Error(
      `${program} ${args[0] ?? ""} failed (exit ${result.exitCode})${detail ? `: ${detail}` : ""}`.trim(),
    );
  }
  return result;
}

export function parseTeamIdentifier(codesignOutput: string): string | null {
  for (const line of codesignOutput.split(/\r?\n/u)) {
    const trimmed = line.trim();
    if (trimmed.startsWith("TeamIdentifier=")) {
      const value = trimmed.slice("TeamIdentifier=".length).trim();
      return value.length > 0 && value !== "not set" ? value : null;
    }
  }
  return null;
}

export function hasDeveloperIdAuthority(codesignOutput: string): boolean {
  for (const line of codesignOutput.split(/\r?\n/u)) {
    if (line.trim().startsWith("Authority=Developer ID Application:")) {
      return true;
    }
  }
  return false;
}

export function hasHardenedRuntimeFlag(codesignOutput: string): boolean {
  for (const line of codesignOutput.split(/\r?\n/u)) {
    if (/^CodeDirectory\b/u.test(line.trim())) {
      const flagsMatch = /\bflags=0x[0-9a-f]+\(([^)]*)\)/iu.exec(line);
      if (flagsMatch !== null) {
        const flags = (flagsMatch[1] ?? "").split(",").map((flag) => flag.trim());
        if (flags.includes("runtime")) {
          return true;
        }
      }
    }
  }
  return false;
}

export function isUnsafeArchiveEntryPath(entryPath: string): boolean {
  if (entryPath.startsWith("/") || entryPath.includes("\\") || entryPath.includes("\0")) return true;
  return entryPath.split("/").some((segment) => segment === "..");
}

export function hasDsymPathSegment(entryPath: string): boolean {
  return entryPath.split("/").some((segment) => segment.endsWith(".dSYM"));
}

export function hasAppleDoubleSegment(entryPath: string): boolean {
  return entryPath.split("/").some((segment) => segment.startsWith("._"));
}

export async function findDsymEntries(rootDir: string, prefix = ""): Promise<string[]> {
  const found: string[] = [];
  const entries = await readdir(rootDir, { withFileTypes: true });
  for (const entry of entries) {
    const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
    if (entry.name.endsWith(".dSYM")) {
      found.push(rel);
      continue;
    }
    if (entry.isDirectory() && !entry.isSymbolicLink()) {
      found.push(...(await findDsymEntries(join(rootDir, entry.name), rel)));
    }
  }
  return found;
}

function isPathInsideRoot(candidate: string, root: string): boolean {
  const rel = relative(root, candidate);
  return rel === "" || (!rel.startsWith("..") && !isAbsolute(rel));
}

export async function findSymlinkEscapes(rootDir: string): Promise<string[]> {
  const rootAbs = resolve(rootDir);
  const rootReal = await realpath(rootAbs);
  const escapes: string[] = [];
  const walk = async (currentDir: string, prefix: string): Promise<void> => {
    const entries = await readdir(currentDir, { withFileTypes: true });
    for (const entry of entries) {
      const fullPath = join(currentDir, entry.name);
      const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
      const st = await lstat(fullPath);
      if (st.isSymbolicLink()) {
        const target = await readlink(fullPath);
        if (isAbsolute(target)) {
          escapes.push(`${rel} -> ${target} (absolute symlink)`);
          continue;
        }
        if (!isPathInsideRoot(resolve(dirname(fullPath), target), rootAbs)) {
          escapes.push(`${rel} -> ${target} (escapes extraction root)`);
          continue;
        }
        try {
          const realTarget = await realpath(fullPath);
          if (!isPathInsideRoot(realTarget, rootReal)) {
            escapes.push(`${rel} -> ${target} (resolves outside extraction root)`);
          }
        } catch {
          try {
            const realParent = await realpath(dirname(fullPath));
            if (!isPathInsideRoot(resolve(realParent, target), rootReal)) {
              escapes.push(`${rel} -> ${target} (dangling symlink escapes extraction root)`);
            }
          } catch {
            escapes.push(`${rel} -> ${target} (unresolvable symlink parent)`);
          }
        }
        continue;
      }
      if (st.isDirectory()) {
        await walk(fullPath, rel);
      }
    }
  };
  await walk(rootAbs, "");
  return escapes;
}

export async function verifyTarArchiveStructure(
  tarPath: string,
  tarName: string,
  expectedStem: string,
  runner: CommandRunner,
): Promise<{ readonly ok: boolean; readonly problems: readonly string[] }> {
  const problems: string[] = [];
  const verboseList = await runner("tar", ["-tvzf", tarPath]);
  const nameList = await runner("tar", ["-tzf", tarPath]);

  if (verboseList.exitCode !== 0) {
    problems.push(`${tarName}: tar -tvzf failed: ${(verboseList.stderr || verboseList.stdout).trim()}`);
  } else {
    const lines = verboseList.stdout.split(/\r?\n/u).filter((l) => l.trim().length > 0);
    if (lines.length === 0) problems.push(`${tarName}: tar archive is empty`);
    for (const line of lines) {
      if (line[0] !== "-" && line[0] !== "d") {
        problems.push(`${tarName}: contains non-regular/non-dir entry: ${line}`);
      }
    }
  }

  if (nameList.exitCode !== 0) {
    problems.push(`${tarName}: tar -tzf failed: ${(nameList.stderr || nameList.stdout).trim()}`);
  } else {
    for (const entry of nameList.stdout.split(/\r?\n/u).filter((l) => l.length > 0)) {
      if (isUnsafeArchiveEntryPath(entry)) problems.push(`${tarName}: unsafe archive path: ${entry}`);
      if (hasAppleDoubleSegment(entry)) problems.push(`${tarName}: contains AppleDouble entry: ${entry}`);
      if (hasDsymPathSegment(entry)) problems.push(`${tarName}: contains forbidden .dSYM entry: ${entry}`);
      if (entry !== expectedStem && entry !== `${expectedStem}/` && !entry.startsWith(`${expectedStem}/`)) {
        problems.push(`${tarName}: entry outside expected root ${expectedStem}/: ${entry}`);
      }
    }
  }
  return { ok: problems.length === 0, problems };
}

export function isMainModule(metaUrl: string): boolean {
  const entry = process.argv[1];
  if (!entry) return false;
  try {
    return realpathSync(fileURLToPath(metaUrl)) === realpathSync(entry);
  } catch {
    return resolve(fileURLToPath(metaUrl)) === resolve(entry);
  }
}

type XmlToken =
  | { readonly kind: "open"; readonly name: string }
  | { readonly kind: "close"; readonly name: string }
  | { readonly kind: "self"; readonly name: string }
  | { readonly kind: "text"; readonly value: string };

function decodeXmlEntities(text: string): string {
  return text.replace(/&(#x[0-9a-fA-F]+|#[0-9]+|amp|lt|gt|quot|apos);/gu, (_, entity: string) => {
    if (entity === "amp") return "&";
    if (entity === "lt") return "<";
    if (entity === "gt") return ">";
    if (entity === "quot") return '"';
    if (entity === "apos") return "'";
    if (entity.startsWith("#x")) return String.fromCodePoint(Number.parseInt(entity.slice(2), 16));
    if (entity.startsWith("#")) return String.fromCodePoint(Number.parseInt(entity.slice(1), 10));
    return `&${entity};`;
  });
}

function tokenizeXmlPlist(rawXml: string): XmlToken[] {
  const stripped = rawXml
    .replace(/<!--[\s\S]*?-->/gu, "")
    .replace(/<\?[\s\S]*?\?>/gu, "")
    .replace(/<!DOCTYPE[\s\S]*?>/gu, "");
  const tokens: XmlToken[] = [];
  const tokenRe = /<(\/?)([A-Za-z0-9_:-]+)(?:\s[^<>]*?)?(\/?)>|([^<]+)/gu;
  let cursor = 0;
  for (;;) {
    const match = tokenRe.exec(stripped);
    if (match === null) break;
    if (match.index !== cursor) throw new Error("Malformed XML syntax in plist.");
    cursor = match.index + match[0].length;
    const text = match[4];
    if (text !== undefined) {
      tokens.push({ kind: "text", value: decodeXmlEntities(text) });
      continue;
    }
    const isClose = match[1] === "/";
    const name = match[2] ?? "";
    const isSelf = match[3] === "/";
    if (isClose && isSelf) throw new Error(`Invalid XML tag </${name}/>`);
    tokens.push(isClose ? { kind: "close", name } : isSelf ? { kind: "self", name } : { kind: "open", name });
  }
  if (cursor !== stripped.length) throw new Error("Unclosed tag or trailing garbage in XML plist.");
  return tokens;
}

/** Zero-dependency recursive XML plist parser supporting nested dicts, arrays, strings, booleans, numbers, dates, and data. */
export function parseXmlPlist(xml: string): unknown {
  const tokens = tokenizeXmlPlist(xml);
  let pos = 0;

  const skipWs = (): void => {
    while (pos < tokens.length) {
      const tok = tokens[pos];
      if (tok !== undefined && tok.kind === "text" && tok.value.trim().length === 0) pos += 1;
      else break;
    }
  };

  const readText = (tagName: string): string => {
    let text = "";
    while (pos < tokens.length) {
      const tok = tokens[pos];
      if (tok === undefined) break;
      if (tok.kind === "text") {
        text += tok.value;
        pos += 1;
      } else if (tok.kind === "close" && tok.name === tagName) {
        pos += 1;
        return text;
      } else {
        throw new Error(`Unexpected token inside <${tagName}>`);
      }
    }
    throw new Error(`Unclosed <${tagName}> element`);
  };

  const parseValue = (): unknown => {
    skipWs();
    const tok = tokens[pos];
    if (tok === undefined) throw new Error("Unexpected end of XML plist");
    if (tok.kind === "self") {
      pos += 1;
      if (tok.name === "true") return true;
      if (tok.name === "false") return false;
      if (tok.name === "dict") return {};
      if (tok.name === "array") return [];
      if (tok.name === "string" || tok.name === "data" || tok.name === "date") return "";
      throw new Error(`Unsupported self-closing plist element <${tok.name}/>`);
    }
    if (tok.kind !== "open") throw new Error(`Expected plist value element, got ${tok.kind}`);
    pos += 1;
    if (tok.name === "dict") {
      const dict: Record<string, unknown> = {};
      for (;;) {
        skipWs();
        const next = tokens[pos];
        if (next === undefined) throw new Error("Unclosed <dict> element");
        if (next.kind === "close" && next.name === "dict") { pos += 1; return dict; }
        if (next.kind !== "open" || next.name !== "key") throw new Error("Expected <key> inside <dict>");
        pos += 1;
        dict[readText("key")] = parseValue();
      }
    }
    if (tok.name === "array") {
      const arr: unknown[] = [];
      for (;;) {
        skipWs();
        const next = tokens[pos];
        if (next === undefined) throw new Error("Unclosed <array> element");
        if (next.kind === "close" && next.name === "array") { pos += 1; return arr; }
        arr.push(parseValue());
      }
    }
    if (tok.name === "string" || tok.name === "date" || tok.name === "data") return readText(tok.name);
    if (tok.name === "integer") {
      const num = Number.parseInt(readText("integer").trim(), 10);
      if (Number.isNaN(num)) throw new Error("Invalid <integer>");
      return num;
    }
    if (tok.name === "real") {
      const num = Number.parseFloat(readText("real").trim());
      if (Number.isNaN(num)) throw new Error("Invalid <real>");
      return num;
    }
    if (tok.name === "true") { readText("true"); return true; }
    if (tok.name === "false") { readText("false"); return false; }
    throw new Error(`Unsupported plist element <${tok.name}>`);
  };

  skipWs();
  const root = tokens[pos];
  if (root === undefined || root.kind !== "open" || root.name !== "plist") throw new Error("Missing <plist> root element");
  pos += 1;
  const value = parseValue();
  skipWs();
  const end = tokens[pos];
  if (end === undefined || end.kind !== "close" || end.name !== "plist") throw new Error("Missing closing </plist> element");
  pos += 1;
  skipWs();
  if (pos !== tokens.length) throw new Error("Unexpected trailing content after </plist>");
  return value;
}
