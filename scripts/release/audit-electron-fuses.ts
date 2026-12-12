#!/usr/bin/env node
// Post-sign Electron fuse audit (Part 14 P14-0): reads the fuse wire straight from the final binary of a packaged GOAT 2
// desktop app, after signing, and checks all 7 managed fuses (apps/desktop/scripts/electron-fuses-config.ts) against
// the release policy. Fails loudly on any mismatch.
//
// What it adds to a plain @electron/fuses getCurrentFuseWire readout (which stops at the first sentinel):
//   - every fuse wire in the file is read: a universal macOS framework carries one per slice, and a slice whose wire
//     differs from the first one fails; more than two wires, or none, fail;
//   - each wire's version byte must be 1 and its length must cover every managed fuse;
//   - the lowest-offset wire (the one getCurrentFuseWire reads; file order, which is not a fat-header slice index) is
//     cross-checked against the library, so this reader and @electron/fuses never disagree silently;
//   - a post-sign readout: with --require-signed (macOS release) or --signing-from-env (Windows: SignPath on and a dry
//     run, or GOAT2_SIGNPATH_REQUIRED on) the file the wire was read from must carry a valid signature over those
//     bytes: macOS `codesign --verify --strict` on the Electron Framework, not ad-hoc, and with --team that Team ID;
//     Windows Get-AuthenticodeSignature through windows-signing.ts (trust release or test). A fuse byte patched after
//     signing breaks that signature, so a passing audit read the signed bytes. Signature presence (Mach-O
//     LC_CODE_SIGNATURE in every slice, a PE security directory) is reported, never taken as proof: it survives a
//     patch that broke the signature, and ad-hoc signatures carry it too.
//   - Linux exception, written down and checked: Electron on Linux does not validate ASAR integrity (there is no
//     integrity resource to compare), so EnableEmbeddedAsarIntegrityValidation=ENABLE protects nothing there. The fuse
//     must still read ENABLE (one wire on every platform) and OnlyLoadAppFromAsar must read ENABLE; the archive itself
//     is covered by the release SHA256SUMS (and its ML-DSA signature). The report names the exception. An AppImage is
//     refused: its payload is a compressed squashfs, so the wire cannot be read without extracting it first.
//
// Usage:
//   node scripts/release/audit-electron-fuses.ts --platform mac --app "<GOAT 2.app>" [--require-signed [--team <ID>]] [--json]
//   node scripts/release/audit-electron-fuses.ts --platform windows --app "<GOAT 2.exe>" [--require-signed | --signing-from-env]
//     [--trust release|test] [--json]
//   node scripts/release/audit-electron-fuses.ts --platform linux --app "<goat2-desktop>" [--json]
// Exit 0 when every check holds, 1 on any issue, 2 on bad arguments.
import { open, stat } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  ELECTRON_FUSE_SENTINEL,
  ELECTRON_FUSE_SPECS,
  electronFuseFile,
  expectedElectronFuseStates,
  formatFuseState,
  FuseV1Options,
  readElectronFuseWire,
  resolveElectronFusePolicy,
  type ResolvedElectronFusePolicy,
} from "../../apps/desktop/scripts/electron-fuses-config.ts";
import { type CommandRunner, defaultCommandRunner, parseTeamIdentifier } from "./release-types.ts";
import { parseTrust, signingRequiredFromEnv, type SigningTrust, verifyAuthenticodeFiles } from "./windows-signing.ts";

export type FuseAuditPlatform = "mac" | "windows" | "linux";

/** The policy every shipped desktop binary carries: Node inspector and RunAsNode off. */
export const RELEASE_FUSE_POLICY: ResolvedElectronFusePolicy = resolveElectronFusePolicy({ allowDevInspect: false, runAsNode: false });

/** The fuse wire format @electron/fuses writes and Electron reads: version 1. */
export const FUSE_WIRE_VERSION = 1;
/** At most one wire per slice of a universal macOS binary (@electron/fuses refuses more). */
export const MAX_FUSE_WIRES = 2;
/** The wire must reach the highest managed fuse (GrantFileProtocolExtraPrivileges is option 7). */
export const MIN_FUSE_WIRE_LENGTH = Math.max(...ELECTRON_FUSE_SPECS.map((spec) => spec.option)) + 1;

