import assert from "node:assert/strict";
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";
import { describe, it } from "node:test";

import {
  DEFAULT_IOS_TEAM_ID,
  MOBILE_APP_IDENTITY,
} from "../packages/goat2-client/src/shared/mobileAppIdentity.ts";

import {
  archiveProblems,
  assertGoatPenXcframework,
  exportOptionsPlist,
  formatDryRunDistributionSummary,
  formatNoCredentialsFallbackNotice,
  parseOptions,
  readMachOSection,
  resolveExternalDistributionPlan,
  resolvePenChannel,
  SIMULATOR_SIGNING_SETTINGS,
  simulatorAppProblems,
  type ArchiveFacts,
} from "./mobile-testflight.ts";
import { loadAscEnvOverlay, resolveAscCredentials } from "./lib/asc-testflight.ts";
import { goatPenRsPrebuildSettings, planGoatPenRs } from "./lib/mobile-goat-pen-rs.ts";
import {
  apiKeyArgs,
  archiveSigningArgs,
  exportArchiveArgs,
  formatLoggedCommand,
  xcodebuildAuthArgs,
} from "./lib/testflight-xcodebuild.ts";

const SCRIPT_PATH = NodePath.join(
  NodePath.dirname(NodeURL.fileURLToPath(import.meta.url)),
  "mobile-testflight.ts",
);

describe("parseOptions", () => {
  it("uploads production with an epoch-minute build number by default", () => {
    assert.deepEqual(parseOptions([], 1_792_000_000_000), {
      variant: "production",
      buildNumber: "29866666",
      buildNumberExplicit: false,
      mode: "upload",
      dryRun: false,
      externalGroup: null,
      noExternal: false,
      whatToTest: null,
      shortVersion: null,
      ascBuildId: null,
      xcodebuildApiKey: false,
    });
  });

  it("parses variant, simulator, export-only, distribute-only, external flags, and dry-run in any order", () => {
    assert.deepEqual(
      parseOptions([
        "--variant",
        "preview",
        "--dry-run",
        "--build-number",
        "42",
        "--external-group",
        "Preview Beta",
        "--what-to-test",
        "Check pairing fix",
        "--short-version",
        "1.2.0",
      ]),
      {
        variant: "preview",
        buildNumber: "42",
        buildNumberExplicit: true,
        mode: "upload",
        dryRun: true,
        externalGroup: "Preview Beta",
        noExternal: false,
        whatToTest: "Check pairing fix",
        shortVersion: "1.2.0",
        ascBuildId: null,
        xcodebuildApiKey: false,
      },
    );
    assert.deepEqual(
      parseOptions([
        "--build-number",
        "99",
        "--distribute-only",
        "--external-group",
        "grp-1",
        "--asc-build-id",
        "build-xyz",
      ]),
      {
        variant: "production",
        buildNumber: "99",
        buildNumberExplicit: true,
        mode: "distribute",
        dryRun: false,
        externalGroup: "grp-1",
        noExternal: false,
        whatToTest: null,
        shortVersion: null,
        ascBuildId: "build-xyz",
        xcodebuildApiKey: false,
      },
    );
    assert.deepEqual(parseOptions(["--no-external"], 1_792_000_000_000), {
      variant: "production",
      buildNumber: "29866666",
      buildNumberExplicit: false,
      mode: "upload",
      dryRun: false,
      externalGroup: null,
      noExternal: true,
      whatToTest: null,
      shortVersion: null,
      ascBuildId: null,
      xcodebuildApiKey: false,
    });
    assert.deepEqual(parseOptions(["--simulator"], 1_792_000_000_000), {
      variant: "production",
      buildNumber: "29866666",
      buildNumberExplicit: false,
      mode: "simulator",
      dryRun: false,
      externalGroup: null,
      noExternal: false,
      whatToTest: null,
      shortVersion: null,
      ascBuildId: null,
      xcodebuildApiKey: false,
    });
    assert.deepEqual(parseOptions(["--export-only"], 1_792_000_000_000), {
      variant: "production",
      buildNumber: "29866666",
      buildNumberExplicit: false,
      mode: "export",
      dryRun: false,
      externalGroup: null,
      noExternal: false,
      whatToTest: null,
      shortVersion: null,
      ascBuildId: null,
      xcodebuildApiKey: false,
    });
  });

  it("rejects invalid build numbers, disallowed variants, conflicting flags, and unknown arguments", () => {
    assert.throws(() => parseOptions(["--build-number", "0"]), /positive integer/);
    assert.throws(() => parseOptions(["--build-number", "1.2"]), /positive integer/);
    assert.throws(() => parseOptions(["--build-number"]), /positive integer/);
    assert.throws(() => parseOptions(["--variant", "development"]), /production or preview/);
    assert.throws(() => parseOptions(["--unknown-flag"]), /Unknown argument --unknown-flag/);
    assert.throws(() => parseOptions(["--external-group", "   "]), /--external-group must be/);
    assert.throws(() => parseOptions(["--external-group", "--dry-run"]), /--external-group must be/);
    assert.throws(() => parseOptions(["--what-to-test", "   "]), /--what-to-test must be/);
    assert.throws(() => parseOptions(["--short-version", "   "]), /--short-version must be/);
    assert.throws(() => parseOptions(["--asc-build-id", "   "]), /--asc-build-id must be/);
    assert.throws(
      () => parseOptions(["--asc-build-id", "build-1"]),
      /--asc-build-id can only be used with --distribute-only/,
    );
    assert.throws(
      () => parseOptions(["--external-group", "GOAT 2 Beta", "--no-external"]),
      /Cannot combine --external-group and --no-external/,
    );
    assert.throws(
      () => parseOptions(["--distribute-only"]),
      /--distribute-only requires an explicit --build-number/,
    );
    assert.throws(
      () => parseOptions(["--distribute-only", "--build-number", "42"]),
      /--distribute-only requires --short-version .* or --asc-build-id/,
    );
    assert.throws(
      () => parseOptions(["--distribute-only", "--build-number", "42", "--short-version", "1.0.0", "--no-external"]),
      /Cannot combine --distribute-only and --no-external/,
    );
    assert.throws(
      () => parseOptions(["--simulator", "--export-only"]),
      /Cannot combine --simulator and --export-only/,
    );
    assert.throws(
      () => parseOptions(["--distribute-only", "--build-number", "42", "--short-version", "1.0.0", "--simulator"]),
      /Cannot combine --distribute-only and --simulator/,
    );
    assert.throws(
      () => parseOptions(["--export-only", "--external-group", "GOAT 2 Beta"]),
      /Cannot combine --export-only with --external-group/,
    );
  });
});

