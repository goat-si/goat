import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { mkdir, mkdtemp, open, rm, symlink, writeFile } from "node:fs/promises";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import {
  LINUX_MAX_CXXABI_VERSION,
  LINUX_MAX_CXXABI_VERSION_STRING,
  LINUX_MAX_GLIBC_VERSION,
  LINUX_MAX_GLIBC_VERSION_STRING,
  LINUX_MAX_GLIBCXX_VERSION,
  LINUX_MAX_GLIBCXX_VERSION_STRING,
  MACOS_MAX_MINOS_VERSION,
  MACOS_MAX_MINOS_VERSION_STRING,
  MACOS_SERVER_NODE_MAX_MINOS_VERSION,
  MACOS_SERVER_NODE_MAX_MINOS_VERSION_STRING,
  WINDOWS_ORT_FORBIDDEN_HARD_IMPORTS,
  WINDOWS_RUST_FORBIDDEN_HARD_IMPORTS,
  auditLinuxTreeElfFloors,
  auditMacTreeMachOFloors,
  auditWindowsPeForbiddenImports,
  buildSyntheticElfWithVerneed,
  buildSyntheticMachOWithBuildVersion,
  buildSyntheticPeWithImports,
  checkElfAbiFloor,
  compareVersionTuples,
  inspectElfAbi,
  inspectMachOAbi,
  inspectPeImports,
  parseSymbolVersion,
} from "./verify-abi-floor.ts";

