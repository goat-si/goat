#!/usr/bin/env node
// Publishes the Office viewer packs that office-packs.ts wrote, one release of goat-si/goat2-releases for each folder. The app
// downloads them the first time a person opens such a document, so they have to be public before the app is.
//
//   publish-office-packs.ts --lock <file> --dir <dir> --repo owner/name                    publish, then check
//   publish-office-packs.ts --lock <file> --dir <dir> --dry-run [--download-base <url>]    check only, changes nothing
//
// The lock is apps/web/office-packs.lock.json of the released commit, the one inside its app. Only the packs it describes are published.
// A pack release is never changed or deleted once it is public: older apps and rollbacks download from it. A file is named by the
// SHA-256 of its unpacked bytes, so its name says what it has to contain.
import { createHash } from "node:crypto";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { parseArgs } from "node:util";
import { gunzipSync } from "node:zlib";
import { createGitHubReleasesClient, type GitHubRelease, type GitHubReleaseAsset, type GitHubReleasesClient } from "./publish-release.ts";

const PACK_FILE = /^([0-9a-f]{64})\.(gz|bin)$/u;
/** Far above any pack file, so a wrong or hostile answer cannot fill the memory. */
const MAX_UNPACKED_BYTES = 256 * 1024 * 1024;

export interface OfficePackFolder {
  readonly tag: string;
  readonly files: readonly { readonly name: string; readonly bytes: Uint8Array }[];
}

type PackClient = Pick<
  GitHubReleasesClient,
  "listReleases" | "listAssets" | "getRelease" | "createDraft" | "publishDraft" | "deleteAsset" | "uploadAsset" | "downloadAsset"
>;

export interface PublishOfficePacksInput {
  readonly packs: readonly OfficePackFolder[];
  readonly client: PackClient;
  /** Reads a published file the way the app does, without a token. */
  readonly download: (tag: string, name: string) => Promise<Uint8Array>;
  /** The tag releases/latest answers, which installers may follow. */
  readonly latestTag: () => Promise<string | null>;
  readonly log: (line: string) => void;
}

const sha256 = (bytes: Uint8Array): string => createHash("sha256").update(bytes).digest("hex");

/** What the app asks for: each pack's tag and file names, made from the lock the way office-packs.ts and the app make them. */
export function expectedOfficePacks(lockText: string): Map<string, readonly string[]> {
  const lock = JSON.parse(lockText) as {
    readonly schema?: unknown;
    readonly packs: Readonly<Record<string, { readonly files: readonly string[] }>>;
    readonly files: Readonly<Record<string, { readonly sha256: string; readonly encoding: string }>>;
  };
  if (lock.schema !== 1) throw new Error("Unsupported office pack lock schema: " + String(lock.schema));
  const packs = new Map<string, readonly string[]>();
  for (const [pack, { files }] of Object.entries(lock.packs)) {
    if (!/^[a-z]+$/u.test(pack)) throw new Error("Not an office pack name: " + pack);
    const names = files.map((name) => {
      const file = lock.files[name];
      const asset = file === undefined ? "" : file.sha256 + (file.encoding === "gzip" ? ".gz" : ".bin");
      if (!PACK_FILE.test(asset)) throw new Error("The lock does not describe " + name);
      return asset;
    }).sort();
    // Never "goat2-", so no feed, installer or listing that looks for goat2-v<version> finds a pack.
    packs.set("office-pack-" + pack + "-" + sha256(Buffer.from(names.join("\n"), "utf8")).slice(0, 16), names);
  }
  if (packs.size === 0) throw new Error("The lock describes no packs");
  return packs;
}

/** Fails unless the file unpacks to the content its name promises. */
export function checkOfficePackFile(name: string, bytes: Uint8Array): void {
  const [, expected, extension] = PACK_FILE.exec(name) ?? [];
  if (expected === undefined) throw new Error("Not an office pack file: " + name);
  let unpacked = bytes;
  if (extension === "gz") {
    try {
      unpacked = gunzipSync(bytes, { maxOutputLength: MAX_UNPACKED_BYTES });
    } catch (cause) {
      throw new Error(name + " cannot be unpacked", { cause });
    }
  }
  if (sha256(unpacked) !== expected) throw new Error(name + " does not contain what its name says");
}