describe("apiKeyArgs", () => {
  it("returns null when no App Store Connect API key is configured", () => {
    assert.equal(apiKeyArgs({}), null);
  });

  it("returns full xcodebuild authentication flags and expands ~/ in ASC_KEY_PATH", () => {
    assert.deepEqual(
      apiKeyArgs(
        {
          ASC_KEY_PATH: " ~/keys/AuthKey_ABC123.p8 ",
          ASC_KEY_ID: " ABC123 ",
          ASC_ISSUER_ID: " 11111111-2222-3333-4444-555555555555 ",
        },
        { homeDir: "/Users/tester" },
      ),
      [
        "-authenticationKeyPath",
        NodePath.join("/Users/tester", "keys/AuthKey_ABC123.p8"),
        "-authenticationKeyID",
        "ABC123",
        "-authenticationKeyIssuerID",
        "11111111-2222-3333-4444-555555555555",
      ],
    );
  });

  it("throws when the API key is only partially configured", () => {
    assert.throws(() => apiKeyArgs({ ASC_KEY_ID: "ABC123" }), /ASC_KEY_PATH/);
    assert.throws(
      () => apiKeyArgs({ ASC_KEY_PATH: "/keys/AuthKey.p8", ASC_KEY_ID: "ABC123" }),
      /ASC_ISSUER_ID/,
    );
  });

  it("redacts authenticationKey* flag values when formatting logged xcodebuild commands", () => {
    const formatted = formatLoggedCommand("xcodebuild", [
      "-allowProvisioningUpdates",
      "-authenticationKeyPath",
      "/secret/AuthKey_ABC123.p8",
      "-authenticationKeyID",
      "ABC123",
      "-authenticationKeyIssuerID",
      "11111111-2222-3333-4444-555555555555",
      "archive",
    ]);
    assert.doesNotMatch(formatted, /AuthKey_ABC123|ABC123|11111111-2222/);
    assert.match(
      formatted,
      /-authenticationKeyPath \[REDACTED\] -authenticationKeyID \[REDACTED\] -authenticationKeyIssuerID \[REDACTED\] archive/,
    );
  });
});

