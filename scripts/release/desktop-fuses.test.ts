// Linux and Windows desktop packages carry the macOS Electron fuse policy (docs/backlog/P1.md "Electron security fuses
// are not applied or verified on Linux and Windows bundles"): every managed fuse flipped and read back, and on Windows
// the exe's Integrity/ElectronAsar resource matching the shipped app.asar.
import assert from "node:assert/strict";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { ELECTRON_FUSE_SENTINEL, ELECTRON_FUSE_SPECS, FuseV1Options, readElectronFuseWire } from "../../apps/desktop/scripts/electron-fuses-config.ts";
import { packDirectoryToAsar } from "../../apps/desktop/scripts/pack-app-asar.ts";
import { readWindowsAsarIntegrity } from "../../apps/desktop/scripts/windows-asar-integrity.ts";
import {
  RELEASE_ELECTRON_FUSE_POLICY,
  fuseDesktopExecutable,
  macAsarIntegrityPlistEntry,
  releaseElectronFuseWire,
  STOCK_ELECTRON_FUSE_WIRE,
  stageDesktopAppFixture,
  stageMacAppFuseFixture,
  verifyDesktopFuses,
  verifyMacDesktopFuses,
  withElectronFuseWire,
} from "./desktop-fuses.ts";
import { cliArchiveFileName, desktopPackageFileName, parseXmlPlist, shortShaOf, type CommandRunner, type CrossPlatform, type PlatformVerifyReport } from "./release-types.ts";
import { buildMinimalElfBuffer, buildMinimalMachOBuffer, buildMinimalNsisPeBuffer, buildMinimalPeBuffer } from "./verify-binary-format.ts";
import { verifyPlatformArtifacts } from "./verify-release-artifacts.ts";

const EXE: Record<CrossPlatform, string> = { linux: "goat2-desktop", windows: "GOAT 2.exe" };

/** Sets fuse bytes in place, independent of @electron/fuses: sentinel, version byte, length byte, then one byte per fuse. */
async function setFuses(exe: string, states: ReadonlyArray<readonly [number, boolean]>): Promise<void> {
  const bytes = await readFile(exe);
  const at = bytes.indexOf(Buffer.from(ELECTRON_FUSE_SENTINEL, "ascii"));
  assert.ok(at >= 0, "fixture has a fuse wire");
  for (const [option, enabled] of states) bytes[at + ELECTRON_FUSE_SENTINEL.length + 2 + option] = enabled ? 0x31 : 0x30;
  await writeFile(exe, bytes);
}

async function stageApp(work: string, platform: CrossPlatform, binary?: Buffer): Promise<{ appDir: string; exe: string }> {
  const appDir = join(work, platform);
  const src = join(work, `${platform}-asar-src`);
  await mkdir(join(appDir, "resources"), { recursive: true });
  await mkdir(join(src, "dist"), { recursive: true });
  await writeFile(join(src, "package.json"), JSON.stringify({ name: "goat2-stable", main: "dist/main.js" }));
  await writeFile(join(src, "dist", "main.js"), "console.log('goat2');\n");
  packDirectoryToAsar(src, join(appDir, "resources", "app.asar"));
  const exe = join(appDir, EXE[platform]);
  const bare = platform === "windows" ? buildMinimalPeBuffer("x64") : buildMinimalElfBuffer("x64");
  await writeFile(exe, binary ?? withElectronFuseWire(bare, platform));
  return { appDir, exe };
}

