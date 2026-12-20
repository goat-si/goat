import * as NodeAssert from "node:assert/strict";
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeTest from "node:test";
import {
  createGitHubReleasesClient,
  feedChannelFor,
  formatReleaseName,
  publishRelease,
  requiredAssetNames,
  sha256Hex,
  SHA256SUMS_MLDSA65_SIG_FILE,
  type GitHubRelease,
  type GitHubReleaseAsset,
  type GitHubReleasesClient,
  type ReleaseChannel,
} from "./publish-release.ts";
import { parsePreflightCliArgs, preflightReleaseManifest } from "./release-manifest-preflight.ts";

const REPO_ROOT = NodePath.join(import.meta.dirname, "..", "..");
const TEST_SHA = "d23021ae6611223344556677889900aabbccddee";
const TEST_SHORT_SHA = TEST_SHA.slice(0, 12);
const STABLE_VERSION = "0.2.0";
const NIGHTLY_VERSION = "0.2.0-nightly.20261220.1";

function buildValidReleaseDir(
  t: NodeTest.TestContext,
  channel: ReleaseChannel,
  version: string,
  overrides: {
    readonly manifestTag?: string;
    readonly manifestCommit?: string;
    readonly hostFeedSumsUrl?: string;
    readonly desktopFeedChannel?: string;
    readonly latestContent?: string;
    readonly tamperHostArchiveHash?: boolean;
  } = {},
): string {
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-preflight-test-"));
  t.after(() => NodeFS.rmSync(dir, { recursive: true, force: true }));

  const tag = `goat2-v${version}`;
  const feedChannel = feedChannelFor(channel);
  const required = requiredAssetNames(version, channel, TEST_SHA);
  const files: Record<string, Buffer> = {};

  for (const name of required) {
    files[name] = Buffer.from(`payload:${name}:${version}\n`, "utf8");
  }
  files["release-public-key.pem"] = NodeFS.readFileSync(
    NodePath.join(REPO_ROOT, "apps", "desktop", "resources", "release-public-key.pem"),
  );

  const manifestFile = `goat2-release-manifest-${channel}-${version}-${TEST_SHORT_SHA}.json`;
  files[manifestFile] = Buffer.from(
    JSON.stringify({
      schemaVersion: 1,
      tag: overrides.manifestTag ?? tag,
      version,
      channel,
      commit: overrides.manifestCommit ?? TEST_SHA,
    }),
    "utf8",
  );
  files[`${feedChannel}.json`] = Buffer.from(
    JSON.stringify({ version, channel: overrides.desktopFeedChannel ?? feedChannel, serial: 42 }),
    "utf8",
  );
  const hostArchiveName = "goat2-host-linux-x64.tar.gz";
  const hostArchiveBytes = files[hostArchiveName]!;
  files[`host-${feedChannel}.json`] = Buffer.from(
    JSON.stringify({
      schemaVersion: 1,
      tag,
      version,
      channel,
      sha256sumsUrl:
        overrides.hostFeedSumsUrl ?? `https://github.com/goat-si/goat2-releases/releases/download/${tag}/SHA256SUMS`,
      archives: {
        "linux-x64": {
          fileName: hostArchiveName,
          url: `https://github.com/goat-si/goat2-releases/releases/download/${tag}/${hostArchiveName}`,
          sha256: overrides.tamperHostArchiveHash ? "0".repeat(64) : sha256Hex(hostArchiveBytes),
          size: hostArchiveBytes.byteLength,
        },
      },
    }),
    "utf8",
  );
  files.latest = Buffer.from(`${overrides.latestContent ?? tag}\n`, "utf8");

  const sumLines: string[] = [];
  for (const [name, bytes] of Object.entries(files)) {
    NodeFS.writeFileSync(NodePath.join(dir, name), bytes);
    sumLines.push(`${sha256Hex(bytes)}  ${name}`);
  }
  NodeFS.writeFileSync(NodePath.join(dir, "SHA256SUMS"), `${sumLines.join("\n")}\n`, "utf8");
  NodeFS.writeFileSync(NodePath.join(dir, "SHA256SUMS.sig"), `${Buffer.alloc(64, 0x11).toString("base64")}\n`, "utf8");
  if (channel === "stable") {
    NodeFS.writeFileSync(
      NodePath.join(dir, SHA256SUMS_MLDSA65_SIG_FILE),
      `${Buffer.alloc(3309, 0x22).toString("base64")}\n`,
      "utf8",
    );
  }
  return dir;
}

