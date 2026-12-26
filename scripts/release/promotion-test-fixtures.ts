import { createHash, generateKeyPairSync } from "node:crypto";
import { signDesktopFeed, desktopFeedExpiresAt } from "./desktop-feed.ts";
import { SHA256SUMS_MLDSA65_SIG_FILE, signMlDsa65Base64 } from "./mldsa65.ts";
import {
  formatSha256Sums,
  signEd25519Base64,
  type HostReleaseFeed,
  type ReleaseManifest,
  type UpdateFeedManifest,
} from "./release-types.ts";

export interface GeneratedReleaseKeypairs {
  readonly ed25519PrivatePem: string;
  readonly ed25519PublicPem: string;
  readonly mldsa65PrivatePem: string;
  readonly mldsa65PublicPem: string;
}

export function generateReleaseKeypairs(): GeneratedReleaseKeypairs {
  const ed = generateKeyPairSync("ed25519");
  const pq = generateKeyPairSync("ml-dsa-65");
  return {
    ed25519PrivatePem: ed.privateKey.export({ type: "pkcs8", format: "pem" }).toString().trim(),
    ed25519PublicPem: ed.publicKey.export({ type: "spki", format: "pem" }).toString().trim(),
    mldsa65PrivatePem: pq.privateKey.export({ type: "pkcs8", format: "pem" }).toString().trim(),
    mldsa65PublicPem: pq.publicKey.export({ type: "spki", format: "pem" }).toString().trim(),
  };
}

export interface MockReleaseBundle {
  readonly tag: string;
  readonly version: string;
  readonly channel: "nightly" | "stable";
  readonly sha: string;
  readonly shortSha: string;
  readonly releaseName: string;
  readonly builtAt: string;
  readonly serial: number;
  readonly files: Map<string, Uint8Array>;
  readonly manifest: ReleaseManifest;
  readonly desktopFeed: UpdateFeedManifest;
  readonly hostFeed: HostReleaseFeed;
}

function sha256Hex(bytes: Uint8Array): string {
  return createHash("sha256").update(bytes).digest("hex");
}

function sha512Hex(bytes: Uint8Array): string {
  return createHash("sha512").update(bytes).digest("hex");
}

function sha512Base64(bytes: Uint8Array): string {
  return createHash("sha512").update(bytes).digest("base64");
}

