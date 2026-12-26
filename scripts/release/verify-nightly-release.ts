#!/usr/bin/env node
/** Verify a published Nightly release using the checkout-owned release public key. */
import * as NodeFS from "node:fs/promises";
import * as NodeProcess from "node:process";
import { createHash } from "node:crypto";
import { createWriteStream } from "node:fs";
import { Readable, Transform } from "node:stream";
import { pipeline } from "node:stream/promises";
import {
  mapGitHubPromotedNightlyRelease,
  resolvePromotedNightlyMetadata,
  verifyPromotedNightly,
  writeReusableNightlyArtifacts,
  isReusableWebDistAsset,
  validatePromotedNightlyAssetUrls,
  type NightlyMetadataFiles,
  type PromotedNightlyRelease,
  type PromotedNightlyReleaseAsset,
} from "./promoted-nightly.ts";
import { isMainModule } from "./release-types.ts";

const REPO_RE = /^[\w.-]+\/[\w.-]+$/u;

function fail(message: string): never {
  throw new Error(`verify-nightly-release: ${message}`);
}
function take(argv: readonly string[], index: number, flag: string): string {
  const value = argv[index + 1];
  if (value === undefined || value.startsWith("--")) fail(`${flag} requires a value`);
  return value;
}

function parseArgs(argv: readonly string[]): {
  readonly repo: string;
  readonly tag: string;
  readonly trustedPublicKeyFile: string;
  readonly trustedMldsa65PublicKeyFile?: string;
  readonly requireMldsa65: boolean;
  readonly expectedSha?: string;
  readonly outDir?: string;
  readonly resolveOnly: boolean;
  readonly json: boolean;
} {
  let repo = "goat-si/goat2-releases";
  let tag = "";
  let trustedPublicKeyFile = "";
  let trustedMldsa65PublicKeyFile: string | undefined;
  let requireMldsa65 = false;
  let expectedSha: string | undefined;
  let outDir: string | undefined;
  let resolveOnly = false;
  let json = false;
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--repo") { repo = take(argv, i, arg); i += 1; }
    else if (arg === "--tag") { tag = take(argv, i, arg); i += 1; }
    else if (arg === "--trusted-public-key-file") { trustedPublicKeyFile = take(argv, i, arg); i += 1; }
    else if (arg === "--trusted-mldsa65-public-key-file") { trustedMldsa65PublicKeyFile = take(argv, i, arg); i += 1; }
    else if (arg === "--require-mldsa65") requireMldsa65 = true;
    else if (arg === "--expected-sha") { expectedSha = take(argv, i, arg); i += 1; }
    else if (arg === "--out-dir") { outDir = take(argv, i, arg); i += 1; }
    else if (arg === "--resolve-only") resolveOnly = true;
    else if (arg === "--json") json = true;
    else fail(`unknown argument ${String(arg)}`);
  }
  if (!REPO_RE.test(repo)) fail("--repo must be owner/repository");
  if (!tag) fail("--tag is required");
  if (!trustedPublicKeyFile) fail("--trusted-public-key-file is required");
  if (resolveOnly && outDir !== undefined) fail("--out-dir cannot be combined with --resolve-only");
  return {
    repo,
    tag,
    trustedPublicKeyFile,
    ...(trustedMldsa65PublicKeyFile !== undefined ? { trustedMldsa65PublicKeyFile } : {}),
    requireMldsa65,
    ...(expectedSha !== undefined ? { expectedSha } : {}),
    ...(outDir !== undefined ? { outDir } : {}),
    resolveOnly,
    json,
  };
}

function headers(): Record<string, string> {
  const result: Record<string, string> = {
    Accept: "application/vnd.github+json",
    "User-Agent": "goat2-release-nightly-verifier",
  };
  const token = NodeProcess.env.GH_TOKEN?.trim() || NodeProcess.env.GITHUB_TOKEN?.trim();
  if (token) result.Authorization = `Bearer ${token}`;
  return result;
}

