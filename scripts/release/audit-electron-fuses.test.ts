// Post-sign Electron fuse audit (audit-electron-fuses.ts): every wire in the binary, 7/7 managed fuses, the wire version
// and length, signature presence of the bytes read, and the Linux ASAR integrity exception.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtemp, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import { ELECTRON_FUSE_SENTINEL, FuseV1Options } from "../../apps/desktop/scripts/electron-fuses-config.ts";
import {
  auditElectronFuses,
  auditFuseSlices,
  findFuseWiresInBuffer,
  formatFuseAudit,
  isAppImageHeader,
  LINUX_ASAR_INTEGRITY_EXCEPTION,
  machOHasCodeSignature,
  parseAuditArgs,
  peHasAuthenticodeSignature,
  readFuseWires,
  type ReadAt,
} from "./audit-electron-fuses.ts";
import { releaseElectronFuseWire, stageMacAppFuseFixture, STOCK_ELECTRON_FUSE_WIRE, withElectronFuseWire } from "./desktop-fuses.ts";
import type { CommandRunner } from "./release-types.ts";
import { buildMinimalElfBuffer, buildMinimalMachOBuffer, buildMinimalPeBuffer } from "./verify-binary-format.ts";

const work = await mkdtemp(join(tmpdir(), "goat2-fuse-audit-"));
after(async () => rm(work, { recursive: true, force: true }));
let seq = 0;
const fresh = (name: string): string => join(work, String((seq += 1)) + "-" + name);

/** The release wire with one fuse flipped ("1" on, "0" off). */
function flipped(option: number, on: boolean, wire = releaseElectronFuseWire()): string {
  const chars = wire.split("");
  chars[option] = on ? "1" : "0";
  return chars.join("");
}

function wireBytes(wire: string, version = 1): Buffer {
  return Buffer.concat([Buffer.from(ELECTRON_FUSE_SENTINEL, "ascii"), Buffer.from([version, wire.length]), Buffer.from(wire, "ascii")]);
}

const bufferReader = (bytes: Buffer): ReadAt => async (offset, length) => bytes.subarray(offset, offset + length);

/** Get-AuthenticodeSignature as windows-signing.ts reads it, per status. */
function authenticodeRunner(status: "Valid" | "NotSigned" | "HashMismatch", seen: string[] = []): CommandRunner {
  return async (program, _args, options) => {
    assert.equal(program, "pwsh");
    seen.push(options?.env?.["GOAT2_AUTHENTICODE_PATH"] ?? "");
    const signed = status !== "NotSigned";
    const sig = {
      status, statusMessage: "", timestamped: signed,
      signerSubject: signed ? "CN=SignPath Foundation, O=SignPath Foundation" : null, thumbprint: signed ? "AA11" : null,
    };
    return { exitCode: 0, stdout: JSON.stringify(sig), stderr: "" };
  };
}

/** codesign as macOS answers it for a framework: --verify exit code, -dvvv details. */
function codesignRunner(opts: { readonly verifyExit?: number; readonly adhoc?: boolean; readonly team?: string }, seen: string[] = []): CommandRunner {
  return async (program, args) => {
    assert.equal(program, "codesign");
    seen.push(args.join(" "));
    if (args[0] === "--verify") return { exitCode: opts.verifyExit ?? 0, stdout: "", stderr: opts.verifyExit ? "a sealed resource is missing or invalid" : "" };
    const sig = opts.adhoc === true ? "Signature=adhoc\nTeamIdentifier=not set" : "Authority=Developer ID Application: GOAT Inc. (" + (opts.team ?? "TEAM123456") + ")\nTeamIdentifier=" + (opts.team ?? "TEAM123456");
    return { exitCode: 0, stdout: "", stderr: "Executable=x\n" + sig + "\n" };
  };
}