export function buildMockReleaseBundle(input: {
  readonly tag: string;
  readonly version: string;
  readonly channel: "nightly" | "stable";
  readonly sha: string;
  readonly builtAt: string;
  readonly serial: number;
  readonly keys: GeneratedReleaseKeypairs;
  readonly repo?: string;
  readonly includeMldsa65?: boolean;
  readonly includeLinuxAppImageAndDeb?: boolean;
  readonly includeLatestYml?: boolean;
  readonly includeChannelSafeWebDist?: boolean;
  readonly salt?: string;
}): MockReleaseBundle {
  const repo = input.repo ?? "goat-si/goat2-releases";
  const shortSha = input.sha.slice(0, 12);
  const feedChannel = input.channel === "nightly" ? "nightly" : "latest";
  const releaseName =
    input.channel === "nightly"
      ? `GOAT 2 Nightly ${input.version} (${shortSha})`
      : `GOAT 2 ${input.version} (${shortSha})`;
  const salt = input.salt ?? `${input.tag}:${input.version}`;
  const files = new Map<string, Uint8Array>();

  const desktopEntries = [
    { key: "darwin-arm64", name: `GOAT-2-${input.channel}-${input.version}-${shortSha}-darwin-arm64.dmg` },
    { key: "darwin-arm64-zip", name: `GOAT-2-${input.channel}-${input.version}-${shortSha}-darwin-arm64.zip` },
    { key: "linux-x64", name: `GOAT-2-${input.channel}-${input.version}-${shortSha}-linux-x64.tar.gz` },
    { key: "linux-arm64", name: `GOAT-2-${input.channel}-${input.version}-${shortSha}-linux-arm64.tar.gz` },
    { key: "win32-x64", name: `GOAT-2-${input.channel}-${input.version}-${shortSha}-win-x64-setup.exe` },
    { key: "win32-arm64", name: `GOAT-2-${input.channel}-${input.version}-${shortSha}-win-arm64-setup.exe` },
  ] as const;

  for (const entry of desktopEntries) {
    files.set(entry.name, Buffer.from(`binary:${salt}:${entry.name}`, "utf8"));
  }

  const optionalLinuxNames: string[] = [];
  if (input.includeLinuxAppImageAndDeb) {
    const appImage = `GOAT-2-${input.channel}-${input.version}-${shortSha}-linux-x64.AppImage`;
    const deb = `GOAT-2-${input.channel}-${input.version}-${shortSha}-linux-x64.deb`;
    files.set(appImage, Buffer.from(`appimage:${salt}:${appImage}`, "utf8"));
    files.set(deb, Buffer.from(`deb:${salt}:${deb}`, "utf8"));
    optionalLinuxNames.push(appImage, deb);
  }

  const hostEntries = [
    { key: "darwin-arm64", name: "goat2-host-darwin-arm64.tar.gz" },
    { key: "linux-x64", name: "goat2-host-linux-x64.tar.gz" },
    { key: "linux-arm64", name: "goat2-host-linux-arm64.tar.gz" },
    { key: "windows-x64", name: "goat2-host-windows-x64.zip" },
    { key: "windows-arm64", name: "goat2-host-windows-arm64.zip" },
  ] as const;

  for (const entry of hostEntries) {
    files.set(entry.name, Buffer.from(`host:${salt}:${entry.name}`, "utf8"));
  }

  const channelSafeWebDistName = `goat2-web-dist-${shortSha}.tar.gz`;
  if (input.includeChannelSafeWebDist) {
    files.set(channelSafeWebDistName, Buffer.from(`web-dist:${salt}:${channelSafeWebDistName}`, "utf8"));
  }

  files.set("install-goat2-server.sh", Buffer.from(`#!/bin/sh\n# ${input.tag}\n`, "utf8"));
  files.set("install-goat2-server.ps1", Buffer.from(`# ${input.tag}\n`, "utf8"));
  files.set("latest", Buffer.from(`${input.tag}\n`, "utf8"));
  files.set("release-public-key.pem", Buffer.from(`${input.keys.ed25519PublicPem}\n`, "utf8"));

  const dlBase = `https://github.com/${repo}/releases/download/${encodeURIComponent(input.tag)}`;

  const manifestAssets = [
    ...desktopEntries.map((e) => e.name),
    ...optionalLinuxNames,
    ...hostEntries.map((e) => e.name),
    ...(input.includeChannelSafeWebDist ? [channelSafeWebDistName] : []),
  ]
    .sort()
    .map((name) => {
      const bytes = files.get(name) ?? new Uint8Array();
      return {
        name,
        size: bytes.byteLength,
        sha256: sha256Hex(bytes),
        sha512: sha512Hex(bytes),
      };
    });

  const manifest: ReleaseManifest = {
    schemaVersion: 1,
    version: input.version,
    channel: input.channel,
    tag: input.tag,
    commit: input.sha,
    shortSha,
    releaseName,
    builtAt: input.builtAt,
    desktop: { teamId: "U9ATA49N28", notarized: true, stapled: true },
    assets: manifestAssets,
  };
  files.set(
    `goat2-release-manifest-${input.channel}-${input.version}-${shortSha}.json`,
    Buffer.from(`${JSON.stringify(manifest, null, 2)}\n`, "utf8"),
  );

  const feedPlatforms: Record<string, UpdateFeedManifest["platforms"][string]> = {};
  for (const entry of desktopEntries) {
    if (entry.key === "darwin-arm64-zip") continue;
    const bytes = files.get(entry.name) ?? new Uint8Array();
    feedPlatforms[entry.key] = {
      url: `${dlBase}/${encodeURIComponent(entry.name)}`,
      sha256: sha256Hex(bytes),
      sha512: sha512Hex(bytes),
      size: bytes.byteLength,
      fileName: entry.name,
      signature: signEd25519Base64(bytes, input.keys.ed25519PrivatePem),
      signatureAlgorithm: "ed25519",
    };
  }
  const unsignedFeed: UpdateFeedManifest = {
    version: input.version,
    releaseDate: input.builtAt,
    releaseName,
    releaseNotes: `${releaseName} (${input.tag})`,
    platforms: feedPlatforms,
    channel: feedChannel,
    serial: input.serial,
    expiresAt: desktopFeedExpiresAt(input.builtAt),
  };
  const desktopFeed = signDesktopFeed(unsignedFeed, input.keys.ed25519PrivatePem, [input.keys.ed25519PublicPem]);
  files.set(`${feedChannel}.json`, Buffer.from(`${JSON.stringify(desktopFeed, null, 2)}\n`, "utf8"));

  const archives: Record<string, HostReleaseFeed["archives"][string]> = {};
  for (const entry of hostEntries) {
    const bytes = files.get(entry.name) ?? new Uint8Array();
    archives[entry.key] = {
      fileName: entry.name,
      url: `${dlBase}/${encodeURIComponent(entry.name)}`,
      sha256: sha256Hex(bytes),
      size: bytes.byteLength,
    };
  }
  const hostFeed: HostReleaseFeed = {
    schemaVersion: 1,
    tag: input.tag,
    version: input.version,
    channel: input.channel,
    commit: input.sha,
    shortSha,
    sha256sumsUrl: `${dlBase}/SHA256SUMS`,
    archives,
  };
  files.set(`host-${feedChannel}.json`, Buffer.from(`${JSON.stringify(hostFeed, null, 2)}\n`, "utf8"));

  if (input.includeLatestYml) {
    const winExeName = `GOAT-2-${input.channel}-${input.version}-${shortSha}-win-x64-setup.exe`;
    const winBytes = files.get(winExeName) ?? new Uint8Array();
    const latestYml = [
      `version: ${input.version}`,
      "files:",
      `  - url: ${winExeName}`,
      `    sha512: ${sha512Base64(winBytes)}`,
      `    size: ${winBytes.byteLength}`,
      `path: ${winExeName}`,
      `sha512: ${sha512Base64(winBytes)}`,
      `releaseDate: '${input.builtAt}'`,
      "",
    ].join("\n");
    files.set("latest.yml", Buffer.from(latestYml, "utf8"));

    const macZipName = `GOAT-2-${input.channel}-${input.version}-${shortSha}-darwin-arm64.zip`;
    const macBytes = files.get(macZipName) ?? new Uint8Array();
    const latestMacYml = [
      `version: ${input.version}`,
      "files:",
      `  - url: ${macZipName}`,
      `    sha512: ${sha512Base64(macBytes)}`,
      `    size: ${macBytes.byteLength}`,
      `path: ${macZipName}`,
      `sha512: ${sha512Base64(macBytes)}`,
      `releaseDate: '${input.builtAt}'`,
      "",
    ].join("\n");
    files.set("latest-mac.yml", Buffer.from(latestMacYml, "utf8"));
  }

  const sumEntries = [...files.entries()].map(([name, bytes]) => ({ name, sha256: sha256Hex(bytes) }));
  const sumsContent = formatSha256Sums(sumEntries);
  const sumsBytes = Buffer.from(sumsContent, "utf8");
  files.set("SHA256SUMS", sumsBytes);
  files.set("SHA256SUMS.sig", Buffer.from(`${signEd25519Base64(sumsBytes, input.keys.ed25519PrivatePem)}\n`, "utf8"));
  if (input.includeMldsa65 !== false) {
    files.set(
      SHA256SUMS_MLDSA65_SIG_FILE,
      Buffer.from(`${signMlDsa65Base64(sumsBytes, input.keys.mldsa65PrivatePem)}\n`, "utf8"),
    );
  }

  return {
    tag: input.tag,
    version: input.version,
    channel: input.channel,
    sha: input.sha,
    shortSha,
    releaseName,
    builtAt: input.builtAt,
    serial: input.serial,
    files,
    manifest,
    desktopFeed,
    hostFeed,
  };
}
