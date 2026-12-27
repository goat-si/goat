import * as NodeAssert from "node:assert/strict";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeTest from "node:test";

import {
  compareSemverVersions,
  createGitHubReleasesClient,
  feedChannelFor,
  formatReleaseName,
  gitBlobSha,
  parsePublishCliArgs,
  publishRelease,
  readAndVerifyLocalReleaseAssets,
  requiredAssetNames,
  sha256Hex,
  SHA256SUMS_MLDSA65_SIG_FILE,
  writePublishOutputs,
  type GitHubRelease,
  type GitHubReleaseAsset,
  type GitHubReleasesClient,
  type PublishCliOptions,
  type ReleaseChannel,
} from "./publish-release.ts";

const TEST_SHA = "d23021ae6611223344556677889900aabbccddee";
const TEST_SHORT_SHA = TEST_SHA.slice(0, 12);
const NIGHTLY_VERSION = "0.1.0-nightly.20261203.1";
const STABLE_VERSION = "0.1.0";
const EXPECTED_BASE_ASSETS = 18; // 17 required files + SHA256SUMS
const EXPECTED_TOTAL_ASSETS = 20; // 17 required files + SHA256SUMS + SHA256SUMS.sig + release public key
const EXPECTED_STABLE_TOTAL_ASSETS = 21; // + SHA256SUMS.mldsa65.sig, which stable requires

function makeTempReleaseDir(
  t: NodeTest.TestContext,
  channel: ReleaseChannel,
  version: string,
  sha = TEST_SHA,
  extraFiles: Record<string, string> = {},
  options: { readonly includeSig?: boolean; readonly includeMldsaSig?: boolean; readonly includePublicKey?: boolean } = {},
): string {
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-publish-test-"));
  t.after(() => {
    NodeFS.rmSync(dir, { recursive: true, force: true });
  });
  const required = requiredAssetNames(version, channel, sha);
  const files: Record<string, string> = {};
  for (const name of required) {
    files[name] =
      name === "latest"
        ? `goat2-v${version}\n`
        : `content-for-${name}-${version}-${sha.slice(0, 12)}\n`;
  }
  if (options.includePublicKey ?? (options.includeSig !== false)) {
    files["release-public-key.pem"] = NodeFS.readFileSync(new URL("../../apps/desktop/resources/release-public-key.pem", import.meta.url), "utf8");
  }
  Object.assign(files, extraFiles);

  const sumLines: string[] = [];
  for (const [name, content] of Object.entries(files)) {
    const bytes = Buffer.from(content, "utf8");
    NodeFS.writeFileSync(NodePath.join(dir, name), bytes);
    sumLines.push(`${sha256Hex(bytes)}  ${name}`);
  }
  NodeFS.writeFileSync(NodePath.join(dir, "SHA256SUMS"), `${sumLines.join("\n")}\n`, "utf8");
  if (options.includeSig !== false) {
    NodeFS.writeFileSync(
      NodePath.join(dir, "SHA256SUMS.sig"),
      `${Buffer.alloc(64, 0xab).toString("base64")}\n`,
      "utf8",
    );
  }
  // Stable releases must carry the ML-DSA-65 signature (R4-PQ-1); nightlies only once the key is committed.
  if (options.includeMldsaSig ?? channel === "stable") {
    NodeFS.writeFileSync(
      NodePath.join(dir, SHA256SUMS_MLDSA65_SIG_FILE),
      `${Buffer.alloc(3309, 0xcd).toString("base64")}\n`,
      "utf8",
    );
  }
  return dir;
}

function makeOptions(
  dir: string,
  channel: ReleaseChannel,
  version: string,
  overrides: Partial<PublishCliOptions> = {},
): PublishCliOptions {
  const dryRun = overrides.dryRun ?? false;
  return {
    repo: "goat-si/goat2-releases",
    dir,
    version,
    tag: overrides.tag ?? (dryRun ? `goat2-dryrun-v${version}` : `goat2-v${version}`),
    channel,
    name: overrides.name ?? formatReleaseName(channel, version, TEST_SHA),
    sha: TEST_SHA,
    dryRun,
    ...overrides,
  };
}

class FakeGitHubClient implements GitHubReleasesClient {
  releases: GitHubRelease[] = [];
  assetsByRelease = new Map<number, GitHubReleaseAsset[]>();
  assetBytesById = new Map<number, Uint8Array>();
  contentsByPath = new Map<string, string>();
  putContentsCalls: Array<{ repoPath: string; tag: string; sha?: string }> = [];
  uploadCalls: string[] = [];
  deleteCalls: number[] = [];
  publishCalls: Array<{ id: number; tag: string; prerelease: boolean; makeLatest: "false" | "true"; body: string }> = [];
  createDraftCalls: Array<{ tag: string; prerelease: boolean; target?: string }> = [];
  events: string[] = [];
  failOnPublishDraft = false;
  failOnPutContents = false;
  nextId = 100;

  async listReleases(): Promise<readonly GitHubRelease[]> {
    return [...this.releases];
  }

  async listAssets(releaseId: number): Promise<readonly GitHubReleaseAsset[]> {
    return [...(this.assetsByRelease.get(releaseId) ?? [])];
  }

  async getRelease(releaseId: number): Promise<GitHubRelease> {
    this.events.push(`getRelease:${releaseId}`);
    const found = this.releases.find((r) => r.id === releaseId);
    if (!found) throw new Error(`release ${releaseId} not found`);
    return found;
  }