const SENTINEL = Buffer.from(ELECTRON_FUSE_SENTINEL, "ascii");
const MAX_WIRE_BYTES = 2 + 255;
const SCAN_CHUNK = 4 * 1024 * 1024;

export interface FuseWireSlice {
  /** File offset of the sentinel. */
  readonly offset: number;
  readonly version: number;
  readonly length: number;
  /** One state byte per fuse (FuseState: 48 DISABLE, 49 ENABLE, 114 REMOVED, 144 INHERIT). */
  readonly states: readonly number[];
}

function sliceAt(bytes: Buffer, offset: number): FuseWireSlice {
  const at = offset + SENTINEL.length;
  const version = bytes[at] ?? -1;
  const length = bytes[at + 1] ?? 0;
  const states = [...bytes.subarray(at + 2, Math.min(at + 2 + length, bytes.length))];
  return { offset, version, length, states };
}

/** Every fuse wire in an in-memory binary, in file order. */
export function findFuseWiresInBuffer(bytes: Buffer): FuseWireSlice[] {
  const wires: FuseWireSlice[] = [];
  let at = bytes.indexOf(SENTINEL);
  while (at !== -1) {
    wires.push(sliceAt(bytes, at));
    at = bytes.indexOf(SENTINEL, at + 1);
  }
  return wires;
}

/** Every fuse wire in a file, read in chunks (an Electron Framework is 150 MB or more). */
export async function readFuseWires(file: string): Promise<FuseWireSlice[]> {
  const handle = await open(file, "r");
  try {
    const { size } = await handle.stat();
    const overlap = SENTINEL.length - 1;
    const buf = Buffer.allocUnsafe(SCAN_CHUNK + overlap);
    // A Set: however chunk overlaps line up, one sentinel is one wire.
    const offsets = new Set<number>();
    for (let start = 0; start < size; start += SCAN_CHUNK) {
      const { bytesRead } = await handle.read(buf, 0, Math.min(SCAN_CHUNK + overlap, size - start), start);
      const hay = buf.subarray(0, bytesRead);
      let idx = hay.indexOf(SENTINEL);
      while (idx !== -1) {
        offsets.add(start + idx);
        idx = hay.indexOf(SENTINEL, idx + 1);
      }
    }
    const wires: FuseWireSlice[] = [];
    for (const offset of [...offsets].sort((a, b) => a - b)) {
      const head = Buffer.alloc(SENTINEL.length + MAX_WIRE_BYTES);
      const { bytesRead } = await handle.read(head, 0, head.length, offset);
      wires.push({ ...sliceAt(head.subarray(0, bytesRead), 0), offset });
    }
    return wires;
  } finally {
    await handle.close();
  }
}

export interface FuseAuditCheck {
  readonly name: string;
  readonly option: number;
  readonly expected: string;
  /** The fuse's state in each wire, in file order. */
  readonly actual: readonly string[];
  readonly ok: boolean;
  readonly rationale: string;
}

export interface FuseSliceAudit {
  readonly checks: readonly FuseAuditCheck[];
  /** Managed fuses that hold in every wire. */
  readonly passed: number;
  readonly total: number;
  readonly exceptions: readonly string[];
  readonly issues: readonly string[];
}

export const LINUX_ASAR_INTEGRITY_EXCEPTION =
  "Linux: EnableEmbeddedAsarIntegrityValidation reads ENABLE, but Electron on Linux does not validate app.asar " +
  "integrity (there is no integrity resource to compare); OnlyLoadAppFromAsar=ENABLE keeps code in the archive and " +
  "the release SHA256SUMS cover it";

