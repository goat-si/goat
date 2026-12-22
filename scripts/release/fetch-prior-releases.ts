#!/usr/bin/env node
// Downloads the files of the newest earlier releases of a channel, to build delta patches from
// (`verify-release-artifacts.ts assemble --delta-base-dir`, release-deltas.ts). Every file is checked against its own release's
// SHA256SUMS, and that against the trusted release key. This runs in a workflow step of its own, without signing keys.
//
// Patches are an optimization: an earlier release that cannot be downloaded or does not verify is left out with a warning and
// never stops the new release.
import { createHash } from "node:crypto";
import { createWriteStream } from "node:fs";
import { mkdir, readFile, rm, statfs } from "node:fs/promises";
import { join, resolve } from "node:path";
import { Readable } from "node:stream";
import { pipeline } from "node:stream/promises";
import { SHA256SUMS_MLDSA65_SIG_FILE, verifyMlDsa65Base64 } from "./mldsa65.ts";
import { compareSemverVersions } from "./publish-release.ts";
import { deltaTargets, priorAssetName, type ReleaseIdentity } from "./release-deltas.ts";
import {
  GOAT2_RELEASES_REPO, isMainModule, parseReleaseTag, parseSha256Sums, shortShaOf, validateReleaseChannel, verifyEd25519Base64,
} from "./release-types.ts";

export const DEFAULT_PRIOR_RELEASES = 3;
export const MAX_PRIOR_RELEASES = 10;
/** Kept free on the disk for the release itself, its patches and one rebuilt file. */
const RESERVED_DISK_BYTES = 8 * 1024 ** 3;
const MAX_SMALL_FILE_BYTES = 1024 * 1024;
const MAX_LIST_PAGES = 5;

interface Asset {
  readonly name: string;
  readonly size: number;
  readonly browser_download_url: string;
}

interface Release {
  readonly tag_name: string;
  readonly draft: boolean;
  readonly prerelease: boolean;
  readonly assets: readonly Asset[];
}

export interface FetchPriorReleasesOptions extends Omit<ReleaseIdentity, "shortSha"> {
  readonly repo: string;
  readonly sha: string;
  readonly count: number;
  readonly outDir: string;
  readonly publicKeyPem: string;
  readonly mldsa65PublicKeyPem?: string | undefined;
  readonly token?: string | undefined;
  readonly fetch?: typeof globalThis.fetch;
  readonly freeBytes?: (dir: string) => Promise<number>;
  readonly warn?: (line: string) => void;
}

/** `DELTA_PRIOR_RELEASES`: empty means the default, 0 turns patches off. */
export function parsePriorCount(raw: string | undefined): number {
  const text = raw?.trim() ?? "";
  if (text === "") return DEFAULT_PRIOR_RELEASES;
  const count = Number(text);
  if (!/^\d+$/u.test(text) || count > MAX_PRIOR_RELEASES) throw new Error(`The number of prior releases must be 0 to ${MAX_PRIOR_RELEASES}, got: ${text}`);
  return count;
}

async function listEarlierReleases(options: FetchPriorReleasesOptions, fetchImpl: typeof globalThis.fetch): Promise<Array<Release & { readonly version: string }>> {
  const found = [];
  for (let page = 1; page <= MAX_LIST_PAGES; page += 1) {
    const response = await fetchImpl(`https://api.github.com/repos/${options.repo}/releases?per_page=100&page=${page}`, {
      headers: { accept: "application/vnd.github+json", ...(options.token ? { authorization: `Bearer ${options.token}` } : {}) },
      signal: AbortSignal.timeout(60_000),
    });
    if (!response.ok) throw new Error(`listing releases answered HTTP ${response.status}`);
    const releases = (await response.json()) as Release[];
    for (const release of releases) {
      // Other products publish into the same repository; a release candidate is a prerelease with a stable tag.
      if (release.draft || !release.tag_name.startsWith("goat2-v") || (options.channel === "stable" && release.prerelease)) continue;
      const { channel, version } = parseReleaseTag(release.tag_name);
      if (channel === options.channel && compareSemverVersions(version, options.version) < 0) found.push({ ...release, version });
    }
    if (releases.length < 100) break;
  }
  return found.sort((a, b) => compareSemverVersions(b.version, a.version)).slice(0, options.count);
}

async function download(asset: Asset, repo: string, fetchImpl: typeof globalThis.fetch): Promise<Response> {
  if (!asset.browser_download_url.startsWith(`https://github.com/${repo}/releases/download/`)) throw new Error(`${asset.name} has an unexpected download URL`);
  const response = await fetchImpl(asset.browser_download_url, { signal: AbortSignal.timeout(10 * 60_000) });
  if (!response.ok || response.body === null) throw new Error(`${asset.name} answered HTTP ${response.status}`);
  return response;
}

async function downloadText(release: Release, name: string, repo: string, fetchImpl: typeof globalThis.fetch): Promise<string> {
  const asset = release.assets.find((entry) => entry.name === name);
  if (asset === undefined || asset.size > MAX_SMALL_FILE_BYTES) throw new Error(`${name} is missing or too large`);
  return (await download(asset, repo, fetchImpl)).text();
}