NodeTest.test("release-manifest-preflight validates complete stable and nightly release bundles via library and CLI", (t) => {
  const stableDir = buildValidReleaseDir(t, "stable", STABLE_VERSION);
  const report = preflightReleaseManifest({
    dir: stableDir,
    version: STABLE_VERSION,
    channel: "stable",
    tag: `goat2-v${STABLE_VERSION}`,
    sha: TEST_SHA,
  });
  NodeAssert.equal(report.assetCount, 21);
  NodeAssert.equal(report.hostArchiveCount, 1);

  const nightlyDir = buildValidReleaseDir(t, "nightly", NIGHTLY_VERSION);
  const cliArgs = [
    NodePath.join(REPO_ROOT, "scripts", "release", "release-manifest-preflight.ts"),
    "--dir", nightlyDir,
    "--version", NIGHTLY_VERSION,
    "--channel", "nightly",
    "--tag", `goat2-v${NIGHTLY_VERSION}`,
    "--sha", TEST_SHA,
  ];
  const parsed = parsePreflightCliArgs(cliArgs.slice(1));
  NodeAssert.equal(parsed.channel, "nightly");
  const cliRun = NodeChildProcess.spawnSync(process.execPath, cliArgs, { encoding: "utf8" });
  NodeAssert.equal(cliRun.status, 0, cliRun.stderr);
  NodeAssert.match(cliRun.stdout, /release-manifest-preflight: OK/u);

  // Stable RC builds assemble latest.json with channel="rc" and must pass preflight with --stage rc.
  const rcDir = buildValidReleaseDir(t, "stable", STABLE_VERSION, { desktopFeedChannel: "rc" });
  const rcReport = preflightReleaseManifest({
    dir: rcDir,
    version: STABLE_VERSION,
    channel: "stable",
    stage: "rc",
    tag: `goat2-v${STABLE_VERSION}`,
    sha: TEST_SHA,
  });
  NodeAssert.equal(rcReport.desktopFeedFile, "latest.json");

  // Stable RC preflight must fail closed if latest.json carries channel="latest" instead of "rc".
  NodeAssert.throws(
    () =>
      preflightReleaseManifest({
        dir: stableDir,
        version: STABLE_VERSION,
        channel: "stable",
        stage: "rc",
        tag: `goat2-v${STABLE_VERSION}`,
        sha: TEST_SHA,
      }),
    /channel "latest" !== "rc"/u,
  );
});

NodeTest.test("release-manifest-preflight fails closed on manifest/feed/latest/hash mismatches", (t) => {
  const cases: Array<[string, Parameters<typeof buildValidReleaseDir>[3], RegExp]> = [
    ["manifest tag drift", { manifestTag: "goat2-v9.9.9" }, /tag .* !==/u],
    ["manifest commit drift", { manifestCommit: "f".repeat(40) }, /commit .* !==/u],
    ["non-HTTPS host feed sums URL", { hostFeedSumsUrl: `http://example.com/goat2-v${STABLE_VERSION}/SHA256SUMS` }, /sha256sumsUrl must be HTTPS/u],
    ["desktop feed channel mismatch", { desktopFeedChannel: "nightly" }, /channel "nightly" !== "latest"/u],
    ["latest pointer mismatch", { latestContent: "goat2-v0.1.0" }, /latest file/u],
    ["host feed archive hash mismatch", { tamperHostArchiveHash: true }, /sha256\/size mismatch/u],
  ];
  for (const [label, overrides, pattern] of cases) {
    const dir = buildValidReleaseDir(t, "stable", STABLE_VERSION, overrides);
    NodeAssert.throws(
      () =>
        preflightReleaseManifest({
          dir,
          version: STABLE_VERSION,
          channel: "stable",
          tag: `goat2-v${STABLE_VERSION}`,
          sha: TEST_SHA,
        }),
      pattern,
      `expected preflight failure for ${label}`,
    );
  }
});

