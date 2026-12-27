#!/usr/bin/env node
/** Verify, checksum, feed and publish the signed Android mobile release artifacts. */

import { createHash } from "node:crypto";
import { execFile as execFileCallback } from "node:child_process";
import { readdir, readFile, stat, writeFile } from "node:fs/promises";
import { basename, relative, resolve, sep } from "node:path";
import NodeProcess from "node:process";
import { promisify } from "node:util";
import {
  getMobileReleaseConfig,
  validateAndroidTag,
  validateShaPin,
  validateSourceNightlyTag,
  validateVersionCode,
  type MobileReleaseChannel,
} from "./mobile-release-config.ts";

export class AndroidPublishError extends Error {
  override readonly name = "AndroidPublishError";
}

function refuse(message: string): never {
  throw new AndroidPublishError(message);
}

type Json = null | boolean | number | string | readonly Json[] | { readonly [key: string]: Json };

function object(value: Json, what: string): { readonly [key: string]: Json } {
  if (typeof value !== "object" || value === null || Array.isArray(value)) refuse(`${what} must be a JSON object.`);
  return value as { readonly [key: string]: Json };
}

function text(value: Json | undefined, what: string): string {
  if (typeof value !== "string" || value === "") refuse(`${what} must be a non-empty string.`);
  return value;
}

function integer(value: Json | undefined, what: string): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value)) refuse(`${what} must be a safe integer.`);
  return value;
}

export interface AndroidArtifactInspection {
  readonly applicationId: string;
  readonly versionCode: number;
  readonly certificateSha256: string;
}

export interface AndroidArtifact {
  readonly path: string;
  readonly name: string;
  readonly sha256: string;
  readonly size: number;
  readonly inspection: AndroidArtifactInspection;
}

export type AndroidArtifactInspector = (path: string) => Promise<AndroidArtifactInspection>;

function normalizedFingerprint(value: string): string {
  const normalized = value.replace(/[\s:]/gu, "").toLowerCase();
  if (!/^[0-9a-f]{64}$/u.test(normalized)) refuse("signing certificate SHA-256 must be 64 hexadecimal characters.");
  return normalized;
}

export function normalizeCertificateSha256(value: string): string {
  return normalizedFingerprint(value);
}

async function hashFile(path: string): Promise<{ readonly sha256: string; readonly size: number }> {
  const bytes = await readFile(path);
  return { sha256: createHash("sha256").update(bytes).digest("hex"), size: bytes.byteLength };
}

export interface Sha256SumEntry {
  readonly name: string;
  readonly sha256: string;
}

export function formatSha256Sums(entries: readonly Sha256SumEntry[]): string {
  const names = new Set<string>();
  return [...entries].sort((a, b) => a.name.localeCompare(b.name)).map((entry) => {
    if (names.has(entry.name)) refuse(`SHA256SUMS has duplicate artifact ${entry.name}.`);
    names.add(entry.name);
    if (!/^[0-9a-f]{64}$/u.test(entry.sha256) || entry.name === "" || entry.name.includes("\n")) refuse(`Invalid checksum entry for ${entry.name || "unnamed artifact"}.`);
    return `${entry.sha256}  ${entry.name}`;
  }).join("\n") + (entries.length > 0 ? "\n" : "");
}

export function parseSha256Sums(contents: string): Sha256SumEntry[] {
  const entries: Sha256SumEntry[] = [];
  for (const line of contents.split(/\r?\n/u)) {
    if (line === "") continue;
    const match = /^(?<sha>[0-9a-f]{64})  (?<name>[^\n]+)$/u.exec(line);
    if (!match?.groups?.sha || !match.groups.name) refuse("SHA256SUMS contains a malformed line.");
    entries.push({ sha256: match.groups.sha, name: match.groups.name });
  }
  return entries;
}

export async function writeSha256Sums(directory: string, names?: readonly string[]): Promise<{ readonly path: string; readonly contents: string; readonly entries: readonly Sha256SumEntry[] }> {
  const selected = names === undefined
    ? (await readdir(directory, { withFileTypes: true })).filter((entry) => entry.isFile() && entry.name !== "SHA256SUMS").map((entry) => entry.name)
    : [...names];
  const entries: Sha256SumEntry[] = [];
  for (const name of selected) {
    if (name === "SHA256SUMS" || name.includes(sep) || name.includes("\n")) refuse(`Invalid Android artifact name ${name}.`);
    const file = resolve(directory, name);
    const details = await stat(file);
    if (!details.isFile()) refuse(`Android artifact ${name} is not a regular file.`);
    entries.push({ name, sha256: (await hashFile(file)).sha256 });
  }
  const contents = formatSha256Sums(entries);
  const path = resolve(directory, "SHA256SUMS");
  await writeFile(path, contents, "utf8");
  if ((await readFile(path, "utf8")) !== contents) refuse("SHA256SUMS read-back verification failed.");
  return { path, contents, entries };
}

