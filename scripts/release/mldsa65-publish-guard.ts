#!/usr/bin/env node
// Publish-time ML-DSA-65 continuity gate (R4-PQ-1). The release workflow runs THIS file from its own commit
// (github.workflow_sha), so a dispatch that builds an older commit cannot skip it with that commit's older scripts.
// Usage: mldsa65-publish-guard.ts --repo OWNER/REPO --dir DIR --channel nightly|stable --tag TAG [--trusted-key-file PEM]
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeProcess from "node:process";
import { MAX_MLDSA65_SIG_FILE_BYTES, SHA256SUMS_MLDSA65_SIG_FILE, checkMldsa65PublishContinuity } from "./mldsa65.ts";
import {
  compareSemverVersions, createGitHubReleasesClient, extractChannelReleaseVersion,
  type GitHubRelease, type GitHubReleasesClient, type ReleaseChannel,
} from "./publish-release.ts";

const MAX_SUMS_BYTES = 1024 * 1024;

/** The newest published release of `channel` other than `tag`, with its SHA256SUMS and ML-DSA-65 signature. */
export async function previousChannelRelease(
  client: GitHubReleasesClient,
  channel: ReleaseChannel,
  tag: string,
): Promise<{ readonly tag: string; readonly sums: Uint8Array; readonly signature: string | undefined } | undefined> {
  let newest: { readonly release: GitHubRelease; readonly version: string } | undefined;
  for (const release of await client.listReleases()) {
    if (release.draft || release.tag_name === tag) continue;
    const version = extractChannelReleaseVersion(release, channel);
    if (version !== null && (newest === undefined || compareSemverVersions(version, newest.version) > 0)) newest = { release, version };
  }
  if (newest === undefined) return undefined;
  const assets = await client.listAssets(newest.release.id);
  const sumsAsset = assets.find((a) => a.name === "SHA256SUMS");
  const sigAsset = assets.find((a) => a.name === SHA256SUMS_MLDSA65_SIG_FILE);
  if (sigAsset === undefined) return { tag: newest.release.tag_name, sums: new Uint8Array(), signature: undefined };
  if (sumsAsset === undefined || sumsAsset.size > MAX_SUMS_BYTES || sigAsset.size > MAX_MLDSA65_SIG_FILE_BYTES) {
    throw new Error(`${newest.release.tag_name} has an unusable SHA256SUMS / ${SHA256SUMS_MLDSA65_SIG_FILE} pair.`);
  }
  const sums = await client.downloadAsset(sumsAsset.id);
  const sig = await client.downloadAsset(sigAsset.id);
  if (sums.byteLength > MAX_SUMS_BYTES || sig.byteLength > MAX_MLDSA65_SIG_FILE_BYTES) {
    throw new Error(`${newest.release.tag_name} served an oversized SHA256SUMS / ${SHA256SUMS_MLDSA65_SIG_FILE}.`);
  }
  return { tag: newest.release.tag_name, sums, signature: Buffer.from(sig).toString("utf8") };
}

export async function runMldsa65PublishGuard(input: {
  readonly client: GitHubReleasesClient;
  readonly dir: string;
  readonly channel: ReleaseChannel;
  readonly tag: string;
  readonly trustedPublicKeyPem: string | undefined;
}): Promise<void> {
  const sigPath = NodePath.join(input.dir, SHA256SUMS_MLDSA65_SIG_FILE);
  const candidate = {
    sums: NodeFS.readFileSync(NodePath.join(input.dir, "SHA256SUMS")),
    signature: NodeFS.existsSync(sigPath) ? NodeFS.readFileSync(sigPath, "utf8") : undefined,
  };
  const previous = await previousChannelRelease(input.client, input.channel, input.tag);
  checkMldsa65PublishContinuity({ trustedPublicKeyPem: input.trustedPublicKeyPem, candidate, previous });
}

async function main(argv: readonly string[]): Promise<void> {
  const values = new Map<string, string>();
  for (let i = 0; i < argv.length; i += 2) {
    const flag = argv[i] ?? "";
    const value = argv[i + 1];
    if (!["--repo", "--dir", "--channel", "--tag", "--trusted-key-file"].includes(flag) || value === undefined) {
      throw new Error(`Unknown or incomplete option: ${flag}`);
    }
    values.set(flag, value);
  }
  const req = (flag: string): string => {
    const value = values.get(flag);
    if (value === undefined) throw new Error(`Missing ${flag}`);
    return value;
  };
  const channel = req("--channel");
  if (channel !== "nightly" && channel !== "stable") throw new Error("--channel must be nightly or stable");
  const keyFile = values.get("--trusted-key-file");
  const client = createGitHubReleasesClient(req("--repo"), { token: NodeProcess.env.GOAT_RELEASES_TOKEN?.trim() ?? "" });
  await runMldsa65PublishGuard({
    client, dir: req("--dir"), channel, tag: req("--tag"),
    trustedPublicKeyPem: keyFile === undefined ? undefined : NodeFS.readFileSync(keyFile, "utf8"),
  });
  NodeProcess.stdout.write("mldsa65-publish-guard: ok\n");
}

if (import.meta.main) {
  main(NodeProcess.argv.slice(2)).catch((error: unknown) => {
    NodeProcess.stderr.write(`mldsa65-publish-guard: ${error instanceof Error ? error.message : String(error)}\n`);
    NodeProcess.exit(1);
  });
}
