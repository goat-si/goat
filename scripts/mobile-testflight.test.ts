import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  DEFAULT_IOS_TEAM_ID,
  MOBILE_APP_IDENTITY,
} from "../packages/v1/shared/src/mobileAppIdentity.ts";

import {
  apiKeyArgs,
  archiveProblems,
  assertGoatPenXcframework,
  exportOptionsPlist,
  parseOptions,
  readMachOSection,
  resolvePenChannel,
  SIMULATOR_SIGNING_SETTINGS,
  simulatorAppProblems,
  type ArchiveFacts,
} from "./mobile-testflight.ts";

describe("parseOptions", () => {
  it("uploads production with an epoch-minute build number by default", () => {
    assert.deepEqual(parseOptions([], 1_792_000_000_000), {
      variant: "production",
      buildNumber: "29866666",
      mode: "upload",
      dryRun: false,
    });
  });

  it("parses variant, simulator, export-only, dry-run, and explicit build number flags", () => {
    assert.deepEqual(parseOptions(["--variant", "preview", "--dry-run", "--build-number", "42"]), {
      variant: "preview",
      buildNumber: "42",
      mode: "upload",
      dryRun: true,
    });
    assert.deepEqual(parseOptions(["--simulator"], 1_792_000_000_000), {
      variant: "production",
      buildNumber: "29866666",
      mode: "simulator",
      dryRun: false,
    });
    assert.deepEqual(parseOptions(["--export-only"], 1_792_000_000_000), {
      variant: "production",
      buildNumber: "29866666",
      mode: "export",
      dryRun: false,
    });
  });

  it("rejects invalid build numbers, disallowed variants, and unknown arguments", () => {
    assert.throws(() => parseOptions(["--build-number", "0"]), /positive integer/);
    assert.throws(() => parseOptions(["--build-number", "1.2"]), /positive integer/);
    assert.throws(() => parseOptions(["--build-number"]), /positive integer/);
    assert.throws(() => parseOptions(["--variant", "development"]), /production or preview/);
    assert.throws(() => parseOptions(["--unknown-flag"]), /Unknown argument --unknown-flag/);
  });
});

describe("apiKeyArgs", () => {
  it("returns null when no App Store Connect API key is configured", () => {
    assert.equal(apiKeyArgs({}), null);
  });

  it("returns full xcodebuild authentication flags when all three variables are set", () => {
    assert.deepEqual(
      apiKeyArgs({
        ASC_KEY_PATH: " /keys/AuthKey_ABC123.p8 ",
        ASC_KEY_ID: " ABC123 ",
        ASC_ISSUER_ID: " 11111111-2222-3333-4444-555555555555 ",
      }),
      [
        "-authenticationKeyPath",
        "/keys/AuthKey_ABC123.p8",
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
  it("returns the GoatPen.xcframework path when present with a release channel marker", () => {
    const resolved = assertGoatPenXcframework(
      "/repo/apps/mobile",
      (filePath) =>
        filePath.endsWith("modules/goat-pen/ios/Vendor/GoatPen.xcframework") ||
        filePath.endsWith("modules/goat-pen/ios/Vendor/GoatPen.channel"),
      () => "release\n",
    );
    assert.equal(resolved, "/repo/apps/mobile/modules/goat-pen/ios/Vendor/GoatPen.xcframework");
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
          filePath.endsWith("modules/goat-pen/ios/Vendor/GoatPen.xcframework"),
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
            filePath.endsWith("modules/goat-pen/ios/Vendor/GoatPen.xcframework") ||
            filePath.endsWith("modules/goat-pen/ios/Vendor/GoatPen.channel"),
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