describe("desktop Electron fuses (Linux, Windows)", () => {
  for (const platform of ["linux", "windows"] as const) {
    it(`${platform}: fuses a stock Electron exe to the macOS policy and verifies it`, async () => {
      const work = await mkdtemp(join(tmpdir(), `goat2-fuses-${platform}-`));
      try {
        const { appDir, exe } = await stageApp(work, platform);
        const stock = await verifyDesktopFuses(platform, appDir, exe);
        assert.equal(stock.ok, false, "an unfused Electron exe never passes");
        for (const name of ["EnableCookieEncryption", "EnableNodeOptionsEnvironmentVariable", "EnableNodeCliInspectArguments", "EnableEmbeddedAsarIntegrityValidation", "OnlyLoadAppFromAsar", "GrantFileProtocolExtraPrivileges"]) {
          assert.ok(stock.issues.some((issue) => issue.includes(name)), `stock wire flags ${name}`);
        }

        await fuseDesktopExecutable(platform, appDir, exe);
        const report = await verifyDesktopFuses(platform, appDir, exe);
        assert.deepEqual(report.issues, []);
        const wire = await readElectronFuseWire(exe);
        for (const spec of ELECTRON_FUSE_SPECS) {
          assert.equal(wire[spec.option] === 49, spec.expected(RELEASE_ELECTRON_FUSE_POLICY), spec.name);
        }
        // Fuses the policy does not manage stay as Electron shipped them.
        assert.equal(wire[FuseV1Options.LoadBrowserProcessSpecificV8Snapshot], 48);
        assert.equal(wire[FuseV1Options.WasmTrapHandlers], 49);
      } finally {
        await rm(work, { recursive: true, force: true });
      }
    });

    it(`${platform}: a bundle missing any one fuse fails verification, naming that fuse`, async () => {
      const work = await mkdtemp(join(tmpdir(), `goat2-fuses-missing-${platform}-`));
      try {
        const { appDir, exe } = await stageApp(work, platform);
        await fuseDesktopExecutable(platform, appDir, exe);
        const fused = await readFile(exe);
        for (const spec of ELECTRON_FUSE_SPECS) {
          await writeFile(exe, fused);
          await setFuses(exe, [[spec.option, !spec.expected(RELEASE_ELECTRON_FUSE_POLICY)]]);
          const report = await verifyDesktopFuses(platform, appDir, exe);
          assert.equal(report.ok, false, `${spec.name} flipped back is refused`);
          assert.equal(report.issues.length, 1, report.issues.join("; "));
          assert.match(report.issues[0] ?? "", new RegExp(`^Electron fuse ${spec.name}: `, "u"));
        }
      } finally {
        await rm(work, { recursive: true, force: true });
      }
    });

    it(`${platform}: an exe without a fuse wire is refused when fusing and when verifying`, async () => {
      const work = await mkdtemp(join(tmpdir(), `goat2-fuses-nowire-${platform}-`));
      try {
        const bare = platform === "windows" ? buildMinimalPeBuffer("x64") : buildMinimalElfBuffer("x64");
        const { appDir, exe } = await stageApp(work, platform, bare);
        await assert.rejects(() => fuseDesktopExecutable(platform, appDir, exe), /sentinel/u);
        const report = await verifyDesktopFuses(platform, appDir, exe);
        assert.ok(report.issues.some((issue) => /^Electron fuse no Electron fuse wire/u.test(issue)), report.issues.join("; "));
      } finally {
        await rm(work, { recursive: true, force: true });
      }
    });

    it(`${platform}: an unpacked resources/app or a leftover default_app.asar fails verification`, async () => {
      const work = await mkdtemp(join(tmpdir(), `goat2-fuses-layout-${platform}-`));
      try {
        const { appDir, exe } = await stageApp(work, platform);
        await fuseDesktopExecutable(platform, appDir, exe);
        await writeFile(join(appDir, "resources", "default_app.asar"), "default");
        await mkdir(join(appDir, "resources", "app"));
        const report = await verifyDesktopFuses(platform, appDir, exe);
        assert.ok(report.issues.some((issue) => issue.includes("default_app.asar")), report.issues.join("; "));
        assert.ok(report.issues.some((issue) => issue.includes("resources/app folder")), report.issues.join("; "));
      } finally {
        await rm(work, { recursive: true, force: true });
      }
    });

    it(`${platform}: with RunAsNode off and no Node helper, the app passes without the shipped Node`, async () => {
      const work = await mkdtemp(join(tmpdir(), `goat2-fuses-helpers-${platform}-`));
      try {
        const { appDir, exe } = await stageApp(work, platform);
        await fuseDesktopExecutable(platform, appDir, exe);
        await setFuses(exe, [[FuseV1Options.RunAsNode, false]]);
        const report = await verifyDesktopFuses(platform, appDir, exe);
        assert.ok(!report.issues.some((issue) => /needs the shipped Node|as Node/u.test(issue)), report.issues.join("; "));
      } finally {
        await rm(work, { recursive: true, force: true });
      }
    });
  }

  it("windows: the exe's integrity resource names resources\\app.asar with its header hash, and a stale or missing one is refused", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-fuses-integrity-"));
    try {
      const { appDir, exe } = await stageApp(work, "windows");
      const unfused = await readFile(exe);
      await fuseDesktopExecutable("windows", appDir, exe);
      const integrity = await readWindowsAsarIntegrity(exe);
      assert.equal(integrity.error, undefined);
      assert.equal(integrity.entries?.length, 1);
      assert.equal(integrity.entries?.[0]?.file, "resources\\app.asar");
      assert.equal(integrity.entries?.[0]?.alg, "SHA256");
      assert.match(integrity.entries?.[0]?.value ?? "", /^[0-9a-f]{64}$/u);

      // Fusing twice keeps one entry (replaced, not appended).
      await fuseDesktopExecutable("windows", appDir, exe);
      assert.equal((await readWindowsAsarIntegrity(exe)).entries?.length, 1);

      // app.asar changed after fusing: Electron would exit at launch, so the verifier refuses it.
      const src = join(work, "windows-asar-src");
      await writeFile(join(src, "dist", "main.js"), "console.log('changed');\n");
      packDirectoryToAsar(src, join(appDir, "resources", "app.asar"));
      const stale = await verifyDesktopFuses("windows", appDir, exe);
      assert.equal(stale.issues.length, 1, stale.issues.join("; "));
      assert.match(stale.issues[0] ?? "", /^ASAR integrity: exe has [0-9a-f]{64} for resources\\app\.asar, app\.asar header is [0-9a-f]{64}$/u);

      // Fuses flipped without the integrity resource (what @electron/fuses alone would ship): refused.
      await writeFile(exe, unfused);
      await setFuses(exe, ELECTRON_FUSE_SPECS.map((s) => [s.option, s.expected(RELEASE_ELECTRON_FUSE_POLICY)] as const));
      const missing = await verifyDesktopFuses("windows", appDir, exe);
      assert.deepEqual(missing.issues, ["ASAR integrity: no Integrity/ElectronAsar resource"]);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});
describe("verify-release-artifacts platform: Electron fuses of the shipped desktop exe", () => {
  const VERSION = "0.2.0";
  const SHA = "0123456789abcdef0123456789abcdef01234567";
  // Only the desktop tree matters here: every other piece is absent, so the report always fails; the assertions read
  // which fuse problems and checks it carries.
  async function report(platform: CrossPlatform, fused: boolean): Promise<PlatformVerifyReport> {
    const work = await mkdtemp(join(tmpdir(), `goat2-verify-fuses-${platform}-`));
    try {
      const dir = join(work, "artifacts");
      await mkdir(dir, { recursive: true });
      const desktopName = desktopPackageFileName("stable", VERSION, shortShaOf(SHA), platform, "x64");
      const stem = desktopName.replace(/\.tar\.gz$/u, "");
      await writeFile(join(dir, desktopName), platform === "windows" ? buildMinimalNsisPeBuffer("x86") : Buffer.from("tar"));
      await writeFile(join(dir, cliArchiveFileName(platform, "x64")), Buffer.from("cli"));
      const stagedAppDir = join(work, "installed");
      if (platform === "windows") await stageDesktopAppFixture(stagedAppDir, "windows", "GOAT 2.exe", buildMinimalPeBuffer("x64"), fused);
      const runner: CommandRunner = async (program, args) => {
        if (program === "tar" && args[0] === "-tzf" && args[1]?.endsWith(desktopName)) return { exitCode: 0, stdout: `${stem}/\n${stem}/goat2-desktop\n`, stderr: "" };
        if (program === "tar" && args[0] === "-xzf" && args[1]?.endsWith(desktopName)) {
          await stageDesktopAppFixture(join(args[3] ?? "", stem), "linux", "goat2-desktop", buildMinimalElfBuffer("x64"), fused);
        }
        return { exitCode: 0, stdout: "", stderr: "" };
      };
      const reportPath = join(work, "report.json");
      await assert.rejects(() => verifyPlatformArtifacts(
        { platform, arch: "x64", dir, version: VERSION, channel: "stable", sha: SHA, reportPath, ...(platform === "windows" ? { stagedAppDir } : {}) },
        runner,
      ));
      return JSON.parse(await readFile(reportPath, "utf8")) as PlatformVerifyReport;
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  }

  it("linux: the extracted tarball's exe is checked; an unfused one is refused", async () => {
    const ok = await report("linux", true);
    assert.deepEqual(ok.problems.filter((p) => /Electron fuse|app\.asar/u.test(p)), []);
    assert.ok(ok.checks.some((c) => /linux-x64\.tar\.gz: Electron fuses 7\/7 \(1 wire\): RunAsNode=DISABLE, EnableCookieEncryption=ENABLE/u.test(c)), ok.checks.join("\n"));
    assert.ok(ok.checks.some((c) => /linux-x64\.tar\.gz: Electron fuses: exception: Linux: EnableEmbeddedAsarIntegrityValidation reads ENABLE/u.test(c)), ok.checks.join("\n"));
    const bad = await report("linux", false);
    assert.match(bad.problems.join("\n"), /linux-x64\.tar\.gz: Electron fuse OnlyLoadAppFromAsar: actual DISABLE, expected ENABLE/u);
  });

  it("windows: the installed exe is checked for fuses and the integrity resource; an unfused one is refused", async () => {
    const ok = await report("windows", true);
    assert.deepEqual(ok.problems.filter((p) => /Electron fuse|ASAR integrity/u.test(p)), []);
    assert.ok(ok.checks.some((c) => /installed GOAT 2\.exe: ASAR integrity: resources\\app\.asar SHA256=[0-9a-f]{64}$/u.test(c)), ok.checks.join("\n"));
    const bad = (await report("windows", false)).problems.join("\n");
    assert.match(bad, /installed GOAT 2\.exe: Electron fuse EnableEmbeddedAsarIntegrityValidation: actual DISABLE, expected ENABLE/u);
    assert.match(bad, /installed GOAT 2\.exe: ASAR integrity: no Integrity\/ElectronAsar resource/u);
  });
});

describe("macOS .app Electron fuses and ASAR integrity (release verification)", () => {
  const plistOf = (hash: string): Record<string, unknown> =>
    parseXmlPlist(`<plist version="1.0"><dict>${macAsarIntegrityPlistEntry(hash)}</dict></plist>`) as Record<string, unknown>;
  const stage = async (work: string, wire?: string): Promise<{ app: string; hash: string }> => {
    const app = join(work, "GOAT 2.app");
    const hash = stageMacAppFuseFixture(app, buildMinimalMachOBuffer("arm64"), wire);
    return { app, hash };
  };

  it("passes a release-fused .app whose Info.plist names its app.asar header hash", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-mac-fuses-ok-"));
    try {
      const { app, hash } = await stage(work);
      const report = await verifyMacDesktopFuses(app, plistOf(hash));
      assert.deepEqual(report.issues, []);
      assert.ok(report.checks.some((c) => c.startsWith("Electron fuses 7/7 (1 wire): RunAsNode=DISABLE, EnableCookieEncryption=ENABLE")), report.checks.join("\n"));
      assert.ok(report.checks.includes(`ASAR integrity: Resources/app.asar SHA256=${hash}`));
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("reads every slice of a universal framework: a second wire with RunAsNode on is refused", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-mac-fuses-universal-"));
    try {
      const { app, hash } = await stage(work);
      const framework = join(app, "Contents", "Frameworks", "Electron Framework.framework", "Electron Framework");
      const release = releaseElectronFuseWire();
      const runAsNodeOn = `1${release.slice(1)}`;
      // The x64 slice keeps the release wire; the arm64 slice was left with RunAsNode on.
      await writeFile(framework, Buffer.concat([await readFile(framework), withElectronFuseWire(buildMinimalMachOBuffer("arm64"), "linux", runAsNodeOn)]));
      const report = await verifyMacDesktopFuses(app, plistOf(hash));
      assert.equal(report.ok, false);
      assert.deepEqual(report.issues, ["Electron fuse RunAsNode: actual DISABLE / ENABLE, expected DISABLE"]);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("post-sign: with signing required the framework must pass codesign --verify under the team", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-mac-fuses-signed-"));
    try {
      const { app, hash } = await stage(work);
      assert.deepEqual((await verifyMacDesktopFuses(app, plistOf(hash))).issues, [], "unsigned is fine when signing is not required");
      const codesign = (verifyExit: number): CommandRunner => async (_program, args) =>
        args[0] === "--verify"
          ? { exitCode: verifyExit, stdout: "", stderr: verifyExit === 0 ? "" : "code object is not signed at all" }
          : { exitCode: 0, stdout: "", stderr: "TeamIdentifier=TEAM123456\n" };
      const signed = await verifyMacDesktopFuses(app, plistOf(hash), { requireSigned: true, team: "TEAM123456", runner: codesign(0) });
      assert.deepEqual(signed.issues, []);
      assert.ok(signed.checks.includes("Electron fuses read from validly signed bytes (mach-o)"), signed.checks.join("\n"));
      const report = await verifyMacDesktopFuses(app, plistOf(hash), { requireSigned: true, team: "TEAM123456", runner: codesign(1) });
      assert.equal(report.issues.length, 1, report.issues.join("; "));
      assert.match(report.issues[0] ?? "", /^Electron fuse post-sign audit: codesign --verify --strict .*Electron Framework\.framework failed: code object is not signed at all$/u);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("refuses an unfused framework, a swapped app.asar, a missing integrity entry, default_app.asar and Resources/app", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-mac-fuses-bad-"));
    try {
      const stock = await stage(join(work, "stock"), STOCK_ELECTRON_FUSE_WIRE);
      const unfused = await verifyMacDesktopFuses(stock.app, plistOf(stock.hash));
      for (const name of ["EnableCookieEncryption", "EnableNodeOptionsEnvironmentVariable", "EnableNodeCliInspectArguments", "EnableEmbeddedAsarIntegrityValidation", "OnlyLoadAppFromAsar", "GrantFileProtocolExtraPrivileges"]) {
        assert.ok(unfused.issues.some((issue) => issue.startsWith(`Electron fuse ${name}: actual`)), `stock wire flags ${name}`);
      }

      const inspect = await stage(join(work, "inspect"));
      await setFuses(join(inspect.app, "Contents", "Frameworks", "Electron Framework.framework", "Electron Framework"), [[FuseV1Options.EnableNodeCliInspectArguments, true]]);
      assert.deepEqual((await verifyMacDesktopFuses(inspect.app, plistOf(inspect.hash))).issues, [
        "Electron fuse EnableNodeCliInspectArguments: actual ENABLE, expected DISABLE",
      ]);

      const swapped = await stage(join(work, "swapped"));
      const src = join(work, "swap-src");
      await mkdir(src, { recursive: true });
      await writeFile(join(src, "package.json"), JSON.stringify({ name: "goat2-stable", main: "dist/other.js" }));
      packDirectoryToAsar(src, join(swapped.app, "Contents", "Resources", "app.asar"));
      const swappedReport = await verifyMacDesktopFuses(swapped.app, plistOf(swapped.hash));
      assert.equal(swappedReport.ok, false);
      assert.match(swappedReport.issues.join("\n"), /ASAR integrity: ElectronAsarIntegrity hash mismatch: Info\.plist has [0-9a-f]{64}, app\.asar header is [0-9a-f]{64}/u);

      const missing = await stage(join(work, "missing"));
      assert.deepEqual((await verifyMacDesktopFuses(missing.app, {})).issues, ["ASAR integrity: Info.plist missing ElectronAsarIntegrity dictionary"]);
      assert.deepEqual((await verifyMacDesktopFuses(missing.app, null)).issues, ["ASAR integrity: Info.plist unreadable"]);

      const extras = await stage(join(work, "extras"));
      await writeFile(join(extras.app, "Contents", "Resources", "default_app.asar"), "stock");
      await mkdir(join(extras.app, "Contents", "Resources", "app"), { recursive: true });
      const extrasIssues = (await verifyMacDesktopFuses(extras.app, plistOf(extras.hash))).issues.join("\n");
      assert.match(extrasIssues, /default_app\.asar still ships/u);
      assert.match(extrasIssues, /unpacked Resources\/app directory still exists/u);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});