describe("xcodebuild authentication", () => {
  const ascEnv = {
    ASC_KEY_PATH: "/keys/AuthKey_ABC123.p8",
    ASC_KEY_ID: "ABC123",
    ASC_ISSUER_ID: "11111111-2222-3333-4444-555555555555",
  } as const;
  const keyArgs = [
    "-authenticationKeyPath",
    NodePath.normalize("/keys/AuthKey_ABC123.p8"),
    "-authenticationKeyID",
    "ABC123",
    "-authenticationKeyIssuerID",
    "11111111-2222-3333-4444-555555555555",
  ];
  const exportInput = {
    archivePath: "/out/GOAT2.xcarchive",
    exportOptionsPlistPath: "/out/ExportOptions.plist",
    exportPath: "/out/export",
  } as const;
  const baseArchiveArgs = [
    "-allowProvisioningUpdates",
    "-allowProvisioningDeviceRegistration",
    "DEVELOPMENT_TEAM=U9ATA49N28",
    "CODE_SIGN_STYLE=Automatic",
    "CURRENT_PROJECT_VERSION=77",
  ];
  const baseExportArgs = [
    "-exportArchive",
    "-archivePath",
    "/out/GOAT2.xcarchive",
    "-exportOptionsPlist",
    "/out/ExportOptions.plist",
    "-exportPath",
    "/out/export",
    "-allowProvisioningUpdates",
  ];

  it("exports with Xcode's signed-in Apple Account by default while ASC REST distribution keeps the API key", () => {
    const options = parseOptions(["--build-number", "77"]);
    assert.equal(options.xcodebuildApiKey, false);
    const authArgs = xcodebuildAuthArgs(options, ascEnv);
    assert.equal(authArgs, null);
    const args = exportArchiveArgs({ ...exportInput, authArgs });
    assert.deepEqual(args, baseExportArgs);
    assert.ok(!args.some((arg) => arg.startsWith("-authenticationKey")));
    assert.deepEqual(archiveSigningArgs({ teamId: "U9ATA49N28", buildNumber: "77", authArgs }), baseArchiveArgs);

    const credentials = resolveAscCredentials(ascEnv);
    assert.notEqual(credentials, null);
    assert.deepEqual(resolveExternalDistributionPlan(options, ascEnv, credentials), {
      enabled: true,
      groupTarget: "GOAT 2 Beta",
      whatToTest: "GOAT 2 mobile beta (build 77).",
    });
  });

  it("passes the ASC API key to xcodebuild when --xcodebuild-api-key opts in", () => {
    const options = parseOptions(["--xcodebuild-api-key", "--export-only"]);
    assert.equal(options.xcodebuildApiKey, true);
    const authArgs = xcodebuildAuthArgs(options, ascEnv);
    assert.deepEqual(authArgs, keyArgs);
    assert.deepEqual(exportArchiveArgs({ ...exportInput, authArgs }), [...baseExportArgs, ...keyArgs]);
    assert.deepEqual(archiveSigningArgs({ teamId: "U9ATA49N28", buildNumber: "77", authArgs }), [
      ...baseArchiveArgs.slice(0, 2),
      ...keyArgs,
      ...baseArchiveArgs.slice(2),
    ]);
  });

  it("reads GOAT2_XCODEBUILD_USE_ASC_API_KEY from ~/.appstoreconnect/goat2.env with the key", () => {
    const overlay = (file: string) =>
      loadAscEnvOverlay({}, { homeDir: "/home/tester", existsSync: () => true, readFileSync: () => file });
    const keyFile = `ASC_KEY_PATH=/keys/AuthKey_ABC123.p8
ASC_KEY_ID=ABC123
ASC_ISSUER_ID=11111111-2222-3333-4444-555555555555
`;
    assert.deepEqual(
      xcodebuildAuthArgs(parseOptions([]), overlay(`${keyFile}GOAT2_XCODEBUILD_USE_ASC_API_KEY=1
`)),
      keyArgs,
    );
    assert.equal(xcodebuildAuthArgs(parseOptions([]), overlay(`${keyFile}GOAT2_XCODEBUILD_USE_ASC_API_KEY=0
`)), null);
    assert.equal(xcodebuildAuthArgs(parseOptions([]), overlay(keyFile)), null);
  });

  it("passes the ASC API key to xcodebuild when GOAT2_XCODEBUILD_USE_ASC_API_KEY=1 opts in", () => {
    const options = parseOptions([]);
    assert.deepEqual(
      xcodebuildAuthArgs(options, { ...ascEnv, GOAT2_XCODEBUILD_USE_ASC_API_KEY: "1" }),
      keyArgs,
    );
    assert.deepEqual(
      xcodebuildAuthArgs(options, { ...ascEnv, GOAT2_XCODEBUILD_USE_ASC_API_KEY: " 1 " }),
      keyArgs,
    );
    assert.equal(xcodebuildAuthArgs(options, { ...ascEnv, GOAT2_XCODEBUILD_USE_ASC_API_KEY: "0" }), null);
    assert.equal(xcodebuildAuthArgs(options, { ...ascEnv, GOAT2_XCODEBUILD_USE_ASC_API_KEY: "" }), null);
    assert.throws(
      () => xcodebuildAuthArgs(options, { ...ascEnv, GOAT2_XCODEBUILD_USE_ASC_API_KEY: "yes" }),
      /GOAT2_XCODEBUILD_USE_ASC_API_KEY must be 1 or 0/,
    );
  });

  it("fails fast when xcodebuild is told to use an API key that is not configured", () => {
    assert.throws(
      () => xcodebuildAuthArgs(parseOptions(["--xcodebuild-api-key"]), {}),
      /--xcodebuild-api-key.*requires ASC_KEY_PATH, ASC_KEY_ID, and ASC_ISSUER_ID/,
    );
    assert.throws(
      () => xcodebuildAuthArgs(parseOptions([]), { GOAT2_XCODEBUILD_USE_ASC_API_KEY: "1" }),
      /requires ASC_KEY_PATH, ASC_KEY_ID, and ASC_ISSUER_ID/,
    );
    assert.throws(
      () => xcodebuildAuthArgs(parseOptions(["--xcodebuild-api-key"]), { ASC_KEY_ID: "ABC123" }),
      /ASC_KEY_PATH/,
    );
  });

  it("rejects --xcodebuild-api-key in modes that never sign with xcodebuild", () => {
    assert.throws(
      () => parseOptions(["--simulator", "--xcodebuild-api-key"]),
      /Cannot combine --simulator with --xcodebuild-api-key/,
    );
    assert.throws(
      () =>
        parseOptions([
          "--distribute-only",
          "--build-number",
          "42",
          "--short-version",
          "1.0.0",
          "--xcodebuild-api-key",
        ]),
      /Cannot combine --distribute-only with --xcodebuild-api-key/,
    );
  });
});