/** Downloads into `<outDir>/<tag>/`; answers the files kept, as `<tag>/<name>`. */
export async function fetchPriorReleases(options: FetchPriorReleasesOptions): Promise<string[]> {
  const fetchImpl = options.fetch ?? globalThis.fetch;
  const freeBytes = options.freeBytes ?? (async (dir: string) => { const fs = await statfs(dir); return fs.bavail * fs.bsize; });
  const warn = options.warn ?? ((line: string) => process.stdout.write(`::warning::${line}\n`));
  const identity: ReleaseIdentity = { channel: options.channel, version: options.version, shortSha: shortShaOf(options.sha) };
  await mkdir(options.outDir, { recursive: true });
  if (options.count === 0) return [];
  const kept: string[] = [];
  let releases: Awaited<ReturnType<typeof listEarlierReleases>>;
  try {
    releases = await listEarlierReleases(options, fetchImpl);
  } catch (error) {
    warn(`No delta patches: ${String(error)}`);
    return [];
  }
  for (const release of releases) {
    const tag = release.tag_name;
    let sums: Map<string, string>;
    try {
      const text = await downloadText(release, "SHA256SUMS", options.repo, fetchImpl);
      const bytes = Buffer.from(text, "utf8");
      if (!verifyEd25519Base64(bytes, await downloadText(release, "SHA256SUMS.sig", options.repo, fetchImpl), options.publicKeyPem)) {
        throw new Error("SHA256SUMS.sig does not verify under the release key");
      }
      if (options.mldsa65PublicKeyPem !== undefined && release.assets.some((asset) => asset.name === SHA256SUMS_MLDSA65_SIG_FILE)) {
        const signature = await downloadText(release, SHA256SUMS_MLDSA65_SIG_FILE, options.repo, fetchImpl);
        if (!verifyMlDsa65Base64(bytes, signature, options.mldsa65PublicKeyPem)) throw new Error(`${SHA256SUMS_MLDSA65_SIG_FILE} does not verify`);
      }
      sums = new Map(parseSha256Sums(text).map((entry) => [entry.name, entry.sha256]));
    } catch (error) {
      warn(`No delta patches from ${tag}: ${String(error)}`);
      continue;
    }
    for (const file of deltaTargets(identity).flatMap((target) => target.files)) {
      const name = priorAssetName(file, identity, release.version, [...sums.keys()]);
      const asset = release.assets.find((entry) => entry.name === name);
      if (name === undefined || asset === undefined) continue;
      if ((await freeBytes(options.outDir)) - asset.size < RESERVED_DISK_BYTES) {
        warn(`Delta patches cover fewer earlier releases: not enough free disk space for ${tag}/${name}`);
        return kept;
      }
      const path = join(options.outDir, tag, name);
      try {
        await mkdir(join(options.outDir, tag), { recursive: true });
        const body = (await download(asset, options.repo, fetchImpl)).body;
        if (body === null) throw new Error("empty response");
        const hash = createHash("sha256");
        await pipeline(
          Readable.fromWeb(body as import("node:stream/web").ReadableStream),
          async function* (chunks: AsyncIterable<Buffer>) {
            let size = 0;
            for await (const chunk of chunks) {
              size += chunk.length;
              if (size > asset.size) throw new Error("the download is longer than its release says");
              hash.update(chunk);
              yield chunk;
            }
          },
          createWriteStream(path, { flags: "wx" }),
        );
        if (hash.digest("hex") !== sums.get(name)) throw new Error("the digest differs from the signed SHA256SUMS");
        kept.push(`${tag}/${name}`);
      } catch (error) {
        await rm(path, { force: true });
        warn(`No delta patch from ${tag}/${name}: ${String(error)}`);
      }
    }
  }
  return kept;
}

if (isMainModule(import.meta.url)) {
  try {
    const argv = process.argv.slice(2);
    const values = new Map<string, string>();
    for (let i = 0; i < argv.length; i += 2) {
      const [flag, value] = [argv[i] ?? "", argv[i + 1]];
      if (!["--repo", "--channel", "--version", "--sha", "--count", "--out", "--public-key-file", "--mldsa65-public-key-file"].includes(flag) || value === undefined) {
        throw new Error(`Unknown option or missing value: ${flag}`);
      }
      values.set(flag, value);
    }
    const need = (flag: string): string => {
      const value = values.get(flag);
      if (!value) throw new Error(`Missing required flag: ${flag}`);
      return value;
    };
    const mldsaFile = values.get("--mldsa65-public-key-file");
    const kept = await fetchPriorReleases({
      repo: values.get("--repo") ?? GOAT2_RELEASES_REPO,
      channel: validateReleaseChannel(need("--channel")),
      version: need("--version"),
      sha: need("--sha"),
      count: parsePriorCount(values.get("--count")),
      outDir: resolve(need("--out")),
      publicKeyPem: await readFile(need("--public-key-file"), "utf8"),
      ...(mldsaFile !== undefined ? { mldsa65PublicKeyPem: await readFile(mldsaFile, "utf8") } : {}),
      token: process.env["GH_TOKEN"],
    });
    process.stdout.write(`Verified ${kept.length} file(s) of earlier releases for delta patches.\n${kept.map((name) => `  ${name}\n`).join("")}`);
  } catch (error) {
    process.stderr.write(`fetch-prior-releases: ${error instanceof Error ? error.message : String(error)}\n`);
    process.exit(1);
  }
}