/** Reads the packs the lock describes. The folder has to hold exactly those, so nothing else can be published in their place. */
export function readOfficePackFolders(dir: string, expected: ReadonlyMap<string, readonly string[]>): OfficePackFolder[] {
  const same = (found: string[], wanted: Iterable<string>) => found.sort().join("\n") === [...wanted].sort().join("\n");
  if (!same(readdirSync(dir), expected.keys())) throw new Error(dir + " does not hold the packs of the lock");
  return [...expected].map(([tag, names]) => {
    if (!same(readdirSync(join(dir, tag)), names)) throw new Error(tag + " does not hold the files of the lock");
    const files = names.map((name) => ({ name, bytes: new Uint8Array(readFileSync(join(dir, tag, name))) }));
    for (const file of files) checkOfficePackFile(file.name, file.bytes);
    return { tag, files };
  });
}

/** Compares a release's files with the pack. The compressed bytes may differ from this build's, the content may not. */
async function checkDownloads(pack: OfficePackFolder, download: PublishOfficePacksInput["download"]): Promise<void> {
  for (const { name } of pack.files) checkOfficePackFile(name, await download(pack.tag, name));
}

/** Whether GitHub really stored these bytes. Read back, so a cut or damaged upload is found while it can still be replaced. */
async function holds(client: PackClient, asset: GitHubReleaseAsset, bytes: Uint8Array): Promise<boolean> {
  if (asset.size !== bytes.length || (asset.state !== undefined && asset.state !== "uploaded")) return false;
  return sha256(await client.downloadAsset(asset.id)) === sha256(bytes);
}

/** Another run may have published the draft in the meantime. A public pack release is never changed. */
async function requireDraft(client: PackClient, release: GitHubRelease): Promise<void> {
  if (!(await client.getRelease(release.id)).draft) throw new Error(release.tag_name + " was published by another run. Run this again.");
}

async function uploadMissing(client: PackClient, draft: GitHubRelease, pack: OfficePackFolder): Promise<void> {
  await requireDraft(client, draft);
  const kept = new Set<string>();
  // An earlier run may have stopped here. Only this draft is cleaned up, never a public release.
  for (const asset of await client.listAssets(draft.id)) {
    const file = pack.files.find((entry) => entry.name === asset.name);
    if (file !== undefined && !kept.has(asset.name) && (await holds(client, asset, file.bytes))) kept.add(asset.name);
    else await client.deleteAsset(asset.id);
  }
  for (const { name, bytes } of pack.files) if (!kept.has(name)) await client.uploadAsset(draft.id, name, bytes);

  const stored = await client.listAssets(draft.id);
  if (stored.length !== pack.files.length) throw new Error(pack.tag + ": the draft does not hold the pack's files");
  for (const { name, bytes } of pack.files) {
    const asset = stored.find((entry) => entry.name === name);
    if (asset === undefined || !(await holds(client, asset, bytes))) throw new Error(pack.tag + ": " + name + " was not stored correctly");
  }
  await requireDraft(client, draft);
}

const assetNames = async (client: PackClient, release: GitHubRelease): Promise<string> =>
  (await client.listAssets(release.id)).map((asset) => asset.name).sort().join("\n");