/** Pure: judges the wires read from one binary against the release policy. */
export function auditFuseSlices(
  slices: readonly FuseWireSlice[],
  platform: FuseAuditPlatform,
  policy: ResolvedElectronFusePolicy = RELEASE_FUSE_POLICY,
): FuseSliceAudit {
  const issues: string[] = [];
  const exceptions: string[] = [];
  if (slices.length === 0) {
    issues.push("no Electron fuse wire (sentinel " + ELECTRON_FUSE_SENTINEL + ") in the binary: not an Electron binary, or the wire is inside a compressed payload");
  }
  if (slices.length > MAX_FUSE_WIRES) {
    issues.push(slices.length + " fuse wires in the binary, at most " + MAX_FUSE_WIRES + " expected (one per slice of a universal macOS binary)");
  }
  slices.forEach((slice, i) => {
    if (slice.version !== FUSE_WIRE_VERSION) issues.push("wire " + (i + 1) + ": version " + slice.version + ", expected " + FUSE_WIRE_VERSION);
    if (slice.length < MIN_FUSE_WIRE_LENGTH || slice.states.length < slice.length) {
      issues.push("wire " + (i + 1) + ": " + slice.states.length + " of " + MIN_FUSE_WIRE_LENGTH + " needed fuse positions present");
    }
  });
  const checks: FuseAuditCheck[] = expectedElectronFuseStates(policy).map((item) => {
    const actual = slices.map((slice) => formatFuseState(slice.states[item.spec.option]));
    const ok = slices.length > 0 && slices.every((slice) => slice.states[item.spec.option] === item.expectedState);
    if (!ok) {
      issues.push(item.spec.name + ": actual " + (actual.length === 0 ? "unreadable" : actual.join(" / ")) + ", expected " + formatFuseState(item.expectedState));
    }
    return { name: item.spec.name, option: item.spec.option, expected: formatFuseState(item.expectedState), actual, ok, rationale: item.spec.rationale };
  });
  if (platform === "linux") {
    // Recorded only while both archive fuses hold; when either is off, its own fuse issue above already fails the audit.
    const integrity = checks.find((c) => c.option === FuseV1Options.EnableEmbeddedAsarIntegrityValidation);
    const asarOnly = checks.find((c) => c.option === FuseV1Options.OnlyLoadAppFromAsar);
    if (integrity?.ok === true && asarOnly?.ok === true) exceptions.push(LINUX_ASAR_INTEGRITY_EXCEPTION);
  }
  const passed = checks.filter((c) => c.ok).length;
  return { checks, passed, total: checks.length, exceptions, issues };
}

// ---------- signature presence (a readout of the signed bytes) ----------

export type ReadAt = (offset: number, length: number) => Promise<Buffer>;

const LC_CODE_SIGNATURE = 0x1d;
const MH_MAGIC = 0xfeedface;
const MH_MAGIC_64 = 0xfeedfacf;
const FAT_MAGIC = 0xcafebabe;
const FAT_MAGIC_64 = 0xcafebabf;

async function thinMachOHasSignature(readAt: ReadAt, base: number): Promise<boolean | null> {
  const head = await readAt(base, 32);
  if (head.length < 28) return null;
  const magic = head.readUInt32LE(0);
  if (magic !== MH_MAGIC && magic !== MH_MAGIC_64) return null;
  const ncmds = head.readUInt32LE(16);
  const sizeofcmds = head.readUInt32LE(20);
  const headerSize = magic === MH_MAGIC_64 ? 32 : 28;
  const cmds = await readAt(base + headerSize, sizeofcmds);
  let at = 0;
  for (let i = 0; i < ncmds && at + 8 <= cmds.length; i += 1) {
    const cmd = cmds.readUInt32LE(at);
    const cmdsize = cmds.readUInt32LE(at + 4);
    if (cmd === LC_CODE_SIGNATURE) return true;
    if (cmdsize < 8) return false;
    at += cmdsize;
  }
  return false;
}

/** true: every Mach-O slice carries LC_CODE_SIGNATURE; false: one does not; null: not a Mach-O file. */
export async function machOHasCodeSignature(readAt: ReadAt): Promise<boolean | null> {
  const head = await readAt(0, 8);
  if (head.length < 8) return null;
  const fat = head.readUInt32BE(0);
  if (fat === FAT_MAGIC || fat === FAT_MAGIC_64) {
    const count = head.readUInt32BE(4);
    if (count === 0 || count > 16) return null;
    const entry = fat === FAT_MAGIC_64 ? 32 : 20;
    const table = await readAt(8, count * entry);
    for (let i = 0; i < count; i += 1) {
      const at = i * entry;
      const offset = fat === FAT_MAGIC_64 ? Number(table.readBigUInt64BE(at + 8)) : table.readUInt32BE(at + 8);
      const signed = await thinMachOHasSignature(readAt, offset);
      if (signed !== true) return signed === null ? null : false;
    }
    return true;
  }
  return thinMachOHasSignature(readAt, 0);
}

