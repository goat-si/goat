import * as NodeAssert from "node:assert/strict";
import * as NodeChild from "node:child_process";
import * as NodeFS from "node:fs";
import { describe, it } from "node:test";
import {
  getMobileReleaseConfig,
  MobileReleaseConfigError,
  parsePackageIdentity,
  sourceShaForStablePromotion,
  validateAndroidTag,
  validateMobileReleaseIdentity,
  validateShaPin,
  validateSourceNightlyTag,
  validateVersionCode,
  validateWorkflowRunId,
} from "./mobile-release-config.ts";

const SHA = "a".repeat(40);
const NIGHTLY_TAG = "goat2-native-android-v1.2.3-nightly.20261226.1";
const STABLE_TAG = "goat2-android-v1.2.3";
const refused = (pattern: RegExp) => (error: unknown): boolean => error instanceof MobileReleaseConfigError && pattern.test(error.message);

describe("mobile release channel mapping", () => {
  it("maps the two public channels to their exact native identities", () => {
    NodeAssert.deepEqual(getMobileReleaseConfig("nightly"), {
      channel: "nightly",
      ios: { scheme: "GOAT2Native", xcconfig: "Preview.xcconfig", bundleId: "si.goat.goat2.native", ascAppId: "6849753575", defaultTestFlightGroup: "GOAT 2 Native Beta" },
      android: { flavor: "preview", applicationId: "si.goat.goat2.native", artifactType: "apk", tagPrefix: "goat2-native-android-v", feedPath: "feeds/android-nightly.json", ffiArtifactPrefix: "mobile-ffi-android-", signingCertificateEnv: "GOAT_ANDROID_NIGHTLY_CERT_SHA256", playTracks: ["none"] },
    });
    NodeAssert.equal(getMobileReleaseConfig("stable").ios.ascAppId, "6841968709");
    NodeAssert.equal(getMobileReleaseConfig("stable").android.applicationId, "si.goat.goat2.mobile");
  });

  it("rejects unknown channels and cross-channel identities", () => {
    NodeAssert.throws(() => getMobileReleaseConfig("preview"), refused(/nightly or stable/u));
    NodeAssert.throws(() => validateMobileReleaseIdentity({ channel: "stable", applicationId: "si.goat.goat2.native" }), refused(/another mobile channel/u));
    NodeAssert.throws(() => validateMobileReleaseIdentity({ channel: "nightly", bundleId: "si.goat.goat2.mobile" }), refused(/another mobile channel/u));
  });
});

describe("mobile release validation", () => {
  it("requires an exact pinned SHA and a version code above the RN floor", () => {
    NodeAssert.equal(validateShaPin(SHA), SHA);
    NodeAssert.equal(validateVersionCode("2"), 2);
    for (const sha of ["A".repeat(40), "a".repeat(39), "a".repeat(41), "not-a-sha"]) {
      NodeAssert.throws(() => validateShaPin(sha), refused(/40 lowercase/u), sha);
    }
    for (const value of [0, 1, "1", "1.5", Number.MAX_SAFE_INTEGER + 1]) {
      NodeAssert.throws(() => validateVersionCode(value), refused(/greater than the RN floor/u), String(value));
    }
  });

  it("accepts only a positive numeric FFI workflow run ID", () => {
    NodeAssert.equal(validateWorkflowRunId("42"), "42");
    NodeAssert.equal(validateWorkflowRunId(""), undefined);
    NodeAssert.throws(() => validateWorkflowRunId("0"), refused(/positive numeric/u));
    NodeAssert.throws(() => validateWorkflowRunId("run-42"), refused(/positive numeric/u));
  });

  it("keeps Android tag families channel-specific", () => {
    NodeAssert.equal(validateAndroidTag("nightly", NIGHTLY_TAG), NIGHTLY_TAG);
    NodeAssert.equal(validateAndroidTag("stable", STABLE_TAG), STABLE_TAG);
    NodeAssert.throws(() => validateAndroidTag("stable", NIGHTLY_TAG), refused(/stable Android/u));
    NodeAssert.throws(() => validateAndroidTag("nightly", STABLE_TAG), refused(/nightly Android/u));
  });

  it("allows source Nightly provenance only on Stable and pins its SHA", () => {
    NodeAssert.equal(validateSourceNightlyTag("stable", NIGHTLY_TAG), NIGHTLY_TAG);
    NodeAssert.equal(sourceShaForStablePromotion("stable", NIGHTLY_TAG, SHA), SHA);
    NodeAssert.throws(() => validateMobileReleaseIdentity({ channel: "stable", sourceNightlyTag: NIGHTLY_TAG }), refused(/source SHA/u));
    NodeAssert.throws(() => validateSourceNightlyTag("nightly", NIGHTLY_TAG), refused(/only valid for stable/u));
    NodeAssert.throws(() => validateSourceNightlyTag("stable", "goat2-ios-v1.0.0-b1"), refused(/source_nightly_tag/u));
    NodeAssert.throws(() => sourceShaForStablePromotion("stable", NIGHTLY_TAG, "drift"), refused(/40 lowercase/u));
  });

  it("reads the package and version code from aapt2 and bundletool output", () => {
    const expected = { applicationId: "si.goat.goat2.native", versionCode: 102 };
    NodeAssert.deepEqual(parsePackageIdentity("package: name='si.goat.goat2.native' versionCode='102' versionName='1.2.3' compileSdkVersion='36'\nminSdkVersion:'24'\n"), expected);
    NodeAssert.deepEqual(parsePackageIdentity('<manifest xmlns:android="http://schemas.android.com/apk/res/android" android:versionCode="102" package="si.goat.goat2.native">'), expected);
    NodeAssert.equal(parsePackageIdentity("package: name='si.goat.goat2.native'"), null);
  });

  it("runs the CLI with environment input and emits only the selected mapping", () => {
    const run = NodeChild.spawnSync(process.execPath, ["scripts/release/mobile-release-config.ts", "validate"], {
      encoding: "utf8",
      env: { PATH: process.env["PATH"], MOBILE_RELEASE_CHANNEL: "nightly", MOBILE_RELEASE_TAG: NIGHTLY_TAG, MOBILE_SOURCE_SHA: SHA, MOBILE_VERSION_CODE: "2" },
    });
    NodeAssert.equal(run.status, 0, run.stderr);
    NodeAssert.equal(JSON.parse(run.stdout).android.applicationId, "si.goat.goat2.native");
  });
});

describe("manual release workflow contract", () => {
  it("keeps both workflows manual, pinned, channel-aware and dry-run by default", () => {
    for (const path of [".github/workflows/mobile-ios-release.yml", ".github/workflows/mobile-android-release.yml"]) {
      const workflow = NodeFS.readFileSync(path, "utf8");
      NodeAssert.match(workflow, /workflow_dispatch:/u);
      NodeAssert.match(workflow, /channel:[\s\S]*options: \[nightly, stable\]/u);
      NodeAssert.match(workflow, /\n      sha:\n[\s\S]*source_nightly_tag:/u);
      NodeAssert.match(workflow, /ffi_run_id:/u);
      NodeAssert.match(workflow, /dry_run:[\s\S]*default: true/u);
      for (const action of workflow.matchAll(/uses: (\S+)/gu)) NodeAssert.match(action[1] ?? "", /^\.\/|@[0-9a-f]{40}$/u);
      for (const shell of workflow.matchAll(/\n\s+run: \|\n((?:\s{10,}.*\n|\n)+)/gu)) NodeAssert.doesNotMatch(shell[1] ?? "", /\$\{\{/u);
    }
  });
});
