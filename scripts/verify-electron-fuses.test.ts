import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync, chmodSync, copyFileSync, mkdtempSync, mkdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { afterEach, describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import {
  buildElectronFuseConfig,
  ELECTRON_FUSE_SENTINEL,
  FuseState,
  FuseV1Options,
  parseElectronFuseEnv,
} from "../apps/desktop/scripts/electron-fuses-config.ts";
import {
  ASAR_INTEGRITY_BLOCK_SIZE,
  computeFileIntegrity,
  packDirectoryToAsar,
  readAsarHeader,
} from "../apps/desktop/scripts/pack-app-asar.ts";
import { applyElectronFuses } from "../apps/desktop/scripts/set-electron-fuses.ts";
import {
  classifyMacEntitlementRole,
  GOAT_DEVELOPER_ID_TEAM,
  MAC_ENTITLEMENT_FILENAMES,
  resolveMacSignIdentity,
  resolveMacSigningOptions,
  selectMacEntitlementsPath,
} from "../apps/desktop/scripts/sign-macos-ad-hoc.ts";
import {
  BUNDLED_NODE_HELPERS,
  CAMERA_ENTITLEMENT_KEY,
  DISABLE_LIBRARY_VALIDATION_KEY,
  formatVerificationReport,
  parsePlistBooleanKeys,
  REQUIRED_MAC_ENTITLEMENT_PLISTS,
  verifyAsarBundleIntegrity,
  verifyElectronFusesAndEntitlements,
  verifyFuseWireStates,
  verifyHelperRuntimes,
  verifyMacEntitlementPlists,
  verifySignedAppEntitlements,
} from "./verify-electron-fuses.ts";

const REPO_ROOT = resolve(fileURLToPath(new URL(".", import.meta.url)), "..");
const REAL_RESOURCES_DIR = join(REPO_ROOT, "apps", "desktop", "resources");

const tempDirs: string[] = [];

const APPLE_EVENTS = "com.apple.security.automation.apple-events";

function makeTempDir(prefix: string): string {
  const dir = mkdtempSync(join(tmpdir(), prefix));
  tempDirs.push(dir);
  return dir;
}

/** Builds a synthetic Electron binary containing the V1 fuse sentinel and 9-byte fuse wire. */
function writeSyntheticFuseBinary(filePath: string, initialWire: readonly number[]): void {
  const sentinelBuf = Buffer.from(ELECTRON_FUSE_SENTINEL, "utf8");
  const header = Buffer.from([1, initialWire.length, ...initialWire]);
  const padding = Buffer.alloc(64, 0xaa);
  writeFileSync(filePath, Buffer.concat([padding, sentinelBuf, header, padding]));
}

function defaultElectron45Wire(): number[] {
  return [
    FuseState.ENABLE, // 0 RunAsNode
    FuseState.DISABLE, // 1 EnableCookieEncryption
    FuseState.ENABLE, // 2 EnableNodeOptionsEnvironmentVariable
    FuseState.ENABLE, // 3 EnableNodeCliInspectArguments
    FuseState.DISABLE, // 4 EnableEmbeddedAsarIntegrityValidation
    FuseState.DISABLE, // 5 OnlyLoadAppFromAsar
    FuseState.DISABLE, // 6 LoadBrowserProcessSpecificV8Snapshot
    FuseState.ENABLE, // 7 GrantFileProtocolExtraPrivileges
    FuseState.ENABLE, // 8 WasmTrapHandlers
  ];
}

function lockedWire(overrides: Partial<Record<number, number>> = {}): Record<number, number> {
  return {
    [FuseV1Options.RunAsNode]: FuseState.DISABLE,
    [FuseV1Options.EnableCookieEncryption]: FuseState.ENABLE,
    [FuseV1Options.EnableNodeOptionsEnvironmentVariable]: FuseState.DISABLE,
    [FuseV1Options.EnableNodeCliInspectArguments]: FuseState.DISABLE,
    [FuseV1Options.EnableEmbeddedAsarIntegrityValidation]: FuseState.ENABLE,
    [FuseV1Options.OnlyLoadAppFromAsar]: FuseState.ENABLE,
    [FuseV1Options.LoadBrowserProcessSpecificV8Snapshot]: FuseState.DISABLE,
    [FuseV1Options.GrantFileProtocolExtraPrivileges]: FuseState.DISABLE,
    [FuseV1Options.WasmTrapHandlers]: FuseState.ENABLE,
    ...overrides,
  };
}

function copyRealPlists(destDir: string): void {
  mkdirSync(destDir, { recursive: true });
  for (const spec of REQUIRED_MAC_ENTITLEMENT_PLISTS) {
    copyFileSync(join(REAL_RESOURCES_DIR, spec.filename), join(destDir, spec.filename));
  }
}

function writeMinimalInfoPlist(infoPlistPath: string, hash: string, algorithm = "SHA256"): void {
  const xml = `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
  <dict>
    <key>CFBundleIdentifier</key>
    <string>si.goat.goat2.dev</string>
    <key>ElectronAsarIntegrity</key>
    <dict>
      <key>Resources/app.asar</key>
      <dict>
        <key>algorithm</key>
        <string>${algorithm}</string>
        <key>hash</key>
        <string>${hash}</string>
      </dict>
    </dict>
  </dict>
</plist>
`;
  writeFileSync(infoPlistPath, xml, "utf8");
}

afterEach(() => {
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop();
    if (dir !== undefined) rmSync(dir, { recursive: true, force: true });
  }
});