/** true: the PE carries an embedded Authenticode blob (security directory); false: none; null: not a PE file. */
export async function peHasAuthenticodeSignature(readAt: ReadAt, fileSize: number): Promise<boolean | null> {
  const dos = await readAt(0, 64);
  if (dos.length < 64 || dos.readUInt16LE(0) !== 0x5a4d) return null;
  const pe = dos.readUInt32LE(0x3c);
  const head = await readAt(pe, 24 + 112 + 16 * 8);
  if (head.length < 24 + 96 || head.readUInt32LE(0) !== 0x00004550) return null;
  const optMagic = head.readUInt16LE(24);
  const dirBase = optMagic === 0x20b ? 24 + 112 : optMagic === 0x10b ? 24 + 96 : -1;
  if (dirBase < 0) return null;
  const rvaCount = head.readUInt32LE(dirBase - 4);
  const securityEntry = dirBase + 4 * 8;
  if (rvaCount <= 4 || securityEntry + 8 > head.length) return false;
  const offset = head.readUInt32LE(securityEntry);
  const size = head.readUInt32LE(securityEntry + 4);
  return offset > 0 && size > 0 && offset + size <= fileSize;
}

/** An AppImage: an ELF runtime ("\x7fELF") with the AppImage magic "AI" and type 1 or 2 at bytes 8-10. */
export function isAppImageHeader(head: Buffer): boolean {
  return (
    head.length >= 11 && head[0] === 0x7f && head[1] === 0x45 && head[2] === 0x4c && head[3] === 0x46 &&
    head[8] === 0x41 && head[9] === 0x49 && (head[10] === 1 || head[10] === 2)
  );
}

// ---------- the audit ----------

export interface FuseAuditOptions {
  readonly platform: FuseAuditPlatform;
  /** macOS: the .app bundle; Windows and Linux: the desktop executable. */
  readonly appPath: string;
  /** The file the wire is read from must carry a valid signature over its bytes (a post-sign readout). */
  readonly requireSigned: boolean;
  /** macOS, with requireSigned: the Team ID the Electron Framework must be signed by. */
  readonly team?: string;
  /** Windows, with requireSigned: the Authenticode trust the exe must meet (default release). */
  readonly trust?: SigningTrust;
  /** Runs codesign / pwsh (tests pass a fake). */
  readonly runner?: CommandRunner;
}

export interface FuseAuditSignature {
  readonly kind: "mach-o" | "authenticode" | "none";
  /** A signature blob is there (information only: not proof). null on Linux or when the file is not that format. */
  readonly present: boolean | null;
  readonly required: boolean;
  /** The signature checked valid over the bytes read; null when not required (not checked). */
  readonly valid: boolean | null;
}

export interface FuseAuditReport extends FuseSliceAudit {
  readonly ok: boolean;
  readonly platform: FuseAuditPlatform;
  /** The file whose bytes carry the wire (macOS: Electron Framework inside the bundle). */
  readonly fuseFile: string;
  readonly wires: number;
  /** Every wire read, in file order. */
  readonly slices: readonly FuseWireSlice[];
  readonly signature: FuseAuditSignature;
}

async function fileReader(file: string): Promise<{ readonly readAt: ReadAt; readonly close: () => Promise<void>; readonly size: number }> {
  const handle = await open(file, "r");
  const { size } = await handle.stat();
  return {
    size,
    readAt: async (offset, length) => {
      if (offset < 0 || offset >= size || length <= 0) return Buffer.alloc(0);
      const buf = Buffer.alloc(Math.min(length, size - offset));
      const { bytesRead } = await handle.read(buf, 0, buf.length, offset);
      return buf.subarray(0, bytesRead);
    },
    close: () => handle.close(),
  };
}