/** A thin 64-bit Mach-O with one LC_CODE_SIGNATURE load command (what codesign adds). */
function signedThinMachO(cpu: number): Buffer {
  const buf = Buffer.alloc(32 + 16 + 64);
  buf.writeUInt32LE(0xfeedfacf, 0);
  buf.writeUInt32LE(cpu, 4);
  buf.writeUInt32LE(2, 12);
  buf.writeUInt32LE(1, 16);
  buf.writeUInt32LE(16, 20);
  buf.writeUInt32LE(0x1d, 32);
  buf.writeUInt32LE(16, 36);
  buf.writeUInt32LE(48, 40);
  buf.writeUInt32LE(64, 44);
  return buf;
}

function fat(slices: readonly Buffer[]): Buffer {
  const header = Buffer.alloc(8 + 20 * slices.length);
  header.writeUInt32BE(0xcafebabe, 0);
  header.writeUInt32BE(slices.length, 4);
  let offset = header.length;
  slices.forEach((slice, i) => {
    header.writeUInt32BE(offset, 8 + i * 20 + 8);
    header.writeUInt32BE(slice.length, 8 + i * 20 + 12);
    offset += slice.length;
  });
  return Buffer.concat([header, ...slices]);
}

/** buildMinimalPeBuffer with an appended WIN_CERTIFICATE named by the security directory (what signtool adds). */
function signedPe(pe: Buffer): Buffer {
  const cert = Buffer.alloc(64, 0x30);
  const out = Buffer.concat([pe, cert]);
  const eLfanew = out.readUInt32LE(0x3c);
  const dd = eLfanew + 24 + 112;
  out.writeUInt32LE(pe.length, dd + 32);
  out.writeUInt32LE(cert.length, dd + 36);
  return out;
}

async function linuxExe(wire: string, extra?: Buffer): Promise<string> {
  const exe = fresh("goat2-desktop");
  await writeFile(exe, Buffer.concat([withElectronFuseWire(buildMinimalElfBuffer("x64"), "linux", wire), extra ?? Buffer.alloc(0)]));
  return exe;
}

describe("fuse wire reader", () => {
  it("finds every wire in file order, also across the 4 MiB scan chunk boundary", async () => {
    const first = wireBytes(releaseElectronFuseWire());
    const second = wireBytes(flipped(FuseV1Options.RunAsNode, true));
    const pad = Buffer.alloc(4 * 1024 * 1024 - 10, 0x00);
    const file = fresh("two-wires.bin");
    await writeFile(file, Buffer.concat([Buffer.alloc(100), first, pad, second, Buffer.alloc(100)]));
    const wires = await readFuseWires(file);
    assert.equal(wires.length, 2);
    assert.equal(wires[0]?.offset, 100);
    assert.equal(wires[1]?.offset, 100 + first.length + pad.length);
    assert.deepEqual(wires, findFuseWiresInBuffer(await readFile(file)));
    assert.equal(wires[1]?.states[FuseV1Options.RunAsNode], 49);
  });

  it("counts a sentinel that straddles the 4 MiB chunk boundary once", async () => {
    const chunk = 4 * 1024 * 1024;
    for (const at of [chunk - 31, chunk - 10, chunk - 1, chunk]) {
      const file = fresh("straddle.bin");
      await writeFile(file, Buffer.concat([Buffer.alloc(at), wireBytes(releaseElectronFuseWire()), Buffer.alloc(64)]));
      const wires = await readFuseWires(file);
      assert.deepEqual(wires.map((w) => w.offset), [at], "sentinel at " + at);
    }
  });
});

