#!/usr/bin/env node
/**
 * Fast (<5s), offline preflight check for an assembled GOAT 2 release directory.
 * Validates SHA256SUMS, required signatures, release manifest, desktop/host feeds,
 * and `latest` tag consistency before publishing to GitHub Releases.
 */
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeProcess from "node:process";
import {
  feedChannelFor,
  formatReleaseName,
  PublishReleaseError,
  readAndVerifyLocalReleaseAssets,
  validatePublishOptions,
  type LocalReleaseAsset,
  type ReleaseChannel,
} from "./publish-release.ts";

export interface PreflightOptions {
  readonly dir: string;
  readonly version: string;
  readonly channel: ReleaseChannel;
  readonly tag: string;
  readonly sha: string;
  readonly stage?: "rc" | "stable";
  readonly dryRun?: boolean;
}

export interface PreflightReport {
  readonly assetCount: number;
  readonly manifestFile: string;
  readonly desktopFeedFile: string;
  readonly hostFeedFile: string;
  readonly hostArchiveCount: number;
}

function isObjectRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function readJsonObject(filePath: string, label: string): Record<string, unknown> {
  let parsed: unknown;
  try {
    parsed = JSON.parse(NodeFS.readFileSync(filePath, "utf8")) as unknown;
  } catch {
    throw new PublishReleaseError(`Preflight: ${label} is not valid JSON.`);
  }
  if (!isObjectRecord(parsed)) {
    throw new PublishReleaseError(`Preflight: ${label} must be a JSON object.`);
  }
  return parsed;
}

export function preflightReleaseManifest(options: PreflightOptions): PreflightReport {
  const dryRun = options.dryRun ?? false;
  validatePublishOptions({
    repo: "goat-si/goat2-releases",
    dir: options.dir,
    version: options.version,
    tag: options.tag,
    channel: options.channel,
    ...(options.stage !== undefined ? { stage: options.stage } : {}),
    name: formatReleaseName(options.channel, options.version, options.sha),
    sha: options.sha,
    dryRun,
  });

  const assets = readAndVerifyLocalReleaseAssets({
    dir: options.dir,
    version: options.version,
    channel: options.channel,
    sha: options.sha,
    requireSha256SumsSig: !dryRun,
    requireMldsa65Sig: !dryRun && options.channel === "stable",
  });
  const byName = new Map<string, LocalReleaseAsset>(assets.map((asset) => [asset.name, asset]));

  const shortSha = options.sha.slice(0, 12);
  const feedChannel = feedChannelFor(options.channel);
  const manifestFile = `goat2-release-manifest-${options.channel}-${options.version}-${shortSha}.json`;
  const desktopFeedFile = `${feedChannel}.json`;
  const hostFeedFile = `host-${feedChannel}.json`;

  const manifest = readJsonObject(NodePath.join(options.dir, manifestFile), manifestFile);
  if (manifest.tag !== options.tag) {
    throw new PublishReleaseError(`Preflight: ${manifestFile} tag "${String(manifest.tag)}" !== "${options.tag}".`);
  }
  if (manifest.version !== options.version) {
    throw new PublishReleaseError(`Preflight: ${manifestFile} version "${String(manifest.version)}" !== "${options.version}".`);
  }
  if (manifest.channel !== options.channel) {
    throw new PublishReleaseError(`Preflight: ${manifestFile} channel "${String(manifest.channel)}" !== "${options.channel}".`);
  }
  if (manifest.commit !== options.sha) {
    throw new PublishReleaseError(`Preflight: ${manifestFile} commit "${String(manifest.commit)}" !== "${options.sha}".`);
  }

  const desktopFeed = readJsonObject(NodePath.join(options.dir, desktopFeedFile), desktopFeedFile);
  if (desktopFeed.version !== options.version) {
    throw new PublishReleaseError(`Preflight: ${desktopFeedFile} version "${String(desktopFeed.version)}" !== "${options.version}".`);
  }
  const expectedDesktopFeedChannel =
    options.channel === "stable" && options.stage === "rc" ? "rc" : feedChannel;
  if (desktopFeed.channel !== expectedDesktopFeedChannel) {
    throw new PublishReleaseError(`Preflight: ${desktopFeedFile} channel "${String(desktopFeed.channel)}" !== "${expectedDesktopFeedChannel}".`);
  }

  const hostFeed = readJsonObject(NodePath.join(options.dir, hostFeedFile), hostFeedFile);
  if (hostFeed.tag !== options.tag || hostFeed.channel !== options.channel) {
    throw new PublishReleaseError(`Preflight: ${hostFeedFile} tag/channel mismatch.`);
  }
  const sumsUrl = typeof hostFeed.sha256sumsUrl === "string" ? hostFeed.sha256sumsUrl : "";
  if (!sumsUrl.startsWith("https://") || !sumsUrl.endsWith(`/${options.tag}/SHA256SUMS`)) {
    throw new PublishReleaseError(`Preflight: ${hostFeedFile} sha256sumsUrl must be HTTPS ending with /${options.tag}/SHA256SUMS.`);
  }
  if (!isObjectRecord(hostFeed.archives) || Object.keys(hostFeed.archives).length === 0) {
    throw new PublishReleaseError(`Preflight: ${hostFeedFile} archives map must be a non-empty object.`);
  }
  let hostArchiveCount = 0;
  for (const [platformKey, entry] of Object.entries(hostFeed.archives)) {
    if (!isObjectRecord(entry)) {
      throw new PublishReleaseError(`Preflight: ${hostFeedFile} archive entry "${platformKey}" must be an object.`);
    }
    const fileName = typeof entry.fileName === "string" ? entry.fileName : "";
    const url = typeof entry.url === "string" ? entry.url : "";
    const sha256 = typeof entry.sha256 === "string" ? entry.sha256.toLowerCase() : "";
    const size = typeof entry.size === "number" ? entry.size : -1;
    const local = byName.get(fileName);
    if (!local) {
      throw new PublishReleaseError(`Preflight: ${hostFeedFile} archive "${fileName}" missing from SHA256SUMS.`);
    }
    if (!url.startsWith("https://") || !url.endsWith(`/${options.tag}/${fileName}`)) {
      throw new PublishReleaseError(`Preflight: ${hostFeedFile} archive "${platformKey}" URL mismatch.`);
    }
    if (sha256 !== local.sha256 || size !== local.size) {
      throw new PublishReleaseError(`Preflight: ${hostFeedFile} archive "${fileName}" sha256/size mismatch with SHA256SUMS.`);
    }
    hostArchiveCount += 1;
  }

  const latestText = NodeFS.readFileSync(NodePath.join(options.dir, "latest"), "utf8").trim();
  if (latestText !== options.tag) {
    throw new PublishReleaseError(`Preflight: latest file "${latestText}" !== "${options.tag}".`);
  }

  return {
    assetCount: assets.length,
    manifestFile,
    desktopFeedFile,
    hostFeedFile,
    hostArchiveCount,
  };
}