export async function auditElectronFuses(options: FuseAuditOptions): Promise<FuseAuditReport> {
  const appPath = resolve(options.appPath);
  const fuseFile = options.platform === "mac" ? electronFuseFile(appPath) : appPath;
  const kind: FuseAuditSignature["kind"] = options.platform === "mac" ? "mach-o" : options.platform === "windows" ? "authenticode" : "none";
  const fail = (issue: string): FuseAuditReport => ({
    ok: false, platform: options.platform, fuseFile, wires: 0, slices: [], checks: [], passed: 0, total: ELECTRON_FUSE_SPECS.length,
    exceptions: [], issues: [issue], signature: { kind, present: null, required: options.requireSigned, valid: null },
  });
  if (options.platform === "mac" && !appPath.endsWith(".app")) return fail("macOS: --app must be the .app bundle, got " + appPath);
  try {
    if (!(await stat(fuseFile)).isFile()) return fail(fuseFile + " is not a regular file");
  } catch {
    return fail(fuseFile + " not found");
  }
  const reader = await fileReader(fuseFile);
  let present: boolean | null = null;
  try {
    if (options.platform === "linux" && isAppImageHeader(await reader.readAt(0, 16))) {
      return fail("AppImage: the fuse wire sits in its compressed squashfs payload; extract it (--appimage-extract) and audit squashfs-root's desktop executable");
    }
    if (options.platform === "mac") present = await machOHasCodeSignature(reader.readAt);
    else if (options.platform === "windows") present = await peHasAuthenticodeSignature(reader.readAt, reader.size);
  } finally {
    await reader.close();
  }
  const slices = await readFuseWires(fuseFile);
  const audit = auditFuseSlices(slices, options.platform);
  const issues = [...audit.issues];
  const first = slices[0];
  if (first !== undefined) {
    // The library reads only the first wire; it must agree with this reader on it.
    try {
      const library = await readElectronFuseWire(options.platform === "mac" ? appPath : fuseFile);
      const disagree = first.states.findIndex((state, i) => library[i] !== state);
      if (disagree !== -1) issues.push("@electron/fuses reads fuse " + disagree + " as " + formatFuseState(library[disagree]) + ", the direct readout as " + formatFuseState(first.states[disagree]));
    } catch (error) {
      issues.push("@electron/fuses could not read the wire: " + (error instanceof Error ? error.message : String(error)));
    }
  }
  if (kind !== "none" && present === null) issues.push(fuseFile + " is not a " + (kind === "mach-o" ? "Mach-O" : "PE") + " file");
  let valid: boolean | null = null;
  if (options.requireSigned) {
    const signingIssues = await signatureIssues(options, fuseFile);
    valid = signingIssues.length === 0;
    issues.push(...signingIssues.map((issue) => "post-sign audit: " + issue));
  }
  return {
    ...audit,
    issues,
    ok: issues.length === 0,
    platform: options.platform,
    fuseFile,
    wires: slices.length,
    slices,
    signature: { kind, present, required: options.requireSigned, valid },
  };
}

/** Why the file the wire was read from is not validly signed (empty when it is). */
async function signatureIssues(options: FuseAuditOptions, fuseFile: string): Promise<string[]> {
  const runner = options.runner ?? defaultCommandRunner;
  if (options.platform === "linux") return ["Linux binaries carry no code signature; --require-signed does not apply"];
  if (options.platform === "windows") {
    const { problems } = await verifyAuthenticodeFiles([fuseFile], options.trust ?? "release", runner);
    return problems;
  }
  // The framework bundle holds the fuse file; its own signature covers the bytes of the wire.
  const framework = dirname(fuseFile);
  const verify = await runner("codesign", ["--verify", "--strict", framework]);
  if (verify.exitCode !== 0) return ["codesign --verify --strict " + framework + " failed: " + (verify.stderr || verify.stdout).trim()];
  const details = await runner("codesign", ["-dvvv", framework]);
  const out = details.stdout + "\n" + details.stderr;
  if (details.exitCode !== 0) return ["codesign -dvvv " + framework + " failed: " + out.trim()];
  if (/^Signature=adhoc$/mu.test(out)) return [framework + " has an ad-hoc signature, not a release signature"];
  const team = parseTeamIdentifier(out);
  if (options.team !== undefined && team !== options.team) return [framework + " is signed by TeamIdentifier=" + (team ?? "none") + ", expected " + options.team];
  return [];
}