describe("resolveExternalDistributionPlan and formatting", () => {
  const creds = { keyPath: "/keys/AuthKey.p8", keyId: "KEY1", issuerId: "ISSUER1" } as const;

  it("defaults production upload to ASC_EXTERNAL_GROUP or GOAT 2 Beta, and preview upload to disabled", () => {
    const prodOpts = parseOptions([], 1_792_000_000_000);
    assert.deepEqual(resolveExternalDistributionPlan(prodOpts, {}, creds), {
      enabled: true,
      groupTarget: "GOAT 2 Beta",
      whatToTest: "GOAT 2 mobile beta (build 29866666).",
    });
    assert.deepEqual(
      resolveExternalDistributionPlan(prodOpts, { ASC_EXTERNAL_GROUP: "  Custom Group  " }, creds),
      {
        enabled: true,
        groupTarget: "Custom Group",
        whatToTest: "GOAT 2 mobile beta (build 29866666).",
      },
    );
    assert.deepEqual(
      resolveExternalDistributionPlan(prodOpts, { ASC_EXTERNAL_GROUP: "   " }, creds),
      {
        enabled: true,
        groupTarget: "GOAT 2 Beta",
        whatToTest: "GOAT 2 mobile beta (build 29866666).",
      },
    );

    const previewOpts = parseOptions(["--variant", "preview"], 1_792_000_000_000);
    assert.deepEqual(resolveExternalDistributionPlan(previewOpts, { ASC_EXTERNAL_GROUP: "Ignored" }, creds), {
      enabled: false,
      reason: "preview_default",
      groupTarget: null,
      whatToTest: "GOAT 2 mobile beta (build 29866666).",
    });

    const previewExplicit = parseOptions(
      ["--variant", "preview", "--external-group", "Preview Testers", "--what-to-test", "Smoke check"],
      1_792_000_000_000,
    );
    assert.deepEqual(resolveExternalDistributionPlan(previewExplicit, {}, creds), {
      enabled: true,
      groupTarget: "Preview Testers",
      whatToTest: "Smoke check",
    });
  });

  it("handles no-key fallback cleanly on upload and rejects preview distribute-only without group", () => {
    const prodOpts = parseOptions(["--build-number", "77"]);
    const noCredsPlan = resolveExternalDistributionPlan(prodOpts, {}, null);
    assert.deepEqual(noCredsPlan, {
      enabled: false,
      reason: "no_credentials",
      groupTarget: "GOAT 2 Beta",
      whatToTest: "GOAT 2 mobile beta (build 77).",
    });

    const fallbackNotice = formatNoCredentialsFallbackNotice({
      appName: "GOAT 2",
      variant: "production",
      buildNumber: "77",
      shortVersion: "1.0.0",
      groupTarget: "GOAT 2 Beta",
    });
    assert.match(fallbackNotice, /docs\/operations\/mobile-testflight-goat2\.md/);
    assert.match(fallbackNotice, /--distribute-only --variant production --build-number 77 --short-version 1\.0\.0/);

    const dryRunSummary = formatDryRunDistributionSummary({
      bundleId: "si.goat.goat2.mobile",
      buildNumber: "77",
      shortVersion: "1.0.0",
      variant: "production",
      plan: noCredsPlan,
    });
    assert.match(dryRunSummary, /SKIPPED \(missing ASC API key\)/);
    assert.match(dryRunSummary, /GOAT 2 Beta/);

    const previewDistribute = parseOptions([
      "--variant",
      "preview",
      "--distribute-only",
      "--build-number",
      "77",
      "--short-version",
      "1.0.0",
    ]);
    assert.throws(
      () => resolveExternalDistributionPlan(previewDistribute, {}, creds),
      /No external TestFlight group configured for preview/,
    );
  });

  it("runs --dry-run and --distribute-only CLI flows with zero network calls and clean fallback", () => {
    const isolatedHome = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-tf-test-"));
    try {
      const cleanEnv: NodeJS.ProcessEnv = {
        PATH: process.env.PATH,
        HOME: isolatedHome,
        // os.homedir() reads USERPROFILE on Windows, so isolate it too.
        USERPROFILE: isolatedHome,
      };

      // The upload flow stops on anything but macOS ("iOS builds need macOS with Xcode"), even
      // with --dry-run; --distribute-only returns before that check, so it runs on every OS.
      const uploadDryRun = NodeChildProcess.spawnSync(
        process.execPath,
        [SCRIPT_PATH, "--dry-run", "--build-number", "777"],
        { env: cleanEnv, encoding: "utf8" },
      );
      if (process.platform === "darwin") {
        assert.equal(uploadDryRun.status, 0, uploadDryRun.stderr);
        assert.match(uploadDryRun.stdout, /Planned external TestFlight distribution: SKIPPED \(missing ASC API key\)/);
        assert.match(uploadDryRun.stdout, /targetGroup: GOAT 2 Beta/);
      } else {
        assert.equal(uploadDryRun.status, 1);
        assert.match(uploadDryRun.stderr, /iOS builds need macOS with Xcode/);
      }

      const distDryRun = NodeChildProcess.spawnSync(
        process.execPath,
        [SCRIPT_PATH, "--distribute-only", "--build-number", "777", "--asc-build-id", "build-abc", "--dry-run"],
        {
          env: {
            ...cleanEnv,
            ASC_KEY_PATH: "~/AuthKey_DUMMY.p8",
            ASC_KEY_ID: "DUMMYKEY",
            ASC_ISSUER_ID: "00000000-0000-0000-0000-000000000000",
          },
          encoding: "utf8",
        },
      );
      assert.equal(distDryRun.status, 0, distDryRun.stderr);
      assert.match(distDryRun.stdout, /Planned external TestFlight distribution:/);
      assert.match(distDryRun.stdout, /ascBuildId: build-abc/);
      assert.doesNotMatch(distDryRun.stdout, /shortVersion:/);
      assert.match(distDryRun.stdout, /group: GOAT 2 Beta/);
      assert.doesNotMatch(distDryRun.stdout, /xcodebuild/);

      const distMissingKey = NodeChildProcess.spawnSync(
        process.execPath,
        [SCRIPT_PATH, "--distribute-only", "--build-number", "777", "--short-version", "1.0.0"],
        { env: cleanEnv, encoding: "utf8" },
      );
      assert.equal(distMissingKey.status, 1);
      assert.match(distMissingKey.stderr, /--distribute-only requires App Store Connect API credentials/);
    } finally {
      NodeFS.rmSync(isolatedHome, { recursive: true, force: true });
    }
  });
});

