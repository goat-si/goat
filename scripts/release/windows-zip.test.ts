import assert from "node:assert/strict";
import { generateKeyPairSync } from "node:crypto";
import { mkdir, mkdtemp, readdir, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import {
  GOAT2_CLI_BINARIES, cliArchiveFileName, cliArchiveStem, desktopPackageFileName,
  type CommandRunner, type PlatformVerifyReport,
} from "./release-types.ts";
import { buildMinimalNsisPeBuffer } from "./verify-binary-format.ts";
import { createMockPlatformRunner, seedWindowsStagedApp } from "./verify-platform-test-fixtures.ts";
import { verifyPlatformArtifacts } from "./verify-release-artifacts.ts";
import { listZipEntriesFromCentralDirectory, resolveWindowsBsdtarPath } from "./windows-zip.ts";

const TEST_SHA = "0123456789abcdef0123456789abcdef01234567";
const TEST_SHORT_SHA = "0123456789ab";
const STABLE_VERSION = "0.2.0";
const CLR_FATAL_ERR = "Fatal error. Internal CLR error. (0x80131506)";

interface SyntheticZipEntry {
  readonly name: string;
  readonly data?: Buffer;
  readonly externalAttr?: number;
  readonly flags?: number;
  readonly fakeUncompressedSize?: number;
}

function buildSyntheticZip(
  entries: readonly SyntheticZipEntry[],
  options: { readonly zip64?: boolean; readonly trailingCdBytes?: number; readonly diskNumber?: number } = {},
): Buffer {
  const localParts: Buffer[] = [];
  const cdParts: Buffer[] = [];
  let offset = 0;

  for (const entry of entries) {
    const nameBuf = Buffer.from(entry.name, "utf8");
    const data = entry.data ?? Buffer.alloc(0);
    const flags = entry.flags ?? 0x0800;
    const uncompSize = entry.fakeUncompressedSize ?? data.length;

    const lfh = Buffer.alloc(30);
    lfh.writeUInt32LE(0x04034b50, 0);
    lfh.writeUInt16LE(20, 4);
    lfh.writeUInt16LE(flags, 6);
    lfh.writeUInt32LE(data.length, 18);
    lfh.writeUInt32LE(uncompSize, 22);
    lfh.writeUInt16LE(nameBuf.length, 26);
    localParts.push(lfh, nameBuf, data);

    const extra = options.zip64
      ? (() => {
          const z64 = Buffer.alloc(28);
          z64.writeUInt16LE(0x0001, 0);
          z64.writeUInt16LE(24, 2);
          z64.writeBigUInt64LE(BigInt(uncompSize), 4);
          z64.writeBigUInt64LE(BigInt(data.length), 12);
          z64.writeBigUInt64LE(BigInt(offset), 20);
          return z64;
        })()
      : Buffer.alloc(0);

    const cdh = Buffer.alloc(46);
    cdh.writeUInt32LE(0x02014b50, 0);
    cdh.writeUInt16LE((3 << 8) | 20, 4);
    cdh.writeUInt16LE(options.zip64 ? 45 : 20, 6);
    cdh.writeUInt16LE(flags, 8);
    cdh.writeUInt32LE(options.zip64 ? 0xffffffff : data.length, 20);
    cdh.writeUInt32LE(options.zip64 ? 0xffffffff : uncompSize, 24);
    cdh.writeUInt16LE(nameBuf.length, 28);
    cdh.writeUInt16LE(extra.length, 30);
    cdh.writeUInt32LE(entry.externalAttr ?? ((0o100644 << 16) >>> 0), 38);
    cdh.writeUInt32LE(options.zip64 ? 0xffffffff : offset, 42);
    cdParts.push(cdh, nameBuf, extra);

    offset += lfh.length + nameBuf.length + data.length;
  }

  const cdOffset = offset;
  if (options.trailingCdBytes && options.trailingCdBytes > 0) {
    cdParts.push(Buffer.alloc(options.trailingCdBytes));
  }
  const cdBuf = Buffer.concat(cdParts);
  const parts: Buffer[] = [...localParts, cdBuf];

  if (options.zip64) {
    const z64EocdOffset = cdOffset + cdBuf.length;
    const z64Eocd = Buffer.alloc(56);
    z64Eocd.writeUInt32LE(0x06064b50, 0);
    z64Eocd.writeBigUInt64LE(44n, 4);
    z64Eocd.writeUInt16LE(45, 12);
    z64Eocd.writeUInt16LE(45, 14);
    z64Eocd.writeUInt32LE(options.diskNumber ?? 0, 16);
    z64Eocd.writeUInt32LE(0, 20);
    z64Eocd.writeBigUInt64LE(BigInt(entries.length), 24);
    z64Eocd.writeBigUInt64LE(BigInt(entries.length), 32);
    z64Eocd.writeBigUInt64LE(BigInt(cdBuf.length), 40);
    z64Eocd.writeBigUInt64LE(BigInt(cdOffset), 48);

    const z64Loc = Buffer.alloc(20);
    z64Loc.writeUInt32LE(0x07064b50, 0);
    z64Loc.writeUInt32LE(0, 4);
    z64Loc.writeBigUInt64LE(BigInt(z64EocdOffset), 8);
    z64Loc.writeUInt32LE(1, 16);

    const eocd = Buffer.alloc(22);
    eocd.writeUInt32LE(0x06054b50, 0);
    eocd.writeUInt16LE(0xffff, 4);
    eocd.writeUInt16LE(0xffff, 6);
    eocd.writeUInt16LE(0xffff, 8);
    eocd.writeUInt16LE(0xffff, 10);
    eocd.writeUInt32LE(0xffffffff, 12);
    eocd.writeUInt32LE(0xffffffff, 16);
    parts.push(z64Eocd, z64Loc, eocd);
  } else {
    const eocd = Buffer.alloc(22);
    eocd.writeUInt32LE(0x06054b50, 0);
    eocd.writeUInt16LE(options.diskNumber ?? 0, 4);
    eocd.writeUInt16LE(0, 6);
    eocd.writeUInt16LE(entries.length, 8);
    eocd.writeUInt16LE(entries.length, 10);
    eocd.writeUInt32LE(cdBuf.length, 12);
    eocd.writeUInt32LE(cdOffset, 16);
    parts.push(eocd);
  }
  return Buffer.concat(parts);
}

function validArm64HostZipEntries(): SyntheticZipEntry[] {
  const stem = cliArchiveStem("windows", "arm64");
  return [
    { name: `${stem}/`, externalAttr: ((0o040755 << 16) | 0x10) >>> 0 },
    ...GOAT2_CLI_BINARIES.map((b) => ({ name: `${stem}/${b}.exe`, data: Buffer.from("pe") })),
    { name: `${stem}/LICENSE`, data: Buffer.from("MIT\n") },
    { name: `${stem}/NOTICE`, data: Buffer.from("Notice\n") },
    { name: `${stem}/runtime-manifest.json`, data: Buffer.from("{}") },
  ];
}

describe("resolveWindowsBsdtarPath", () => {
  it("resolves %SystemRoot%\\System32\\tar.exe on win32 and bare tar elsewhere", () => {
    assert.equal(resolveWindowsBsdtarPath("win32", { SystemRoot: "C:\\Windows" }), "C:\\Windows\\System32\\tar.exe");
    assert.equal(resolveWindowsBsdtarPath("win32", { SYSTEMROOT: "D:\\WinOS" }), "D:\\WinOS\\System32\\tar.exe");
    assert.equal(resolveWindowsBsdtarPath("win32", { SystemRoot: "/c/Windows" }), "C:\\Windows\\System32\\tar.exe");
    assert.equal(resolveWindowsBsdtarPath("win32", {}), "C:\\Windows\\System32\\tar.exe");
    assert.equal(resolveWindowsBsdtarPath("linux", {}), "tar");
    assert.equal(resolveWindowsBsdtarPath("darwin", {}), "tar");
  });
});

describe("listZipEntriesFromCentralDirectory (pure-Node ZIP/ZIP64 parser)", () => {
  it("parses standard ZIP and ZIP64 entries and classifies POSIX symlinks, Windows reparse points, and special modes", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-winzip-cd-"));
    try {
      const stem = cliArchiveStem("windows", "arm64");
      const stdPath = join(work, "std.zip");
      await writeFile(stdPath, buildSyntheticZip([
        { name: `${stem}/`, externalAttr: ((0o040755 << 16) | 0x10) >>> 0 },
        { name: `${stem}\\goat2.exe`, data: Buffer.from("pe"), externalAttr: 0x20 },
        { name: `${stem}/posix-link`, data: Buffer.from("../etc/passwd"), externalAttr: (0o120777 << 16) >>> 0 },
        { name: `${stem}/ntfs-reparse`, data: Buffer.from("x"), externalAttr: 0x0400 },
        { name: `${stem}/ntfs-junction/`, externalAttr: 0x0410 },
        { name: `${stem}/fifo-pipe`, externalAttr: (0o010644 << 16) >>> 0 },
      ]));
      const std = await listZipEntriesFromCentralDirectory(stdPath);
      assert.equal(std.ok, true);
      if (std.ok) {
        assert.deepEqual(std.lines, [
          `D\t${stem}/`,
          `F\t${stem}\\goat2.exe`,
          `L\t${stem}/posix-link`,
          `L\t${stem}/ntfs-reparse`,
          `L\t${stem}/ntfs-junction/`,
          `S\t${stem}/fifo-pipe`,
        ]);
      }

      const z64Path = join(work, "zip64.zip");
      await writeFile(z64Path, buildSyntheticZip(validArm64HostZipEntries(), { zip64: true }));
      const z64 = await listZipEntriesFromCentralDirectory(z64Path);
      assert.equal(z64.ok, true);
      if (z64.ok) {
        assert.equal(z64.lines[0], `D\t${stem}/`);
        assert.ok(z64.lines.includes(`F\t${stem}/goat2-host.exe`));
      }

      // Fail-closed corruption and smuggling cases.
      const cases: ReadonlyArray<readonly [string, Buffer, RegExp]> = [
        ["non-zip.zip", Buffer.from("not a zip archive at all"), /missing ZIP End of Central Directory/u],
        ["tiny.zip", Buffer.from("PK\x05\x06"), /too small/u],
        ["trailing.zip", buildSyntheticZip(validArm64HostZipEntries(), { trailingCdBytes: 4 }), /trailing bytes/u],
        ["multidisk.zip", buildSyntheticZip(validArm64HostZipEntries(), { diskNumber: 1 }), /multi-disk/u],
        ["nul-name.zip", buildSyntheticZip([{ name: `${stem}/bad\0name.exe` }]), /forbidden control character/u],
        ["lf-name.zip", buildSyntheticZip([{ name: `${stem}/bad\nF\t${stem}/ok.exe` }]), /forbidden control character/u],
        ["dir-size.zip", buildSyntheticZip([{ name: `${stem}/dir/`, externalAttr: 0x10, fakeUncompressedSize: 8 }]), /non-zero uncompressed size/u],
      ];
      for (const [fileName, bytes, pattern] of cases) {
        const path = join(work, fileName);
        await writeFile(path, bytes);
        const res = await listZipEntriesFromCentralDirectory(path);
        assert.equal(res.ok, false, fileName);
        if (!res.ok) assert.match(res.error, pattern, fileName);
      }

      const linkPath = join(work, "link.zip");
      await symlink(stdPath, linkPath);
      const linkRes = await listZipEntriesFromCentralDirectory(linkPath);
      assert.equal(linkRes.ok, false);
      if (!linkRes.ok) assert.match(linkRes.error, /regular non-symlink/u);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});

describe("verifyPlatformArtifacts CLR-safe Windows ARM64 ZIP fallback", () => {
  it("recovers when pwsh crashes with 0x80131506 on listing and extraction, wiping partial files before tar -xf", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-winzip-clr-ok-"));
    try {
      const dir = join(work, "artifacts");
      const stagedAppDir = join(work, "staged-win-arm64");
      await mkdir(dir, { recursive: true });
      const pubPem = generateKeyPairSync("ed25519").publicKey.export({ type: "spki", format: "pem" }).toString();
      const pubPath = join(work, "pub.pem");
      await writeFile(pubPath, pubPem, "utf8");
      await seedWindowsStagedApp(stagedAppDir, "stable", "arm64", pubPem);

      const winDesktop = desktopPackageFileName("stable", STABLE_VERSION, TEST_SHORT_SHA, "windows", "arm64");
      const winCli = cliArchiveFileName("windows", "arm64");
      await writeFile(join(dir, winDesktop), buildMinimalNsisPeBuffer("x86"));
      await writeFile(join(dir, winCli), buildSyntheticZip(validArm64HostZipEntries()));

      const base = createMockPlatformRunner({
        platform: "windows", arch: "arm64", version: STABLE_VERSION, channel: "stable",
        sha: TEST_SHA, shortSha: TEST_SHORT_SHA, pubKeyPem: pubPem,
      });

      let tarExtractSawCleanDir = false;
      let tarInvocations = 0;
      const runner: CommandRunner = async (program, args, opts) => {
        if (program === "pwsh" && args.some((a) => a.includes("ZipFile"))) {
          return { exitCode: 134, stdout: "", stderr: CLR_FATAL_ERR };
        }
        if (program === "pwsh" && args.some((a) => a.includes("Expand-Archive"))) {
          const dest = opts?.env?.["GOAT2_ZIP_DEST"] ?? "";
          await mkdir(join(dest, "partial-leftover"), { recursive: true });
          await writeFile(join(dest, "partial-leftover", "stale.exe"), "corrupt-partial");
          return { exitCode: 134, stdout: "", stderr: CLR_FATAL_ERR };
        }
        if (/(?:^|[\\/])tar(?:\.exe)?$/iu.test(program) && args[0] === "-xf") {
          tarInvocations += 1;
          const dest = args[args.indexOf("-C") + 1] ?? "";
          const beforeEntries = await readdir(dest);
          tarExtractSawCleanDir = beforeEntries.length === 0;
          return base("pwsh", ["-Command", "Expand-Archive"], { env: { GOAT2_ZIP_DEST: dest } });
        }
        return base(program, args, opts);
      };

      const report = await verifyPlatformArtifacts(
        {
          platform: "windows", arch: "arm64", dir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA,
          reportPath: join(work, "verify-win-arm64.json"), stagedAppDir, expectPublicKeyFile: pubPath,
        },
        runner,
      );
      assert.equal(report.ok, true, report.problems.join("\n"));
      assert.equal(tarInvocations, 1);
      assert.equal(tarExtractSawCleanDir, true, "tempExtract must be reset to an empty directory before tar fallback");
      assert.ok(report.checks.some((c) => c.includes("Node Central Directory fallback after pwsh failure")));
      assert.ok(report.checks.some((c) => c.includes("extracted via Windows bsdtar fallback after pwsh failure")));
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("fails closed on symlink, reparse point, traversal, .dSYM, AppleDouble, outside-root, or corrupt zip even when pwsh crashes", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-winzip-clr-sec-"));
    try {
      const dir = join(work, "artifacts");
      await mkdir(dir, { recursive: true });
      const stem = cliArchiveStem("windows", "arm64");
      const winDesktop = desktopPackageFileName("stable", STABLE_VERSION, TEST_SHORT_SHA, "windows", "arm64");
      const winCli = cliArchiveFileName("windows", "arm64");
      await writeFile(join(dir, winDesktop), buildMinimalNsisPeBuffer("x86"));

      const badListingCases: ReadonlyArray<readonly [string, Buffer, RegExp]> = [
        ["posix-symlink", buildSyntheticZip([{ name: `${stem}/evil.exe`, externalAttr: (0o120777 << 16) >>> 0 }]), /symlink or special entry/u],
        ["ntfs-reparse", buildSyntheticZip([{ name: `${stem}/junction.exe`, externalAttr: 0x0400 }]), /symlink or special entry/u],
        ["traversal", buildSyntheticZip([{ name: `${stem}/../escape.exe` }]), /unsafe zip entry path/u],
        ["drive-letter", buildSyntheticZip([{ name: "C:/Windows/evil.dll" }]), /unsafe zip entry path/u],
        ["dsym", buildSyntheticZip([{ name: `${stem}/goat2-host.dSYM/Info.plist` }]), /forbidden \.dSYM entry/u],
        ["appledouble", buildSyntheticZip([{ name: `${stem}/._goat2.exe` }]), /AppleDouble entry/u],
        ["outside-root", buildSyntheticZip([{ name: "other-root/goat2.exe" }]), /outside expected root/u],
        ["corrupt", Buffer.from("corrupt-zip-payload"), /pure-Node ZIP fallback failed/u],
      ];

      for (const [label, zipBytes, expectedProblem] of badListingCases) {
        await writeFile(join(dir, winCli), zipBytes);
        let extractCalled = false;
        const runner: CommandRunner = async (program, args) => {
          if (program === "pwsh" && args.some((a) => a.includes("ZipFile"))) {
            return { exitCode: 134, stdout: "", stderr: CLR_FATAL_ERR };
          }
          if (args.some((a) => a.includes("Expand-Archive")) || args[0] === "-xf") {
            extractCalled = true;
          }
          return { exitCode: 0, stdout: "", stderr: "" };
        };
        const reportPath = join(work, `bad-${label}.json`);
        await assert.rejects(() =>
          verifyPlatformArtifacts(
            { platform: "windows", arch: "arm64", dir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, reportPath },
            runner,
          ),
        );
        assert.equal(extractCalled, false, `${label}: must never extract an unsafe/corrupt archive`);
        const saved = JSON.parse(await readFile(reportPath, "utf8")) as PlatformVerifyReport;
        assert.match(saved.problems.join("\n"), expectedProblem, label);
      }

      // Extraction dual-failure (both pwsh and tar -xf fail on a corrupt archive) fails closed.
      await writeFile(join(dir, winCli), buildSyntheticZip(validArm64HostZipEntries()));
      const base = createMockPlatformRunner({
        platform: "windows", arch: "arm64", version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, shortSha: TEST_SHORT_SHA,
      });
      const bothFailPath = join(work, "both-fail.json");
      await assert.rejects(() =>
        verifyPlatformArtifacts(
          { platform: "windows", arch: "arm64", dir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, reportPath: bothFailPath },
          async (program, args, opts) => {
            if (program === "pwsh" && args.some((a) => a.includes("Expand-Archive"))) {
              return { exitCode: 134, stdout: "", stderr: CLR_FATAL_ERR };
            }
            if (/(?:^|[\\/])tar(?:\.exe)?$/iu.test(program) && args[0] === "-xf") {
              return { exitCode: 1, stdout: "", stderr: "tar: Error opening archive: Unrecognized archive format" };
            }
            return base(program, args, opts);
          },
        ),
      );
      const bothFail = JSON.parse(await readFile(bothFailPath, "utf8")) as PlatformVerifyReport;
      assert.match(bothFail.problems.join("\n"), /extraction failed: pwsh: .*0x80131506.*tar fallback/u);

      // Post-extraction symlink escape and .dSYM after tar -xf fallback still fail closed.
      for (const mode of ["symlink-escape", "dsym"] as const) {
        const postPath = join(work, `post-${mode}.json`);
        await assert.rejects(() =>
          verifyPlatformArtifacts(
            { platform: "windows", arch: "arm64", dir, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, reportPath: postPath },
            async (program, args, opts) => {
              if (program === "pwsh" && args.some((a) => a.includes("Expand-Archive"))) {
                return { exitCode: 134, stdout: "", stderr: CLR_FATAL_ERR };
              }
              if (/(?:^|[\\/])tar(?:\.exe)?$/iu.test(program) && args[0] === "-xf") {
                const dest = args[args.indexOf("-C") + 1] ?? "";
                const res = await base("pwsh", ["-Command", "Expand-Archive"], { env: { GOAT2_ZIP_DEST: dest } });
                if (mode === "symlink-escape") {
                  await symlink("/etc/passwd", join(dest, stem, "escape-link"));
                } else {
                  await mkdir(join(dest, stem, "goat2-host.dSYM"), { recursive: true });
                }
                return res;
              }
              return base(program, args, opts);
            },
          ),
        );
        const postReport = JSON.parse(await readFile(postPath, "utf8")) as PlatformVerifyReport;
        assert.match(
          postReport.problems.join("\n"),
          mode === "symlink-escape" ? /symlink escape detected/u : /forbidden \.dSYM entries/u,
        );
      }
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});