  async createDraft(input: {
    readonly tag: string;
    readonly name: string;
    readonly body: string;
    readonly prerelease: boolean;
    readonly target?: string;
  }): Promise<GitHubRelease> {
    this.events.push(`createDraft:${input.tag}`);
    this.createDraftCalls.push({
      tag: input.tag,
      prerelease: input.prerelease,
      target: input.target,
    });
    const release: GitHubRelease = {
      id: ++this.nextId,
      tag_name: input.tag,
      draft: true,
      prerelease: input.prerelease,
      name: input.name,
      html_url: `https://github.com/goat-si/goat2-releases/releases/tag/${input.tag}`,
    };
    this.releases.push(release);
    this.assetsByRelease.set(release.id, []);
    return release;
  }

  async publishDraft(input: {
    readonly id: number;
    readonly tag: string;
    readonly prerelease: boolean;
    readonly makeLatest: "false" | "true";
    readonly name: string;
    readonly body: string;
  }): Promise<void> {
    this.events.push(`publishDraft:${input.id}:${input.makeLatest}`);
    if (this.failOnPublishDraft) {
      throw new Error("simulated publishDraft failure");
    }
    this.publishCalls.push({
      id: input.id,
      tag: input.tag,
      prerelease: input.prerelease,
      makeLatest: input.makeLatest,
      body: input.body,
    });
    const index = this.releases.findIndex((r) => r.id === input.id);
    if (index === -1) throw new Error(`release ${input.id} not found`);
    const existing = this.releases[index];
    if (!existing) throw new Error("missing release");
    this.releases[index] = {
      ...existing,
      tag_name: input.tag,
      draft: false,
      prerelease: input.prerelease,
      name: input.name,
    };
  }

  async deleteAsset(assetId: number): Promise<void> {
    this.deleteCalls.push(assetId);
    for (const [releaseId, list] of this.assetsByRelease.entries()) {
      this.assetsByRelease.set(
        releaseId,
        list.filter((asset) => asset.id !== assetId),
      );
    }
    this.assetBytesById.delete(assetId);
  }

  async uploadAsset(
    releaseId: number,
    name: string,
    bytes: Uint8Array,
  ): Promise<GitHubReleaseAsset> {
    this.uploadCalls.push(name);
    const id = ++this.nextId;
    const asset: GitHubReleaseAsset = {
      id,
      name,
      size: bytes.byteLength,
      digest: `sha256:${sha256Hex(bytes)}`,
      state: "uploaded",
    };
    const list = this.assetsByRelease.get(releaseId) ?? [];
    list.push(asset);
    this.assetsByRelease.set(releaseId, list);
    this.assetBytesById.set(id, Uint8Array.from(bytes));
    return asset;
  }

  async downloadAsset(assetId: number): Promise<Uint8Array> {
    const bytes = this.assetBytesById.get(assetId);
    if (!bytes) throw new Error(`asset ${assetId} not found`);
    return bytes;
  }

  async getContents(repoPath: string): Promise<{ readonly sha: string } | null> {
    const sha = this.contentsByPath.get(repoPath);
    return sha === undefined ? null : { sha };
  }

  async putContents(
    repoPath: string,
    bytes: Uint8Array,
    tag: string,
    sha?: string,
  ): Promise<void> {
    this.events.push(`putContents:${repoPath}`);
    if (this.failOnPutContents) {
      throw new Error(`simulated putContents failure on ${repoPath}`);
    }
    this.putContentsCalls.push({ repoPath, tag, sha });
    this.contentsByPath.set(repoPath, gitBlobSha(bytes));
  }
}

NodeTest.test("compareSemverVersions orders stable and nightly semver strictly", () => {
  NodeAssert.ok(compareSemverVersions("0.1.0", "0.2.0") < 0);
  NodeAssert.ok(compareSemverVersions("0.2.0", "0.1.9") > 0);
  NodeAssert.ok(compareSemverVersions("0.1.0-nightly.20261203.2", "0.1.0-nightly.20261203.10") < 0);
  NodeAssert.ok(compareSemverVersions("0.1.0-nightly.20261202.9", "0.1.0-nightly.20261203.1") < 0);
  NodeAssert.ok(compareSemverVersions("0.1.0-nightly.20261203.9", "0.1.0") < 0);
  NodeAssert.equal(compareSemverVersions("0.1.0", "0.1.0"), 0);
});

NodeTest.test("readAndVerifyLocalReleaseAssets validates all 5 platform desktop+host assets", (t) => {
  const nightlyDir = makeTempReleaseDir(t, "nightly", NIGHTLY_VERSION);
  const nightlyAssets = readAndVerifyLocalReleaseAssets({
    dir: nightlyDir,
    version: NIGHTLY_VERSION,
    channel: "nightly",
    sha: TEST_SHA,
  });
  NodeAssert.equal(nightlyAssets.length, EXPECTED_TOTAL_ASSETS);
  for (const expectedName of [
    `GOAT-2-nightly-${NIGHTLY_VERSION}-${TEST_SHORT_SHA}-darwin-arm64.dmg`,
    `GOAT-2-nightly-${NIGHTLY_VERSION}-${TEST_SHORT_SHA}-darwin-arm64.zip`,
    `GOAT-2-nightly-${NIGHTLY_VERSION}-${TEST_SHORT_SHA}-linux-x64.tar.gz`,
    `GOAT-2-nightly-${NIGHTLY_VERSION}-${TEST_SHORT_SHA}-linux-arm64.tar.gz`,
    `GOAT-2-nightly-${NIGHTLY_VERSION}-${TEST_SHORT_SHA}-win-x64-setup.exe`,
    `GOAT-2-nightly-${NIGHTLY_VERSION}-${TEST_SHORT_SHA}-win-arm64-setup.exe`,
    "goat2-host-darwin-arm64.tar.gz",
    "goat2-host-linux-x64.tar.gz",
    "goat2-host-linux-arm64.tar.gz",
    "goat2-host-windows-x64.zip",
    "goat2-host-windows-arm64.zip",
    `goat2-release-manifest-nightly-${NIGHTLY_VERSION}-${TEST_SHORT_SHA}.json`,
    "latest",
    "nightly.json",
    "host-nightly.json",
    "install-goat2-server.sh",
    "install-goat2-server.ps1",
    "SHA256SUMS",
    "SHA256SUMS.sig",
    "release-public-key.pem",
  ]) {
    NodeAssert.ok(
      nightlyAssets.some((a) => a.name === expectedName),
      `expected nightly asset ${expectedName}`,
    );
  }

  const stableDir = makeTempReleaseDir(t, "stable", STABLE_VERSION);
  const stableAssets = readAndVerifyLocalReleaseAssets({
    dir: stableDir,
    version: STABLE_VERSION,
    channel: "stable",
    sha: TEST_SHA,
  });
  NodeAssert.equal(stableAssets.length, EXPECTED_STABLE_TOTAL_ASSETS);
  NodeAssert.ok(stableAssets.some((a) => a.name === "latest.json"));
  NodeAssert.ok(stableAssets.some((a) => a.name === "host-latest.json"));
  NodeAssert.ok(stableAssets.some((a) => a.name === "latest"));
});