describe("exportOptionsPlist", () => {
  it("generates upload and export plists with teamID, fixed build number, and symbols", () => {
    const uploadPlist = exportOptionsPlist({ teamId: "U9ATA49N28", destination: "upload" });
    assert.match(uploadPlist, /<key>destination<\/key><string>upload<\/string>/);
    assert.match(uploadPlist, /<key>teamID<\/key><string>U9ATA49N28<\/string>/);
    assert.match(uploadPlist, /<key>manageAppVersionAndBuildNumber<\/key><false\/>/);
    assert.match(uploadPlist, /<key>uploadSymbols<\/key><true\/>/);

    const exportPlist = exportOptionsPlist({ teamId: "U9ATA49N28", destination: "export" });
    assert.match(exportPlist, /<key>destination<\/key><string>export<\/string>/);
    assert.match(exportPlist, /<key>teamID<\/key><string>U9ATA49N28<\/string>/);
    assert.match(exportPlist, /<key>manageAppVersionAndBuildNumber<\/key><false\/>/);
    assert.match(exportPlist, /<key>uploadSymbols<\/key><true\/>/);
  });

  it("escapes XML special characters in teamId and rejects an empty teamId", () => {
    const plist = exportOptionsPlist({ teamId: 'A&B<"C">', destination: "export" });
    assert.match(plist, /<key>teamID<\/key><string>A&amp;B&lt;&quot;C&quot;&gt;<\/string>/);
    assert.throws(() => exportOptionsPlist({ teamId: "   ", destination: "upload" }), /team ID/);
  });
});