export async function publishOfficePacks(input: PublishOfficePacksInput): Promise<void> {
  const { client, log } = input;
  const latestBefore = await input.latestTag();
  const releases = await client.listReleases();

  for (const pack of input.packs) {
    const names = pack.files.map((file) => file.name).join("\n");
    let release = releases.find((entry) => entry.tag_name === pack.tag && !entry.draft);
    if (release === undefined) {
      const text = { name: pack.tag, body: "Files the GOAT 2 document viewer downloads when it is first needed. This is not an app release." };
      const draft =
        releases.find((entry) => entry.tag_name === pack.tag && entry.draft) ??
        (await client.createDraft({ tag: pack.tag, ...text, prerelease: true }));
      await uploadMissing(client, draft, pack);
      await client.publishDraft({ id: draft.id, tag: pack.tag, prerelease: true, makeLatest: "false", ...text });
      release = await client.getRelease(draft.id);
      log(pack.tag + ": published, " + pack.files.length + " files");
    } else {
      log(pack.tag + ": already published");
    }
    if (release.draft || !release.prerelease || release.tag_name !== pack.tag) throw new Error(pack.tag + " must be a public prerelease");
    if ((await assetNames(client, release)) !== names) throw new Error(pack.tag + ": the public release does not hold the pack's files");
    await checkDownloads(pack, input.download);
    log(pack.tag + ": every file downloads and matches");
  }

  const latestAfter = await input.latestTag();
  if (latestAfter !== latestBefore) throw new Error("releases/latest changed from " + String(latestBefore) + " to " + String(latestAfter));
}

/** Downloads from <base>/<tag>/<name>. A file that was just published can take a moment to appear. */
export function officePackDownloader(base: string, options: { readonly attempts?: number; readonly waitMs?: number } = {}) {
  const { attempts = 5, waitMs = 5_000 } = options;
  return async (tag: string, name: string): Promise<Uint8Array> => {
    let problem = "";
    for (let attempt = 1; attempt <= attempts; attempt++) {
      if (attempt > 1) await new Promise((done) => setTimeout(done, waitMs));
      try {
        const response = await fetch([base, tag, name].join("/"), { signal: AbortSignal.timeout(60_000) });
        if (response.ok) return new Uint8Array(await response.arrayBuffer());
        problem = "HTTP " + response.status;
      } catch (cause) {
        problem = cause instanceof Error ? cause.message : String(cause);
      }
    }
    throw new Error(tag + "/" + name + " could not be downloaded: " + problem);
  };
}

/** Reads the redirect of releases/latest, which is what an installer that uses it would follow. */
async function readLatestTag(repo: string): Promise<string | null> {
  const response = await fetch("https://github.com/" + repo + "/releases/latest", { redirect: "manual", signal: AbortSignal.timeout(30_000) });
  if (response.status !== 302) throw new Error("releases/latest answered HTTP " + response.status);
  return /\/releases\/tag\/([^/]+)$/u.exec(response.headers.get("location") ?? "")?.[1] ?? null;
}

async function main(args: string[]): Promise<void> {
  const { values } = parseArgs({
    args,
    options: { repo: { type: "string" }, lock: { type: "string" }, dir: { type: "string" }, "download-base": { type: "string" }, "dry-run": { type: "boolean", default: false } },
  });
  const { repo, lock, dir } = values;
  const log = (line: string) => void process.stdout.write(line + "\n");
  if (lock === undefined || dir === undefined) throw new Error("--lock and --dir are required");
  const packs = readOfficePackFolders(dir, expectedOfficePacks(readFileSync(lock, "utf8")));
  for (const pack of packs) log(pack.tag + ": " + pack.files.length + " files ready");
  if (values["dry-run"]) {
    const base = values["download-base"];
    if (base !== undefined) {
      const download = officePackDownloader(base, { attempts: 1 });
      for (const pack of packs) {
        await checkDownloads(pack, download);
        log(pack.tag + ": every file downloads and matches");
      }
    }
    log("Dry run: nothing was published");
    return;
  }
  if (repo === undefined) throw new Error("--repo is required");
  if (values["download-base"] !== undefined) throw new Error("--download-base is only for --dry-run");
  await publishOfficePacks({
    packs,
    client: createGitHubReleasesClient(repo, { token: process.env.GOAT_RELEASES_TOKEN ?? "" }),
    download: officePackDownloader("https://github.com/" + repo + "/releases/download"),
    latestTag: () => readLatestTag(repo),
    log,
  });
}

if (process.argv[1] !== undefined && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main(process.argv.slice(2)).catch((error: unknown) => {
    process.stderr.write((error instanceof Error ? error.message : String(error)) + "\n");
    process.exitCode = 1;
  });
}