NodeTest.test("SHA256SUMS validation rejects empty, duplicate, traversal, unexpected, missing, and mismatched files", (t) => {
  const emptyDir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-empty-"));
  t.after(() => NodeFS.rmSync(emptyDir, { recursive: true, force: true }));
  NodeAssert.throws(
    () => readAndVerifyLocalReleaseAssets({ dir: emptyDir, version: NIGHTLY_VERSION, channel: "nightly", sha: TEST_SHA }),
    /Missing SHA256SUMS/,
  );

  NodeFS.writeFileSync(NodePath.join(emptyDir, "SHA256SUMS"), "\n  \n");
  NodeAssert.throws(
    () => readAndVerifyLocalReleaseAssets({ dir: emptyDir, version: NIGHTLY_VERSION, channel: "nightly", sha: TEST_SHA }),
    /must not be empty/,
  );

  const dupDir = makeTempReleaseDir(t, "nightly", NIGHTLY_VERSION);
  const sumsPath = NodePath.join(dupDir, "SHA256SUMS");
  const firstLine = NodeFS.readFileSync(sumsPath, "utf8").split("\n")[0];
  NodeFS.appendFileSync(sumsPath, `${firstLine}\n`);
  NodeAssert.throws(
    () => readAndVerifyLocalReleaseAssets({ dir: dupDir, version: NIGHTLY_VERSION, channel: "nightly", sha: TEST_SHA }),
    /Invalid or duplicate SHA256SUMS/,
  );

  const travDir = makeTempReleaseDir(t, "nightly", NIGHTLY_VERSION);
  NodeFS.appendFileSync(NodePath.join(travDir, "SHA256SUMS"), `${"a".repeat(64)}  ../escape.txt\n`);
  NodeAssert.throws(
    () => readAndVerifyLocalReleaseAssets({ dir: travDir, version: NIGHTLY_VERSION, channel: "nightly", sha: TEST_SHA }),
    /Invalid or duplicate SHA256SUMS/,
  );

  const extraDir = makeTempReleaseDir(t, "nightly", NIGHTLY_VERSION);
  NodeFS.writeFileSync(NodePath.join(extraDir, "untracked.bin"), "oops");
  NodeAssert.throws(
    () => readAndVerifyLocalReleaseAssets({ dir: extraDir, version: NIGHTLY_VERSION, channel: "nightly", sha: TEST_SHA }),
    /unexpected file outside SHA256SUMS/,
  );

  // Missing host-nightly.json must be rejected.
  const missingHostFeedDir = makeTempReleaseDir(t, "nightly", NIGHTLY_VERSION);
  NodeFS.rmSync(NodePath.join(missingHostFeedDir, "host-nightly.json"));
  const filteredSums = NodeFS.readFileSync(NodePath.join(missingHostFeedDir, "SHA256SUMS"), "utf8")
    .split("\n")
    .filter((line) => !line.endsWith(" host-nightly.json"))
    .join("\n");
  NodeFS.writeFileSync(NodePath.join(missingHostFeedDir, "SHA256SUMS"), filteredSums);
  NodeAssert.throws(
    () => readAndVerifyLocalReleaseAssets({ dir: missingHostFeedDir, version: NIGHTLY_VERSION, channel: "nightly", sha: TEST_SHA }),
    /missing required release files: host-nightly\.json/,
  );

  // Checksum mismatch fails before any network call.
  const mismatchDir = makeTempReleaseDir(t, "nightly", NIGHTLY_VERSION);
  const dmgName = `GOAT-2-nightly-${NIGHTLY_VERSION}-${TEST_SHORT_SHA}-darwin-arm64.dmg`;
  NodeFS.writeFileSync(NodePath.join(mismatchDir, dmgName), "tampered-bytes");
  NodeAssert.throws(
    () => readAndVerifyLocalReleaseAssets({ dir: mismatchDir, version: NIGHTLY_VERSION, channel: "nightly", sha: TEST_SHA }),
    /Local SHA-256 mismatch/,
  );

  // Listing SHA256SUMS.sig inside SHA256SUMS itself must be rejected.
  const selfSigDir = makeTempReleaseDir(t, "nightly", NIGHTLY_VERSION);
  NodeFS.appendFileSync(NodePath.join(selfSigDir, "SHA256SUMS"), `${"b".repeat(64)}  SHA256SUMS.sig\n`);
  NodeAssert.throws(
    () => readAndVerifyLocalReleaseAssets({ dir: selfSigDir, version: NIGHTLY_VERSION, channel: "nightly", sha: TEST_SHA }),
    /Invalid or duplicate SHA256SUMS/,
  );

  // Empty or oversized SHA256SUMS.sig must be rejected.
  const emptySigDir = makeTempReleaseDir(t, "nightly", NIGHTLY_VERSION);
  NodeFS.writeFileSync(NodePath.join(emptySigDir, "SHA256SUMS.sig"), "");
  NodeAssert.throws(
    () => readAndVerifyLocalReleaseAssets({ dir: emptySigDir, version: NIGHTLY_VERSION, channel: "nightly", sha: TEST_SHA, requireSha256SumsSig: true }),
    /Invalid SHA256SUMS\.sig/,
  );
  const bigSigDir = makeTempReleaseDir(t, "nightly", NIGHTLY_VERSION);
  NodeFS.writeFileSync(NodePath.join(bigSigDir, "SHA256SUMS.sig"), "x".repeat(4097));
  NodeAssert.throws(
    () => readAndVerifyLocalReleaseAssets({ dir: bigSigDir, version: NIGHTLY_VERSION, channel: "nightly", sha: TEST_SHA, requireSha256SumsSig: true }),
    /Invalid SHA256SUMS\.sig/,
  );
});