async function withTempDir(fn: (dir: string) => Promise<void>): Promise<void> {
  const dir = await mkdtemp(join(tmpdir(), "goat2-abi-floor-test-"));
  try {
    await fn(dir);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}

// A static ELF like Go's goat2-pen: no program interpreter, no dynamic section, and a .noptrbss (SHT_NOBITS) whose
// sh_offset lies past the end of the file, which the ELF format allows for a section with no file bytes.
function buildStaticElfWithNobitsPastEof(): Buffer {
  const buf = Buffer.alloc(64 + 2 * 64);
  buf.set([0x7f, 0x45, 0x4c, 0x46, 2, 1, 1, 0]);
  buf.writeUInt16LE(2, 16); // ET_EXEC
  buf.writeUInt16LE(62, 18); // EM_X86_64
  buf.writeUInt32LE(1, 20);
  buf.writeBigUInt64LE(64n, 40); // e_shoff
  buf.writeUInt16LE(64, 52);
  buf.writeUInt16LE(56, 54);
  buf.writeUInt16LE(64, 58); // e_shentsize
  buf.writeUInt16LE(2, 60); // e_shnum
  buf.writeUInt32LE(8, 128 + 4); // section 1: SHT_NOBITS
  buf.writeBigUInt64LE(0x100000n, 128 + 24); // sh_offset past EOF
  buf.writeBigUInt64LE(0x2000000n, 128 + 32); // sh_size
  return buf;
}

describe("ABI floor constants and version helpers", () => {
  it("exports single-source floor constants matching RHEL 8, macOS 13.5, and Windows CRT/DirectML policy", () => {
    assert.deepEqual(LINUX_MAX_GLIBC_VERSION, [2, 28]);
    assert.equal(LINUX_MAX_GLIBC_VERSION_STRING, "2.28");
    assert.deepEqual(LINUX_MAX_GLIBCXX_VERSION, [3, 4, 25]);
    assert.equal(LINUX_MAX_GLIBCXX_VERSION_STRING, "3.4.25");
    assert.deepEqual(LINUX_MAX_CXXABI_VERSION, [1, 3, 11]);
    assert.equal(LINUX_MAX_CXXABI_VERSION_STRING, "1.3.11");
    assert.deepEqual(MACOS_MAX_MINOS_VERSION, [13, 5]);
    assert.equal(MACOS_MAX_MINOS_VERSION_STRING, "13.5");
    assert.ok(WINDOWS_RUST_FORBIDDEN_HARD_IMPORTS.includes("vcruntime140.dll"));
    assert.ok(WINDOWS_RUST_FORBIDDEN_HARD_IMPORTS.includes("directml.dll"));
    assert.deepEqual(WINDOWS_ORT_FORBIDDEN_HARD_IMPORTS, ["directml.dll", "d3d12.dll"]);
  });

  it("compares version tuples and parses symbol version tags fail-closed", () => {
    assert.equal(compareVersionTuples([2, 2, 5], [2, 28]), -1);
    assert.equal(compareVersionTuples([2, 28], [2, 28, 0]), 0);
    assert.equal(compareVersionTuples([2, 29], [2, 28]), 1);
    assert.equal(compareVersionTuples([3, 4, 22], [3, 4, 25]), -1);
    assert.equal(compareVersionTuples([3, 4, 31], [3, 4, 25]), 1);
    assert.equal(compareVersionTuples([13, 0], [13, 0, 0]), 0);
    assert.equal(compareVersionTuples([14, 0], [13, 0]), 1);

    assert.deepEqual(parseSymbolVersion("GLIBC_2.2.5", "GLIBC_"), [2, 2, 5]);
    assert.deepEqual(parseSymbolVersion("GLIBC_2.28", "GLIBC_"), [2, 28]);
    assert.deepEqual(parseSymbolVersion("GLIBCXX_3.4.25", "GLIBCXX_"), [3, 4, 25]);
    assert.deepEqual(parseSymbolVersion("CXXABI_1.3.11", "CXXABI_"), [1, 3, 11]);
    assert.equal(parseSymbolVersion("GLIBC_PRIVATE", "GLIBC_"), null);
    assert.equal(parseSymbolVersion("GLIBC_", "GLIBC_"), null);
    assert.equal(parseSymbolVersion("GLIBC_2.28rc1", "GLIBC_"), null);
    assert.equal(parseSymbolVersion("ALSA_0.9.0rc4", "GLIBC_"), null);
  });
});

describe("Linux ELF64 ABI floor inspection and audit", () => {
  it("passes GREEN for GLIBC_2.28, GLIBC_2.25, GLIBCXX_3.4.22, CXXABI_1.3.11, static ELFs, and unrelated ALSA tags", async () => {
    await withTempDir(async (dir) => {
      const glibc228Path = join(dir, "ok-228");
      await writeFile(
        glibc228Path,
        buildSyntheticElfWithVerneed({
          arch: "x64",
          neededLibs: ["libc.so.6", "libstdc++.so.6", "libasound.so.2"],
          versionsByLib: {
            "libc.so.6": ["GLIBC_2.2.5", "GLIBC_2.25", "GLIBC_2.28"],
            "libstdc++.so.6": ["GLIBCXX_3.4.21", "GLIBCXX_3.4.22", "CXXABI_1.3.11"],
            "libasound.so.2": ["ALSA_0.9", "ALSA_0.9.0rc4"],
          },
        }),
      );
      const res = await checkElfAbiFloor(glibc228Path, "x64");
      assert.equal(res.ok, true);
      if (res.ok) {
        assert.equal(res.arch, "x64");
        assert.equal(res.maxGlibc, "2.28");
        assert.equal(res.maxGlibcxx, "3.4.22");
        assert.equal(res.maxCxxabi, "1.3.11");
        assert.deepEqual(res.neededLibs, ["libc.so.6", "libstdc++.so.6", "libasound.so.2"]);
      }

      const staticPath = join(dir, "static-hc");
      await writeFile(staticPath, buildSyntheticElfWithVerneed({ arch: "arm64" }));
      const staticRes = await checkElfAbiFloor(staticPath, "arm64");
      assert.equal(staticRes.ok, true);
      if (staticRes.ok) {
        assert.equal(staticRes.maxGlibc, null);
        assert.equal(staticRes.maxGlibcxx, null);
        assert.equal(staticRes.maxCxxabi, null);
      }
    });
  });

  it("fails RED for GLIBC_2.29, GLIBC_2.39, GLIBC_2.43, GLIBCXX_3.4.31, CXXABI_1.3.15, and unparseable GLIBC tags", async () => {
    await withTempDir(async (dir) => {
      const redCases: Array<{
        readonly name: string;
        readonly arch: "x64" | "arm64";
        readonly expectedArch: "x64" | "arm64";
        readonly versionsByLib: Record<string, string[]>;
        readonly pattern: RegExp;
      }> = [
        { name: "glibc-229", arch: "x64", expectedArch: "x64", versionsByLib: { "libc.so.6": ["GLIBC_2.29"] }, pattern: /GLIBC_2\.29/u },
        { name: "glibc-239", arch: "arm64", expectedArch: "arm64", versionsByLib: { "libc.so.6": ["GLIBC_2.39"] }, pattern: /GLIBC_2\.39/u },
        { name: "glibc-243", arch: "x64", expectedArch: "x64", versionsByLib: { "libm.so.6": ["GLIBC_2.43"] }, pattern: /GLIBC_2\.43/u },
        { name: "glibcxx-3431", arch: "x64", expectedArch: "x64", versionsByLib: { "libstdc++.so.6": ["GLIBCXX_3.4.31"] }, pattern: /GLIBCXX_3\.4\.31/u },
        { name: "cxxabi-1315", arch: "arm64", expectedArch: "arm64", versionsByLib: { "libstdc++.so.6": ["CXXABI_1.3.15"] }, pattern: /CXXABI_1\.3\.15/u },
        { name: "glibc-private", arch: "x64", expectedArch: "x64", versionsByLib: { "libc.so.6": ["GLIBC_2.28", "GLIBC_PRIVATE"] }, pattern: /unparseable GLIBC version tag/u },
        { name: "arch-mismatch", arch: "arm64", expectedArch: "x64", versionsByLib: { "libc.so.6": ["GLIBC_2.25"] }, pattern: /arch mismatch/u },
      ];

      for (const tc of redCases) {
        const p = join(dir, tc.name);
        await writeFile(p, buildSyntheticElfWithVerneed({ arch: tc.arch, neededLibs: Object.keys(tc.versionsByLib), versionsByLib: tc.versionsByLib }));
        const res = await checkElfAbiFloor(p, tc.expectedArch);
        assert.equal(res.ok, false, `expected ${tc.name} to fail`);
        if (!res.ok) assert.match(res.error, tc.pattern);
      }

      const truncPath = join(dir, "truncated-elf");
      await writeFile(truncPath, Buffer.from([0x7f, 0x45, 0x4c, 0x46, 2, 1, 1, 0]));
      const truncRes = await inspectElfAbi(truncPath);
      assert.equal(truncRes.ok, false);
    });
  });

  it("audits Linux directory trees, skipping symlinks and failing closed on empty dirs or bad ELFs", async () => {
    await withTempDir(async (dir) => {
      // A static Go binary (goat2-pen) passes as GLIBC=static even though its NOBITS .noptrbss offset is past EOF.
      await mkdir(join(dir, "static"));
      await writeFile(join(dir, "static", "goat2-pen"), buildStaticElfWithNobitsPastEof(), { mode: 0o755 });
      const staticProblems: string[] = [];
      const staticChecks: string[] = [];
      await auditLinuxTreeElfFloors({ rootDir: join(dir, "static"), label: "static", arch: "x64", problems: staticProblems, checks: staticChecks });
      assert.deepEqual(staticProblems, []);
      assert.match(staticChecks.join("\n"), /goat2-pen: GLIBC=static/u);

      const emptyDir = join(dir, "empty");
      await mkdir(emptyDir);
      const emptyProblems: string[] = [];
      const emptyChecks: string[] = [];
      const emptyEntries = await auditLinuxTreeElfFloors({ rootDir: emptyDir, label: "empty-tree", arch: "x64", problems: emptyProblems, checks: emptyChecks });
      assert.equal(emptyEntries.length, 0);
      assert.equal(emptyProblems.length, 1);
      assert.match(emptyProblems[0] ?? "", /no ELF binaries found/u);

      const tree = join(dir, "tree");
      await mkdir(join(tree, "resources", "bin"), { recursive: true });
      await writeFile(join(tree, "resources", "readme.txt"), "not an elf binary\n");
      const okBin = join(tree, "resources", "bin", "hc");
      await writeFile(okBin, buildSyntheticElfWithVerneed({ arch: "x64" }));
      await writeFile(
        join(tree, "resources", "bin", "binding.node"),
        buildSyntheticElfWithVerneed({ arch: "x64", neededLibs: ["libc.so.6"], versionsByLib: { "libc.so.6": ["GLIBC_2.25"] } }),
      );
      await symlink(okBin, join(tree, "resources", "bin", "hc-link"));

      const okProblems: string[] = [];
      const okChecks: string[] = [];
      const okEntries = await auditLinuxTreeElfFloors({ rootDir: tree, label: "linux-ok", arch: "x64", problems: okProblems, checks: okChecks });
      assert.equal(okEntries.length, 2);
      assert.deepEqual(okProblems, []);
      assert.equal(okChecks.length, 2);

      await writeFile(
        join(tree, "resources", "bin", "goat2-host"),
        buildSyntheticElfWithVerneed({ arch: "x64", neededLibs: ["libm.so.6"], versionsByLib: { "libm.so.6": ["GLIBC_2.43"] } }),
      );
      const failProblems: string[] = [];
      const failChecks: string[] = [];
      await auditLinuxTreeElfFloors({ rootDir: tree, label: "linux-fail", arch: "x64", problems: failProblems, checks: failChecks });
      assert.equal(failProblems.length, 1);
      assert.match(failProblems[0] ?? "", /GLIBC_2\.43/u);
    });
  });

  it("reads 250 MB sparse ELF64 without loading the file into RAM", async () => {
    await withTempDir(async (dir) => {
      const elfBuf = buildSyntheticElfWithVerneed({ arch: "x64", neededLibs: ["libc.so.6"], versionsByLib: { "libc.so.6": ["GLIBC_2.28"] } });
      const bigPath = join(dir, "huge-electron-elf");
      const handle = await open(bigPath, "w");
      try {
        await handle.write(elfBuf, 0, elfBuf.length, 0);
        await handle.truncate(250 * 1024 * 1024);
      } finally {
        await handle.close();
      }
      const t0 = performance.now();
      const res = await checkElfAbiFloor(bigPath, "x64");
      assert.equal(res.ok, true);
      assert.ok(performance.now() - t0 < 1000, "sparse 250MB ELF header/section read should finish quickly");
    });
  });

  it("handles sectionless ELF64 (e_shoff=0) via PT_DYNAMIC fallback and rejects non-ELF/ELF32/BE/symlinks", async () => {
    await withTempDir(async (dir) => {
      // Build a sectionless ELF64 with PT_LOAD + PT_DYNAMIC pointing at DT_STRTAB + DT_VERNEED (GLIBC_2.39).
      const strtab = Buffer.from("\0libc.so.6\0GLIBC_2.39\0", "utf8");
      const vnBuf = Buffer.alloc(32);
      vnBuf.writeUInt16LE(1, 0);
      vnBuf.writeUInt16LE(1, 2);
      vnBuf.writeUInt32LE(1, 4);
      vnBuf.writeUInt32LE(16, 8);
      vnBuf.writeUInt16LE(2, 22);
      vnBuf.writeUInt32LE(11, 24);
      const dynBuf = Buffer.alloc(6 * 16);
      const dynEntries: Array<readonly [bigint, bigint]> = [
        [1n, 1n],
        [5n, 0x200n],
        [10n, BigInt(strtab.length)],
        [0x6ffffffen, 0x240n],
        [0x6fffffffn, 1n],
        [0n, 0n],
      ];
      dynEntries.forEach(([tag, val], idx) => {
        dynBuf.writeBigInt64LE(tag, idx * 16);
        dynBuf.writeBigUInt64LE(val, idx * 16 + 8);
      });
      const buf = Buffer.alloc(0x300);
      buf.write("\x7fELF", 0, "ascii");
      buf.writeUInt8(2, 4);
      buf.writeUInt8(1, 5);
      buf.writeUInt8(1, 6);
      buf.writeUInt16LE(3, 16);
      buf.writeUInt16LE(0x3e, 18);
      buf.writeUInt32LE(1, 20);
      buf.writeBigUInt64LE(64n, 32); // e_phoff
      buf.writeUInt16LE(64, 52);
      buf.writeUInt16LE(56, 54);
      buf.writeUInt16LE(2, 56); // e_phnum = 2 (PT_LOAD + PT_DYNAMIC)
      // PHDR 0: PT_LOAD covering [0, 0x300) at vaddr 0
      buf.writeUInt32LE(1, 64);
      buf.writeBigUInt64LE(0n, 64 + 8);
      buf.writeBigUInt64LE(0n, 64 + 16);
      buf.writeBigUInt64LE(0x300n, 64 + 32);
      // PHDR 1: PT_DYNAMIC at 0x100
      buf.writeUInt32LE(2, 120);
      buf.writeBigUInt64LE(0x100n, 120 + 8);
      buf.writeBigUInt64LE(0x100n, 120 + 16);
      buf.writeBigUInt64LE(BigInt(dynBuf.length), 120 + 32);
      dynBuf.copy(buf, 0x100);
      strtab.copy(buf, 0x200);
      vnBuf.copy(buf, 0x240);

      const p = join(dir, "stripped-sections-elf");
      await writeFile(p, buf);
      const res = await checkElfAbiFloor(p, "x64");
      assert.equal(res.ok, false);
      if (!res.ok) assert.match(res.error, /GLIBC_2\.39/u);

      const elf32 = Buffer.alloc(64);
      elf32.write("\x7fELF", 0, "ascii");
      elf32.writeUInt8(1, 4);
      await writeFile(join(dir, "elf32"), elf32);
      assert.equal((await inspectElfAbi(join(dir, "elf32"))).ok, false);

      await symlink(p, join(dir, "elf-symlink"));
      assert.equal((await inspectElfAbi(join(dir, "elf-symlink"))).ok, false);
    });
  });
});

describe("macOS Mach-O ABI floor and dylib path audit", () => {
  it("passes GREEN on minos 11.0/13.5 thin & fat binaries and ignores Java .class files", async () => {
    await withTempDir(async (dir) => {
      const appDir = join(dir, "App.app", "Contents");
      await mkdir(join(appDir, "MacOS"), { recursive: true });
      await mkdir(join(appDir, "Resources"), { recursive: true });

      await writeFile(
        join(appDir, "MacOS", "App"),
        buildSyntheticMachOWithBuildVersion({
          arch: "arm64",
          minos: "13.5",
          dylibs: ["/usr/lib/libSystem.B.dylib", "@rpath/Electron Framework"],
        }),
      );
      await writeFile(
        join(appDir, "MacOS", "cua-driver"),
        buildSyntheticMachOWithBuildVersion({
          arch: "universal",
          minos: "11.0",
          dylibs: ["/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation", "@loader_path/libhelper.dylib", "@executable_path/../Frameworks/Squirrel"],
          rpaths: ["/Applications/Xcode_26.6.app/Contents/Developer/Toolchains/usr/lib/swift"],
        }),
      );
      // Fake Java .class file (0xcafebabe, minor=0, major=61) must not trigger Mach-O parser failure.
      const javaClass = Buffer.alloc(64);
      javaClass.writeUInt32BE(0xcafebabe, 0);
      javaClass.writeUInt16BE(0, 4);
      javaClass.writeUInt16BE(61, 6);
      javaClass.writeUInt16BE(12, 8);
      javaClass.writeUInt8(10, 10);
      await writeFile(join(appDir, "Resources", "Main.class"), javaClass);

      const problems: string[] = [];
      const checks: string[] = [];
      const entries = await auditMacTreeMachOFloors({ rootDir: dir, label: "mac-ok", problems, checks });
      assert.equal(entries.length, 2);
      assert.deepEqual(problems, []);
      assert.equal(checks.length, 2);
    });
  });

  it("fails RED on minos 14.0, minos 27.0, legacy 14.0, disallowed dylib paths, and empty dirs", async () => {
    await withTempDir(async (dir) => {
      const emptyDir = join(dir, "empty");
      await mkdir(emptyDir);
      const emptyProblems: string[] = [];
      await auditMacTreeMachOFloors({ rootDir: emptyDir, label: "mac-empty", problems: emptyProblems, checks: [] });
      assert.match(emptyProblems[0] ?? "", /no Mach-O binaries found/u);

      const cases: Array<{ readonly name: string; readonly buf: Buffer; readonly expected: RegExp }> = [
        { name: "minos-13-6", buf: buildSyntheticMachOWithBuildVersion({ arch: "arm64", minos: "13.6" }), expected: /minos 13\.6 exceeds max 13\.5/u },
        { name: "minos-14", buf: buildSyntheticMachOWithBuildVersion({ arch: "arm64", minos: "14.0" }), expected: /minos 14\.0 exceeds max 13\.5/u },
        { name: "minos-27", buf: buildSyntheticMachOWithBuildVersion({ arch: "universal", minos: "27.0" }), expected: /minos 27\.0 exceeds max 13\.5/u },
        { name: "legacy-14", buf: buildSyntheticMachOWithBuildVersion({ arch: "arm64", minos: "14.0", useLegacyVersionMin: true }), expected: /minos 14\.0 exceeds max 13\.5/u },
        { name: "homebrew-dylib", buf: buildSyntheticMachOWithBuildVersion({ arch: "arm64", minos: "13.0", dylibs: ["/opt/homebrew/opt/openssl/lib/libssl.3.dylib"] }), expected: /disallowed non-system dylib load path/u },
      ];

      for (const tc of cases) {
        const sub = join(dir, tc.name);
        await mkdir(sub);
        await writeFile(join(sub, "bin"), tc.buf);
        const problems: string[] = [];
        await auditMacTreeMachOFloors({ rootDir: sub, label: tc.name, problems, checks: [] });
        assert.equal(problems.length, 1, `expected failure for ${tc.name}`);
        assert.match(problems[0] ?? "", tc.expected);
      }

      const truncPath = join(dir, "trunc-macho");
      const hdr = Buffer.alloc(16);
      hdr.writeUInt32LE(0xfeedfacf, 0);
      await writeFile(truncPath, hdr);
      const res = await inspectMachOAbi(truncPath);
      assert.equal(res.ok, false);
    });
  });

  it("applies perPathMaxMinos only to the named path (e.g. bundled node/bin/node <= 13.5) and keeps others at 13.0", async () => {
    assert.deepEqual(MACOS_SERVER_NODE_MAX_MINOS_VERSION, [13, 5]);
    assert.equal(MACOS_SERVER_NODE_MAX_MINOS_VERSION_STRING, "13.5");
    await withTempDir(async (dir) => {
      await mkdir(join(dir, "node", "bin"), { recursive: true });
      await writeFile(join(dir, "goat2-host"), buildSyntheticMachOWithBuildVersion({ arch: "arm64", minos: "13.0" }));
      await writeFile(join(dir, "node", "bin", "node"), buildSyntheticMachOWithBuildVersion({ arch: "arm64", minos: "13.5" }));
      const passProblems: string[] = [];
      await auditMacTreeMachOFloors({
        rootDir: dir,
        label: "mac-server",
        maxMinos: [13, 0],
        perPathMaxMinos: { "node/bin/node": MACOS_SERVER_NODE_MAX_MINOS_VERSION },
        problems: passProblems,
        checks: [],
      });
      assert.deepEqual(passProblems, []);

      // GOAT binary at 13.5 must still fail (default 13.0)
      await writeFile(join(dir, "goat2-host"), buildSyntheticMachOWithBuildVersion({ arch: "arm64", minos: "13.5" }));
      const hostProblems: string[] = [];
      await auditMacTreeMachOFloors({
        rootDir: dir,
        label: "mac-server",
        maxMinos: [13, 0],
        perPathMaxMinos: { "node/bin/node": MACOS_SERVER_NODE_MAX_MINOS_VERSION },
        problems: hostProblems,
        checks: [],
      });
      assert.equal(hostProblems.length, 1);
      assert.match(hostProblems[0] ?? "", /goat2-host: slice arm64 minos 13\.5 exceeds max 13\.0/u);

      // Bundled node above 13.5 must still fail closed
      await writeFile(join(dir, "goat2-host"), buildSyntheticMachOWithBuildVersion({ arch: "arm64", minos: "13.0" }));
      await writeFile(join(dir, "node", "bin", "node"), buildSyntheticMachOWithBuildVersion({ arch: "arm64", minos: "14.0" }));
      const nodeProblems: string[] = [];
      await auditMacTreeMachOFloors({
        rootDir: dir,
        label: "mac-server",
        maxMinos: [13, 0],
        perPathMaxMinos: { "node/bin/node": MACOS_SERVER_NODE_MAX_MINOS_VERSION },
        problems: nodeProblems,
        checks: [],
      });
      assert.equal(nodeProblems.length, 1);
      assert.match(nodeProblems[0] ?? "", /node\/bin\/node: slice arm64 minos 14\.0 exceeds max 13\.5/u);
    });
  });
});

describe("Windows PE32/PE32+ import table audit", () => {
  it("passes GREEN for OS-only imports and ORT allowing VCRUNTIME140 while rejecting DirectML", async () => {
    await withTempDir(async (dir) => {
      const cleanExe = join(dir, "goat2-host.exe");
      await writeFile(cleanExe, buildSyntheticPeWithImports({ machine: "x64", dlls: ["KERNEL32.dll", "ntdll.dll", "WS2_32.dll"] }));
      const checks: string[] = [];
      const problems: string[] = [];
      const ok = await auditWindowsPeForbiddenImports({
        filePath: cleanExe,
        relLabel: "goat2-host.exe",
        expectedMachine: "x64",
        forbiddenDlls: WINDOWS_RUST_FORBIDDEN_HARD_IMPORTS,
        problems,
        checks,
      });
      assert.equal(ok, true);
      assert.deepEqual(problems, []);
      assert.equal(checks.length, 1);

      const ortDll = join(dir, "onnxruntime.dll");
      await writeFile(ortDll, buildSyntheticPeWithImports({ machine: "arm64", dlls: ["KERNEL32.dll", "VCRUNTIME140.dll", "MSVCP140.dll"] }));
      const ortOk = await auditWindowsPeForbiddenImports({
        filePath: ortDll,
        relLabel: "onnxruntime.dll",
        expectedMachine: "arm64",
        forbiddenDlls: WINDOWS_ORT_FORBIDDEN_HARD_IMPORTS,
        problems: [],
        checks: [],
      });
      assert.equal(ortOk, true);

      const ortBad = join(dir, "onnxruntime-directml.dll");
      await writeFile(ortBad, buildSyntheticPeWithImports({ machine: "x64", dlls: ["KERNEL32.dll", "DirectML.dll"] }));
      const ortProblems: string[] = [];
      assert.equal(
        await auditWindowsPeForbiddenImports({
          filePath: ortBad,
          relLabel: "onnxruntime-directml.dll",
          expectedMachine: "x64",
          forbiddenDlls: WINDOWS_ORT_FORBIDDEN_HARD_IMPORTS,
          problems: ortProblems,
          checks: [],
        }),
        false,
      );
      assert.match(ortProblems[0] ?? "", /DirectML\.dll/u);
    });
  });

  it("fails RED on VCRUNTIME140, MSVCP140, DirectML, d3d12, dxgi, arch mismatch, and truncated PE", async () => {
    await withTempDir(async (dir) => {
      for (const badDll of ["VCRUNTIME140.dll", "MSVCP140.dll", "DirectML.dll", "d3d12.dll", "dxgi.dll"]) {
        const p = join(dir, `bad-${badDll}.exe`);
        await writeFile(p, buildSyntheticPeWithImports({ machine: "x64", dlls: ["KERNEL32.dll", badDll] }));
        const problems: string[] = [];
        const ok = await auditWindowsPeForbiddenImports({
          filePath: p,
          relLabel: badDll,
          expectedMachine: "x64",
          forbiddenDlls: WINDOWS_RUST_FORBIDDEN_HARD_IMPORTS,
          problems,
          checks: [],
        });
        assert.equal(ok, false);
        assert.match(problems[0] ?? "", new RegExp(badDll.replace(".", "\\."), "u"));
      }

      const armExe = join(dir, "arm64.exe");
      await writeFile(armExe, buildSyntheticPeWithImports({ machine: "arm64", dlls: ["KERNEL32.dll"] }));
      const archProblems: string[] = [];
      assert.equal(
        await auditWindowsPeForbiddenImports({
          filePath: armExe,
          relLabel: "arm64.exe",
          expectedMachine: "x64",
          forbiddenDlls: WINDOWS_RUST_FORBIDDEN_HARD_IMPORTS,
          problems: archProblems,
          checks: [],
        }),
        false,
      );
      assert.match(archProblems[0] ?? "", /machine mismatch/u);

      const truncPe = join(dir, "truncated.exe");
      await writeFile(truncPe, Buffer.from("MZ\x00\x00"));
      const truncRes = await inspectPeImports(truncPe);
      assert.equal(truncRes.ok, false);
    });
  });

  it("reads 250 MB sparse PE32+ without loading the file into RAM", async () => {
    await withTempDir(async (dir) => {
      const peBuf = buildSyntheticPeWithImports({ machine: "x64", dlls: ["KERNEL32.dll", "USER32.dll"] });
      const bigPath = join(dir, "huge-electron.exe");
      const handle = await open(bigPath, "w");
      try {
        await handle.write(peBuf, 0, peBuf.length, 0);
        await handle.truncate(250 * 1024 * 1024);
      } finally {
        await handle.close();
      }
      const t0 = performance.now();
      const res = await inspectPeImports(bigPath);
      assert.equal(res.ok, true);
      if (res.ok) assert.deepEqual(res.importedDlls, ["KERNEL32.dll", "USER32.dll"]);
      assert.ok(performance.now() - t0 < 1000, "sparse 250MB PE import read should finish quickly");
    });
  });

  it("handles PE32 (x86), zero-import PEs, and >204 DLL descriptors straddling chunk boundaries", async () => {
    await withTempDir(async (dir) => {
      const zeroImp = join(dir, "resource.dll");
      await writeFile(zeroImp, buildSyntheticPeWithImports({ machine: "x86", dlls: [] }));
      const zeroRes = await inspectPeImports(zeroImp);
      assert.equal(zeroRes.ok, true);
      if (zeroRes.ok) {
        assert.equal(zeroRes.machine, "x86");
        assert.deepEqual(zeroRes.importedDlls, []);
      }

      const manyDlls = Array.from({ length: 220 }, (_, i) => `CUSTOM_${i}.dll`);
      manyDlls.push("VCRUNTIME140.dll");
      const manyPath = join(dir, "many-imports.exe");
      await writeFile(manyPath, buildSyntheticPeWithImports({ machine: "x64", dlls: manyDlls }));
      const problems: string[] = [];
      const ok = await auditWindowsPeForbiddenImports({
        filePath: manyPath,
        relLabel: "many-imports.exe",
        expectedMachine: "x64",
        forbiddenDlls: WINDOWS_RUST_FORBIDDEN_HARD_IMPORTS,
        problems,
        checks: [],
      });
      assert.equal(ok, false);
      assert.match(problems[0] ?? "", /VCRUNTIME140\.dll/u);
    });
  });
});

describe("Optional real published Nightly binary scratch smoke check", () => {
  const scratchRoot = join(homedir(), ".cache", "goat2", "scratch", "glibc_floor");

  it("catches real Nightly regressions and validates NuGet ORT + macOS .app when scratch exists", async (t) => {
    if (!existsSync(scratchRoot)) {
      t.skip("scratch binaries not downloaded locally");
      return;
    }
    const linuxHostX64 = join(scratchRoot, "linux", "extracted", "host-x64", "goat2-host-linux-x64", "goat2-host");
    if (existsSync(linuxHostX64)) {
      const res = await checkElfAbiFloor(linuxHostX64, "x64");
      assert.equal(res.ok, false);
      if (!res.ok) {
        assert.match(res.error, /GLIBC_2\.43/u);
        assert.match(res.error, /GLIBCXX_3\.4\.31/u);
      }
    }
    const ortSoArm64 = join(scratchRoot, "ort_nuget", "runtimes", "linux-arm64", "native", "libonnxruntime.so");
    if (existsSync(ortSoArm64)) {
      const res = await checkElfAbiFloor(ortSoArm64, "arm64");
      assert.equal(res.ok, true);
    }
    const macApp = join(scratchRoot, "macos", "zip_extract", "GOAT 2 (Nightly).app");
    if (existsSync(macApp)) {
      const problems: string[] = [];
      await auditMacTreeMachOFloors({ rootDir: macApp, label: "nightly-mac-app", problems, checks: [] });
      assert.deepEqual(problems, []);
    }
    const winHostX64 = join(scratchRoot, "windows", "nsis-x64-pes", "pe_08_size_214021632.bin");
    if (existsSync(winHostX64)) {
      const problems: string[] = [];
      const ok = await auditWindowsPeForbiddenImports({
        filePath: winHostX64,
        relLabel: "goat2-host.exe",
        expectedMachine: "x64",
        forbiddenDlls: WINDOWS_RUST_FORBIDDEN_HARD_IMPORTS,
        problems,
        checks: [],
      });
      assert.equal(ok, false);
      assert.match(problems[0] ?? "", /VCRUNTIME140\.dll/u);
      assert.match(problems[0] ?? "", /DirectML\.dll/u);
    }
  });
});