describe("auditFuseSlices (release policy)", () => {
  const audit = (wires: readonly Buffer[], platform: "mac" | "windows" | "linux" = "mac") =>
    auditFuseSlices(findFuseWiresInBuffer(Buffer.concat(wires)), platform);

  it("passes the release wire 7/7", () => {
    const report = audit([wireBytes(releaseElectronFuseWire())]);
    assert.deepEqual(report.issues, []);
    assert.equal(report.passed, 7);
    assert.equal(report.total, 7);
  });

  it("fails the stock Electron wire, naming every unflipped fuse", () => {
    const report = audit([wireBytes(STOCK_ELECTRON_FUSE_WIRE)]);
    assert.ok(report.passed < 7);
    for (const name of ["RunAsNode", "EnableNodeOptionsEnvironmentVariable", "EnableNodeCliInspectArguments", "EnableEmbeddedAsarIntegrityValidation", "OnlyLoadAppFromAsar", "GrantFileProtocolExtraPrivileges"]) {
      assert.ok(report.issues.some((issue) => issue.startsWith(name + ":")), name);
    }
  });

  for (const [name, option, on] of [
    ["RunAsNode", FuseV1Options.RunAsNode, true],
    ["EnableNodeCliInspectArguments", FuseV1Options.EnableNodeCliInspectArguments, true],
    ["EnableNodeOptionsEnvironmentVariable", FuseV1Options.EnableNodeOptionsEnvironmentVariable, true],
    ["EnableCookieEncryption", FuseV1Options.EnableCookieEncryption, false],
    ["EnableEmbeddedAsarIntegrityValidation", FuseV1Options.EnableEmbeddedAsarIntegrityValidation, false],
    ["OnlyLoadAppFromAsar", FuseV1Options.OnlyLoadAppFromAsar, false],
    ["GrantFileProtocolExtraPrivileges", FuseV1Options.GrantFileProtocolExtraPrivileges, true],
  ] as const) {
    it("fails 6/7 when " + name + " is flipped", () => {
      const report = audit([wireBytes(flipped(option, on))]);
      assert.equal(report.passed, 6);
      assert.deepEqual(report.issues.filter((i) => !i.startsWith("Linux")), [name + ": actual " + (on ? "ENABLE" : "DISABLE") + ", expected " + (on ? "DISABLE" : "ENABLE")]);
    });
  }

  it("reads every slice: a universal binary whose second wire has RunAsNode on fails", () => {
    const report = audit([wireBytes(releaseElectronFuseWire()), wireBytes(flipped(FuseV1Options.RunAsNode, true))]);
    assert.equal(report.passed, 6);
    assert.ok(report.issues.includes("RunAsNode: actual DISABLE / ENABLE, expected DISABLE"), report.issues.join("; "));
  });

  it("fails a wire with another version, one too short for the managed fuses, no wire and three wires", () => {
    assert.ok(audit([wireBytes(releaseElectronFuseWire(), 2)]).issues.includes("wire 1: version 2, expected 1"));
    const short = audit([wireBytes(releaseElectronFuseWire().slice(0, 6))]);
    assert.ok(short.issues.some((i) => i.startsWith("wire 1: 6 of 8")), short.issues.join("; "));
    assert.ok(short.issues.some((i) => i.startsWith("GrantFileProtocolExtraPrivileges: actual UNKNOWN")), short.issues.join("; "));
    const none = audit([Buffer.from("no wire here")]);
    assert.equal(none.passed, 0);
    assert.ok(none.issues[0]?.startsWith("no Electron fuse wire"));
    const w = wireBytes(releaseElectronFuseWire());
    assert.ok(audit([w, w, w]).issues.some((i) => i.startsWith("3 fuse wires")));
  });

  it("Linux: records the ASAR integrity exception only while both archive fuses read ENABLE", () => {
    const ok = audit([wireBytes(releaseElectronFuseWire())], "linux");
    assert.deepEqual(ok.issues, []);
    assert.deepEqual(ok.exceptions, [LINUX_ASAR_INTEGRITY_EXCEPTION]);
    assert.deepEqual(audit([wireBytes(releaseElectronFuseWire())], "mac").exceptions, []);
    const off = audit([wireBytes(flipped(FuseV1Options.EnableEmbeddedAsarIntegrityValidation, false))], "linux");
    assert.deepEqual(off.exceptions, []);
    assert.deepEqual(off.issues, ["EnableEmbeddedAsarIntegrityValidation: actual DISABLE, expected ENABLE"]);
    const loose = audit([wireBytes(flipped(FuseV1Options.OnlyLoadAppFromAsar, false))], "linux");
    assert.deepEqual(loose.exceptions, []);
    assert.deepEqual(loose.issues, ["OnlyLoadAppFromAsar: actual DISABLE, expected ENABLE"]);
  });
});