export async function verifySha256Sums(directory: string, contents: string): Promise<readonly Sha256SumEntry[]> {
  const entries = parseSha256Sums(contents);
  for (const entry of entries) {
    const actual = (await hashFile(resolve(directory, entry.name))).sha256;
    if (actual !== entry.sha256) refuse(`SHA256SUMS mismatch for ${entry.name}.`);
  }
  return entries;
}

export interface FfiManifestEntry extends Sha256SumEntry {
  readonly path: string;
  readonly size: number;
}

export interface FfiManifest {
  readonly schemaVersion: 1;
  readonly sourceSha: string;
  readonly sourceNightlyTag?: string;
  readonly runId?: string;
  readonly platform: "ios" | "android";
  readonly rustPackage?: string;
  readonly rustToolchain?: string;
  readonly abis?: readonly string[];
  readonly artifacts: readonly FfiManifestEntry[];
}

function requiredFfiAbis(platform: "ios" | "android"): readonly string[] {
  return platform === "android" ? ["arm64-v8a", "x86_64"] : ["ios-arm64", "ios-arm64-simulator"];
}

function validateFfiPayloadPaths(platform: "ios" | "android", files: readonly string[]): void {
  if (platform === "android") {
    const allowed = /^(?:jniLibs\/(?:arm64-v8a|x86_64)\/libgoat2_client_ffi\.so|bindings\/expo\/modules\/goatpenrs\/core\/goat_client_core\.kt)$/u;
    if (files.some((path) => !allowed.test(path))) refuse("FFI payload contains a noncanonical Android artifact path.");
    for (const abi of requiredFfiAbis(platform)) {
      if (!files.some((path) => path.includes(`jniLibs/${abi}/libgoat2_client_ffi.so`))) refuse(`FFI payload is missing the Android ${abi} client library.`);
    }
    if (!files.some((path) => path.endsWith("goat_client_core.kt"))) refuse("FFI payload is missing the generated Kotlin bindings.");
  } else {
    if (files.some((path) => !path.startsWith("GoatClientCoreFFI.xcframework/") && path !== "GoatClientCore/GoatClientCore.swift")) refuse("FFI payload contains a noncanonical iOS artifact path.");
    for (const slice of requiredFfiAbis(platform)) {
      if (!files.some((path) => path.includes(`GoatClientCoreFFI.xcframework/${slice}/`))) refuse(`FFI payload is missing the iOS ${slice} slice.`);
    }
    if (!files.some((path) => path.includes("GoatClientCoreFFI.xcframework/"))) refuse("FFI payload is missing the iOS XCFramework.");
    if (!files.some((path) => path.endsWith("GoatClientCore.swift"))) refuse("FFI payload is missing the generated Swift bindings.");
  }
}

async function listFiles(root: string, current = root): Promise<string[]> {
  const found: string[] = [];
  for (const entry of await readdir(current, { withFileTypes: true })) {
    const path = resolve(current, entry.name);
    if (entry.isDirectory()) found.push(...await listFiles(root, path));
    else if (entry.isFile()) found.push(relative(root, path).split(sep).join("/"));
    else refuse(`FFI artifact bundle contains a non-regular entry ${relative(root, path)}.`);
  }
  return found.sort();
}

export async function writeFfiManifest(input: {
  readonly directory: string;
  readonly sourceSha: string;
  readonly sourceNightlyTag?: string;
  readonly platform: "ios" | "android";
  readonly runId?: string;
  readonly rustPackage?: string;
  readonly rustToolchain?: string;
  readonly abis?: readonly string[];
}): Promise<FfiManifest> {
  const sourceSha = validateShaPin(input.sourceSha, "source SHA");
  const sourceNightlyTag = input.sourceNightlyTag?.trim() || undefined;
  if (sourceNightlyTag !== undefined) validateSourceNightlyTag("stable", sourceNightlyTag);
  if (JSON.stringify([...(input.abis ?? [])].sort()) !== JSON.stringify([...requiredFfiAbis(input.platform)].sort())) refuse(`FFI ABI inventory must be exactly ${requiredFfiAbis(input.platform).join(", ")}.`);
  const files = (await listFiles(input.directory)).filter((path) => path !== "ffi-manifest.json" && path !== "SHA256SUMS");
  if (files.length === 0) refuse("FFI artifact bundle is empty.");
  validateFfiPayloadPaths(input.platform, files);
  const artifacts: FfiManifestEntry[] = [];
  for (const path of files) {
    const details = await hashFile(resolve(input.directory, path));
    artifacts.push({ path, name: path, size: details.size, sha256: details.sha256 });
  }
  const manifest: FfiManifest = {
    schemaVersion: 1,
    sourceSha,
    ...(sourceNightlyTag === undefined ? {} : { sourceNightlyTag }),
    ...(input.runId === undefined ? {} : { runId: input.runId }),
    platform: input.platform,
    ...(input.rustPackage === undefined ? {} : { rustPackage: input.rustPackage }),
    ...(input.rustToolchain === undefined ? {} : { rustToolchain: input.rustToolchain }),
    ...(input.abis === undefined ? {} : { abis: [...input.abis].sort() }),
    artifacts,
  };
  await writeFile(resolve(input.directory, "ffi-manifest.json"), JSON.stringify(manifest, null, 2) + "\n", "utf8");
  await writeFile(resolve(input.directory, "SHA256SUMS"), formatSha256Sums(artifacts), "utf8");
  return manifest;
}

