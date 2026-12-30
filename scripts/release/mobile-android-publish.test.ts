import * as NodeAssert from "node:assert/strict";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import {
  AndroidPublishError,
  formatSha256Sums,
  createMobileReleaseManifest,
  generateAndroidFeed,
  normalizeCertificateSha256,
  renderAndroidFeed,
  publishAndroidBundle,
  promotePlayTrack,
  validatePlayTrackTransition,
  verifyAndroidArtifacts,
  verifyFfiManifest,
  writeFfiManifest,
  writeSha256Sums,
} from "./mobile-android-publish.ts";

const SHA = "a".repeat(40);
const CERT = "b".repeat(64);
const NIGHTLY_TAG = "goat2-native-android-v1.2.3-nightly.20261226.1";
const STABLE_TAG = "goat2-android-v1.2.3";
const refused = (pattern: RegExp) => (error: unknown): boolean => error instanceof AndroidPublishError && pattern.test(error.message);

describe("Android checksum and FFI manifests", () => {
  it("accepts the iOS layout that build-goat-pen-rs.sh writes and sync-goat-client-core.sh reads", async () => {
    const dir = await mkdtemp(join(tmpdir(), "goat2-mobile-release-"));
    try {
      const { mkdir } = await import("node:fs/promises");
      for (const slice of ["ios-arm64", "ios-arm64-simulator"]) {
        await mkdir(join(dir, "GoatClientCoreFFI.xcframework", slice), { recursive: true });
        await writeFile(join(dir, "GoatClientCoreFFI.xcframework", slice, "libGoatClientCoreFFI.a"), slice);
      }
      await writeFile(join(dir, "GoatClientCore.swift"), "swift");
      const abis = ["ios-arm64", "ios-arm64-simulator"];
      await writeFfiManifest({ directory: dir, sourceSha: SHA, platform: "ios", runId: "7", abis });
      NodeAssert.equal((await verifyFfiManifest(dir, { sourceSha: SHA, platform: "ios", runId: "7", abis })).artifacts.length, 3);
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });

  it("writes deterministic sorted checksums and verifies FFI bytes against an exact SHA", async () => {
    const dir = await mkdtemp(join(tmpdir(), "goat2-mobile-release-"));
    try {
      await writeFile(join(dir, "z.bin"), "z");
      await writeFile(join(dir, "a.bin"), "a");
      const sums = await writeSha256Sums(dir);
      NodeAssert.deepEqual(sums.entries.map((entry) => entry.name), ["a.bin", "z.bin"]);
      NodeAssert.equal(await readFile(join(dir, "SHA256SUMS"), "utf8"), sums.contents);
      const ffiDir = join(dir, "ffi");
      const { mkdir } = await import("node:fs/promises");
      await mkdir(ffiDir);
      await mkdir(join(ffiDir, "jniLibs/arm64-v8a"), { recursive: true });
      await mkdir(join(ffiDir, "jniLibs/x86_64"), { recursive: true });
      await mkdir(join(ffiDir, "bindings/expo/modules/goatpenrs/core"), { recursive: true });
      await writeFile(join(ffiDir, "jniLibs/arm64-v8a/libgoat2_client_ffi.so"), "ffi-arm");
      await writeFile(join(ffiDir, "jniLibs/x86_64/libgoat2_client_ffi.so"), "ffi-x86");
      await writeFile(join(ffiDir, "bindings/expo/modules/goatpenrs/core/goat_client_core.kt"), "bindings");
      await writeFfiManifest({ directory: ffiDir, sourceSha: SHA, platform: "android", abis: ["arm64-v8a", "x86_64"] });
      NodeAssert.equal((await verifyFfiManifest(ffiDir, { sourceSha: SHA, platform: "android", abis: ["arm64-v8a", "x86_64"] })).sourceSha, SHA);
      await writeFile(join(ffiDir, "jniLibs/arm64-v8a/libgoat2_client_ffi.so"), "tampered");
      await NodeAssert.rejects(verifyFfiManifest(ffiDir, { sourceSha: SHA, platform: "android", abis: ["arm64-v8a", "x86_64"] }), refused(/mismatch|failed manifest/u));
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });

  it("normalizes certificate fingerprints and rejects malformed checksum rows", () => {
    NodeAssert.equal(normalizeCertificateSha256(CERT.match(/.{2}/gu)!.join(":")), CERT);
    NodeAssert.equal(formatSha256Sums([{ name: "b", sha256: "b".repeat(64) }, { name: "a", sha256: "a".repeat(64) }]), `${"a".repeat(64)}  a\n${"b".repeat(64)}  b\n`);
    NodeAssert.throws(() => formatSha256Sums([{ name: "a", sha256: "a".repeat(64) }, { name: "a", sha256: "a".repeat(64) }]), refused(/duplicate/u));
  });
});

describe("signed Android artifact verification", () => {
  it("checks channel artifact type, package, version and signing certificate", async () => {
    const dir = await mkdtemp(join(tmpdir(), "goat2-mobile-artifact-"));
    try {
      const apk = join(dir, "app-universal.apk");
      const aab = join(dir, "app.aab");
      await writeFile(apk, "apk");
      await writeFile(aab, "aab");
      const inspect = async (path: string) => ({ applicationId: path.endsWith(".apk") ? "si.goat.goat2.native" : "si.goat.goat2.mobile", versionCode: 2, certificateSha256: CERT });
      const artifacts = await verifyAndroidArtifacts({ channel: "nightly", paths: [apk], expectedCertificateSha256: CERT, versionCode: 2, inspector: inspect });
      NodeAssert.equal(artifacts[0]?.name, "app-universal.apk");
      await NodeAssert.rejects(verifyAndroidArtifacts({ channel: "stable", paths: [apk], expectedCertificateSha256: CERT, versionCode: 2, inspector: inspect }), refused(/not a aab/u));
      await NodeAssert.rejects(verifyAndroidArtifacts({ channel: "nightly", paths: [aab], expectedCertificateSha256: CERT, versionCode: 2, inspector: inspect }), refused(/not a apk/u));
      await NodeAssert.rejects(verifyAndroidArtifacts({ channel: "nightly", paths: [apk], expectedCertificateSha256: CERT, versionCode: 3, inspector: inspect }), refused(/versionCode/u));
      await NodeAssert.rejects(verifyAndroidArtifacts({ channel: "nightly", paths: [apk], expectedCertificateSha256: "c".repeat(64), versionCode: 2, inspector: inspect }), refused(/certificate/u));
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });
});

describe("Android feeds and Play track promotion", () => {
  it("renders channel feeds with monotonic serials and exact source SHA", () => {
    const previous = JSON.stringify({ serial: 4 });
    const feed = generateAndroidFeed({ channel: "nightly", serial: 5, previous, tag: NIGHTLY_TAG, sourceSha: SHA, version: "1.2.3", versionCode: 2, ffiManifestSha256: "d".repeat(64), sha256sumsUrl: "https://example.invalid/SHA256SUMS", artifacts: [{ name: "app.apk", url: "https://example.invalid/app.apk", sha256: "c".repeat(64) }] });
    NodeAssert.deepEqual([feed.serial, feed.channel, feed.applicationId], [5, "nightly", "si.goat.goat2.native"]);
    NodeAssert.throws(() => generateAndroidFeed({ channel: "nightly", serial: 4, previous, tag: NIGHTLY_TAG, sourceSha: SHA, version: "1.2.3", versionCode: 2, ffiManifestSha256: "d".repeat(64), sha256sumsUrl: "https://example.invalid/SHA256SUMS", artifacts: [{ name: "app.apk", url: "https://example.invalid/app.apk", sha256: "c".repeat(64) }] }), refused(/monotonically/u));
    NodeAssert.throws(() => generateAndroidFeed({ channel: "stable", serial: 5, tag: NIGHTLY_TAG, sourceSha: SHA, version: "1.2.3", versionCode: 2, ffiManifestSha256: "d".repeat(64), sha256sumsUrl: "https://example.invalid/SHA256SUMS", artifacts: [{ name: "app.aab", url: "https://example.invalid/app.aab", sha256: "c".repeat(64) }] }), /stable Android/u);
    NodeAssert.equal(generateAndroidFeed({ channel: "stable", serial: 1, tag: STABLE_TAG, sourceSha: SHA, version: "1.2.3", versionCode: 2, ffiManifestSha256: "d".repeat(64), sha256sumsUrl: "https://example.invalid/SHA256SUMS", artifacts: [{ name: "app.aab", url: "https://example.invalid/app.aab", sha256: "c".repeat(64) }] }).applicationId, "si.goat.goat2.mobile");
    const same = generateAndroidFeed({ channel: "nightly", serial: 5, tag: NIGHTLY_TAG, sourceSha: SHA, version: "1.2.3", versionCode: 2, ffiManifestSha256: "d".repeat(64), sha256sumsUrl: "https://example.invalid/SHA256SUMS", artifacts: [{ name: "app.apk", url: "https://example.invalid/app.apk", sha256: "c".repeat(64) }] });
    NodeAssert.deepEqual(generateAndroidFeed({ ...same, previous: renderAndroidFeed(same) }), same);
  });

  it("only promotes one step at a time and defaults to no mutation", async () => {
    NodeAssert.doesNotThrow(() => validatePlayTrackTransition("internal", "alpha"));
    NodeAssert.throws(() => validatePlayTrackTransition("internal", "production"), refused(/next track/u));
    const calls: string[] = [];
    const tracks = new Map<string, number[]>([["internal", [2]], ["alpha", []]]);
    const client = { getTrackVersionCodes: async (track: string) => { calls.push(`get:${track}`); return tracks.get(track) ?? []; }, setTrackVersionCode: async (track: string, versionCode: number) => { calls.push(`set:${track}:${versionCode}`); tracks.set(track, [versionCode]); } };
    NodeAssert.deepEqual(await promotePlayTrack({ channel: "stable", from: "internal", to: "alpha", versionCode: 2, client }), { outcome: "would_promote", versionCode: 2 });
    NodeAssert.deepEqual(calls, []);
    NodeAssert.deepEqual(await promotePlayTrack({ channel: "stable", from: "internal", to: "alpha", versionCode: 2, dryRun: false, client }), { outcome: "promoted", versionCode: 2 });
    NodeAssert.deepEqual(calls, ["get:internal", "set:alpha:2", "get:alpha"]);
    await NodeAssert.rejects(promotePlayTrack({ channel: "nightly", from: "internal", to: "alpha", versionCode: 2, client }), refused(/only available for stable/u));
  });

  it("keeps Play upload dry-run side effect free and publishes an existing AAB once", async () => {
    const calls: string[] = [];
    const client = {
      uploadBundle: async (path: string) => { calls.push(`upload:${path}`); return { versionCode: 2 }; },
      setTrackVersionCode: async (track: "internal" | "alpha", versionCode: number) => { calls.push(`track:${track}:${versionCode}`); },
      commit: async () => { calls.push("commit"); },
    };
    NodeAssert.deepEqual(await publishAndroidBundle({ channel: "stable", artifactPath: "app.aab", versionCode: 2, playTrack: "internal", client }), { outcome: "would_publish", versionCode: 2, playTrack: "internal" });
    NodeAssert.deepEqual(calls, []);
    NodeAssert.deepEqual(await publishAndroidBundle({ channel: "stable", artifactPath: "app.aab", versionCode: 2, playTrack: "internal", dryRun: false, client }), { outcome: "published", versionCode: 2, playTrack: "internal" });
    NodeAssert.deepEqual(calls, ["upload:app.aab", "track:internal:2", "commit"]);
    await NodeAssert.rejects(publishAndroidBundle({ channel: "stable", artifactPath: "app.apk", versionCode: 2, playTrack: "none", dryRun: false, client }), refused(/signed AAB/u));
  });

  it("binds the published Nightly manifest to its producer run and source SHA", () => {
    const manifest = createMobileReleaseManifest({ channel: "nightly", tag: NIGHTLY_TAG, sourceSha: SHA, runId: "42", version: "1.2.3", versionCode: 2, ffiManifestSha256: "d".repeat(64), artifacts: [{ name: "app.apk", url: "https://example.invalid/app.apk", sha256: "c".repeat(64) }] });
    NodeAssert.deepEqual([manifest.runId, manifest.sourceSha, manifest.applicationId], ["42", SHA, "si.goat.goat2.native"]);
    NodeAssert.throws(() => createMobileReleaseManifest({ channel: "nightly", tag: NIGHTLY_TAG, sourceSha: SHA, runId: "0", version: "1.2.3", versionCode: 2, ffiManifestSha256: "d".repeat(64), artifacts: [] }), refused(/runId/u));
  });
});