/** One line for a release report: "Electron fuses 7/7 (1 wire): RunAsNode=DISABLE, ...", the first wire's states. */
export function fuseAuditSummary(report: FuseAuditReport): string {
  return "Electron fuses " + report.passed + "/" + report.total + " (" + report.wires + " wire" + (report.wires === 1 ? "" : "s") + "): " +
    report.checks.map((c) => c.name + "=" + c.actual.join("/")).join(", ");
}

export function formatFuseAudit(report: FuseAuditReport): string {
  const lines = [
    "Electron fuses " + report.passed + "/" + report.total + " (" + report.platform + ", " + report.wires + " wire" + (report.wires === 1 ? "" : "s") + "): " + (report.ok ? "PASS" : "FAIL"),
  ];
  for (const check of report.checks) {
    lines.push("  [" + (check.ok ? "PASS" : "FAIL") + "] " + check.name.padEnd(38) + " " + (check.actual.join(" / ") || "-").padEnd(16) + " expected " + check.expected);
  }
  const sig = report.signature;
  lines.push(
    "  signature: " + (sig.kind === "none" ? "none on this platform" : sig.kind + " " + (sig.present === true ? "present" : sig.present === false ? "absent" : "unreadable")) +
      (sig.required ? ", required: " + (sig.valid === true ? "valid" : "NOT valid") : ", not required"),
  );
  for (const exception of report.exceptions) lines.push("  exception: " + exception);
  for (const issue of report.issues) lines.push("  issue: " + issue);
  return lines.join("\n");
}

function isMainModule(): boolean {
  const entry = process.argv[1];
  return entry !== undefined && resolve(entry) === fileURLToPath(import.meta.url);
}

export function parseAuditArgs(argv: readonly string[], env: Readonly<Record<string, string | undefined>>): { readonly options: FuseAuditOptions; readonly json: boolean } {
  let platform: FuseAuditPlatform | undefined;
  let appPath: string | undefined;
  let team: string | undefined;
  let trust: SigningTrust | undefined;
  let requireSigned = false;
  let fromEnv = false;
  let json = false;
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--platform" || arg === "--app" || arg === "--team" || arg === "--trust") {
      const value = argv[i + 1];
      if (value === undefined || value.startsWith("--")) throw new Error(arg + " needs a value");
      if (arg === "--app") appPath = value;
      else if (arg === "--team") team = value;
      else if (arg === "--trust") trust = parseTrust(value);
      else if (value === "mac" || value === "windows" || value === "linux") platform = value;
      else throw new Error("--platform must be mac, windows or linux");
      i += 1;
    } else if (arg === "--require-signed") requireSigned = true;
    else if (arg === "--signing-from-env") fromEnv = true;
    else if (arg === "--json") json = true;
    else throw new Error("unknown argument: " + String(arg));
  }
  if (platform === undefined || appPath === undefined) throw new Error("--platform and --app are required");
  if (fromEnv && platform !== "windows") throw new Error("--signing-from-env reads the Windows SignPath policy and applies to --platform windows only");
  if (team !== undefined && platform !== "mac") throw new Error("--team applies to --platform mac only");
  if (trust !== undefined && platform !== "windows") throw new Error("--trust applies to --platform windows only");
  if (requireSigned && platform === "linux") throw new Error("--require-signed does not apply to Linux binaries");
  return {
    json,
    options: {
      platform, appPath, requireSigned: requireSigned || (fromEnv && signingRequiredFromEnv(env)),
      ...(team !== undefined ? { team } : {}), ...(trust !== undefined ? { trust } : {}),
    },
  };
}

if (isMainModule()) {
  let parsed: { readonly options: FuseAuditOptions; readonly json: boolean };
  try {
    parsed = parseAuditArgs(process.argv.slice(2), process.env);
  } catch (error) {
    console.error("audit-electron-fuses: " + (error instanceof Error ? error.message : String(error)));
    process.exit(2);
  }
  const report = await auditElectronFuses(parsed.options);
  console.log(parsed.json ? JSON.stringify(report, null, 2) : formatFuseAudit(report));
  if (!report.ok) console.error("::error::Electron fuse audit failed: " + report.issues.join("; "));
  process.exit(report.ok ? 0 : 1);
}

