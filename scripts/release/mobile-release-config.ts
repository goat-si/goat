#!/usr/bin/env node
/** The single source of truth for the two native mobile release identities. */

import NodeProcess from "node:process";

export type MobileReleaseChannel = "nightly" | "stable";
export type AndroidArtifactType = "apk" | "aab";

export const RN_VERSION_CODE_FLOOR = 1;
export const MOBILE_RELEASE_TAG_PATTERNS: Readonly<Record<MobileReleaseChannel, RegExp>> = {
  nightly: /^goat2-native-android-v(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)-nightly\.\d{8}\.(?:0|[1-9]\d*)$/u,
  stable: /^goat2-android-v(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)$/u,
};
export const NIGHTLY_TAG_PATTERN = MOBILE_RELEASE_TAG_PATTERNS.nightly;

export interface MobileReleaseConfig {
  readonly channel: MobileReleaseChannel;
  readonly ios: {
    readonly scheme: string;
    readonly xcconfig: string;
    readonly bundleId: string;
    readonly ascAppId: string;
    readonly defaultTestFlightGroup: string;
  };
  readonly android: {
    readonly flavor: "preview" | "production";
    readonly applicationId: string;
    readonly artifactType: AndroidArtifactType;
    readonly tagPrefix: string;
    readonly feedPath: "feeds/android-nightly.json" | "feeds/android-latest.json";
    readonly ffiArtifactPrefix: string;
    readonly signingCertificateEnv: string;
    readonly playTracks: readonly ("none" | "internal" | "alpha" | "production")[];
  };
}

const CONFIGS: Readonly<Record<MobileReleaseChannel, MobileReleaseConfig>> = Object.freeze({
  nightly: Object.freeze({
    channel: "nightly",
    ios: Object.freeze({
      scheme: "GOAT2Native",
      xcconfig: "Preview.xcconfig",
      bundleId: "si.goat.goat2.native",
      ascAppId: "6849753575",
      defaultTestFlightGroup: "GOAT 2 Native Beta",
    }),
    android: Object.freeze({
      flavor: "preview",
      applicationId: "si.goat.goat2.native",
      artifactType: "apk",
      tagPrefix: "goat2-native-android-v",
      feedPath: "feeds/android-nightly.json",
      ffiArtifactPrefix: "mobile-ffi-android-",
      signingCertificateEnv: "GOAT_ANDROID_NIGHTLY_CERT_SHA256",
      playTracks: ["none"] as const,
    }),
  }),
  stable: Object.freeze({
    channel: "stable",
    ios: Object.freeze({
      scheme: "GOAT2ProductionCutover",
      xcconfig: "ProductionCutover.xcconfig",
      bundleId: "si.goat.goat2.mobile",
      ascAppId: "6841968709",
      defaultTestFlightGroup: "GOAT 2 Beta",
    }),
    android: Object.freeze({
      flavor: "production",
      applicationId: "si.goat.goat2.mobile",
      artifactType: "aab",
      tagPrefix: "goat2-android-v",
      feedPath: "feeds/android-latest.json",
      ffiArtifactPrefix: "mobile-ffi-android-",
      signingCertificateEnv: "GOAT_ANDROID_STABLE_CERT_SHA256",
      playTracks: ["none", "internal", "alpha", "production"] as const,
    }),
  }),
});

export class MobileReleaseConfigError extends Error {
  override readonly name = "MobileReleaseConfigError";
}

function refuse(message: string): never {
  throw new MobileReleaseConfigError(message);
}

export function getMobileReleaseConfig(channel: unknown): MobileReleaseConfig {
  if (channel !== "nightly" && channel !== "stable") refuse(`channel must be nightly or stable, got ${JSON.stringify(channel)}.`);
  return CONFIGS[channel];
}

export function validateShaPin(value: unknown, label = "commit SHA"): string {
  if (typeof value !== "string" || !/^[0-9a-f]{40}$/u.test(value)) refuse(`${label} must be exactly 40 lowercase hexadecimal characters.`);
  return value;
}

export function validateVersionCode(value: unknown, rnVersionCodeFloor = RN_VERSION_CODE_FLOOR): number {
  const number = typeof value === "number" ? value : typeof value === "string" && /^\d+$/u.test(value) ? Number(value) : NaN;
  if (!Number.isSafeInteger(number) || number <= rnVersionCodeFloor) {
    refuse(`versionCode must be a safe integer greater than the RN floor ${rnVersionCodeFloor}.`);
  }
  return number;
}

export function validateWorkflowRunId(value: unknown): string | undefined {
  if (value === undefined || value === null || value === "") return undefined;
  if (typeof value !== "string" || !/^[1-9]\d*$/u.test(value)) refuse("ffi_run_id must be a positive numeric GitHub Actions run ID.");
  return value;
}