describe("archiveProblems", () => {
  const expected = {
    appName: "GOAT 2",
    scheme: "goat2",
    bundleId: "si.goat.goat2.mobile",
    buildNumber: "29866666",
  };
  const appBundle = {
    name: "GOAT2.app",
    bundleId: "si.goat.goat2.mobile",
    version: "29866666",
  };
  const widgetsBundle = {
    name: "ExpoWidgetsTarget.appex",
    bundleId: "si.goat.goat2.mobile.widgets",
    version: "29866666",
  };
  const sharingBundle = {
    name: "ShareExtension.appex",
    bundleId: "si.goat.goat2.mobile.sharing",
    version: "29866666",
  };
  const good: ArchiveFacts = {
    bundles: [appBundle, widgetsBundle, sharingBundle],
    embedded: {
      name: "GOAT 2",
      scheme: "goat2",
      ios: { bundleIdentifier: "si.goat.goat2.mobile" },
    },
  };

  it("accepts a valid GOAT 2 archive with widgets and sharing extensions", () => {
    assert.deepEqual(archiveProblems(good, expected), []);
  });

  it("rejects GOAT 1 identity collision", () => {
    assert.deepEqual(
      archiveProblems(
        {
          bundles: [
            { name: "GOAT.app", bundleId: "si.goat.mobile", version: "29866666" },
            { name: "ExpoWidgetsTarget.appex", bundleId: "si.goat.mobile.widgets", version: "29866666" },
          ],
          embedded: {
            name: "GOAT",
            scheme: "goat",
            ios: { bundleIdentifier: "si.goat.mobile" },
          },
        },
        expected,
      ),
      [
        "app bundle id is si.goat.mobile",
        "ExpoWidgetsTarget.appex bundle id is si.goat.mobile.widgets",
        "embedded name is GOAT",
        "embedded scheme is goat",
        "embedded bundle id is si.goat.mobile",
      ],
    );
  });

  it("rejects wrong extension bundle ID and mismatched embedded bundle ID", () => {
    assert.deepEqual(
      archiveProblems(
        {
          bundles: [
            appBundle,
            widgetsBundle,
            { name: "ShareExtension.appex", bundleId: "si.goat.mobile.sharing", version: "29866666" },
          ],
          embedded: {
            name: "GOAT 2",
            scheme: "goat2",
            ios: { bundleIdentifier: "si.goat.goat2.mobile.preview" },
          },
        },
        expected,
      ),
      [
        "ShareExtension.appex bundle id is si.goat.mobile.sharing",
        "embedded bundle id is si.goat.goat2.mobile.preview",
      ],
    );
  });

  it("rejects wrong build number and missing embedded config", () => {
    assert.deepEqual(
      archiveProblems(
        {
          bundles: [appBundle, { ...widgetsBundle, version: "1" }, sharingBundle],
          embedded: null,
        },
        expected,
      ),
      ["ExpoWidgetsTarget.appex has build 1", "the app has no embedded Expo config"],
    );
  });

  it("rejects mismatched embedded name and scheme", () => {
    assert.deepEqual(
      archiveProblems(
        {
          bundles: [appBundle, widgetsBundle, sharingBundle],
          embedded: {
            name: "GOAT 2 Preview",
            scheme: "goat2-preview",
            ios: { bundleIdentifier: "si.goat.goat2.mobile" },
          },
        },
        expected,
      ),
      ["embedded name is GOAT 2 Preview", "embedded scheme is goat2-preview"],
    );
  });
});

describe("MOBILE_APP_IDENTITY for GOAT 2", () => {
  it("exposes GOAT 2 production, preview, and development identities and default team ID", () => {
    assert.equal(DEFAULT_IOS_TEAM_ID, "U9ATA49N28");
    assert.equal(MOBILE_APP_IDENTITY.production.appName, "GOAT 2");
    assert.equal(MOBILE_APP_IDENTITY.production.scheme, "goat2");
    assert.equal(MOBILE_APP_IDENTITY.production.iosBundleIdentifier, "si.goat.goat2.mobile");
    assert.equal(MOBILE_APP_IDENTITY.production.xcodeName, "GOAT2");
    assert.equal(MOBILE_APP_IDENTITY.preview.appName, "GOAT 2 Preview");
    assert.equal(MOBILE_APP_IDENTITY.preview.scheme, "goat2-preview");
    assert.equal(MOBILE_APP_IDENTITY.preview.iosBundleIdentifier, "si.goat.goat2.mobile.preview");
    assert.equal(MOBILE_APP_IDENTITY.preview.xcodeName, "GOAT2Preview");
    assert.equal(MOBILE_APP_IDENTITY.development.scheme, "goat2-dev");
  });
});

describe("resolvePenChannel", () => {
  it("defaults to release when PEN_CHANNEL is unset or blank and accepts explicit release", () => {
    assert.equal(resolvePenChannel({}), "release");
    assert.equal(resolvePenChannel({ PEN_CHANNEL: "   " }), "release");
    assert.equal(resolvePenChannel({ PEN_CHANNEL: "release" }), "release");
    assert.equal(resolvePenChannel({ PEN_CHANNEL: " release " }), "release");
  });

  it("rejects non-release PEN_CHANNEL values with the exact rebuild command", () => {
    assert.throws(
      () => resolvePenChannel({ PEN_CHANNEL: "dev" }),
      /PEN_CHANNEL must be "release".*PEN_CHANNEL=release apps\/mobile\/modules\/goat-pen\/scripts\/build-pen-mobile\.sh ios/,
    );
  });
});