describe("5-plist minimal macOS entitlements", () => {
  it("passes on the repository's 5 plists with 0% disable-library-validation", () => {
    const result = verifyMacEntitlementPlists(REAL_RESOURCES_DIR, [
      join(REPO_ROOT, "apps", "desktop", "native", "computer-use-helper", "entitlements.plist"),
    ]);
    assert.equal(result.ok, true, result.issues.join("\n"));
    assert.equal(result.requiredPlistCount, 5);
    assert.equal(result.disableLibraryValidationCount, 0);
    assert.equal(result.disableLibraryValidationPercent, 0);

    const byRole = new Map(result.plists.map((p) => [p.role, p]));
    assert.deepEqual(byRole.get("main")?.trueKeys, [
      "com.apple.security.cs.allow-jit",
      "com.apple.security.device.audio-input",
      CAMERA_ENTITLEMENT_KEY,
      APPLE_EVENTS,
    ]);
    assert.deepEqual(byRole.get("helper")?.trueKeys, [
      "com.apple.security.cs.allow-jit",
      "com.apple.security.device.audio-input",
    ]);
    assert.deepEqual(byRole.get("gpu")?.trueKeys, ["com.apple.security.cs.allow-jit"]);
    assert.deepEqual(byRole.get("renderer")?.trueKeys, ["com.apple.security.cs.allow-jit"]);
    assert.deepEqual(byRole.get("plugin")?.trueKeys, []);
  });

  for (const spec of REQUIRED_MAC_ENTITLEMENT_PLISTS) {
    it(`fails when ${spec.filename} re-introduces ${DISABLE_LIBRARY_VALIDATION_KEY}`, () => {
      const dir = makeTempDir("goat2-ent-dlv-");
      copyRealPlists(dir);
      writeFileSync(
        join(dir, spec.filename),
        `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>${DISABLE_LIBRARY_VALIDATION_KEY}</key><true/>
</dict></plist>`,
      );
      const result = verifyMacEntitlementPlists(dir);
      assert.equal(result.ok, false);
      assert.equal(result.disableLibraryValidationCount, 1);
      assert.equal(result.disableLibraryValidationPercent, 20);
      assert.ok(result.issues.some((i) => i.includes(spec.filename) && i.includes(DISABLE_LIBRARY_VALIDATION_KEY)));
    });
  }

  for (const spec of REQUIRED_MAC_ENTITLEMENT_PLISTS.filter((entry) => entry.role !== "main")) {
    for (const key of [CAMERA_ENTITLEMENT_KEY, APPLE_EVENTS]) {
      for (const value of ["true", "false"]) {
        it(`refuses ${key} in ${spec.filename}, even set to ${value}`, () => {
          const dir = makeTempDir("goat2-ent-main-only-");
          copyRealPlists(dir);
          const path = join(dir, spec.filename);
          writeFileSync(path, `<plist version="1.0"><dict><key>${key}</key><${value}/></dict></plist>`);
          assert.deepEqual(verifyMacEntitlementPlists(dir).issues, [`${spec.filename}: only the main app may claim ${key}`]);
        });
      }
    }
  }

  it("lets the computer use helper's own plist claim Apple Events, and no other extra plist", () => {
    const helperPlist = join(REPO_ROOT, "apps", "desktop", "native", "computer-use-helper", "entitlements.plist");
    assert.deepEqual(verifyMacEntitlementPlists(REAL_RESOURCES_DIR, [helperPlist]).issues, []);
    const copy = join(makeTempDir("goat2-ent-extra-"), "entitlements.plist");
    copyFileSync(helperPlist, copy);
    assert.deepEqual(verifyMacEntitlementPlists(REAL_RESOURCES_DIR, [copy]).issues, [`${copy}: only the main app may claim ${APPLE_EVENTS}`]);
  });

  it("rejects a plist that hides a key behind a nested dictionary", () => {
    const nested = `<plist version="1.0"><dict><key>a</key><dict><key>b</key><true/></dict><key>${APPLE_EVENTS}</key><true/></dict></plist>`;
    assert.equal(parsePlistBooleanKeys(nested).valid, false);
  });

  it("refuses Apple Events in every signature but the main executable's and the computer use helper's", () => {
    const app = join(makeTempDir("goat2-ent-ae-"), "GOAT 2.app");
    const helperNames = ["GOAT 2 Computer Use", "GOAT 2 Computer Use (Nightly)", "GOAT 2 Computer Use (Dev)"];
    const allowed = helperNames.map((name) => `Contents/Helpers/${name}.app/Contents/MacOS/${name}`);
    const refused = [
      "Contents/MacOS/second-tool",
      "Contents/Frameworks/GOAT 2 Helper.app/Contents/MacOS/GOAT 2 Helper",
      "Contents/Frameworks/GOAT 2 Helper (GPU).app/Contents/MacOS/GOAT 2 Helper (GPU)",
      "Contents/Frameworks/GOAT 2 Helper (Renderer).app/Contents/MacOS/GOAT 2 Helper (Renderer)",
      "Contents/Frameworks/GOAT 2 Helper (Plugin).app/Contents/MacOS/GOAT 2 Helper (Plugin)",
      "Contents/Frameworks/GOAT 2 Host.app/Contents/MacOS/GOAT 2 Host",
      "Contents/Resources/bin/goat2-host",
      "Contents/Helpers/Other.app/Contents/MacOS/Other",
      "Contents/Helpers/GOAT 2 Computer Use.app/Contents/MacOS/second-tool",
      "Contents/Helpers/GOAT 2 Computer Use.app/Contents/Resources/cua-driver/cua-driver",
      "Contents/Resources/Contents/Helpers/GOAT 2 Computer Use.app/Contents/MacOS/GOAT 2 Computer Use",
    ];
    for (const file of ["Contents/MacOS/GOAT 2", ...allowed, ...refused]) {
      mkdirSync(dirname(join(app, file)), { recursive: true });
      writeFileSync(join(app, file), Buffer.from([0xcf, 0xfa, 0xed, 0xfe, 0, 0, 0, 0]));
    }
    const issuesWhenClaimedBy = (file: string, key: string) =>
      verifySignedAppEntitlements(app, {
        mainExecutable: () => "GOAT 2",
        entitlements: (target) =>
          target === app || target === join(app, file) ? `<plist version="1.0"><dict><key>${key}</key><true/></dict></plist>` : "",
      }).issues;
    for (const file of allowed) {
      assert.deepEqual(issuesWhenClaimedBy(file, APPLE_EVENTS), [], file);
      assert.deepEqual(issuesWhenClaimedBy(file, CAMERA_ENTITLEMENT_KEY), [`${file}: only the main app may claim ${CAMERA_ENTITLEMENT_KEY}`]);
    }
    for (const file of refused) {
      assert.deepEqual(issuesWhenClaimedBy(file, APPLE_EVENTS), [`${file}: only the main app may claim ${APPLE_EVENTS}`]);
    }
  });

  it("refuses the camera key in the computer use helper's plist", () => {
    const path = join(makeTempDir("goat2-ent-camera-extra-"), "entitlements.plist");
    writeFileSync(path, `<plist version="1.0"><dict><key>${CAMERA_ENTITLEMENT_KEY}</key><true/></dict></plist>`);
    assert.equal(verifyMacEntitlementPlists(REAL_RESOURCES_DIR, [path]).issues.length, 1);
  });

  it("refuses the camera in the signature of every file but the main executable", () => {
    const app = join(makeTempDir("goat2-ent-signed-"), "GOAT.app");
    const main = "Contents/MacOS/GOAT";
    const nested = [
      "Contents/MacOS/second-tool",
      "Contents/Frameworks/GOAT Helper.app/Contents/MacOS/GOAT Helper",
      "Contents/Frameworks/GOAT Helper (GPU).app/Contents/MacOS/GOAT Helper (GPU)",
      "Contents/Frameworks/GOAT Helper (Renderer).app/Contents/MacOS/GOAT Helper (Renderer)",
      "Contents/Frameworks/GOAT Helper (Plugin).app/Contents/MacOS/GOAT Helper (Plugin)",
      "Contents/Frameworks/GOAT Host.app/Contents/MacOS/GOAT Host",
      "Contents/Helpers/GOAT Computer Use.app/Contents/MacOS/GOAT Computer Use",
      "Contents/Resources/bin/goat2-host",
      "Contents/Resources/node/bin/node",
    ];
    for (const file of [main, ...nested, "Contents/Resources/readme.txt"]) {
      mkdirSync(dirname(join(app, file)), { recursive: true });
      writeFileSync(join(app, file), file.endsWith(".txt") ? "text" : Buffer.from([0xcf, 0xfa, 0xed, 0xfe, 0, 0, 0, 0]));
    }
    symlinkSync("goat2-host", join(app, "Contents/Resources/bin/host-link"));
    const plistOf = (...keys: readonly string[]) =>
      `<plist version="1.0"><dict>${keys.map((key) => `<key>${key}</key><true/>`).join("")}</dict></plist>`;
    const audit = (camera: string | undefined) =>
      verifySignedAppEntitlements(app, {
        mainExecutable: () => "GOAT",
        entitlements: (target) => {
          if (target === app) return plistOf(CAMERA_ENTITLEMENT_KEY);
          const jit = target.endsWith("/bin/node") ? ["com.apple.security.cs.allow-jit"] : [];
          return plistOf(...jit, ...(camera !== undefined && target === join(app, camera) ? [CAMERA_ENTITLEMENT_KEY] : []));
        },
      });
    const clean = audit(undefined);
    assert.deepEqual(clean.issues, []);
    assert.deepEqual(clean.entries.map((entry) => entry.target).sort(), [app, ...nested.map((file) => join(app, file))].sort());
    for (const file of nested) {
      const result = audit(file);
      assert.equal(result.ok, false, file);
      assert.ok(result.issues.includes(`${file}: only the main app may claim ${CAMERA_ENTITLEMENT_KEY}`), file);
    }
  });

  it("reads real signatures", { skip: process.platform !== "darwin" }, () => {
    const app = join(makeTempDir("goat2-ent-codesign-"), "GOAT.app");
    const bin = join(app, "Contents", "Resources", "bin");
    mkdirSync(join(app, "Contents", "MacOS"), { recursive: true });
    mkdirSync(bin, { recursive: true });
    writeFileSync(
      join(app, "Contents", "Info.plist"),
      '<plist version="1.0"><dict><key>CFBundleExecutable</key><string>GOAT</string><key>CFBundleIdentifier</key><string>si.goat.test</string></dict></plist>',
    );
    copyFileSync("/usr/bin/true", join(app, "Contents", "MacOS", "GOAT"));
    copyFileSync("/usr/bin/true", join(bin, "goat2-host"));
    const sign = (target: string, ...extra: readonly string[]) =>
      execFileSync("/usr/bin/codesign", ["--force", "--sign", "-", ...extra, target], { stdio: "pipe" });
    const camera = ["--entitlements", join(REAL_RESOURCES_DIR, MAC_ENTITLEMENT_FILENAMES.main)];
    sign(join(bin, "goat2-host"));
    sign(app, ...camera);
    assert.deepEqual(verifySignedAppEntitlements(app).issues, []);
    sign(join(bin, "goat2-host"), ...camera);
    sign(app, ...camera);
    assert.deepEqual(verifySignedAppEntitlements(app).issues, [
      `Contents/Resources/bin/goat2-host: only the main app may claim ${CAMERA_ENTITLEMENT_KEY}`,
      `Contents/Resources/bin/goat2-host: only the main app may claim ${APPLE_EVENTS}`,
    ]);
  });

  it("fails when a forbidden entitlement like allow-unsigned-executable-memory is added", () => {
    const dir = makeTempDir("goat2-ent-forbid-");
    copyRealPlists(dir);
    writeFileSync(
      join(dir, MAC_ENTITLEMENT_FILENAMES.main),
      `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>com.apple.security.cs.allow-jit</key><true/>
  <key>com.apple.security.cs.allow-unsigned-executable-memory</key><true/>
</dict></plist>`,
    );
    const result = verifyMacEntitlementPlists(dir);
    assert.equal(result.ok, false);
    assert.ok(result.issues.some((i) => i.includes("allow-unsigned-executable-memory")));
  });

  it("fails when any of the 5 required plists is missing", () => {
    const dir = makeTempDir("goat2-ent-missing-");
    copyRealPlists(dir);
    rmSync(join(dir, MAC_ENTITLEMENT_FILENAMES.plugin));
    const result = verifyMacEntitlementPlists(dir);
    assert.equal(result.ok, false);
    assert.ok(result.issues.some((i) => i.includes(MAC_ENTITLEMENT_FILENAMES.plugin)));
  });

  it("rejects malformed XML plists and parses empty dicts cleanly", () => {
    assert.equal(parsePlistBooleanKeys("<not-a-plist/>").valid, false);
    const empty = parsePlistBooleanKeys('<plist version="1.0"><dict/></plist>');
    assert.equal(empty.valid, true);
    assert.deepEqual(empty.trueKeys, []);
  });

  it("routes each macOS helper bundle to its minimal entitlement plist and strips entitlements from leaf utilities", () => {
    const app = "/Applications/GOAT 2 (Dev).app";
    assert.equal(classifyMacEntitlementRole(app), "main");
    assert.equal(classifyMacEntitlementRole(`${app}/Contents/MacOS/GOAT 2 (Dev)`), "main");
    assert.equal(classifyMacEntitlementRole(`${app}/Contents/Frameworks/GOAT 2 (Dev) Helper.app`), "helper");
    assert.equal(
      classifyMacEntitlementRole(`${app}/Contents/Frameworks/GOAT 2 (Dev) Helper.app/Contents/MacOS/GOAT 2 (Dev) Helper`),
      "helper",
    );
    assert.equal(classifyMacEntitlementRole(`${app}/Contents/Frameworks/GOAT 2 (Dev) Helper (GPU).app`), "gpu");
    assert.equal(
      classifyMacEntitlementRole(`${app}/Contents/Frameworks/GOAT 2 (Dev) Helper (GPU).app/Contents/MacOS/GOAT 2 (Dev) Helper (GPU)`),
      "gpu",
    );
    assert.equal(
      classifyMacEntitlementRole(`${app}/Contents/Frameworks/GOAT 2 (Dev) Helper (Renderer).app`),
      "renderer",
    );
    assert.equal(
      classifyMacEntitlementRole(`${app}/Contents/Frameworks/GOAT 2 (Dev) Helper (Plugin).app`),
      "plugin",
    );

    // Leaf utility executables and framework libraries must never inherit main's allow-jit/audio-input/camera.
    for (const utilityPath of [
      `${app}/Contents/Frameworks/Squirrel.framework/Versions/A/Resources/ShipIt`,
      `${app}/Contents/Frameworks/Electron Framework.framework/Versions/A/Helpers/chrome_crashpad_handler`,
      `${app}/Contents/Frameworks/Electron Framework.framework/Versions/A/Libraries/libffmpeg.dylib`,
      `${app}/Contents/Resources/app.asar.unpacked/node_modules/@vscode/ripgrep/bin/rg`,
      `${app}/Contents/Frameworks/GOAT 2 (Dev) Helper.app/Contents/Resources/app_shim_loader`,
      `${app}/Contents/Resources/engine-helper/node_modules/bin/sandbox_helper`,
    ]) {
      assert.equal(classifyMacEntitlementRole(utilityPath), "plugin", utilityPath);
      assert.ok(
        selectMacEntitlementsPath(utilityPath).endsWith(MAC_ENTITLEMENT_FILENAMES.plugin),
        utilityPath,
      );
    }

    assert.ok(selectMacEntitlementsPath(`${app}/Contents/Frameworks/GOAT 2 (Dev) Helper (Plugin).app`).endsWith(MAC_ENTITLEMENT_FILENAMES.plugin));

    const adHocOpts = resolveMacSigningOptions(`${app}/Contents/Frameworks/GOAT 2 (Dev) Helper (GPU).app`, {
      identity: "-",
    });
    assert.equal(adHocOpts.hardenedRuntime, false);
    assert.ok(adHocOpts.entitlements.endsWith(MAC_ENTITLEMENT_FILENAMES.gpu));

    const devIdOpts = resolveMacSigningOptions(`${app}/Contents/Frameworks/GOAT 2 (Dev) Helper (Renderer).app`, {
      identity: "Developer ID Application: Example (TEAM123456)",
    });
    assert.equal(devIdOpts.hardenedRuntime, true);
    assert.ok(devIdOpts.entitlements.endsWith(MAC_ENTITLEMENT_FILENAMES.renderer));
  });
});