describe("signature presence", () => {
  it("Mach-O: LC_CODE_SIGNATURE in every slice, absent in the minimal fixture, null for other formats", async () => {
    assert.equal(await machOHasCodeSignature(bufferReader(signedThinMachO(0x0100000c))), true);
    assert.equal(await machOHasCodeSignature(bufferReader(buildMinimalMachOBuffer("arm64"))), false);
    assert.equal(await machOHasCodeSignature(bufferReader(fat([signedThinMachO(0x01000007), signedThinMachO(0x0100000c)]))), true);
    assert.equal(await machOHasCodeSignature(bufferReader(fat([signedThinMachO(0x01000007), buildMinimalMachOBuffer("arm64")]))), false);
    assert.equal(await machOHasCodeSignature(bufferReader(buildMinimalElfBuffer("x64"))), null);
  });

  it("PE: an embedded Authenticode blob named by the security directory", async () => {
    const bare = buildMinimalPeBuffer("x64");
    assert.equal(await peHasAuthenticodeSignature(bufferReader(bare), bare.length), false);
    const signed = signedPe(bare);
    assert.equal(await peHasAuthenticodeSignature(bufferReader(signed), signed.length), true);
    assert.equal(await peHasAuthenticodeSignature(bufferReader(signed), signed.length - 1), false, "a blob past the end of the file is no signature");
    assert.equal(await peHasAuthenticodeSignature(bufferReader(buildMinimalElfBuffer("x64")), 64), null);
  });

  it("AppImage header", () => {
    const appImage = buildMinimalElfBuffer("x64");
    appImage.write("AI", 8, "ascii");
    appImage[10] = 2;
    assert.equal(isAppImageHeader(appImage), true);
    assert.equal(isAppImageHeader(buildMinimalElfBuffer("x64")), false);
  });
});