describe("assertGoatPenXcframework", () => {
  // assertGoatPenXcframework joins with the platform separator (backslashes on Windows).
  const vendorPath = (name: string) => NodePath.join("modules/goat-pen/ios/Vendor", name);

  it("returns the GoatPen.xcframework path when present with a release channel marker", () => {
    const resolved = assertGoatPenXcframework(
      "/repo/apps/mobile",
      (filePath) =>
        filePath.endsWith(vendorPath("GoatPen.xcframework")) || filePath.endsWith(vendorPath("GoatPen.channel")),
      () => "release\n",
    );
    assert.equal(resolved, NodePath.join("/repo/apps/mobile", vendorPath("GoatPen.xcframework")));
  });

  it("fails fast with the exact build command when GoatPen.xcframework is missing", () => {
    assert.throws(
      () => assertGoatPenXcframework("/repo/apps/mobile", () => false),
      /Missing GoatPen\.xcframework.*PEN_CHANNEL=release apps\/mobile\/modules\/goat-pen\/scripts\/build-pen-mobile\.sh ios/,
    );
  });

  it("fails fast when GoatPen.channel marker is missing beside GoatPen.xcframework", () => {
    assert.throws(
      () =>
        assertGoatPenXcframework("/repo/apps/mobile", (filePath) =>
          filePath.endsWith(vendorPath("GoatPen.xcframework")),
        ),
      /Missing GoatPen\.channel.*PEN_CHANNEL=release apps\/mobile\/modules\/goat-pen\/scripts\/build-pen-mobile\.sh ios/,
    );
  });

  it("fails fast when GoatPen.xcframework was built for the dev channel", () => {
    assert.throws(
      () =>
        assertGoatPenXcframework(
          "/repo/apps/mobile",
          (filePath) =>
            filePath.endsWith(vendorPath("GoatPen.xcframework")) || filePath.endsWith(vendorPath("GoatPen.channel")),
          () => "dev\n",
        ),
      /built for channel "dev".*PEN_CHANNEL=release apps\/mobile\/modules\/goat-pen\/scripts\/build-pen-mobile\.sh ios/,
    );
  });
});

describe("simulator Release signing (#4772)", () => {
  it("signs ad hoc with signing allowed, never CODE_SIGNING_ALLOWED=NO", () => {
    assert.ok(SIMULATOR_SIGNING_SETTINGS.includes("CODE_SIGNING_ALLOWED=YES"));
    assert.ok(SIMULATOR_SIGNING_SETTINGS.includes("CODE_SIGN_IDENTITY=-"));
    assert.ok(!SIMULATOR_SIGNING_SETTINGS.includes("CODE_SIGNING_ALLOWED=NO"));
  });

  /** A thin arm64 Mach-O with one __TEXT segment holding the given sections. */
  function machO(sections: ReadonlyArray<{ readonly name: string; readonly bytes: Uint8Array }>) {
    const commandSize = 72 + sections.length * 80;
    let offset = 32 + commandSize;
    const total = offset + sections.reduce((sum, section) => sum + section.bytes.length, 0);
    const file = new Uint8Array(total);
    const view = new DataView(file.buffer);
    const name = (at: number, value: string) => file.set(new TextEncoder().encode(value), at);
    view.setUint32(0, 0xfeedfacf, true);
    view.setUint32(4, 0x0100000c, true);
    view.setUint32(16, 1, true);
    view.setUint32(20, commandSize, true);
    view.setUint32(32, 0x19, true);
    view.setUint32(36, commandSize, true);
    name(40, "__TEXT");
    view.setUint32(32 + 64, sections.length, true);
    sections.forEach((section, index) => {
      const header = 32 + 72 + index * 80;
      name(header, section.name);
      name(header + 16, "__TEXT");
      view.setBigUint64(header + 40, BigInt(section.bytes.length), true);
      view.setUint32(header + 48, offset, true);
      file.set(section.bytes, offset);
      offset += section.bytes.length;
    });
    return file;
  }

  it("reads the simulated entitlements section of a thin and a fat Mach-O", () => {
    const plist = new TextEncoder().encode("<plist>entitlements</plist>");
    const thin = machO([
      { name: "__text", bytes: new Uint8Array([1, 2, 3]) },
      { name: "__entitlements", bytes: plist },
    ]);
    assert.deepEqual(readMachOSection(thin, "__TEXT", "__entitlements"), plist);
    assert.equal(readMachOSection(thin, "__TEXT", "__ents_der"), null);
    assert.equal(readMachOSection(machO([{ name: "__text", bytes: new Uint8Array([1]) }]), "__TEXT", "__entitlements"), null);

    const fat = new Uint8Array(64 + thin.length);
    const view = new DataView(fat.buffer);
    view.setUint32(0, 0xcafebabe, false);
    view.setUint32(4, 1, false);
    view.setUint32(8, 0x0100000c, false);
    view.setUint32(16, 64, false);
    view.setUint32(20, thin.length, false);
    fat.set(thin, 64);
    assert.deepEqual(readMachOSection(fat, "__TEXT", "__entitlements"), plist);
    assert.equal(readMachOSection(new Uint8Array([0, 1, 2, 3]), "__TEXT", "__entitlements"), null);
    // Truncated input answers null, never a RangeError.
    assert.equal(readMachOSection(fat.subarray(0, 8), "__TEXT", "__entitlements"), null);
    assert.equal(readMachOSection(thin.subarray(0, 40), "__TEXT", "__entitlements"), null);
    assert.equal(readMachOSection(thin.subarray(0, 120), "__TEXT", "__entitlements"), null);
  });

  it("refuses an app whose signature carries keychain-access-groups: the simulator will not launch it", () => {
    assert.deepEqual(
      simulatorAppProblems(
        {
          signature: xcodeSigned,
          verified: true,
          signedEntitlements: "<plist><dict><key>keychain-access-groups</key><array/></dict></plist>",
          simulatedEntitlements: { "keychain-access-groups": [bundleId] },
        },
        bundleId,
      ),
      ["the signature carries keychain-access-groups, so the simulator refuses to launch the app"],
    );
  });

  const xcodeSigned = "Executable=/x/GOAT2.app/GOAT2\nCodeDirectory v=20400 size=1 flags=0x2(adhoc) hashes=1+7\nSignature=adhoc\n";
  const bundleId = "si.goat.goat2.mobile";

  it("accepts an Xcode ad hoc signed app whose executable carries its keychain group", () => {
    assert.deepEqual(
      simulatorAppProblems(
        { signature: xcodeSigned, verified: true, signedEntitlements: "", simulatedEntitlements: { "keychain-access-groups": [bundleId] } },
        bundleId,
      ),
      [],
    );
    assert.deepEqual(
      simulatorAppProblems(
        { signature: xcodeSigned, verified: true, signedEntitlements: "", simulatedEntitlements: { "keychain-access-groups": [`ABCDE12345.${bundleId}`] } },
        bundleId,
      ),
      [],
    );
  });

  it("refuses the linker-signed app CODE_SIGNING_ALLOWED=NO produced, and unresolved or foreign groups", () => {
    const linkerSigned = "CodeDirectory v=20400 size=1 flags=0x20002(adhoc,linker-signed) hashes=1+0\nSignature=adhoc\n";
    assert.deepEqual(simulatorAppProblems({ signature: linkerSigned, verified: true, signedEntitlements: "", simulatedEntitlements: null }, bundleId), [
      "the app is only linker-signed: Xcode did not sign it with its entitlements",
      "the executable has no simulated entitlements section",
    ]);
    assert.equal(
      simulatorAppProblems(
        { signature: xcodeSigned, verified: true, signedEntitlements: "", simulatedEntitlements: { "keychain-access-groups": ["$(AppIdentifierPrefix)si.goat.goat2.mobile"] } },
        bundleId,
      ).length,
      1,
    );
    assert.equal(
      simulatorAppProblems(
        { signature: xcodeSigned, verified: true, signedEntitlements: "", simulatedEntitlements: { "keychain-access-groups": ["si.goat.goat2.mobile.preview"] } },
        bundleId,
      ).length,
      1,
    );
    assert.deepEqual(
      simulatorAppProblems(
        { signature: "Signature=Apple Development\n", verified: false, signedEntitlements: "", simulatedEntitlements: { "keychain-access-groups": [bundleId] } },
        bundleId,
      ),
      ["codesign --verify rejects the app or a bundle nested in it", "the app is not signed ad hoc"],
    );
  });
});