export function validateAndroidTag(channel: MobileReleaseChannel, tag: unknown): string {
  if (typeof tag !== "string" || !MOBILE_RELEASE_TAG_PATTERNS[channel].test(tag)) {
    refuse(`tag does not match the ${channel} Android release tag family.`);
  }
  return tag;
}

export function validateSourceNightlyTag(channel: MobileReleaseChannel, sourceNightlyTag: unknown): string | undefined {
  if (sourceNightlyTag === undefined || sourceNightlyTag === null || sourceNightlyTag === "") return undefined;
  if (channel !== "stable") refuse("source_nightly_tag is only valid for stable releases.");
  if (typeof sourceNightlyTag !== "string" || !NIGHTLY_TAG_PATTERN.test(sourceNightlyTag)) {
    refuse("source_nightly_tag must be a goat2-native-android-v<version>-nightly.<date>.<n> tag.");
  }
  return sourceNightlyTag;
}

/** Reads "aapt2 dump badging" (APK) and "bundletool dump manifest" (AAB) output. */
export function parsePackageIdentity(output: string): { readonly applicationId: string; readonly versionCode: number } | null {
  const applicationId = /^package: name='([\w.]+)'|<manifest\b[^>]*\spackage="([\w.]+)"/mu.exec(output);
  const versionCode = /^package: [^\n]*\sversionCode='(\d+)'|<manifest\b[^>]*\sandroid:versionCode="(\d+)"/mu.exec(output);
  const id = applicationId?.[1] ?? applicationId?.[2], code = versionCode?.[1] ?? versionCode?.[2];
  return id === undefined || code === undefined ? null : { applicationId: id, versionCode: Number(code) };
}

export interface MobileReleaseIdentityInput {
  readonly channel: unknown;
  readonly tag?: unknown;
  readonly sourceNightlyTag?: unknown;
  readonly sourceSha?: unknown;
  readonly versionCode?: unknown;
  readonly ffiRunId?: unknown;
  readonly bundleId?: unknown;
  readonly applicationId?: unknown;
}

export function validateMobileReleaseIdentity(input: MobileReleaseIdentityInput): MobileReleaseConfig {
  const config = getMobileReleaseConfig(input.channel);
  if (input.tag !== undefined) validateAndroidTag(config.channel, input.tag);
  const sourceNightlyTag = validateSourceNightlyTag(config.channel, input.sourceNightlyTag);
  if (input.sourceSha !== undefined) validateShaPin(input.sourceSha, "source SHA");
  if (sourceNightlyTag !== undefined) validateShaPin(input.sourceSha, "source SHA");
  if (input.versionCode !== undefined) validateVersionCode(input.versionCode);
  validateWorkflowRunId(input.ffiRunId);
  if (input.bundleId !== undefined && input.bundleId !== config.ios.bundleId) {
    refuse(`bundle ID ${JSON.stringify(input.bundleId)} belongs to another mobile channel.`);
  }
  if (input.applicationId !== undefined && input.applicationId !== config.android.applicationId) {
    refuse(`application ID ${JSON.stringify(input.applicationId)} belongs to another mobile channel.`);
  }
  return config;
}

export function sourceShaForStablePromotion(channel: MobileReleaseChannel, sourceNightlyTag: unknown, sourceSha: unknown): string | undefined {
  const tag = validateSourceNightlyTag(channel, sourceNightlyTag);
  if (tag === undefined) return undefined;
  return validateShaPin(sourceSha, "source SHA");
}

function requiredEnvironment(name: string): string {
  const value = NodeProcess.env[name]?.trim();
  if (!value) refuse(`${name} is required.`);
  return value;
}

function main(argv: readonly string[]): void {
  const [command] = argv;
  if (command !== "validate") refuse("Use validate.");
  const config = validateMobileReleaseIdentity({
    channel: requiredEnvironment("MOBILE_RELEASE_CHANNEL"),
    tag: NodeProcess.env["MOBILE_RELEASE_TAG"],
    sourceNightlyTag: NodeProcess.env["MOBILE_SOURCE_NIGHTLY_TAG"],
    sourceSha: NodeProcess.env["MOBILE_SOURCE_SHA"],
    versionCode: NodeProcess.env["MOBILE_VERSION_CODE"],
    bundleId: NodeProcess.env["MOBILE_BUNDLE_ID"],
    applicationId: NodeProcess.env["MOBILE_APPLICATION_ID"],
    ffiRunId: NodeProcess.env["MOBILE_FFI_RUN_ID"],
  });
  NodeProcess.stdout.write(JSON.stringify(config) + "\n");
}

if (NodeProcess.argv[1] && import.meta.url === new URL(NodeProcess.argv[1], "file:").href) {
  try {
    main(NodeProcess.argv.slice(2));
  } catch (error: unknown) {
    NodeProcess.stderr.write(`::error::${error instanceof MobileReleaseConfigError ? error.message : "mobile release validation stopped"}\n`);
    NodeProcess.exitCode = 1;
  }
}