async function fetchJson(url: string): Promise<unknown> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 60_000);
  try {
    const response = await fetch(url, { headers: headers(), redirect: "error", signal: controller.signal });
    if (!response.ok) fail(`GitHub API ${url} returned HTTP ${response.status}`);
    try {
      return (await response.json()) as unknown;
    } catch {
      fail(`GitHub API ${url} returned invalid JSON`);
    }
  } finally {
    clearTimeout(timer);
  }
}

async function fetchBytes(asset: PromotedNightlyReleaseAsset): Promise<Uint8Array> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 60_000);
  try {
    const response = await fetch(asset.browserDownloadUrl, {
      headers: { Accept: "application/octet-stream", "User-Agent": "goat2-release-nightly-verifier" },
      redirect: "follow",
      signal: controller.signal,
    });
    if (!response.ok) fail(`release asset ${asset.name} returned HTTP ${response.status}`);
    const contentLength = Number(response.headers.get("content-length") ?? "0");
    if (contentLength > 16 * 1024 * 1024) fail(`metadata asset ${asset.name} exceeds its byte cap`);
    const bytes = new Uint8Array(await response.arrayBuffer());
    if (bytes.byteLength > 16 * 1024 * 1024) fail(`metadata asset ${asset.name} exceeds its byte cap`);
    return bytes;
  } finally {
    clearTimeout(timer);
  }
}

async function downloadAssetToFile(
  asset: PromotedNightlyReleaseAsset,
  expectedSha256: string,
  outDir: string,
): Promise<{ readonly path: string; readonly size: number; readonly sha256: string }> {
  if (!isReusableWebDistAsset(asset.name)) fail(`refusing unexpected reusable asset name ${asset.name}`);
  await NodeFS.mkdir(outDir, { recursive: true });
  const destination = `${outDir}/${asset.name}`;
  const partial = `${destination}.part`;
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 120_000);
  let size = 0;
  const hash = createHash("sha256");
  const counter = new Transform({
    transform(chunk: Buffer, _encoding, callback) {
      size += chunk.byteLength;
      if (size > 512 * 1024 * 1024) {
        callback(new Error(`reusable asset ${asset.name} exceeds the 512 MiB byte cap`));
        return;
      }
      hash.update(chunk);
      callback(null, chunk);
    },
  });
  try {
    const response = await fetch(asset.browserDownloadUrl, {
      headers: { Accept: "application/octet-stream", "User-Agent": "goat2-release-nightly-verifier" },
      redirect: "follow",
      signal: controller.signal,
    });
    if (!response.ok || response.body === null) fail(`release asset ${asset.name} returned HTTP ${response.status}`);
    await pipeline(Readable.fromWeb(response.body as never), counter, createWriteStream(partial, { flags: "w" }));
    const sha256 = hash.digest("hex");
    if (sha256 !== expectedSha256) fail(`reusable asset ${asset.name} SHA-256 mismatch`);
    await NodeFS.rename(partial, destination);
    return { path: destination, size, sha256 };
  } finally {
    clearTimeout(timer);
    await NodeFS.rm(partial, { force: true });
  }
}

function findAsset(release: PromotedNightlyRelease, name: string): PromotedNightlyReleaseAsset {
  const matches = release.assets.filter((asset) => asset.name === name);
  if (matches.length !== 1) fail(`expected exactly one asset ${name}, found ${matches.length}`);
  return matches[0] as PromotedNightlyReleaseAsset;
}

function metadataNames(release: PromotedNightlyRelease): string[] {
  const shortSha = /\(([0-9a-f]{12})\)\s*$/u.exec(release.name)?.[1];
  if (!shortSha) fail(`release title does not contain a 12-character commit SHA: ${release.name}`);
  const version = release.tagName.slice("goat2-v".length);
  const names = [
    `goat2-release-manifest-nightly-${version}-${shortSha}.json`,
    "SHA256SUMS",
    "SHA256SUMS.sig",
    "release-public-key.pem",
  ];
  if (release.assets.some((asset) => asset.name === "SHA256SUMS.mldsa65.sig")) names.push("SHA256SUMS.mldsa65.sig");
  return names;
}