describe("@electron/fuses 6 security locks + Decision B1 RunAsNode", () => {
  it("builds the exact 6 security locks and keeps Decision B1 RunAsNode configurable", () => {
    const defaultPolicy = parseElectronFuseEnv({});
    assert.equal(defaultPolicy.allowDevInspect, false);
    assert.equal(defaultPolicy.runAsNode, false);

    const cfg = buildElectronFuseConfig(defaultPolicy);
    assert.equal(cfg[FuseV1Options.RunAsNode], false);
    assert.equal(cfg[FuseV1Options.EnableCookieEncryption], true);
    assert.equal(cfg[FuseV1Options.EnableNodeOptionsEnvironmentVariable], false);
    assert.equal(cfg[FuseV1Options.EnableNodeCliInspectArguments], false);
    assert.equal(cfg[FuseV1Options.EnableEmbeddedAsarIntegrityValidation], true);
    assert.equal(cfg[FuseV1Options.OnlyLoadAppFromAsar], true);
    assert.equal(cfg[FuseV1Options.GrantFileProtocolExtraPrivileges], false);

    const b1Off = parseElectronFuseEnv({ GOAT2_ELECTRON_RUN_AS_NODE: "0" });
    assert.equal(b1Off.runAsNode, false);
    assert.equal(buildElectronFuseConfig(b1Off)[FuseV1Options.RunAsNode], false);

    assert.throws(() => parseElectronFuseEnv({ GOAT2_DEV_INSPECT: "true" }), /GOAT2_DEV_INSPECT/);
    assert.throws(() => parseElectronFuseEnv({ GOAT2_ELECTRON_RUN_AS_NODE: "yes" }), /GOAT2_ELECTRON_RUN_AS_NODE/);
  });

  it("passes when all 6 security locks are set and fails if any single lock is relaxed", () => {
    assert.equal(verifyFuseWireStates(lockedWire()).ok, true);

    const singleViolations: ReadonlyArray<readonly [string, number, number]> = [
      ["RunAsNode", FuseV1Options.RunAsNode, FuseState.ENABLE],
      ["EnableCookieEncryption", FuseV1Options.EnableCookieEncryption, FuseState.DISABLE],
      ["EnableNodeOptionsEnvironmentVariable", FuseV1Options.EnableNodeOptionsEnvironmentVariable, FuseState.ENABLE],
      ["EnableNodeCliInspectArguments", FuseV1Options.EnableNodeCliInspectArguments, FuseState.ENABLE],
      ["EnableEmbeddedAsarIntegrityValidation", FuseV1Options.EnableEmbeddedAsarIntegrityValidation, FuseState.DISABLE],
      ["OnlyLoadAppFromAsar", FuseV1Options.OnlyLoadAppFromAsar, FuseState.DISABLE],
      ["GrantFileProtocolExtraPrivileges", FuseV1Options.GrantFileProtocolExtraPrivileges, FuseState.ENABLE],
    ];
    for (const [name, option, badState] of singleViolations) {
      const res = verifyFuseWireStates(lockedWire({ [option]: badState }));
      assert.equal(res.ok, false, `expected failure when ${name} is relaxed`);
      assert.ok(res.issues.some((i) => i.includes(name)), `expected issue naming ${name}`);
    }
  });

  it("supports --allow-dev-inspect and configurable Decision B1 RunAsNode expectations", () => {
    const devInspectWire = lockedWire({ [FuseV1Options.EnableNodeCliInspectArguments]: FuseState.ENABLE });
    assert.equal(verifyFuseWireStates(devInspectWire, { allowDevInspect: false }).ok, false);
    assert.equal(verifyFuseWireStates(devInspectWire, { allowDevInspect: true }).ok, true);

    const b1DisabledWire = lockedWire({ [FuseV1Options.RunAsNode]: FuseState.DISABLE });
    assert.equal(verifyFuseWireStates(b1DisabledWire, { expectRunAsNode: "enabled" }).ok, false);
    assert.equal(verifyFuseWireStates(b1DisabledWire, { expectRunAsNode: "disabled" }).ok, true);
    assert.equal(verifyFuseWireStates(b1DisabledWire, { expectRunAsNode: "any" }).ok, true);
  });

  it("round-trips applyElectronFuses and verifyElectronFusesAndEntitlements on a synthetic binary", async () => {
    const dir = makeTempDir("goat2-fuse-bin-");
    const fakeBin = join(dir, "Electron");
    writeSyntheticFuseBinary(fakeBin, defaultElectron45Wire());

    // Before flipping, default Electron 45 wire fails verification.
    const before = await verifyElectronFusesAndEntitlements({ appPath: fakeBin });
    assert.equal(before.ok, false);
    assert.equal(before.fuses?.ok, false);

    // Apply the 6 security locks (B1 RunAsNode stays enabled).
    const applied = await applyElectronFuses(fakeBin);
    assert.equal(applied.sentinelsFlipped, 1);

    const after = await verifyElectronFusesAndEntitlements({ appPath: fakeBin });
    assert.equal(after.ok, true, after.issues.join("\n"));
    assert.equal(after.fuses?.ok, true);
    assert.equal(after.entitlements.disableLibraryValidationPercent, 0);

    // Flip Decision B1 RunAsNode off and verify with expectRunAsNode: "disabled".
    await applyElectronFuses(fakeBin, { runAsNode: false });
    const afterB1Off = await verifyElectronFusesAndEntitlements({
      appPath: fakeBin,
      expectRunAsNode: "disabled",
    });
    assert.equal(afterB1Off.ok, true, afterB1Off.issues.join("\n"));
  });
});