export function parsePreflightCliArgs(argv: readonly string[]): PreflightOptions {
  let dir = "";
  let version = "";
  let channel = "";
  let tag = "";
  let sha = "";
  let stage: "rc" | "stable" | undefined;
  let dryRun = false;

  const take = (flag: string, idx: number): string => {
    const val = argv[idx + 1];
    if (val === undefined || val.startsWith("--")) {
      throw new PublishReleaseError(`${flag} requires a value.`);
    }
    return val;
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--dir") { dir = take(arg, i); i += 1; }
    else if (arg === "--version") { version = take(arg, i); i += 1; }
    else if (arg === "--channel") { channel = take(arg, i); i += 1; }
    else if (arg === "--tag") { tag = take(arg, i); i += 1; }
    else if (arg === "--sha") { sha = take(arg, i); i += 1; }
    else if (arg === "--stage") {
      const s = take(arg, i);
      if (s !== "rc" && s !== "stable") throw new PublishReleaseError("--stage must be stable or rc.");
      stage = s;
      i += 1;
    } else if (arg === "--dry-run") { dryRun = true; }
    else throw new PublishReleaseError(`Unknown argument: ${String(arg)}`);
  }
  if (channel !== "nightly" && channel !== "stable") {
    throw new PublishReleaseError("--channel must be nightly or stable.");
  }
  return {
    dir,
    version,
    channel,
    tag,
    sha,
    ...(stage !== undefined ? { stage } : {}),
    dryRun,
  };
}

if (import.meta.main) {
  try {
    const options = parsePreflightCliArgs(NodeProcess.argv.slice(2));
    const report = preflightReleaseManifest(options);
    NodeProcess.stdout.write(
      `release-manifest-preflight: OK (${report.assetCount} assets, ${report.hostArchiveCount} host archives, ${report.manifestFile})\n`,
    );
  } catch (error: unknown) {
    const message = error instanceof Error ? error.message : String(error);
    NodeProcess.stderr.write(`release-manifest-preflight: ${message}\n`);
    NodeProcess.exit(1);
  }
}