export async function verifyFfiManifest(directory: string, expected: { readonly sourceSha: string; readonly platform: "ios" | "android"; readonly sourceNightlyTag?: string; readonly runId?: string; readonly abis?: readonly string[] }): Promise<FfiManifest> {
  const manifest = object(JSON.parse(await readFile(resolve(directory, "ffi-manifest.json"), "utf8")) as Json, "ffi-manifest.json");
  if (manifest.schemaVersion !== 1 || manifest.platform !== expected.platform || manifest.sourceSha !== validateShaPin(expected.sourceSha, "source SHA")) {
    refuse("FFI manifest does not match the requested source SHA and platform.");
  }
  if (expected.sourceNightlyTag !== undefined && manifest.sourceNightlyTag !== undefined && manifest.sourceNightlyTag !== expected.sourceNightlyTag) refuse("FFI manifest Nightly tag does not match the requested source tag.");
  if (expected.runId !== undefined && manifest.runId !== expected.runId) refuse("FFI manifest producer run ID does not match the requested workflow run.");
  const expectedAbis = expected.abis ?? requiredFfiAbis(expected.platform);
  const manifestAbis = Array.isArray(manifest.abis) && manifest.abis.every((abi): abi is string => typeof abi === "string") ? manifest.abis : [];
  if (JSON.stringify([...manifestAbis].sort()) !== JSON.stringify([...expectedAbis].sort())) refuse("FFI manifest ABI inventory does not match the requested payload inventory.");
  const artifacts = manifest.artifacts;
  if (!Array.isArray(artifacts) || artifacts.length === 0) refuse("FFI manifest has no artifacts.");
  const sums = await verifySha256Sums(directory, await readFile(resolve(directory, "SHA256SUMS"), "utf8"));
  if (sums.length !== artifacts.length || sums.some((sum) => !artifacts.some((raw) => {
    const entry = object(raw, "FFI manifest artifact");
    return entry.path === sum.name && entry.sha256 === sum.sha256;
  }))) refuse("FFI SHA256SUMS does not exactly match the manifest artifact inventory.");
  const listed = new Set<string>();
  for (const raw of artifacts) {
    const entry = object(raw, "FFI manifest artifact");
    const path = text(entry.path, "FFI artifact path");
    if (listed.has(path) || path === "ffi-manifest.json" || path === "SHA256SUMS") refuse(`FFI manifest lists duplicate or reserved artifact ${path}.`);
    listed.add(path);
    const sha256 = text(entry.sha256, "FFI artifact SHA-256");
    if (!/^[0-9a-f]{64}$/u.test(sha256)) refuse(`FFI artifact ${path} has an invalid SHA-256.`);
    const actual = await hashFile(resolve(directory, path));
    if (actual.sha256 !== sha256 || actual.size !== integer(entry.size, `FFI artifact ${path} size`)) refuse(`FFI artifact ${path} failed manifest verification.`);
  }
  const actualFiles = (await listFiles(directory)).filter((path) => path !== "ffi-manifest.json" && path !== "SHA256SUMS");
  if (actualFiles.length !== listed.size || actualFiles.some((path) => !listed.has(path))) refuse("FFI artifact bundle has files missing from or extra to its manifest.");
  validateFfiPayloadPaths(expected.platform, actualFiles);
  return JSON.parse(JSON.stringify(manifest)) as FfiManifest;
}

export interface VerifyAndroidArtifactsInput {
  readonly channel: MobileReleaseChannel;
  readonly paths: readonly string[];
  readonly expectedCertificateSha256: string;
  readonly versionCode: number;
  readonly inspector: AndroidArtifactInspector;
}