async function main(): Promise<void> {
  const options = parseArgs(NodeProcess.argv.slice(2));
  const trustedPublicKeyPem = await NodeFS.readFile(options.trustedPublicKeyFile, "utf8");
  const release = mapGitHubPromotedNightlyRelease(
    await fetchJson(`https://api.github.com/repos/${options.repo}/releases/tags/${encodeURIComponent(options.tag)}`),
    options.repo,
  );
  if (release.tagName !== options.tag) fail(`GitHub returned tag ${release.tagName} for ${options.tag}`);
  validatePromotedNightlyAssetUrls(release);

  let result;
  if (options.resolveOnly) {
    const names = metadataNames(release);
    const files = new Map<string, Uint8Array>();
    for (const name of names) files.set(name, await fetchBytes(findAsset(release, name)));
    const metadata: NightlyMetadataFiles = {
      manifest: files.get(names[0] as string) as Uint8Array,
      sums: files.get("SHA256SUMS") as Uint8Array,
      signature: files.get("SHA256SUMS.sig") as Uint8Array,
      releasePublicKey: files.get("release-public-key.pem") as Uint8Array,
      ...(files.has("SHA256SUMS.mldsa65.sig") ? { mldsa65Signature: files.get("SHA256SUMS.mldsa65.sig") as Uint8Array } : {}),
    };
    const trustedMldsa = options.trustedMldsa65PublicKeyFile
      ? await NodeFS.readFile(options.trustedMldsa65PublicKeyFile, "utf8")
      : undefined;
    result = resolvePromotedNightlyMetadata(release, trustedPublicKeyPem, metadata, trustedMldsa, options.requireMldsa65);
  } else {
    const trustedMldsa = options.trustedMldsa65PublicKeyFile
      ? await NodeFS.readFile(options.trustedMldsa65PublicKeyFile, "utf8")
      : undefined;
    if (options.outDir !== undefined) {
      await NodeFS.rm(options.outDir, { recursive: true, force: true });
      await NodeFS.mkdir(options.outDir, { recursive: true });
    }
    const verification = await verifyPromotedNightly({
      release,
      trustedPublicKeyPem,
      trustedMldsa65PublicKeyPem: trustedMldsa,
      requireMldsa65: options.requireMldsa65,
      downloadAsset: fetchBytes,
      ...(options.outDir !== undefined
        ? { downloadAssetToFile, reusableOutputDir: options.outDir }
        : {}),
    });
    if (options.outDir !== undefined) await writeReusableNightlyArtifacts(verification, options.outDir);
    result = {
      tagName: verification.tagName,
      baseVersion: verification.baseVersion,
      shortSha: verification.shortSha,
      commit: verification.commit,
      manifestName: verification.manifestName,
      webDistAssetName: verification.webDistAssetName,
      webDistSha256: verification.webDistAssetName === undefined ? undefined : verification.verifiedAssetDigests.get(verification.webDistAssetName),
    };
  }
  if (options.expectedSha !== undefined && result.commit !== options.expectedSha) {
    fail(`verified Nightly commit ${result.commit} does not match expected commit ${options.expectedSha}`);
  }
  if (options.json) {
    NodeProcess.stdout.write(`${JSON.stringify(result)}\n`);
  } else {
    NodeProcess.stdout.write(`verify-nightly-release: OK ${result.tagName} -> ${result.commit}\n`);
  }
}

if (isMainModule(import.meta.url)) {
  main().catch((error: unknown) => {
    NodeProcess.stderr.write(`${error instanceof Error ? error.message : String(error)}\n`);
    NodeProcess.exit(1);
  });
}