describe("ASAR packaging and ElectronAsarIntegrity verification", () => {
  it("packs nested directories, empty files, multi-block hashes, and rejects symlinks", () => {
    const dir = makeTempDir("goat2-asar-");
    const src = join(dir, "app");
    mkdirSync(join(src, "dist"), { recursive: true });
    writeFileSync(join(src, "package.json"), JSON.stringify({ name: "test", main: "dist/main.js" }));
    writeFileSync(join(src, "empty.txt"), "");
    writeFileSync(join(src, "dist", "main.js"), "console.log('ok');\n");
    chmodSync(join(src, "dist", "main.js"), 0o755);

    const archivePath = join(dir, "app.asar");
    const packed = packDirectoryToAsar(src, archivePath);
    assert.equal(packed.fileCount, 3);
    assert.match(packed.headerHash, /^[0-9a-f]{64}$/u);

    const parsed = readAsarHeader(archivePath);
    assert.equal(parsed.headerHash, packed.headerHash);
    assert.ok("package.json" in parsed.header.files);
    assert.ok("empty.txt" in parsed.header.files);
    assert.ok("dist" in parsed.header.files);

    // Multi-block file integrity check (> 4 MiB produces 2 blocks).
    const twoBlockIntegrity = computeFileIntegrity(Buffer.alloc(ASAR_INTEGRITY_BLOCK_SIZE + 17, 0x42));
    assert.equal(twoBlockIntegrity.blocks.length, 2);
    assert.equal(twoBlockIntegrity.blockSize, ASAR_INTEGRITY_BLOCK_SIZE);

    // Refuses symlinks inside sourceDir.
    const symlinkSrc = join(dir, "symlink-src");
    mkdirSync(symlinkSrc, { recursive: true });
    // Windows refuses file symlinks without Developer Mode or admin rights (EPERM); a directory junction needs
    // neither, and lstat reports it as a symbolic link just the same, so the refusal is checked on every OS.
    if (process.platform === "win32") {
      mkdirSync(join(dir, "outside"));
      symlinkSync(join(dir, "outside"), join(symlinkSrc, "escape"), "junction");
    } else symlinkSync("/etc/hosts", join(symlinkSrc, "escape"));
    assert.throws(() => packDirectoryToAsar(symlinkSrc, join(dir, "bad.asar")), /symlink/i);
  });

  it("verifies .app ASAR integrity and fails on hash mismatch or leftover unpacked Resources/app", async () => {
    const dir = makeTempDir("goat2-app-bundle-");
    const appDir = join(dir, "Sample.app");
    const resDir = join(appDir, "Contents", "Resources");
    const fwDir = join(appDir, "Contents", "Frameworks", "Electron Framework.framework");
    const stageDir = join(dir, "stage");
    mkdirSync(resDir, { recursive: true });
    mkdirSync(fwDir, { recursive: true });
    mkdirSync(stageDir, { recursive: true });

    writeFileSync(join(stageDir, "package.json"), JSON.stringify({ name: "sample", main: "main.js" }));
    writeFileSync(join(stageDir, "main.js"), "console.log('ok');\n");
    const packed = packDirectoryToAsar(stageDir, join(resDir, "app.asar"));
    writeMinimalInfoPlist(join(appDir, "Contents", "Info.plist"), packed.headerHash);
    writeSyntheticFuseBinary(join(fwDir, "Electron Framework"), defaultElectron45Wire());
    await applyElectronFuses(appDir);

    const passReport = await verifyElectronFusesAndEntitlements({ appPath: appDir, skipCodesign: true });
    assert.equal(passReport.ok, true, passReport.issues.join("\n"));
    assert.equal(passReport.asar?.ok, true);
    assert.match(formatVerificationReport(passReport), /disable-library-validation: 0\/5 = 0%/);

    // Tampered hash fails.
    writeMinimalInfoPlist(join(appDir, "Contents", "Info.plist"), "0".repeat(64));
    const badHash = verifyAsarBundleIntegrity(appDir);
    assert.equal(badHash.ok, false);
    assert.ok(badHash.issues.some((i) => i.includes("hash mismatch")));

    // Restore hash, then add leftover unpacked Resources/app directory -> fails.
    writeMinimalInfoPlist(join(appDir, "Contents", "Info.plist"), packed.headerHash);
    mkdirSync(join(resDir, "app"), { recursive: true });
    const leftover = verifyAsarBundleIntegrity(appDir);
    assert.equal(leftover.ok, false);
    assert.ok(leftover.issues.some((i) => i.includes("unpacked Resources/app")));
  });

  it("auto-selects GOAT Developer ID team U9ATA49N28 and falls back cleanly to ad-hoc", () => {
    assert.equal(GOAT_DEVELOPER_ID_TEAM, "U9ATA49N28");
    const sampleIdentities = [
      `  1) AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA "Apple Development: Test (OTHERTEAM1)"`,
      `  2) BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB "Developer ID Application: Other Co (OTHERTEAM2)"`,
      `  3) CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC "Developer ID Application: Lidge AI Inc. (U9ATA49N28)"`,
      `     3 valid identities found`,
    ].join("\n");

    const autoFound = resolveMacSignIdentity({ findIdentityOutput: sampleIdentities });
    assert.deepEqual(autoFound, {
      mode: "certificate",
      identity: "Developer ID Application: Lidge AI Inc. (U9ATA49N28)",
      team: "U9ATA49N28",
      explicit: false,
    });

    const autoFallback = resolveMacSignIdentity({
      findIdentityOutput: `  1) AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA "Developer ID Application: Other Co (OTHERTEAM2)"\n`,
    });
    assert.deepEqual(autoFallback, {
      mode: "ad-hoc",
      identity: "-",
      team: undefined,
      explicit: false,
    });

    const explicitAdHoc = resolveMacSignIdentity({
      explicit: "-",
      findIdentityOutput: sampleIdentities,
    });
    assert.deepEqual(explicitAdHoc, {
      mode: "ad-hoc",
      identity: "-",
      team: undefined,
      explicit: true,
    });

    const explicitByHash = resolveMacSignIdentity({
      explicit: "cccccccccccccccccccccccccccccccccccccccc",
      findIdentityOutput: sampleIdentities,
    });
    assert.deepEqual(explicitByHash, {
      mode: "certificate",
      identity: "Developer ID Application: Lidge AI Inc. (U9ATA49N28)",
      team: "U9ATA49N28",
      explicit: true,
    });

    const missingExplicit = resolveMacSignIdentity({
      explicit: "Developer ID Application: Missing (ZZZZZZZZZZ)",
      findIdentityOutput: sampleIdentities,
    });
    assert.equal(missingExplicit.mode, "error");
  });

  it("skips OS metadata, sourcemaps, debug bundles, and test files when packing ASAR and audits existing archives", () => {
    const dir = makeTempDir("goat2-asar-hygiene-");
    const src = join(dir, "stage");
    mkdirSync(join(src, "dist"), { recursive: true });
    mkdirSync(join(src, "dist", "app.dSYM"), { recursive: true });
    mkdirSync(join(src, "dist", "__MACOSX"), { recursive: true });
    mkdirSync(join(src, "dist", "array.prototype.map"), { recursive: true });
    writeFileSync(join(src, "package.json"), JSON.stringify({ name: "hygiene", main: "dist/main.js" }));
    writeFileSync(join(src, ".DS_Store"), "finder");
    writeFileSync(join(src, "Thumbs.db"), "win");
    writeFileSync(join(src, "._icon.png"), "appledouble");
    writeFileSync(join(src, ".env.local"), "SECRET=1");
    writeFileSync(join(src, ".npmrc"), "//registry/:_authToken=x");
    writeFileSync(join(src, "dist", "main.js"), "console.log('clean');\n");
    writeFileSync(join(src, "dist", "main.js.map"), "{}");
    writeFileSync(join(src, "dist", "main.test.js"), "test();");
    writeFileSync(join(src, "dist", "tsconfig.tsbuildinfo"), "{}");
    writeFileSync(join(src, "dist", "app.dSYM", "dwarf"), "debug");
    writeFileSync(join(src, "dist", "__MACOSX", "junk"), "mac");
    writeFileSync(join(src, "dist", "array.prototype.map", "index.js"), "export default 1;\n");

    const archivePath = join(dir, "app.asar");
    const packed = packDirectoryToAsar(src, archivePath);
    assert.equal(packed.fileCount, 3);
    assert.equal(packed.skippedCount, 10);

    const parsed = readAsarHeader(archivePath);
    assert.deepEqual(Object.keys(parsed.header.files).sort(), ["dist", "package.json"]);
    const distNode = parsed.header.files.dist;
    assert.ok(distNode && "files" in distNode);
    assert.deepEqual(Object.keys(distNode.files).sort(), ["array.prototype.map", "main.js"]);

    // Verify verifyAsarBundleIntegrity catches a hand-crafted ASAR containing forbidden .DS_Store / .map entries.
    const appDir = join(dir, "Dirty.app");
    const resDir = join(appDir, "Contents", "Resources");
    mkdirSync(resDir, { recursive: true });
    const dirtyHeader = JSON.stringify({
      files: {
        ".DS_Store": { size: 0, offset: "0", integrity: computeFileIntegrity(Buffer.alloc(0)) },
        "main.js.map": { size: 0, offset: "0", integrity: computeFileIntegrity(Buffer.alloc(0)) },
      },
    });
    const headerBytes = Buffer.from(dirtyHeader, "utf8");
    const alignedLen = Math.ceil(headerBytes.length / 4) * 4;
    const prefix = Buffer.alloc(16);
    prefix.writeUInt32LE(4, 0);
    prefix.writeUInt32LE(8 + alignedLen, 4);
    prefix.writeUInt32LE(4 + alignedLen, 8);
    prefix.writeUInt32LE(headerBytes.length, 12);
    writeFileSync(join(resDir, "app.asar"), Buffer.concat([prefix, headerBytes, Buffer.alloc(alignedLen - headerBytes.length)]));
    const dirtyHash = readAsarHeader(join(resDir, "app.asar")).headerHash;
    writeMinimalInfoPlist(join(appDir, "Contents", "Info.plist"), dirtyHash);

    const audit = verifyAsarBundleIntegrity(appDir);
    assert.equal(audit.ok, false);
    assert.ok(audit.issues.some((i) => i.includes("forbidden packaging hygiene entries") && i.includes(".DS_Store") && i.includes("main.js.map")));
  });

  it("CLI exits 0 on the repository static audit", () => {
    const out = execFileSync(process.execPath, [join(REPO_ROOT, "scripts", "verify-electron-fuses.ts")], {
      encoding: "utf8",
    });
    assert.match(out, /5-plist Minimal macOS Entitlements: PASS \(disable-library-validation: 0\/5 = 0%\)/);
  });
});