export async function verifyAndroidArtifacts(input: VerifyAndroidArtifactsInput): Promise<readonly AndroidArtifact[]> {
  const config = getMobileReleaseConfig(input.channel);
  const expectedCertificate = normalizedFingerprint(input.expectedCertificateSha256);
  const expectedVersionCode = validateVersionCode(input.versionCode);
  if (input.paths.length === 0) refuse("at least one Android artifact is required.");
  const artifacts: AndroidArtifact[] = [];
  for (const path of input.paths) {
    const name = basename(path);
    const extension = name.endsWith(".apk") ? "apk" : name.endsWith(".aab") ? "aab" : "";
    if (extension !== config.android.artifactType) refuse(`${name} is not a ${config.android.artifactType} for the ${input.channel} channel.`);
    const inspection = await input.inspector(path);
    if (inspection.applicationId !== config.android.applicationId) refuse(`${name} has application ID ${inspection.applicationId}, expected ${config.android.applicationId}.`);
    if (inspection.versionCode !== expectedVersionCode) refuse(`${name} has versionCode ${inspection.versionCode}, expected ${expectedVersionCode}.`);
    if (normalizedFingerprint(inspection.certificateSha256) !== expectedCertificate) refuse(`${name} has the wrong signing certificate.`);
    const details = await hashFile(path);
    artifacts.push({ path, name, sha256: details.sha256, size: details.size, inspection });
  }
  return artifacts;
}

export interface AndroidFeedArtifact {
  readonly name: string;
  readonly url: string;
  readonly sha256: string;
}

export interface AndroidFeed {
  readonly schemaVersion: 1;
  readonly channel: MobileReleaseChannel;
  readonly serial: number;
  readonly tag: string;
  readonly sourceSha: string;
  readonly version: string;
  readonly versionCode: number;
  readonly applicationId: string;
  readonly ffiManifestSha256: string;
  readonly sha256sumsUrl: string;
  readonly artifacts: readonly AndroidFeedArtifact[];
}

export interface MobileReleaseManifest {
  readonly schemaVersion: 1;
  readonly channel: MobileReleaseChannel;
  readonly tag: string;
  readonly sourceSha: string;
  readonly runId: string;
  readonly version: string;
  readonly versionCode: number;
  readonly applicationId: string;
  readonly ffiManifestSha256: string;
  readonly artifacts: readonly AndroidFeedArtifact[];
}

export function createMobileReleaseManifest(input: {
  readonly channel: MobileReleaseChannel;
  readonly tag: string;
  readonly sourceSha: string;
  readonly runId: string;
  readonly version: string;
  readonly versionCode: number;
  readonly ffiManifestSha256: string;
  readonly artifacts: readonly AndroidFeedArtifact[];
}): MobileReleaseManifest {
  const config = getMobileReleaseConfig(input.channel);
  validateAndroidTag(input.channel, input.tag);
  const sourceSha = validateShaPin(input.sourceSha, "source SHA");
  if (!/^[1-9]\d*$/u.test(input.runId)) refuse("mobile release manifest runId must be a positive workflow run ID.");
  if (!/^\d+\.\d+\.\d+$/u.test(input.version)) refuse("mobile release manifest version must be semantic X.Y.Z.");
  const versionCode = validateVersionCode(input.versionCode);
  if (!/^[0-9a-f]{64}$/u.test(input.ffiManifestSha256)) refuse("mobile release manifest FFI SHA-256 is invalid.");
  return {
    schemaVersion: 1,
    channel: input.channel,
    tag: input.tag,
    sourceSha,
    runId: input.runId,
    version: input.version,
    versionCode,
    applicationId: config.android.applicationId,
    ffiManifestSha256: input.ffiManifestSha256,
    artifacts: [...input.artifacts].sort((a, b) => a.name.localeCompare(b.name)),
  };
}

function parsePreviousSerial(previous: string | undefined): number {
  if (previous === undefined || previous.trim() === "") return 0;
  const parsed = object(JSON.parse(previous) as Json, "previous Android feed");
  const serial = integer(parsed.serial, "previous Android feed serial");
  if (serial < 0) refuse("previous Android feed serial must not be negative.");
  return serial;
}