NodeTest.test("createGitHubReleasesClient always sets make_latest=false on createDraft and explicit tag_name on PATCH", async () => {
  const requests: Array<{ method: string; url: string; body: Record<string, unknown> }> = [];
  const client = createGitHubReleasesClient("goat-si/goat2-releases", {
    token: "ghs_test_token",
    fetch: async (input, init) => {
      const url = String(input);
      const method = init?.method ?? "GET";
      const body = typeof init?.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : {};
      requests.push({ method, url, body });
      return new Response(
        JSON.stringify({ id: 55, tag_name: body.tag_name ?? "goat2-v0.2.0", draft: true, prerelease: false }),
        { status: 200 },
      );
    },
  });

  await client.createDraft({
    tag: `goat2-v${STABLE_VERSION}`,
    name: formatReleaseName("stable", STABLE_VERSION, TEST_SHA),
    body: "notes",
    prerelease: false,
  });
  NodeAssert.equal(requests[0]?.method, "POST");
  NodeAssert.equal(requests[0]?.body.tag_name, `goat2-v${STABLE_VERSION}`);
  NodeAssert.equal(requests[0]?.body.draft, true);
  NodeAssert.equal(requests[0]?.body.make_latest, "false");

  await client.publishDraft({
    id: 55,
    tag: `goat2-v${STABLE_VERSION}`,
    prerelease: false,
    makeLatest: "false",
    name: formatReleaseName("stable", STABLE_VERSION, TEST_SHA),
    body: "notes",
  });
  NodeAssert.equal(requests[1]?.method, "PATCH");
  NodeAssert.equal(requests[1]?.body.tag_name, `goat2-v${STABLE_VERSION}`);
  NodeAssert.equal(requests[1]?.body.draft, false);
  NodeAssert.equal(requests[1]?.body.make_latest, "false");

  await client.publishDraft({
    id: 55,
    tag: `goat2-v${STABLE_VERSION}`,
    prerelease: false,
    makeLatest: "true",
    name: formatReleaseName("stable", STABLE_VERSION, TEST_SHA),
    body: "notes",
  });
  NodeAssert.equal(requests[2]?.method, "PATCH");
  NodeAssert.equal(requests[2]?.body.tag_name, `goat2-v${STABLE_VERSION}`);
  NodeAssert.equal(requests[2]?.body.make_latest, "true");

  await NodeAssert.rejects(
    () =>
      client.publishDraft({
        id: 55,
        tag: "   ",
        prerelease: false,
        makeLatest: "false",
        name: "bad",
        body: "bad",
      }),
    /explicit tag_name/u,
  );
  await NodeAssert.rejects(
    () =>
      client.publishDraft({
        id: 55,
        tag: `goat2-v${NIGHTLY_VERSION}`,
        prerelease: true,
        makeLatest: "true",
        name: "bad",
        body: "bad",
      }),
    /Prerelease must not set make_latest=true/u,
  );
});