NodeTest.test("parsePublishCliArgs enforces tag/name contracts and parses --highlights or env", () => {
  const baseArgs = [
    "--repo", "goat-si/goat2-releases",
    "--dir", "/tmp/rel",
    "--version", NIGHTLY_VERSION,
    "--channel", "nightly",
    "--name", formatReleaseName("nightly", NIGHTLY_VERSION, TEST_SHA),
    "--sha", TEST_SHA,
  ];

  NodeAssert.throws(
    () => parsePublishCliArgs([...baseArgs, "--tag", `goat2-dryrun-v${NIGHTLY_VERSION}`]),
    /refusing/,
  );

  const fromFlag = parsePublishCliArgs([
    ...baseArgs,
    "--tag", `goat2-dryrun-v${NIGHTLY_VERSION}`,
    "--dry-run",
    "--highlights", "Cross-platform Linux and Windows builds",
  ]);
  NodeAssert.equal(fromFlag.dryRun, true);
  NodeAssert.equal(fromFlag.highlights, "Cross-platform Linux and Windows builds");

  const fromEnv = parsePublishCliArgs(
    [...baseArgs, "--tag", `goat2-v${NIGHTLY_VERSION}`],
    { GOAT2_RELEASE_HIGHLIGHTS: "- Faster boot\n- Signed feeds" },
  );
  NodeAssert.equal(fromEnv.highlights, "- Faster boot\n- Signed feeds");

  const blankEnv = parsePublishCliArgs(
    [...baseArgs, "--tag", `goat2-v${NIGHTLY_VERSION}`],
    { GOAT2_RELEASE_HIGHLIGHTS: "   \n  " },
  );
  NodeAssert.equal(blankEnv.highlights, undefined);
});