describe("bundled Node helpers and the RunAsNode fuse", () => {
  const made: string[] = [];
  afterEach(() => {
    for (const dir of made.splice(0)) rmSync(dir, { recursive: true, force: true });
  });
  const resources = (helpers: readonly string[], shippedNode: boolean): string => {
    const dir = mkdtempSync(join(tmpdir(), "goat2-helper-runtime-"));
    made.push(dir);
    for (const helper of helpers) {
      mkdirSync(join(dir, helper, "dist"), { recursive: true });
      writeFileSync(join(dir, helper, "dist", "main.js"), "// helper");
    }
    if (shippedNode) {
      mkdirSync(join(dir, "node", "bin"), { recursive: true });
      writeFileSync(join(dir, "node", "bin", "node"), "node");
    }
    return dir;
  };

  // No Node helper ships after Step 6B and EH-2: the rule is checked on a stand-in helper list.
  const example = [{ dir: "example-helper", onShippedNode: true }] as const;
  const audit = (dir: string, wire: number) => verifyHelperRuntimes(dir, wire, "darwin", undefined, example);

  it("with the fuse on, every helper may still start on the app's binary", () => {
    const result = audit(resources(["example-helper"], false), FuseState.ENABLE);
    assert.equal(result.ok, true, result.issues.join("\n"));
  });

  it("with the fuse off, a helper needs the shipped Node", () => {
    const missing = audit(resources(["example-helper"], false), FuseState.DISABLE);
    assert.equal(missing.ok, false);
    assert.match(missing.issues.join("\n"), /example-helper needs the shipped Node at node\/bin\/node/u);
    const shipped = audit(resources(["example-helper"], true), FuseState.DISABLE);
    assert.equal(shipped.ok, true, shipped.issues.join("\n"));
  });

  it("a helper that starts on the app's binary cannot run with the fuse off", () => {
    const onBinary = verifyHelperRuntimes(resources(["example-helper"], true), FuseState.DISABLE, "darwin", undefined, [
      { dir: "example-helper", onShippedNode: false },
    ]);
    assert.match(onBinary.issues.join("\n"), /example-helper starts on the app's binary as Node/u);
  });

  it("retired helper folders are not audited", () => {
    const audit = verifyHelperRuntimes(resources(["forge-helper", "engine-helper"], false), FuseState.DISABLE, "darwin");
    assert.equal(audit.ok, true, audit.issues.join("\n"));
    assert.deepEqual(audit.helpers, []);
  });

  it("an app with no Node helpers can turn the fuse off", () => {
    assert.equal(verifyHelperRuntimes(resources([], false), FuseState.DISABLE, "darwin").ok, true);
  });

  it("no Node helper ships (forge Step 6B and Node Exit EH-2 retired both)", () => {
    assert.deepEqual(BUNDLED_NODE_HELPERS, []);
  });
});

it("stamps the macOS main bundle with boolean downgrade prevention before packing", () => {
  const build = readFileSync(new URL("./build-dev-app.sh", import.meta.url), "utf8");
  const metadata = build.slice(build.indexOf('INFO="$APP/Contents/Info.plist"'), build.indexOf('echo "==> packing Resources/app.asar'));
  assert.match(metadata, /^plutil -replace ElectronSquirrelPreventDowngrades -bool true "\$INFO"$/mu);
});