describe("planGoatPenRs", () => {
  const unavailable = () => ({ ok: false as const, reason: "Rust target(s) not installed: aarch64-apple-ios aarch64-apple-ios-sim." });
  const available = () => ({ ok: true as const });
  const unused = () => {
    throw new Error("preflight should not run");
  };

  it("links artifacts that match the sources without asking whether this Mac could build them", () => {
    assert.equal(planGoatPenRs({ mode: "auto", ready: true, preflight: unused }).action, "link");
    assert.equal(planGoatPenRs({ mode: "required", ready: true, preflight: unused }).action, "link");
  });

  it("builds missing or stale artifacts when this Mac has the Rust iOS targets and Xcode", () => {
    assert.equal(planGoatPenRs({ mode: "auto", ready: false, preflight: available }).action, "build");
    assert.equal(planGoatPenRs({ mode: "required", ready: false, preflight: available }).action, "build");
  });

  it("leaves goat-pen-rs out in auto mode when this Mac cannot build it, and says why", () => {
    const plan = planGoatPenRs({ mode: "auto", ready: false, preflight: unavailable });
    assert.equal(plan.action, "skip");
    assert.match(plan.message, /aarch64-apple-ios.*GOAT_MOBILE_REQUIRE_PEN_RS=1/);
  });

  it("fails in required mode when this Mac cannot build it", () => {
    assert.throws(
      () => planGoatPenRs({ mode: "required", ready: false, preflight: unavailable }),
      /goat-pen-rs is required \(GOAT_MOBILE_REQUIRE_PEN_RS=1\) but this Mac cannot build it: Rust target\(s\) not installed/,
    );
  });

  it("never links with GOAT_MOBILE_LINK_PEN_RS=0", () => {
    assert.deepEqual(planGoatPenRs({ mode: "off", ready: true, preflight: unused }), {
      action: "skip",
      message: "goat-pen-rs left out (GOAT_MOBILE_LINK_PEN_RS=0).",
    });
  });

  it("hands prebuild a strict link after a link or build and an explicit leave-out after a skip", () => {
    for (const action of ["link", "build"] as const) {
      assert.deepEqual(goatPenRsPrebuildSettings({ action, message: "" }), {
        GOAT_MOBILE_LINK_PEN_RS: undefined,
        GOAT_MOBILE_REQUIRE_PEN_RS: "1",
      });
    }
    assert.deepEqual(goatPenRsPrebuildSettings({ action: "skip", message: "" }), {
      GOAT_MOBILE_LINK_PEN_RS: "0",
      GOAT_MOBILE_REQUIRE_PEN_RS: undefined,
    });
  });
});