NodeTest.test("publishRelease executes 2-stage safe promotion (make_latest=false -> verify tag+assets+feeds -> make_latest=true)", async (t) => {
  const dir = buildValidReleaseDir(t, "stable", STABLE_VERSION);
  const events: string[] = [];
  const releases: GitHubRelease[] = [];
  const assets = new Map<number, GitHubReleaseAsset[]>();
  const contents = new Map<string, string>();
  let nextId = 10;
  let failOnFeedPut = false;

  const client: GitHubReleasesClient = {
    listReleases: async () => [...releases],
    listAssets: async (id) => {
      events.push(`listAssets:${id}`);
      return [...(assets.get(id) ?? [])];
    },
    getRelease: async (id) => {
      events.push(`getRelease:${id}`);
      return releases.find((r) => r.id === id)!;
    },
    createDraft: async ({ tag, name, prerelease }) => {
      events.push(`createDraft:${tag}`);
      const rel: GitHubRelease = { id: ++nextId, tag_name: tag, draft: true, prerelease, name };
      releases.push(rel);
      assets.set(rel.id, []);
      return rel;
    },
    publishDraft: async ({ id, tag, prerelease, makeLatest, name }) => {
      events.push(`publishDraft:${tag}:make_latest=${makeLatest}`);
      const idx = releases.findIndex((r) => r.id === id);
      releases[idx] = { ...releases[idx]!, tag_name: tag, draft: false, prerelease, name };
    },
    deleteAsset: async () => {},
    uploadAsset: async (id, name, bytes) => {
      const asset: GitHubReleaseAsset = {
        id: ++nextId,
        name,
        size: bytes.byteLength,
        digest: `sha256:${sha256Hex(bytes)}`,
        state: "uploaded",
      };
      assets.set(id, [...(assets.get(id) ?? []), asset]);
      return asset;
    },
    downloadAsset: async () => new Uint8Array(),
    getContents: async (repoPath) => {
      const sha = contents.get(repoPath);
      return sha ? { sha } : null;
    },
    putContents: async (repoPath, bytes) => {
      events.push(`putContents:${repoPath}`);
      if (failOnFeedPut) throw new Error("simulated feed sync failure");
      const header = Buffer.from(`blob ${bytes.byteLength}\0`, "utf8");
      const sha = (await import("node:crypto")).createHash("sha1").update(header).update(bytes).digest("hex");
      contents.set(repoPath, sha);
    },
  };

  // First simulate a feed sync failure: Stage 1 runs with make_latest=false, Stage 2 MUST NOT run!
  failOnFeedPut = true;
  await NodeAssert.rejects(
    () =>
      publishRelease({
        options: {
          repo: "goat-si/goat2-releases",
          dir,
          version: STABLE_VERSION,
          tag: `goat2-v${STABLE_VERSION}`,
          channel: "stable",
          name: formatReleaseName("stable", STABLE_VERSION, TEST_SHA),
          sha: TEST_SHA,
          dryRun: false,
        },
        client,
      }),
    /simulated feed sync failure/u,
  );
  NodeAssert.ok(events.includes(`publishDraft:goat2-v${STABLE_VERSION}:make_latest=false`));
  NodeAssert.ok(!events.includes(`publishDraft:goat2-v${STABLE_VERSION}:make_latest=true`));

  // Retry succeeds: syncs remaining feeds AND completes Stage 2 make_latest=true!
  failOnFeedPut = false;
  events.length = 0;
  const retryResult = await publishRelease({
    options: {
      repo: "goat-si/goat2-releases",
      dir,
      version: STABLE_VERSION,
      tag: `goat2-v${STABLE_VERSION}`,
      channel: "stable",
      name: formatReleaseName("stable", STABLE_VERSION, TEST_SHA),
      sha: TEST_SHA,
      dryRun: false,
    },
    client,
  });
  NodeAssert.equal(retryResult.outcome, "already-published");
  const lastPutIdx = events.findLastIndex((e) => e.startsWith("putContents:"));
  const promoteIdx = events.indexOf(`publishDraft:goat2-v${STABLE_VERSION}:make_latest=true`);
  NodeAssert.ok(lastPutIdx >= 0 && promoteIdx > lastPutIdx, "Stage 2 promotion must follow feed sync verification");
});

NodeTest.test("workflow goat2-release.yml runs release-manifest-preflight.ts before publish-release.ts", () => {
  const yml = NodeFS.readFileSync(NodePath.join(REPO_ROOT, ".github", "workflows", "goat2-release.yml"), "utf8");
  const preflightIdx = yml.indexOf("scripts/release/release-manifest-preflight.ts");
  const publishIdx = yml.indexOf("scripts/release/publish-release.ts");
  NodeAssert.ok(preflightIdx > 0, "goat2-release.yml must invoke release-manifest-preflight.ts");
  NodeAssert.ok(publishIdx > preflightIdx, "release-manifest-preflight.ts must run before publish-release.ts");
});