describe("auditElectronFuses (files)", () => {
  it("Linux exe: 7/7 with the exception recorded; RunAsNode on fails", async () => {
    const good = await auditElectronFuses({ platform: "linux", appPath: await linuxExe(releaseElectronFuseWire()), requireSigned: false });
    assert.equal(good.ok, true, good.issues.join("; "));
    assert.equal(good.passed, 7);
    assert.deepEqual(good.exceptions, [LINUX_ASAR_INTEGRITY_EXCEPTION]);
    assert.match(formatFuseAudit(good), /^Electron fuses 7\/7 \(linux, 1 wire\): PASS/u);
    const bad = await auditElectronFuses({ platform: "linux", appPath: await linuxExe(flipped(FuseV1Options.RunAsNode, true)), requireSigned: false });
    assert.equal(bad.ok, false);
    assert.ok(bad.issues.includes("RunAsNode: actual ENABLE, expected DISABLE"));
  });

  it("Linux: refuses an AppImage, whose wire sits in a compressed payload", async () => {
    const appImage = buildMinimalElfBuffer("x64");
    appImage.write("AI", 8, "ascii");
    appImage[10] = 2;
    const file = fresh("GOAT_2.AppImage");
    await writeFile(file, Buffer.concat([appImage, wireBytes(releaseElectronFuseWire())]));
    const report = await auditElectronFuses({ platform: "linux", appPath: file, requireSigned: false });
    assert.equal(report.ok, false);
    assert.match(report.issues[0] ?? "", /^AppImage: .*--appimage-extract/u);
  });

  it("Windows exe: an unsigned exe fails only when signing is required; a valid Authenticode signature passes; a stale one fails", async () => {
    const unsigned = fresh("GOAT 2.exe");
    await writeFile(unsigned, withElectronFuseWire(buildMinimalPeBuffer("x64"), "windows", releaseElectronFuseWire()));
    const never: string[] = [];
    const plain = await auditElectronFuses({ platform: "windows", appPath: unsigned, requireSigned: false, runner: authenticodeRunner("Valid", never) });
    assert.equal(plain.ok, true, plain.issues.join("; "));
    assert.deepEqual(plain.signature, { kind: "authenticode", present: false, required: false, valid: null });
    assert.deepEqual(never, [], "no signature check when none is required");
    const required = await auditElectronFuses({ platform: "windows", appPath: unsigned, requireSigned: true, runner: authenticodeRunner("NotSigned") });
    assert.equal(required.ok, false);
    assert.match(required.issues.join("\n"), /^post-sign audit: \d+-GOAT 2\.exe: no Authenticode signature \(status NotSigned\)$/mu);
    const signed = fresh("GOAT 2.exe");
    await writeFile(signed, signedPe(await readFile(unsigned)));
    const seen: string[] = [];
    const post = await auditElectronFuses({ platform: "windows", appPath: signed, requireSigned: true, runner: authenticodeRunner("Valid", seen) });
    assert.equal(post.ok, true, post.issues.join("; "));
    assert.deepEqual(post.signature, { kind: "authenticode", present: true, required: true, valid: true });
    assert.deepEqual(seen, [signed], "the exe the wire was read from is the one checked");
    // A security directory is still there after a fuse byte was patched over a signed exe: presence is no proof.
    const stale = await auditElectronFuses({ platform: "windows", appPath: signed, requireSigned: true, runner: authenticodeRunner("HashMismatch") });
    assert.equal(stale.ok, false);
    assert.equal(stale.signature.present, true);
    assert.equal(stale.signature.valid, false);
    assert.match(stale.issues.join("\n"), /signature is not trusted \(status HashMismatch\)/u);
  });

  it("macOS .app: reads the Electron Framework; with signing required, codesign must verify it, not ad-hoc, with the team", async () => {
    const app = fresh("GOAT 2.app");
    stageMacAppFuseFixture(app, signedThinMachO(0x0100000c));
    const seen: string[] = [];
    const signed = await auditElectronFuses({ platform: "mac", appPath: app, requireSigned: true, team: "TEAM123456", runner: codesignRunner({}, seen) });
    assert.equal(signed.ok, true, signed.issues.join("; "));
    assert.equal(signed.passed, 7);
    assert.match(signed.fuseFile, /Electron Framework\.framework\/Electron Framework$/u);
    assert.deepEqual(signed.signature, { kind: "mach-o", present: true, required: true, valid: true });
    assert.match(seen[0] ?? "", /^--verify --strict .*Electron Framework\.framework$/u);
    const broken = await auditElectronFuses({ platform: "mac", appPath: app, requireSigned: true, runner: codesignRunner({ verifyExit: 1 }) });
    assert.equal(broken.ok, false, "LC_CODE_SIGNATURE survives a patch that broke the signature: presence is no proof");
    assert.match(broken.issues.join("\n"), /^post-sign audit: codesign --verify --strict .* failed: a sealed resource is missing or invalid$/mu);
    const adhoc = await auditElectronFuses({ platform: "mac", appPath: app, requireSigned: true, runner: codesignRunner({ adhoc: true }) });
    assert.match(adhoc.issues.join("\n"), /has an ad-hoc signature, not a release signature/u);
    const otherTeam = await auditElectronFuses({ platform: "mac", appPath: app, requireSigned: true, team: "TEAM123456", runner: codesignRunner({ team: "OTHER00000" }) });
    assert.match(otherTeam.issues.join("\n"), /signed by TeamIdentifier=OTHER00000, expected TEAM123456/u);
  });

  it("macOS .app: a flipped inspector fuse in the framework fails", async () => {
    const app = fresh("GOAT 2.app");
    stageMacAppFuseFixture(app, signedThinMachO(0x0100000c), flipped(FuseV1Options.EnableNodeCliInspectArguments, true));
    const report = await auditElectronFuses({ platform: "mac", appPath: app, requireSigned: true, runner: codesignRunner({}) });
    assert.equal(report.ok, false);
    assert.deepEqual(report.issues, ["EnableNodeCliInspectArguments: actual ENABLE, expected DISABLE"]);
  });

  it("a missing file and a non-bundle macOS path fail loudly", async () => {
    assert.match((await auditElectronFuses({ platform: "linux", appPath: fresh("missing"), requireSigned: false })).issues[0] ?? "", /not found$/u);
    assert.match((await auditElectronFuses({ platform: "mac", appPath: await linuxExe(releaseElectronFuseWire()), requireSigned: false })).issues[0] ?? "", /must be the \.app bundle/u);
  });
});