export function generateAndroidFeed(input: {
  readonly channel: MobileReleaseChannel;
  readonly serial: number;
  readonly previous?: string;
  readonly tag: string;
  readonly sourceSha: string;
  readonly version: string;
  readonly versionCode: number;
  readonly ffiManifestSha256: string;
  readonly sha256sumsUrl: string;
  readonly artifacts: readonly AndroidFeedArtifact[];
}): AndroidFeed {
  const config = getMobileReleaseConfig(input.channel);
  validateAndroidTag(input.channel, input.tag);
  const sourceSha = validateShaPin(input.sourceSha, "source SHA");
  const versionCode = validateVersionCode(input.versionCode);
  if (!/^\d+\.\d+\.\d+$/u.test(input.version)) refuse("Android feed version must be semantic X.Y.Z.");
  if (!/^[0-9a-f]{64}$/u.test(input.ffiManifestSha256)) refuse("Android feed FFI manifest SHA-256 is invalid.");
  if (!/^https:\/\//u.test(input.sha256sumsUrl)) refuse("Android feed SHA256SUMS URL must use HTTPS.");
  const previousSerial = parsePreviousSerial(input.previous);
  if (!Number.isSafeInteger(input.serial) || input.serial < previousSerial || (input.serial === previousSerial && input.previous === undefined)) refuse("Android feed serial must increase monotonically or be an identical retry.");
  const artifacts = [...input.artifacts].sort((a, b) => a.name.localeCompare(b.name));
  if (artifacts.length === 0 || artifacts.some((artifact) => !/^[^/\n]+\.(?:apk|aab)$/u.test(artifact.name) || !/^https:\/\//u.test(artifact.url) || !/^[0-9a-f]{64}$/u.test(artifact.sha256))) refuse("Android feed artifacts must have safe names, HTTPS URLs and SHA-256 digests.");
  const feed = { schemaVersion: 1 as const, channel: input.channel, serial: input.serial, tag: input.tag, sourceSha, version: input.version, versionCode, applicationId: config.android.applicationId, ffiManifestSha256: input.ffiManifestSha256, sha256sumsUrl: input.sha256sumsUrl, artifacts };
  if (input.serial === previousSerial && input.previous?.trim() !== renderAndroidFeed(feed).trim()) refuse("Android feed serial is not monotonically increasing because the equal-serial retry differs from the existing canonical feed.");
  return feed;
}

export function renderAndroidFeed(feed: AndroidFeed): string {
  return JSON.stringify(feed, null, 2) + "\n";
}

export interface PlayTrackClient {
  readonly getTrackVersionCodes: (track: string) => Promise<readonly number[]>;
  readonly setTrackVersionCode: (track: string, versionCode: number) => Promise<void>;
  readonly commit?: () => Promise<void>;
}

export interface PlayBundleClient {
  readonly uploadBundle: (path: string) => Promise<{ readonly versionCode: number }>;
  readonly setTrackVersionCode: (track: Exclude<PlayTrack, "production">, versionCode: number) => Promise<void>;
  readonly commit: () => Promise<void>;
}

const TRACK_ORDER = ["internal", "alpha", "production"] as const;
export type PlayTrack = typeof TRACK_ORDER[number];

export function validatePlayTrackTransition(from: PlayTrack, to: PlayTrack): void {
  if (!TRACK_ORDER.includes(from) || !TRACK_ORDER.includes(to)) refuse("Play track must be internal, alpha or production.");
  if (TRACK_ORDER.indexOf(to) !== TRACK_ORDER.indexOf(from) + 1) refuse(`Play track promotion must move from ${from} to the next track, not ${to}.`);
}

export async function publishAndroidBundle(input: {
  readonly channel: MobileReleaseChannel;
  readonly artifactPath: string;
  readonly versionCode: number;
  readonly playTrack: "none" | "internal" | "alpha";
  readonly dryRun?: boolean;
  readonly client: PlayBundleClient;
}): Promise<{ readonly outcome: "would_publish" | "published"; readonly versionCode: number; readonly playTrack: string }> {
  const config = getMobileReleaseConfig(input.channel);
  if (config.channel !== "stable") refuse("Google Play bundle publishing is only available for stable.");
  if (!input.artifactPath.endsWith(".aab")) refuse("Google Play publishing requires a signed AAB.");
  const versionCode = validateVersionCode(input.versionCode);
  if (!config.android.playTracks.includes(input.playTrack)) refuse(`Play track ${input.playTrack} is not allowed for ${input.channel}.`);
  if (input.dryRun !== false) return { outcome: "would_publish", versionCode, playTrack: input.playTrack };
  const uploaded = await input.client.uploadBundle(input.artifactPath);
  if (uploaded.versionCode !== versionCode) refuse(`Google Play accepted versionCode ${uploaded.versionCode}, expected ${versionCode}.`);
  if (input.playTrack !== "none") await input.client.setTrackVersionCode(input.playTrack, versionCode);
  await input.client.commit();
  return { outcome: "published", versionCode, playTrack: input.playTrack };
}

export async function promotePlayTrack(input: {
  readonly channel: MobileReleaseChannel;
  readonly from: PlayTrack;
  readonly to: PlayTrack;
  readonly versionCode: number;
  readonly dryRun?: boolean;
  readonly client: PlayTrackClient;
}): Promise<{ readonly outcome: "would_promote" | "promoted"; readonly versionCode: number }> {
  const config = getMobileReleaseConfig(input.channel);
  if (config.channel !== "stable") refuse("Google Play track promotion is only available for stable.");
  validatePlayTrackTransition(input.from, input.to);
  const versionCode = validateVersionCode(input.versionCode);
  if (input.dryRun !== false) return { outcome: "would_promote", versionCode };
  const sourceVersions = await input.client.getTrackVersionCodes(input.from);
  if (!sourceVersions.includes(versionCode)) refuse(`versionCode ${versionCode} is not on the ${input.from} Play track.`);
  await input.client.setTrackVersionCode(input.to, versionCode);
  const targetVersions = await input.client.getTrackVersionCodes(input.to);
  if (!targetVersions.includes(versionCode)) refuse(`Google Play did not list versionCode ${versionCode} on ${input.to} after promotion.`);
  if (input.client.commit) await input.client.commit();
  return { outcome: "promoted", versionCode };
}

function required(name: string): string {
  const value = NodeProcess.env[name]?.trim();
  if (!value) refuse(`${name} is required.`);
  return value;
}

const execFile = promisify(execFileCallback);

function googlePlayBundleClient(applicationId: string, accessToken: string): PlayBundleClient {
  const base = `https://androidpublisher.googleapis.com/androidpublisher/v3/applications/${encodeURIComponent(applicationId)}`;
  let editId = "";
  const request = async (method: string, path: string, body?: Uint8Array | string, contentType = "application/json"): Promise<Json> => {
    const response = await fetch(base + path, {
      method,
      headers: { authorization: `Bearer ${accessToken}`, "content-type": contentType },
      ...(body === undefined ? {} : { body: typeof body === "string" ? body : Buffer.from(body) }),
      redirect: "error",
      signal: AbortSignal.timeout(30_000),
    });
    const raw = await response.text();
    if (!response.ok) refuse(`Google Play answered ${response.status}.`);
    return raw === "" ? null : JSON.parse(raw) as Json;
  };
  const ensureEdit = async (): Promise<string> => {
    if (editId !== "") return editId;
    const answer = object(await request("POST", "/edits", JSON.stringify({})), "Google Play edit");
    editId = text(answer.id, "Google Play edit ID");
    return editId;
  };
  return {
    uploadBundle: async (path) => {
      const id = await ensureEdit();
      const response = await fetch(`https://androidpublisher.googleapis.com/upload/androidpublisher/v3/applications/${encodeURIComponent(applicationId)}/edits/${encodeURIComponent(id)}/bundles?uploadType=media`, {
        method: "POST",
        headers: { authorization: `Bearer ${accessToken}`, "content-type": "application/octet-stream" },
        body: Buffer.from(await readFile(path)),
        redirect: "error",
        signal: AbortSignal.timeout(120_000),
      });
      const raw = await response.text();
      if (!response.ok) refuse(`Google Play answered ${response.status} while uploading the bundle.`);
      const answer = object(JSON.parse(raw) as Json, "Google Play bundle upload");
      const versionCode = answer.versionCode ?? (Array.isArray(answer.versionCodes) && answer.versionCodes.length === 1 ? answer.versionCodes[0] : undefined);
      const parsedVersionCode = Number(versionCode);
      if (!Number.isSafeInteger(parsedVersionCode) || parsedVersionCode <= 0) refuse("Google Play returned an unexpected bundle version code.");
      return { versionCode: parsedVersionCode };
    },
    setTrackVersionCode: async (track, versionCode) => {
      const id = await ensureEdit();
      await request("PUT", `/edits/${encodeURIComponent(id)}/tracks/${encodeURIComponent(track)}`, JSON.stringify({ track, releases: [{ status: "completed", versionCodes: [String(versionCode)] }] }));
    },
    commit: async () => {
      const id = await ensureEdit();
      await request("POST", `/edits/${encodeURIComponent(id)}:commit`);
    },
  };
}

function googlePlayTrackClient(applicationId: string, accessToken: string): PlayTrackClient {
  const base = `https://androidpublisher.googleapis.com/androidpublisher/v3/applications/${encodeURIComponent(applicationId)}`;
  let editId = "";
  const request = async (method: string, path: string, body?: string): Promise<Json> => {
    const response = await fetch(base + path, {
      method,
      headers: { authorization: `Bearer ${accessToken}`, "content-type": "application/json" },
      ...(body === undefined ? {} : { body }),
      redirect: "error",
      signal: AbortSignal.timeout(30_000),
    });
    const raw = await response.text();
    if (!response.ok) refuse(`Google Play answered ${response.status}.`);
    return raw === "" ? null : JSON.parse(raw) as Json;
  };
  const ensureEdit = async (): Promise<string> => {
    if (editId !== "") return editId;
    const answer = object(await request("POST", "/edits", JSON.stringify({})), "Google Play edit");
    editId = text(answer.id, "Google Play edit ID");
    return editId;
  };
  return {
    getTrackVersionCodes: async (track) => {
      const id = await ensureEdit();
      const answer = object(await request("GET", `/edits/${encodeURIComponent(id)}/tracks/${encodeURIComponent(track)}`), "Google Play track");
      const releases = Array.isArray(answer.releases) ? answer.releases : [];
      return releases.flatMap((release) => {
        if (typeof release !== "object" || release === null || Array.isArray(release)) return [];
        const codes = (release as { readonly versionCodes?: Json }).versionCodes;
        return Array.isArray(codes) ? codes.map((code) => Number(code)).filter(Number.isSafeInteger) : [];
      });
    },
    setTrackVersionCode: async (track, versionCode) => {
      const id = await ensureEdit();
      await request("PUT", `/edits/${encodeURIComponent(id)}/tracks/${encodeURIComponent(track)}`, JSON.stringify({ track, releases: [{ status: "completed", versionCodes: [String(versionCode)] }] }));
    },
    commit: async () => {
      const id = await ensureEdit();
      await request("POST", `/edits/${encodeURIComponent(id)}:commit`);
    },
  };
}

async function inspectAndroidArtifactWithSdk(path: string): Promise<AndroidArtifactInspection> {
  const extension = path.endsWith(".apk") ? "apk" : path.endsWith(".aab") ? "aab" : "";
  if (extension === "") refuse(`Unsupported Android artifact ${basename(path)}.`);
  const manifestOutput = extension === "apk"
    ? (await execFile("apkanalyzer", ["manifest", "print", path])).stdout
    : (await execFile("bundletool", ["dump", "manifest", `--bundle=${path}`])).stdout;
  const packageMatch = /package(?:\s+name)?[=: ]+['"]?([A-Za-z0-9_.]+)['"]?/u.exec(manifestOutput);
  const versionMatch = /versionCode[=: ]+['"]?(\d+)['"]?/u.exec(manifestOutput);
  if (!packageMatch?.[1] || !versionMatch?.[1]) refuse(`Could not inspect application ID and versionCode for ${basename(path)}.`);
  const certificateOutput = extension === "apk"
    ? (await execFile("apksigner", ["verify", "--print-certs", path])).stdout
    : (await execFile("keytool", ["-printcert", "-jarfile", path])).stdout;
  const certificateMatch = /SHA-?256(?: digest|:)[^0-9A-Fa-f]*([0-9A-Fa-f: ]{64,})/u.exec(certificateOutput);
  if (!certificateMatch?.[1]) refuse(`Could not inspect the signing certificate for ${basename(path)}.`);
  return { applicationId: packageMatch[1], versionCode: Number(versionMatch[1]), certificateSha256: certificateMatch[1] };
}

function main(argv: readonly string[]): Promise<void> {
  const [command] = argv;
  if (command === "write-checksums") return writeSha256Sums(required("MOBILE_ARTIFACT_DIR")).then((result) => NodeProcess.stdout.write(JSON.stringify(result) + "\n")).then(() => undefined);
  if (command === "write-ffi-manifest") return writeFfiManifest({
    directory: required("MOBILE_FFI_DIR"), sourceSha: required("MOBILE_SOURCE_SHA"), sourceNightlyTag: NodeProcess.env["MOBILE_SOURCE_NIGHTLY_TAG"],
    runId: NodeProcess.env["MOBILE_FFI_RUN_ID"], rustPackage: "goat2-client-ffi", rustToolchain: NodeProcess.env["RUST_TOOLCHAIN"],
    abis: NodeProcess.env["MOBILE_FFI_ABIS"]?.split(",").map((abi) => abi.trim()).filter(Boolean), platform: required("MOBILE_FFI_PLATFORM") as "ios" | "android",
  }).then((result) => NodeProcess.stdout.write(JSON.stringify(result) + "\n")).then(() => undefined);
  if (command === "verify-ffi") return verifyFfiManifest(required("MOBILE_FFI_DIR"), {
    sourceSha: required("MOBILE_SOURCE_SHA"), platform: required("MOBILE_FFI_PLATFORM") as "ios" | "android", sourceNightlyTag: NodeProcess.env["MOBILE_SOURCE_NIGHTLY_TAG"] || undefined, runId: NodeProcess.env["MOBILE_FFI_RUN_ID"] || undefined, abis: NodeProcess.env["MOBILE_FFI_ABIS"]?.split(",").map((abi) => abi.trim()).filter(Boolean),
  }).then((result) => NodeProcess.stdout.write(JSON.stringify(result) + "\n")).then(() => undefined);
  if (command === "verify") {
    const paths = required("MOBILE_ARTIFACT_PATHS").split("\n").filter(Boolean);
    return verifyAndroidArtifacts({
      channel: required("MOBILE_RELEASE_CHANNEL") as MobileReleaseChannel,
      paths,
      expectedCertificateSha256: required("MOBILE_CERT_SHA256"),
      versionCode: Number(required("MOBILE_VERSION_CODE")),
      inspector: inspectAndroidArtifactWithSdk,
    }).then((result) => NodeProcess.stdout.write(JSON.stringify(result) + "\n")).then(() => undefined);
  }
  if (command === "write-feed") {
    const feed = generateAndroidFeed({
      channel: required("MOBILE_RELEASE_CHANNEL") as MobileReleaseChannel,
      serial: Number(required("MOBILE_FEED_SERIAL")), previous: NodeProcess.env["MOBILE_FEED_PREVIOUS"],
      tag: required("MOBILE_RELEASE_TAG"), sourceSha: required("MOBILE_SOURCE_SHA"), version: required("MOBILE_RELEASE_VERSION"),
      versionCode: Number(required("MOBILE_VERSION_CODE")), ffiManifestSha256: required("MOBILE_FFI_MANIFEST_SHA256"), sha256sumsUrl: required("MOBILE_SHA256SUMS_URL"),
      artifacts: JSON.parse(required("MOBILE_FEED_ARTIFACTS_JSON")) as AndroidFeedArtifact[],
    });
    return writeFile(required("MOBILE_FEED_FILE"), renderAndroidFeed(feed), "utf8").then(() => { NodeProcess.stdout.write(JSON.stringify(feed) + "\n"); });
  }
  if (command === "write-release-manifest") {
    const manifest = createMobileReleaseManifest(JSON.parse(required("MOBILE_RELEASE_MANIFEST_JSON")) as Parameters<typeof createMobileReleaseManifest>[0]);
    return writeFile(required("MOBILE_RELEASE_MANIFEST_FILE"), JSON.stringify(manifest, null, 2) + "\n", "utf8").then(() => { NodeProcess.stdout.write(JSON.stringify(manifest) + "\n"); });
  }
  if (command === "publish-play") {
    const dryRun = NodeProcess.env["MOBILE_DRY_RUN"] !== "false";
    const client = dryRun ? { uploadBundle: async () => ({ versionCode: 0 }), setTrackVersionCode: async () => undefined, commit: async () => undefined } : googlePlayBundleClient(required("MOBILE_APPLICATION_ID"), required("GOOGLE_PLAY_ACCESS_TOKEN"));
    return publishAndroidBundle({
      channel: required("MOBILE_RELEASE_CHANNEL") as MobileReleaseChannel,
      artifactPath: required("MOBILE_ARTIFACT_PATH"), versionCode: Number(required("MOBILE_VERSION_CODE")),
      playTrack: (NodeProcess.env["MOBILE_PLAY_TRACK"] || "none") as "none" | "internal" | "alpha", dryRun, client,
    }).then((result) => NodeProcess.stdout.write(JSON.stringify(result) + "\n")).then(() => undefined);
  }
  if (command === "promote-play-track") {
    const dryRun = NodeProcess.env["MOBILE_DRY_RUN"] !== "false";
    const client = dryRun ? { getTrackVersionCodes: async () => [], setTrackVersionCode: async () => undefined } : googlePlayTrackClient(required("MOBILE_APPLICATION_ID"), required("GOOGLE_PLAY_ACCESS_TOKEN"));
    return promotePlayTrack({
      channel: required("MOBILE_RELEASE_CHANNEL") as MobileReleaseChannel,
      from: required("MOBILE_FROM_TRACK") as PlayTrack, to: required("MOBILE_TO_TRACK") as PlayTrack,
      versionCode: Number(required("MOBILE_VERSION_CODE")), dryRun, client,
    }).then((result) => NodeProcess.stdout.write(JSON.stringify(result) + "\n")).then(() => undefined);
  }
  refuse("Use write-checksums, write-ffi-manifest, verify-ffi, verify, write-feed, write-release-manifest, publish-play or promote-play-track in the workflow helper CLI.");
}

if (NodeProcess.argv[1] && import.meta.url === new URL(NodeProcess.argv[1], "file:").href) {
  main(NodeProcess.argv.slice(2)).catch((error: unknown) => {
    NodeProcess.stderr.write(`::error::${error instanceof AndroidPublishError ? error.message : "Android publish stopped"}\n`);
    NodeProcess.exitCode = 1;
  });
}