NodeTest.test("publishRelease dry-run renders ### Highlights, allows missing SHA256SUMS.sig, and performs zero mutations", async (t) => {
  const dir = makeTempReleaseDir(t, "stable", STABLE_VERSION);
  const options = makeOptions(dir, "stable", STABLE_VERSION, {
    dryRun: true,
    highlights: "- Cross-platform installers\n* Ed25519 signed update feeds",
  });
  const result = await publishRelease({ options });
  NodeAssert.equal(result.outcome, "dry-run");
  NodeAssert.equal(result.assetCount, EXPECTED_STABLE_TOTAL_ASSETS);
  NodeAssert.match(result.notes, /### Highlights\n\n- Cross-platform installers\n- Ed25519 signed update feeds/);
  NodeAssert.match(result.notes, /goat2-host-linux-x64\.tar\.gz/);
  NodeAssert.match(result.notes, /goat2-host-windows-arm64\.zip/);
  NodeAssert.match(result.notes, /SHA256SUMS\.sig/);
  NodeAssert.match(result.notes, /Download .*release-public-key\.pem.*SHA256SUMS/);
  NodeAssert.ok(result.notes.includes("openssl base64 -d -in SHA256SUMS.sig -out SHA256SUMS.sig.raw"));
  NodeAssert.ok(result.notes.includes("openssl pkeyutl -verify -pubin -inkey release-public-key.pem -rawin -in SHA256SUMS -sigfile SHA256SUMS.sig.raw"));
  NodeAssert.ok(result.notes.indexOf("openssl pkeyutl -verify") < result.notes.indexOf("shasum -a 256 -c"));

  const unsignedDryDir = makeTempReleaseDir(t, "stable", STABLE_VERSION, TEST_SHA, {}, { includeSig: false });
  const unsignedDryResult = await publishRelease({
    options: makeOptions(unsignedDryDir, "stable", STABLE_VERSION, { dryRun: true }),
  });
  NodeAssert.equal(unsignedDryResult.outcome, "dry-run");
  NodeAssert.equal(unsignedDryResult.assetCount, EXPECTED_BASE_ASSETS + 1);
  NodeAssert.doesNotMatch(unsignedDryResult.notes, /openssl pkeyutl/);
});

NodeTest.test("publishRelease fails closed on production publish when SHA256SUMS.sig is missing", async (t) => {
  const unsignedDir = makeTempReleaseDir(t, "nightly", NIGHTLY_VERSION, TEST_SHA, {}, { includeSig: false });
  const client = new FakeGitHubClient();
  await NodeAssert.rejects(
    () => publishRelease({ options: makeOptions(unsignedDir, "nightly", NIGHTLY_VERSION), client }),
    /Missing required SHA256SUMS\.sig/,
  );
  NodeAssert.equal(client.createDraftCalls.length, 0);
  NodeAssert.equal(client.uploadCalls.length, 0);
  NodeAssert.equal(client.publishCalls.length, 0);
  NodeAssert.equal(client.putContentsCalls.length, 0);
});

NodeTest.test("publishRelease requires a checksummed public key for a production release", async (t) => {
  const dir = makeTempReleaseDir(t, "nightly", NIGHTLY_VERSION, TEST_SHA, {}, { includePublicKey: false });
  const client = new FakeGitHubClient();
  await NodeAssert.rejects(
    () => publishRelease({ options: makeOptions(dir, "nightly", NIGHTLY_VERSION), client }),
    /SHA256SUMS is missing the release-public-key\.pem/,
  );
  NodeAssert.equal(client.createDraftCalls.length, 0);
});

NodeTest.test("publishRelease publishes live FIRST, confirms non-draft, then syncs feeds and installers", async (t) => {
  const dir = makeTempReleaseDir(t, "nightly", NIGHTLY_VERSION);
  const client = new FakeGitHubClient();

  const shBytes = NodeFS.readFileSync(NodePath.join(dir, "install-goat2-server.sh"));
  client.contentsByPath.set("install-goat2-server.sh", gitBlobSha(shBytes));
  client.contentsByPath.set("feeds/nightly.json", "0".repeat(40));

  const options = makeOptions(dir, "nightly", NIGHTLY_VERSION);
  const result = await publishRelease({ options, client });

  NodeAssert.equal(result.outcome, "published");
  NodeAssert.equal(client.uploadCalls.length, EXPECTED_TOTAL_ASSETS);
  NodeAssert.ok(client.uploadCalls.includes("SHA256SUMS.sig"));
  NodeAssert.ok(client.uploadCalls.includes("release-public-key.pem"));
  NodeAssert.deepEqual(
    client.putContentsCalls.map((c) => c.repoPath),
    ["feeds/nightly.json", "feeds/host-nightly.json", "install-goat2-server.ps1"],
  );
  NodeAssert.equal(client.putContentsCalls[0]?.sha, "0".repeat(40));
  NodeAssert.equal(client.putContentsCalls[1]?.sha, undefined);

  // Verify publishDraft -> getRelease strictly precedes every putContents call!
  const publishIdx = client.events.findIndex((e) => e.startsWith("publishDraft:"));
  const getReleaseIdx = client.events.findIndex((e) => e.startsWith("getRelease:"));
  const firstPutIdx = client.events.findIndex((e) => e.startsWith("putContents:"));
  NodeAssert.ok(publishIdx >= 0 && getReleaseIdx > publishIdx && firstPutIdx > getReleaseIdx);

  // If publishDraft throws, putContents MUST NEVER be called.
  const failClient = new FakeGitHubClient();
  failClient.failOnPublishDraft = true;
  await NodeAssert.rejects(
    () => publishRelease({ options, client: failClient }),
    /simulated publishDraft failure/,
  );
  NodeAssert.equal(failClient.putContentsCalls.length, 0);
});

NodeTest.test("publishRelease waits for GitHub to show a feed it just wrote, and still refuses one that stays wrong", async (t) => {
  /** Answers the reads right after a write with the content from before it. */
  class LateClient extends FakeGitHubClient {
    private readonly late = new Map<string, number>();
    private readonly staleReads: number;
    constructor(staleReads: number) {
      super();
      this.staleReads = staleReads;
    }
    override async getContents(repoPath: string): Promise<{ readonly sha: string } | null> {
      const left = this.late.get(repoPath) ?? 0;
      if (left > 0) {
        this.late.set(repoPath, left - 1);
        return { sha: "0".repeat(40) };
      }
      return super.getContents(repoPath);
    }
    override async putContents(repoPath: string, bytes: Uint8Array, tag: string, sha?: string): Promise<void> {
      await super.putContents(repoPath, bytes, tag, sha);
      this.late.set(repoPath, this.staleReads);
    }
  }
  const options = makeOptions(makeTempReleaseDir(t, "nightly", NIGHTLY_VERSION), "nightly", NIGHTLY_VERSION);
  const waits: number[] = [];
  const sleep = async (ms: number) => void waits.push(ms);

  const late = new LateClient(2);
  NodeAssert.equal((await publishRelease({ options, client: late, sleep })).outcome, "published");
  NodeAssert.ok(late.putContentsCalls.length > 0);
  NodeAssert.deepEqual(waits, late.putContentsCalls.flatMap(() => [1_000, 2_000]));

  waits.length = 0;
  await NodeAssert.rejects(
    () => publishRelease({ options, client: new LateClient(Number.POSITIVE_INFINITY), sleep }),
    /Synced repository file verification failed/u,
  );
  NodeAssert.deepEqual(waits, [1_000, 2_000, 4_000, 8_000, 15_000], "bounded: 30 s for the first file, then it stops");
});

NodeTest.test("publishRelease enforces monotonic SemVer rollback protection for nightly and stable with zero mutations", async (t) => {
  // Older nightly refused when a newer nightly is published.
  const olderNightlyDir = makeTempReleaseDir(t, "nightly", "0.1.0-nightly.20261203.2");
  const nightlyClient = new FakeGitHubClient();
  nightlyClient.releases.push({
    id: 1,
    tag_name: "goat2-v0.1.0-nightly.20261203.10",
    draft: false,
    prerelease: true,
    name: `GOAT 2 Nightly 0.1.0-nightly.20261203.10 (${TEST_SHORT_SHA})`,
  });
  await NodeAssert.rejects(
    () =>
      publishRelease({
        options: makeOptions(olderNightlyDir, "nightly", "0.1.0-nightly.20261203.2"),
        client: nightlyClient,
      }),
    /Refusing to publish superseded nightly version 0\.1\.0-nightly\.20261203\.2: newer release 0\.1\.0-nightly\.20261203\.10 is already published/,
  );
  NodeAssert.equal(nightlyClient.createDraftCalls.length, 0);
  NodeAssert.equal(nightlyClient.uploadCalls.length, 0);
  NodeAssert.equal(nightlyClient.publishCalls.length, 0);
  NodeAssert.equal(nightlyClient.putContentsCalls.length, 0);

  // Older stable refused when a newer stable is published.
  const olderStableDir = makeTempReleaseDir(t, "stable", "0.1.0");
  const stableClient = new FakeGitHubClient();
  stableClient.releases.push({
    id: 2,
    tag_name: "goat2-v0.2.0",
    draft: false,
    prerelease: false,
    name: `GOAT 2 0.2.0 (${TEST_SHORT_SHA})`,
  });
  await NodeAssert.rejects(
    () =>
      publishRelease({
        options: makeOptions(olderStableDir, "stable", "0.1.0"),
        client: stableClient,
      }),
    /Refusing to publish superseded stable version 0\.1\.0: newer release 0\.2\.0 is already published/,
  );
  NodeAssert.equal(stableClient.createDraftCalls.length, 0);
  NodeAssert.equal(stableClient.uploadCalls.length, 0);
  NodeAssert.equal(stableClient.publishCalls.length, 0);
  NodeAssert.equal(stableClient.putContentsCalls.length, 0);
});

NodeTest.test("publishRelease reconciles draft, syncs stable latest+host feeds, and handles already-published retries safely", async (t) => {
  const dir = makeTempReleaseDir(t, "stable", STABLE_VERSION);
  const client = new FakeGitHubClient();

  const draft = await client.createDraft({
    tag: `goat2-v${STABLE_VERSION}`,
    name: formatReleaseName("stable", STABLE_VERSION, TEST_SHA),
    body: "old",
    prerelease: false,
  });
  const keepName = `${feedChannelFor("stable")}.json`;
  const keptAsset = await client.uploadAsset(
    draft.id,
    keepName,
    NodeFS.readFileSync(NodePath.join(dir, keepName)),
  );
  const badAsset = await client.uploadAsset(draft.id, "install-goat2-server.sh", Buffer.from("corrupt"));
  const strayAsset = await client.uploadAsset(draft.id, "stray.txt", Buffer.from("stray"));
  client.uploadCalls = [];
  client.createDraftCalls = [];

  const options = makeOptions(dir, "stable", STABLE_VERSION);
  const first = await publishRelease({ options, client });
  NodeAssert.equal(first.outcome, "published");
  NodeAssert.equal(client.createDraftCalls.length, 0);
  NodeAssert.deepEqual(client.deleteCalls.sort((a, b) => a - b), [badAsset.id, strayAsset.id]);
  NodeAssert.ok(!client.uploadCalls.includes(keptAsset.name));
  NodeAssert.equal(client.uploadCalls.length, EXPECTED_STABLE_TOTAL_ASSETS - 1);
  NodeAssert.deepEqual(
    client.putContentsCalls.map((c) => c.repoPath),
    [
      "feeds/latest.json",
      "feeds/host-latest.json",
      "install-goat2-server.sh",
      "install-goat2-server.ps1",
      "latest",
    ],
  );

  // Retry when current & feed was missing (simulates interrupted sync): repairs feed and completes Stage 2 make_latest=true!
  client.contentsByPath.delete("feeds/host-latest.json");
  const publishedAssets = client.assetsByRelease.get(draft.id) ?? [];
  if (publishedAssets[0]) publishedAssets[0] = { ...publishedAssets[0], digest: null };
  client.uploadCalls = [];
  client.putContentsCalls = [];
  client.publishCalls = [];

  const repaired = await publishRelease({ options, client });
  NodeAssert.equal(repaired.outcome, "already-published");
  NodeAssert.equal(client.uploadCalls.length, 0);
  NodeAssert.deepEqual(
    client.publishCalls.map((c) => ({ tag: c.tag, makeLatest: c.makeLatest, prerelease: c.prerelease })),
    [{ tag: `goat2-v${STABLE_VERSION}`, makeLatest: "true", prerelease: false }],
  );
  NodeAssert.deepEqual(
    client.putContentsCalls.map((c) => c.repoPath),
    ["feeds/host-latest.json"],
  );

  // Retry when a NEWER stable is already published: MUST skip feed sync AND Stage 2 make_latest promotion!
  client.releases.push({
    id: 999,
    tag_name: "goat2-v0.2.0",
    draft: false,
    prerelease: false,
    name: `GOAT 2 0.2.0 (${TEST_SHORT_SHA})`,
  });
  client.contentsByPath.set("feeds/latest.json", "f".repeat(40));
  client.putContentsCalls = [];
  client.publishCalls = [];

  const supersededRetry = await publishRelease({ options, client });
  NodeAssert.equal(supersededRetry.outcome, "already-published");
  NodeAssert.equal(client.putContentsCalls.length, 0);
  NodeAssert.equal(client.publishCalls.length, 0);

  // Tamper remote asset bytes -> must refuse!
  if (publishedAssets[0]) {
    client.assetBytesById.set(publishedAssets[0].id, Buffer.from("different-bytes"));
  }
  await NodeAssert.rejects(
    () => publishRelease({ options, client }),
    /already published with different bytes/,
  );
});

NodeTest.test("createGitHubReleasesClient restricts token hosts, retries 5xx/429, and never leaks token", async () => {
  const secretToken = "ghs_super_secret_token_value_12345";
  const seenUrls: string[] = [];
  const sleeps: number[] = [];
  let attempt = 0;

  const client = createGitHubReleasesClient("goat-si/goat2-releases", {
    token: secretToken,
    retries: 3,
    sleep: async (ms) => { sleeps.push(ms); },
    fetch: async (input) => {
      const url = String(input);
      seenUrls.push(url);
      attempt += 1;
      if (attempt === 1) return new Response("server error", { status: 502 });
      if (attempt === 2) {
        return new Response("rate limited", { status: 429, headers: { "retry-after": "2" } });
      }
      if (url.includes("/releases?per_page=100")) {
        return new Response(JSON.stringify([]), {
          status: 200,
          headers: { link: '<https://evil.example/steal-token>; rel="next"' },
        });
      }
      return new Response(JSON.stringify({ sha: "abc" }), { status: 200 });
    },
  });

  await NodeAssert.rejects(
    () => client.listReleases(),
    (error: unknown) => {
      NodeAssert.ok(error instanceof Error);
      NodeAssert.match(error.message, /disallowed host/);
      NodeAssert.ok(!error.message.includes(secretToken));
      return true;
    },
  );
  NodeAssert.equal(sleeps.length, 2);
  NodeAssert.equal(sleeps[1], 2_000);
  NodeAssert.ok(!seenUrls.some((url) => url.includes("evil.example")));

  let contentsUrl = "";
  const pathClient = createGitHubReleasesClient("goat-si/goat2-releases", {
    token: secretToken,
    fetch: async (input) => {
      contentsUrl = String(input);
      return new Response(null, { status: 404 });
    },
  });
  NodeAssert.equal(await pathClient.getContents("feeds/host-nightly.json"), null);
  NodeAssert.equal(
    contentsUrl,
    "https://api.github.com/repos/goat-si/goat2-releases/contents/feeds/host-nightly.json?ref=main",
  );
});

NodeTest.test("writePublishOutputs appends release_url and outcome to GITHUB_OUTPUT", (t) => {
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-output-"));
  t.after(() => NodeFS.rmSync(dir, { recursive: true, force: true }));
  const outFile = NodePath.join(dir, "github_output.txt");

  writePublishOutputs(
    {
      outcome: "published",
      releaseUrl: "https://github.com/goat-si/goat2-releases/releases/tag/goat2-v0.1.0",
      assetCount: EXPECTED_TOTAL_ASSETS,
      notes: "",
    },
    { GITHUB_OUTPUT: outFile },
  );

  const written = NodeFS.readFileSync(outFile, "utf8");
  NodeAssert.equal(
    written,
    "release_url=https://github.com/goat-si/goat2-releases/releases/tag/goat2-v0.1.0\noutcome=published\n",
  );
});

NodeTest.test("ML-DSA-65 SHA256SUMS signature: required for stable, never inside SHA256SUMS, bounded", (t) => {
  const missing = makeTempReleaseDir(t, "stable", STABLE_VERSION, TEST_SHA, {}, { includeMldsaSig: false });
  NodeAssert.throws(
    () => readAndVerifyLocalReleaseAssets({ dir: missing, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA, requireSha256SumsSig: true, requireMldsa65Sig: true }),
    /Missing required SHA256SUMS\.mldsa65\.sig/,
  );
  // A nightly may still ship without it (before the release key is committed), and is published as-is.
  const nightly = makeTempReleaseDir(t, "nightly", NIGHTLY_VERSION);
  const nightlyAssets = readAndVerifyLocalReleaseAssets({ dir: nightly, version: NIGHTLY_VERSION, channel: "nightly", sha: TEST_SHA, requireSha256SumsSig: true });
  NodeAssert.ok(!nightlyAssets.some((a) => a.name === SHA256SUMS_MLDSA65_SIG_FILE));
  const signedNightly = makeTempReleaseDir(t, "nightly", NIGHTLY_VERSION, TEST_SHA, {}, { includeMldsaSig: true });
  const signedAssets = readAndVerifyLocalReleaseAssets({ dir: signedNightly, version: NIGHTLY_VERSION, channel: "nightly", sha: TEST_SHA, requireSha256SumsSig: true });
  NodeAssert.ok(signedAssets.some((a) => a.name === SHA256SUMS_MLDSA65_SIG_FILE));

  const listed = makeTempReleaseDir(t, "stable", STABLE_VERSION);
  NodeFS.appendFileSync(NodePath.join(listed, "SHA256SUMS"), `${"c".repeat(64)}  ${SHA256SUMS_MLDSA65_SIG_FILE}\n`);
  NodeAssert.throws(
    () => readAndVerifyLocalReleaseAssets({ dir: listed, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA }),
    /Invalid or duplicate SHA256SUMS entry/,
  );
  const big = makeTempReleaseDir(t, "stable", STABLE_VERSION);
  NodeFS.writeFileSync(NodePath.join(big, SHA256SUMS_MLDSA65_SIG_FILE), "A".repeat(8 * 1024 + 1));
  NodeAssert.throws(
    () => readAndVerifyLocalReleaseAssets({ dir: big, version: STABLE_VERSION, channel: "stable", sha: TEST_SHA }),
    /Invalid SHA256SUMS\.mldsa65\.sig/,
  );
});

NodeTest.test("publishRelease refuses a stable release without the ML-DSA-65 signature", async (t) => {
  const dir = makeTempReleaseDir(t, "stable", STABLE_VERSION, TEST_SHA, {}, { includeMldsaSig: false });
  const client = new FakeGitHubClient();
  await NodeAssert.rejects(
    () => publishRelease({ options: makeOptions(dir, "stable", STABLE_VERSION), client }),
    /Missing required SHA256SUMS\.mldsa65\.sig/,
  );
  NodeAssert.equal(client.createDraftCalls.length + client.uploadCalls.length + client.publishCalls.length, 0);
});

NodeTest.test("publishRelease never drops the ML-DSA-65 signature once a channel shipped one", async (t) => {
  const previous = (client: FakeGitHubClient, withMldsa: boolean): void => {
    client.releases.push({
      id: 7,
      tag_name: "goat2-v0.1.0-nightly.20261202.1",
      draft: false,
      prerelease: true,
      name: `GOAT 2 Nightly 0.1.0-nightly.20261202.1 (${TEST_SHORT_SHA})`,
    });
    client.assetsByRelease.set(7, [
      { id: 70, name: "SHA256SUMS", size: 1 },
      ...(withMldsa ? [{ id: 71, name: SHA256SUMS_MLDSA65_SIG_FILE, size: 1 }] : []),
    ]);
  };
  // The previous nightly had it: one without it is refused before any mutation.
  const unsigned = makeTempReleaseDir(t, "nightly", NIGHTLY_VERSION);
  const strict = new FakeGitHubClient();
  previous(strict, true);
  await NodeAssert.rejects(
    () => publishRelease({ options: makeOptions(unsigned, "nightly", NIGHTLY_VERSION), client: strict }),
    /Refusing to publish without SHA256SUMS\.mldsa65\.sig: the previous nightly release goat2-v0\.1\.0-nightly\.20261202\.1 has one/,
  );
  NodeAssert.equal(strict.createDraftCalls.length + strict.uploadCalls.length + strict.publishCalls.length + strict.putContentsCalls.length, 0);

  // With it, the same release publishes and uploads it.
  const signed = makeTempReleaseDir(t, "nightly", NIGHTLY_VERSION, TEST_SHA, {}, { includeMldsaSig: true });
  const ok = new FakeGitHubClient();
  previous(ok, true);
  NodeAssert.equal((await publishRelease({ options: makeOptions(signed, "nightly", NIGHTLY_VERSION), client: ok })).outcome, "published");
  NodeAssert.ok(ok.uploadCalls.includes(SHA256SUMS_MLDSA65_SIG_FILE));

  // Before the channel ever shipped one, a nightly without it still publishes (the transition).
  const transitional = new FakeGitHubClient();
  previous(transitional, false);
  NodeAssert.equal((await publishRelease({ options: makeOptions(unsigned, "nightly", NIGHTLY_VERSION), client: transitional })).outcome, "published");
});

NodeTest.test("publishRelease enforces monotonic live desktop feed serial (blocks rollback-undo and older-serial publishes)", async (t) => {
  const dir = makeTempReleaseDir(t, "stable", STABLE_VERSION, TEST_SHA, {}, { includeMldsaSig: true });
  const feedPath = NodePath.join(dir, "latest.json");
  NodeFS.writeFileSync(feedPath, JSON.stringify({ version: STABLE_VERSION, channel: "latest", serial: 1000 }), "utf8");
  const updatedSums = NodeFS.readFileSync(NodePath.join(dir, "SHA256SUMS"), "utf8")
    .split(/\r?\n/)
    .filter((l) => l.trim().length > 0)
    .map((line) => (line.endsWith("  latest.json") ? `${sha256Hex(NodeFS.readFileSync(feedPath))}  latest.json` : line));
  NodeFS.writeFileSync(NodePath.join(dir, "SHA256SUMS"), `${updatedSums.join("\n")}\n`, "utf8");

  const client = new FakeGitHubClient() as FakeGitHubClient & { getLiveFeedJson?: (p: string) => Promise<string | null> };
  client.getLiveFeedJson = async (repoPath) =>
    repoPath === "feeds/latest.json" ? JSON.stringify({ version: "0.0.9", channel: "latest", serial: 2000 }) : null;

  await NodeAssert.rejects(
    () => publishRelease({ options: makeOptions(dir, "stable", STABLE_VERSION), client }),
    /non-monotonic stable feed serial 1000 \(live feed serial is 2000\)/,
  );
  NodeAssert.equal(client.createDraftCalls.length, 0);
  NodeAssert.equal(client.publishCalls.length, 0);
});

NodeTest.test("publishRelease --stage rc publishes immutable goat2-vX.Y.Z as prerelease without syncing Stable feeds", async (t) => {
  const dir = makeTempReleaseDir(t, "stable", STABLE_VERSION, TEST_SHA, {}, { includeMldsaSig: true });
  const client = new FakeGitHubClient();
  const res = await publishRelease({
    options: { ...makeOptions(dir, "stable", STABLE_VERSION), stage: "rc" },
    client,
  });
  NodeAssert.equal(res.outcome, "published");
  NodeAssert.equal(client.createDraftCalls[0]?.prerelease, true);
  NodeAssert.equal(client.publishCalls[0]?.prerelease, true);
  NodeAssert.equal(client.putContentsCalls.length, 0, "RC staging must not touch feeds/latest.json or latest");
});

NodeTest.test("the publish CLI checks both Stable holds before a live publication", () => {
  const args = [
    "--repo", "goat-si/goat2-releases", "--dir", "release", "--version", STABLE_VERSION,
    "--channel", "stable", "--name", formatReleaseName("stable", STABLE_VERSION, TEST_SHA),
    "--sha", TEST_SHA, "--tag", `goat2-v${STABLE_VERSION}`,
  ];
  NodeAssert.throws(() => parsePublishCliArgs(args, { GITHUB_ACTIONS: "true", GOAT2_STABLE_HOLD: "" }), /Missing workflow binding for GOAT_STABLE_HOLD/);
  for (const name of ["GOAT2_STABLE_HOLD", "GOAT_STABLE_HOLD"]) {
    NodeAssert.throws(() => parsePublishCliArgs(args, { [name]: "yes" }), new RegExp(name));
    NodeAssert.ok(parsePublishCliArgs([...args, "--dry-run"], { [name]: "yes" }).dryRun);
  }
});