describe("CLI", () => {
  it("--signing-from-env requires a signature exactly when SignPath signing is enforced", () => {
    const req = (env: Record<string, string>) => parseAuditArgs(["--platform", "windows", "--app", "x.exe", "--signing-from-env"], env).options.requireSigned;
    assert.equal(req({ GOAT2_SIGNPATH_ENABLED: "on", GOAT2_SIGNPATH_REQUIRED: "on", DRY_RUN: "false" }), true);
    assert.equal(req({ GOAT2_SIGNPATH_ENABLED: "on", DRY_RUN: "true" }), true, "a dry run with SignPath on is enforced");
    assert.equal(req({ GOAT2_SIGNPATH_ENABLED: "on", DRY_RUN: "false" }), false, "a published release without REQUIRED ships unsigned with a warning");
    assert.equal(req({ GOAT2_SIGNPATH_REQUIRED: "on", DRY_RUN: "false" }), false, "SignPath off: nothing is signed");
    assert.throws(() => parseAuditArgs(["--platform", "mac", "--app", "x.app", "--signing-from-env"], {}), /Windows SignPath policy/u);
    assert.throws(() => parseAuditArgs(["--platform", "bsd", "--app", "x"], {}), /--platform must be/u);
    assert.equal(parseAuditArgs(["--platform", "mac", "--app", "x.app", "--require-signed"], {}).options.requireSigned, true);
    assert.throws(() => parseAuditArgs(["--platform", "linux", "--app", "x", "--require-signed"], {}), /does not apply to Linux/u);
    assert.throws(() => parseAuditArgs(["--platform", "windows", "--app", "x.exe", "--team", "T"], {}), /--team applies to --platform mac only/u);
    assert.equal(parseAuditArgs(["--platform", "windows", "--app", "x.exe", "--require-signed", "--trust", "test"], {}).options.trust, "test");
  });

  it("exits 1 with the failing fuse named, 0 on the release wire", async () => {
    const cli = fileURLToPath(new URL("./audit-electron-fuses.ts", import.meta.url));
    const good = execFileSync(process.execPath, [cli, "--platform", "linux", "--app", await linuxExe(releaseElectronFuseWire())], { encoding: "utf8" });
    assert.match(good, /Electron fuses 7\/7 \(linux, 1 wire\): PASS/u);
    const bad = await linuxExe(flipped(FuseV1Options.EnableNodeCliInspectArguments, true));
    assert.throws(
      () => execFileSync(process.execPath, [cli, "--platform", "linux", "--app", bad], { encoding: "utf8", stdio: "pipe" }),
      (error: { status?: number; stdout?: string }) => error.status === 1 && /\[FAIL\] EnableNodeCliInspectArguments/u.test(error.stdout ?? ""),
    );
  });
});

