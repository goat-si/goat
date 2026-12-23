import * as NodeAssert from "node:assert/strict";
import * as NodeFS from "node:fs";
import * as NodeTest from "node:test";
import {
  MAX_CHANGELOG_ITEMS,
  MirrorPublicReleaseError,
  classifyChangelogCommits,
  createMirrorGitHubClient,
  escapeMarkdownText,
  findPreviousPublicTag,
  formatPublicReleaseTitle,
  formatSizeMiB,
  mirrorPublicRelease,
  parseMirrorCliArgs,
  renderPublicReleaseBody,
  selectDesktopDownloads,
  type CompareCommit,
  type MirrorGitHubClient,
  type SourceRelease,
  type SourceReleaseAsset,
  type TargetRelease,
} from "./mirror-public-release.ts";

const SAMPLE_SHA = "e23388f9f145a1b2c3d4e5f60718293a4b5c6d7e";
const SAMPLE_SOURCE_REPO = "goat-si/goat2-releases";
const SAMPLE_TARGET_REPO = "goat-si/goat";

function makeAsset(name: string, size: number, tag = "goat2-v0.1.0-nightly.20261223.3"): SourceReleaseAsset {
  return {
    name,
    size,
    browser_download_url: `https://github.com/${SAMPLE_SOURCE_REPO}/releases/download/${tag}/${name}`,
  };
}

const REALISTIC_NIGHTLY_ASSETS: readonly SourceReleaseAsset[] = [
  makeAsset("GOAT-2-nightly-0.1.0-nightly.20261223.3-e23388f9f145-darwin-arm64.dmg", 432_278_892),
  makeAsset("GOAT-2-nightly-0.1.0-nightly.20261223.3-e23388f9f145-darwin-arm64.zip", 392_897_492),
  makeAsset("GOAT-2-nightly-0.1.0-nightly.20261223.3-e23388f9f145-linux-arm64.tar.gz", 428_949_019),
  makeAsset("GOAT-2-nightly-0.1.0-nightly.20261223.3-e23388f9f145-linux-x64.tar.gz", 448_605_002),
  makeAsset("GOAT-2-nightly-0.1.0-nightly.20261223.3-e23388f9f145-win-arm64-setup.exe", 460_293_226),
  makeAsset("GOAT-2-nightly-0.1.0-nightly.20261223.3-e23388f9f145-win-x64-setup.exe", 498_847_149),
  makeAsset("goat2-host-darwin-arm64.tar.gz", 220_004_328),
  makeAsset("goat2-host-linux-arm64.tar.gz", 277_773_065),
  makeAsset("goat2-host-linux-x64.tar.gz", 298_646_379),
  makeAsset("goat2-host-windows-arm64.zip", 277_186_603),
  makeAsset("goat2-host-windows-x64.zip", 319_409_161),
  makeAsset("SHA256SUMS", 2090),
  makeAsset("SHA256SUMS.sig", 89),
  makeAsset("nightly.json", 4068),
  makeAsset("install-goat2-server.sh", 40_835),
];

const REALISTIC_STABLE_ASSETS: readonly SourceReleaseAsset[] = [
  makeAsset("GOAT-2-stable-1.0.0-e23388f9f145-darwin-arm64.dmg", 430_000_000, "goat2-v1.0.0"),
  makeAsset("GOAT-2-stable-1.0.0-e23388f9f145-darwin-arm64.zip", 390_000_000, "goat2-v1.0.0"),
  makeAsset("GOAT-2-stable-1.0.0-e23388f9f145-win-x64-setup.exe", 495_000_000, "goat2-v1.0.0"),
  makeAsset("GOAT-2-stable-1.0.0-e23388f9f145-win-arm64-setup.exe", 458_000_000, "goat2-v1.0.0"),
  makeAsset("GOAT-2-stable-1.0.0-e23388f9f145-linux-x64.tar.gz", 445_000_000, "goat2-v1.0.0"),
  makeAsset("GOAT-2-stable-1.0.0-e23388f9f145-linux-arm64.tar.gz", 425_000_000, "goat2-v1.0.0"),
  makeAsset("goat2-host-linux-x64.tar.gz", 298_000_000, "goat2-v1.0.0"),
  makeAsset("SHA256SUMS", 2090, "goat2-v1.0.0"),
];

NodeTest.test("formatPublicReleaseTitle formats nightly, RC, and stable cleanly without SHA noise", () => {
  NodeAssert.equal(
    formatPublicReleaseTitle({ channel: "nightly", version: "0.1.0-nightly.20261223.3" }),
    "GOAT 2 Nightly · 2026.12.23.3",
  );
  NodeAssert.equal(
    formatPublicReleaseTitle({ channel: "nightly", version: "0.1.0-nightly.42" }),
    "GOAT 2 Nightly · 0.1.0-nightly.42",
  );
  NodeAssert.equal(
    formatPublicReleaseTitle({ channel: "stable", version: "1.0.0-rc.1", stage: "rc" }),
    "GOAT 2 v1.0.0-rc.1",
  );
  NodeAssert.equal(
    formatPublicReleaseTitle({ channel: "stable", version: "1.0.0", stage: "rc" }),
    "GOAT 2 v1.0.0 (RC)",
  );
  NodeAssert.equal(
    formatPublicReleaseTitle({ channel: "stable", version: "1.0.0", stage: "stable" }),
    "GOAT 2 v1.0.0",
  );
  NodeAssert.equal(
    formatPublicReleaseTitle({ channel: "stable", version: "1.0.0" }),
    "GOAT 2 v1.0.0",
  );
});

NodeTest.test("selectDesktopDownloads picks all 5 primary desktop installers for nightly and stable with MiB sizes", () => {
  const nightlyRows = selectDesktopDownloads(REALISTIC_NIGHTLY_ASSETS, SAMPLE_SOURCE_REPO);
  NodeAssert.deepEqual(
    nightlyRows.map((r) => [r.platform, r.name, r.sizeLabel]),
    [
      ["macOS (Apple Silicon)", "GOAT-2-nightly-0.1.0-nightly.20261223.3-e23388f9f145-darwin-arm64.dmg", "412.3 MiB"],
      ["Windows (x64)", "GOAT-2-nightly-0.1.0-nightly.20261223.3-e23388f9f145-win-x64-setup.exe", "475.7 MiB"],
      ["Windows (ARM64)", "GOAT-2-nightly-0.1.0-nightly.20261223.3-e23388f9f145-win-arm64-setup.exe", "439.0 MiB"],
      ["Linux (x64)", "GOAT-2-nightly-0.1.0-nightly.20261223.3-e23388f9f145-linux-x64.tar.gz", "427.8 MiB"],
      ["Linux (ARM64)", "GOAT-2-nightly-0.1.0-nightly.20261223.3-e23388f9f145-linux-arm64.tar.gz", "409.1 MiB"],
    ],
  );

  const stableRows = selectDesktopDownloads(REALISTIC_STABLE_ASSETS, SAMPLE_SOURCE_REPO);
  NodeAssert.deepEqual(
    stableRows.map((r) => r.platform),
    ["macOS (Apple Silicon)", "Windows (x64)", "Windows (ARM64)", "Linux (x64)", "Linux (ARM64)"],
  );
  NodeAssert.equal(formatSizeMiB(0), "—");
  NodeAssert.equal(formatSizeMiB(-10), "—");

  // Rejects assets whose download URL does not belong to source-repo.
  const untrusted = selectDesktopDownloads(
    [
      {
        name: "GOAT-2-stable-1.0.0-e23388f9f145-darwin-arm64.dmg",
        size: 100_000_000,
        browser_download_url: "https://evil.example/GOAT-2.dmg",
      },
    ],
    SAMPLE_SOURCE_REPO,
  );
  NodeAssert.equal(untrusted.length, 0);
});

NodeTest.test("classifyChangelogCommits balances Features/Fixes/Other, filters noise, deduplicates, escapes Markdown/HTML, and neutralizes mentions", () => {
  const commits: CompareCommit[] = [
    { message: "Merge pull request #7100 from goat-si/feat/foo\n\nLong body" },
    { message: "Merge branch 'goat2' into feat/bar" },
    { message: "chore(deps): bump tokio to 1.54.2 (#7101)" },
    { message: "ci: increase Windows check timeout (#7159)" },
    { message: "test: add flake coverage (#7102)" },
    { message: "fixup! wip thing" },
    { message: "Bump agent-iphone to alpha.27 (#7161)" },
    ...Array.from({ length: 34 }, (_, idx) => ({
      message: `feat(ui): feature ${idx + 1} (#${7200 + idx})`,
    })),
    { message: "feat(ui): feature 1 (#7200)" }, // duplicate PR
    ...Array.from({ length: 19 }, (_, idx) => ({
      message: `fix(core): fix ${idx + 1} (#${7300 + idx})`,
    })),
    ...Array.from({ length: 17 }, (_, idx) => ({
      message: `perf(web): perf ${idx + 1} (#${7400 + idx})`,
    })),
  ];

  // Heavy release (34 features, 19 fixes, 17 other = 70): preserves all 3 sections cleanly (10/7/3 = 20).
  const balanced = classifyChangelogCommits(commits);
  NodeAssert.equal(balanced.features.length, 10);
  NodeAssert.equal(balanced.fixes.length, 7);
  NodeAssert.equal(balanced.other.length, 3);
  NodeAssert.equal(balanced.totalShown, MAX_CHANGELOG_ITEMS);
  NodeAssert.equal(balanced.totalFiltered, 70);

  // Escapes HTML/Markdown links and neutralizes @mentions without breaking normal text.
  NodeAssert.equal(
    escapeMarkdownText("move to @goat2/client <script>x</script> [click](https://evil) @admin"),
    "move to `@goat2/client` &lt;script&gt;x&lt;/script&gt; \\[click\\](https://evil) `@admin`",
  );
  const sanitized = classifyChangelogCommits([
    { message: "feat(client): move modules to @goat2/client (#7104)" },
    { message: "fix(web): block <img src=x> and [evil](https://x) by @user (#7105)" },
  ]);
  NodeAssert.equal(sanitized.features[0], "**client**: move modules to `@goat2/client` (#7104)");
  NodeAssert.equal(
    sanitized.fixes[0],
    "**web**: block &lt;img src=x&gt; and \\[evil\\](https://x) by `@user` (#7105)",
  );
});

NodeTest.test("findPreviousPublicTag picks prior same-channel release and skips v1, drafts, RCs, and demoted stables", () => {
  const releases: TargetRelease[] = [
    { id: 1, tag_name: "v0.1.21-nightly.20261207.445", draft: false, prerelease: true },
    { id: 2, tag_name: "goat2-v0.1.0-nightly.20261223.1", draft: false, prerelease: true },
    { id: 3, tag_name: "goat2-v0.1.0-nightly.20261223.2", draft: false, prerelease: true },
    { id: 4, tag_name: "goat2-v0.1.0-nightly.20261223.3", draft: false, prerelease: true },
    { id: 5, tag_name: "goat2-v0.1.0-nightly.20261223.4", draft: true, prerelease: true },
    { id: 6, tag_name: "goat2-v1.0.0", draft: false, prerelease: false },
    { id: 7, tag_name: "goat2-v1.0.1", draft: false, prerelease: true }, // demoted / rolled-back or abandoned RC
    { id: 8, tag_name: "goat2-v1.1.0-rc.2", draft: false, prerelease: true },
  ];
  NodeAssert.equal(
    findPreviousPublicTag({
      releases,
      channel: "nightly",
      currentVersion: "0.1.0-nightly.20261223.3",
      currentTag: "goat2-v0.1.0-nightly.20261223.3",
    }),
    "goat2-v0.1.0-nightly.20261223.2",
  );
  // Stable 1.1.0 skips both demoted 1.0.1 (prerelease: true) and 1.1.0-rc.2, comparing against 1.0.0.
  NodeAssert.equal(
    findPreviousPublicTag({
      releases,
      channel: "stable",
      currentVersion: "1.1.0",
      currentTag: "goat2-v1.1.0",
    }),
    "goat2-v1.0.0",
  );
});

NodeTest.test("renderPublicReleaseBody produces clean markdown with Downloads table, What's Changed, Full Changelog, and Verification link", () => {
  const body = renderPublicReleaseBody({
    sourceRepo: SAMPLE_SOURCE_REPO,
    targetRepo: SAMPLE_TARGET_REPO,
    tag: "goat2-v0.1.0-nightly.20261223.3",
    downloads: selectDesktopDownloads(REALISTIC_NIGHTLY_ASSETS, SAMPLE_SOURCE_REPO),
    changelog: classifyChangelogCommits([
      { message: "feat(desktop): auto-bootstrap hidden agent tab host (#7099)" },
      { message: "fix(screen): box-pin direct_cdp dispatch (#7140)" },
    ]),
    previousTag: "goat2-v0.1.0-nightly.20261223.2",
  });

  NodeAssert.match(body, /## Downloads\n\n\| Platform \| Installer \| Size \|/);
  NodeAssert.match(body, /\| macOS \(Apple Silicon\) \| \[`GOAT-2-nightly-0\.1\.0-nightly\.20261223\.3-e23388f9f145-darwin-arm64\.dmg`\]/);
  NodeAssert.doesNotMatch(body, /goat2-host-darwin-arm64/);
  NodeAssert.doesNotMatch(body, /darwin-arm64\.zip/);
  NodeAssert.match(body, /## What's Changed\n\n### Features\n\n- \*\*desktop\*\*: auto-bootstrap hidden agent tab host \(#7099\)/);
  NodeAssert.match(body, /### Fixes\n\n- \*\*screen\*\*: box-pin direct_cdp dispatch \(#7140\)/);
  NodeAssert.match(
    body,
    /\*\*Full Changelog\*\*: \[`goat2-v0\.1\.0-nightly\.20261223\.2\.\.\.goat2-v0\.1\.0-nightly\.20261223\.3`\]\(https:\/\/github\.com\/goat-si\/goat\/compare\/goat2-v0\.1\.0-nightly\.20261223\.2\.\.\.goat2-v0\.1\.0-nightly\.20261223\.3\)/,
  );
  NodeAssert.match(
    body,
    /## Verification & All Assets\n\nHost binaries, install scripts, checksums \(`SHA256SUMS`\), and signatures are available in \[`goat-si\/goat2-releases` \(`goat2-v0\.1\.0-nightly\.20261223\.3`\)\]\(https:\/\/github\.com\/goat-si\/goat2-releases\/releases\/tag\/goat2-v0\.1\.0-nightly\.20261223\.3\)\./,
  );
});

function makeFakeClient(state: {
  sourceReleases: SourceRelease[];
  sourceLatestTag?: string | null;
  targetReleases: TargetRelease[];
  compareCommits?: CompareCommit[] | null;
  failFirstCreateWith422?: boolean;
}): {
  readonly client: MirrorGitHubClient;
  readonly calls: { readonly op: string; readonly payload?: unknown }[];
} {
  const calls: { readonly op: string; readonly payload?: unknown }[] = [];
  let failedOnce = false;
  const client: MirrorGitHubClient = {
    async getSourceReleaseByTag(sourceRepo, tag) {
      calls.push({ op: "getSourceReleaseByTag", payload: { sourceRepo, tag } });
      return state.sourceReleases.find((r) => r.tag_name === tag) ?? null;
    },
    async getSourceLatestRelease(sourceRepo) {
      calls.push({ op: "getSourceLatestRelease", payload: { sourceRepo } });
      if (!state.sourceLatestTag) return null;
      return state.sourceReleases.find((r) => r.tag_name === state.sourceLatestTag) ?? null;
    },
    async resolveTargetTagSha(targetRepo, tag) {
      calls.push({ op: "resolveTargetTagSha", payload: { targetRepo, tag } });
      return SAMPLE_SHA;
    },
    async listTargetReleases(targetRepo) {
      calls.push({ op: "listTargetReleases", payload: { targetRepo } });
      return [...state.targetReleases];
    },
    async getTargetReleaseByTag(targetRepo, tag) {
      calls.push({ op: "getTargetReleaseByTag", payload: { targetRepo, tag } });
      return state.targetReleases.find((r) => !r.draft && r.tag_name === tag) ?? null;
    },
    async compareTargetCommits(targetRepo, baseTag, headSha) {
      calls.push({ op: "compareTargetCommits", payload: { targetRepo, baseTag, headSha } });
      return state.compareCommits ?? [];
    },
    async createTargetRelease(targetRepo, input) {
      calls.push({ op: "createTargetRelease", payload: { targetRepo, input } });
      if (state.failFirstCreateWith422 && !failedOnce) {
        failedOnce = true;
        // Simulate lost response where GitHub actually persisted the release.
        state.targetReleases.push({
          id: 777,
          tag_name: input.tag,
          name: input.name,
          body: input.body,
          draft: false,
          prerelease: input.prerelease,
          html_url: `https://github.com/${targetRepo}/releases/tag/${input.tag}`,
        });
        throw new MirrorPublicReleaseError("Validation Failed (already_exists)", 422);
      }
      const created: TargetRelease = {
        id: 100 + state.targetReleases.length,
        tag_name: input.tag,
        name: input.name,
        body: input.body,
        draft: false,
        prerelease: input.prerelease,
        html_url: `https://github.com/${targetRepo}/releases/tag/${input.tag}`,
      };
      state.targetReleases.push(created);
      return created;
    },
    async updateTargetRelease(targetRepo, releaseId, input) {
      calls.push({ op: "updateTargetRelease", payload: { targetRepo, releaseId, input } });
      const updated: TargetRelease = {
        id: releaseId,
        tag_name: input.tag,
        name: input.name,
        body: input.body,
        draft: false,
        prerelease: input.prerelease,
        html_url: `https://github.com/${targetRepo}/releases/tag/${input.tag}`,
      };
      const idx = state.targetReleases.findIndex((r) => r.id === releaseId);
      if (idx >= 0) state.targetReleases[idx] = updated;
      return updated;
    },
  };
  return { client, calls };
}

NodeTest.test("mirrorPublicRelease supports dry-run, idempotent create/update, target draft reconciliation, and 422 create recovery", async () => {
  const sourceRelease: SourceRelease = {
    id: 900,
    tag_name: "goat2-v0.1.0-nightly.20261223.3",
    name: "GOAT 2 Nightly 0.1.0-nightly.20261223.3 (e23388f9f145)",
    draft: false,
    prerelease: true,
    assets: REALISTIC_NIGHTLY_ASSETS,
  };
  const state = {
    sourceReleases: [sourceRelease],
    targetReleases: [
      { id: 10, tag_name: "goat2-v0.1.0-nightly.20261223.2", draft: false, prerelease: true },
    ] as TargetRelease[],
    compareCommits: [
      { message: "feat(desktop): hidden tab host (#7099)" },
      { message: "fix(provenance): linked reads (#7160)" },
    ],
    failFirstCreateWith422: true,
  };
  const { client, calls } = makeFakeClient(state);

  const baseOptions = parseMirrorCliArgs([
    "--source-repo", SAMPLE_SOURCE_REPO,
    "--target-repo", SAMPLE_TARGET_REPO,
    "--tag", "goat2-v0.1.0-nightly.20261223.3",
    "--version", "0.1.0-nightly.20261223.3",
    "--channel", "nightly",
    "--sha", SAMPLE_SHA,
    "--dry-run",
  ]);

  const dry = await mirrorPublicRelease({ options: baseOptions, client });
  NodeAssert.equal(dry.outcome, "dry-run");
  NodeAssert.equal(dry.title, "GOAT 2 Nightly · 2026.12.23.3");
  NodeAssert.equal(dry.prerelease, true);
  NodeAssert.equal(dry.makeLatest, "false");
  NodeAssert.equal(
    calls.filter((c) => c.op === "createTargetRelease" || c.op === "updateTargetRelease").length,
    0,
  );

  // Create hits simulated 422 (lost response) and recovers cleanly by updating release id 777.
  const liveOptions = { ...baseOptions, dryRun: false };
  const recovered = await mirrorPublicRelease({ options: liveOptions, client });
  NodeAssert.equal(recovered.outcome, "updated");
  NodeAssert.equal(recovered.existingReleaseId, 777);

  // Target draft with same tag is updated and published rather than duplicated.
  const draftState = {
    sourceReleases: [sourceRelease],
    targetReleases: [
      { id: 55, tag_name: "goat2-v0.1.0-nightly.20261223.3", draft: true, prerelease: true },
    ],
  };
  const { client: draftClient, calls: draftCalls } = makeFakeClient(draftState);
  const fromDraft = await mirrorPublicRelease({ options: liveOptions, client: draftClient });
  NodeAssert.equal(fromDraft.outcome, "updated");
  NodeAssert.equal(fromDraft.existingReleaseId, 55);
  NodeAssert.equal(draftCalls.filter((c) => c.op === "createTargetRelease").length, 0);
});

NodeTest.test("mirrorPublicRelease never promotes an older stable re-run to Latest, and handles RC -> Stable promotion and Stable rollback", async () => {
  const source100: SourceRelease = {
    id: 901,
    tag_name: "goat2-v1.0.0",
    draft: false,
    prerelease: true, // initially published as RC
    assets: REALISTIC_STABLE_ASSETS,
  };
  const source101: SourceRelease = {
    id: 902,
    tag_name: "goat2-v1.0.1",
    draft: false,
    prerelease: false,
    assets: [makeAsset("GOAT-2-stable-1.0.1-e23388f9f145-darwin-arm64.dmg", 431_000_000, "goat2-v1.0.1")],
  };

  // 1. Cut 1.0.0 as RC -> prerelease=true, make_latest="false", title "GOAT 2 v1.0.0 (RC)".
  const state = {
    sourceReleases: [source100],
    sourceLatestTag: null as string | null,
    targetReleases: [] as TargetRelease[],
  };
  const { client } = makeFakeClient(state);
  const rcCut = await mirrorPublicRelease({
    options: parseMirrorCliArgs([
      "--source-repo", SAMPLE_SOURCE_REPO,
      "--target-repo", SAMPLE_TARGET_REPO,
      "--tag", "goat2-v1.0.0",
      "--version", "1.0.0",
      "--channel", "stable",
      "--stage", "rc",
      "--sha", SAMPLE_SHA,
    ]),
    client,
  });
  NodeAssert.equal(rcCut.outcome, "created");
  NodeAssert.equal(rcCut.title, "GOAT 2 v1.0.0 (RC)");
  NodeAssert.equal(rcCut.prerelease, true);
  NodeAssert.equal(rcCut.makeLatest, "false");

  // 2. Promote 1.0.0 from RC to Stable (goat2-promote.yml): sourceRelease.prerelease becomes false, sourceLatest becomes goat2-v1.0.0.
  state.sourceReleases[0] = { ...source100, prerelease: false };
  state.sourceLatestTag = "goat2-v1.0.0";
  const promoted = await mirrorPublicRelease({
    options: parseMirrorCliArgs([
      "--source-repo", SAMPLE_SOURCE_REPO,
      "--target-repo", SAMPLE_TARGET_REPO,
      "--tag", "goat2-v1.0.0",
      "--version", "1.0.0",
      "--channel", "stable",
    ]),
    client,
  });
  NodeAssert.equal(promoted.outcome, "updated");
  NodeAssert.equal(promoted.title, "GOAT 2 v1.0.0");
  NodeAssert.equal(promoted.prerelease, false);
  NodeAssert.equal(promoted.makeLatest, "true");

  // 3. Ship 1.0.1 as newer stable, then re-run older 1.0.0 -> 1.0.0 MUST stay make_latest="false"!
  state.sourceReleases.push(source101);
  state.sourceLatestTag = "goat2-v1.0.1";
  const cut101 = await mirrorPublicRelease({
    options: parseMirrorCliArgs([
      "--source-repo", SAMPLE_SOURCE_REPO,
      "--target-repo", SAMPLE_TARGET_REPO,
      "--tag", "goat2-v1.0.1",
      "--version", "1.0.1",
      "--channel", "stable",
      "--sha", SAMPLE_SHA,
    ]),
    client,
  });
  NodeAssert.equal(cut101.makeLatest, "true");

  const rerun100 = await mirrorPublicRelease({
    options: parseMirrorCliArgs([
      "--source-repo", SAMPLE_SOURCE_REPO,
      "--target-repo", SAMPLE_TARGET_REPO,
      "--tag", "goat2-v1.0.0",
      "--version", "1.0.0",
      "--channel", "stable",
      "--sha", SAMPLE_SHA,
    ]),
    client,
  });
  NodeAssert.equal(rerun100.outcome, "updated");
  NodeAssert.equal(rerun100.makeLatest, "false");

  // Fallback check when getSourceLatestRelease returns null: targetReleases still blocks older 1.0.0 from becoming Latest.
  state.sourceLatestTag = null;
  const rerun100Fallback = await mirrorPublicRelease({
    options: parseMirrorCliArgs([
      "--source-repo", SAMPLE_SOURCE_REPO,
      "--target-repo", SAMPLE_TARGET_REPO,
      "--tag", "goat2-v1.0.0",
      "--version", "1.0.0",
      "--channel", "stable",
      "--sha", SAMPLE_SHA,
    ]),
    client,
  });
  NodeAssert.equal(rerun100Fallback.makeLatest, "false");

  // 4. Rollback 1.0.1 -> 1.0.0: source 1.0.1 demoted (prerelease=true), source latest restored to 1.0.0.
  state.sourceReleases[1] = { ...source101, prerelease: true };
  state.sourceLatestTag = "goat2-v1.0.0";
  const demoted101 = await mirrorPublicRelease({
    options: parseMirrorCliArgs([
      "--source-repo", SAMPLE_SOURCE_REPO,
      "--target-repo", SAMPLE_TARGET_REPO,
      "--tag", "goat2-v1.0.1",
      "--version", "1.0.1",
      "--channel", "stable",
    ]),
    client,
  });
  NodeAssert.equal(demoted101.prerelease, true);
  NodeAssert.equal(demoted101.makeLatest, "false");

  const restored100 = await mirrorPublicRelease({
    options: parseMirrorCliArgs([
      "--source-repo", SAMPLE_SOURCE_REPO,
      "--target-repo", SAMPLE_TARGET_REPO,
      "--tag", "goat2-v1.0.0",
      "--version", "1.0.0",
      "--channel", "stable",
    ]),
    client,
  });
  NodeAssert.equal(restored100.prerelease, false);
  NodeAssert.equal(restored100.makeLatest, "true");
});

NodeTest.test("createMirrorGitHubClient paginates >100 releases, reverses compare commits, resolves annotated tags, retries 5xx, and never leaks tokens", async () => {
  const secretToken = "ghs_super_secret_token_value_12345";
  const seenUrls: string[] = [];
  let retryAttempts = 0;

  const fakeFetch: typeof globalThis.fetch = async (input) => {
    const url = input instanceof URL ? input.toString() : String(input);
    seenUrls.push(url);
    if (url.includes("/releases?per_page=100&page=1")) {
      const page1 = Array.from({ length: 100 }, (_, i) => ({
        id: i + 1,
        tag_name: `goat2-v0.1.0-nightly.20261201.${i + 1}`,
        draft: false,
        prerelease: true,
      }));
      return new Response(JSON.stringify(page1), { status: 200 });
    }
    if (url.includes("/releases?per_page=100&page=2")) {
      return new Response(
        JSON.stringify([{ id: 101, tag_name: "goat2-v1.0.0", draft: false, prerelease: false }]),
        { status: 200 },
      );
    }
    if (url.includes("/compare/")) {
      return new Response(
        JSON.stringify({
          commits: [
            { sha: "111", commit: { message: "feat: older commit (#1)" } },
            { sha: "222", commit: { message: "fix: newer commit (#2)" } },
          ],
        }),
        { status: 200 },
      );
    }
    if (url.includes("/git/ref/tags/goat2-v1.0.0")) {
      return new Response(JSON.stringify({ object: { type: "tag", sha: "tagobj123" } }), { status: 200 });
    }
    if (url.includes("/git/tags/tagobj123")) {
      return new Response(JSON.stringify({ object: { type: "commit", sha: SAMPLE_SHA } }), { status: 200 });
    }
    if (url.includes("/releases/tags/retry-me")) {
      retryAttempts += 1;
      if (retryAttempts === 1) {
        return new Response(`transient failure echoing ${secretToken}`, { status: 503 });
      }
      return new Response(
        JSON.stringify({ id: 5, tag_name: "retry-me", draft: false, prerelease: true, assets: [] }),
        { status: 200 },
      );
    }
    if (url.includes("/releases/tags/fail-401")) {
      return new Response(`bad creds ${secretToken}`, { status: 401 });
    }
    return new Response("not found", { status: 404 });
  };

  const client = createMirrorGitHubClient({
    token: secretToken,
    fetch: fakeFetch,
    sleep: async () => {},
    retries: 2,
  });

  const releases = await client.listTargetReleases(SAMPLE_TARGET_REPO);
  NodeAssert.equal(releases.length, 101);
  NodeAssert.equal(releases[100]?.tag_name, "goat2-v1.0.0");

  const commits = await client.compareTargetCommits(SAMPLE_TARGET_REPO, "goat2-v1.0.0", SAMPLE_SHA);
  NodeAssert.deepEqual(
    commits?.map((c) => c.message),
    ["fix: newer commit (#2)", "feat: older commit (#1)"],
  );

  const peeledSha = await client.resolveTargetTagSha?.(SAMPLE_TARGET_REPO, "goat2-v1.0.0");
  NodeAssert.equal(peeledSha, SAMPLE_SHA);

  const retried = await client.getSourceReleaseByTag(SAMPLE_SOURCE_REPO, "retry-me");
  NodeAssert.equal(retried?.id, 5);
  NodeAssert.equal(retryAttempts, 2);

  NodeAssert.equal(await client.getSourceReleaseByTag(SAMPLE_SOURCE_REPO, "missing-404"), null);

  await NodeAssert.rejects(
    () => client.getSourceReleaseByTag(SAMPLE_SOURCE_REPO, "fail-401"),
    (err: unknown) => {
      NodeAssert.ok(err instanceof MirrorPublicReleaseError);
      NodeAssert.equal(err.status, 401);
      NodeAssert.doesNotMatch(err.message, new RegExp(secretToken));
      NodeAssert.match(err.message, /\[REDACTED\]/);
      return true;
    },
  );
  NodeAssert.ok(seenUrls.every((u) => u.startsWith("https://api.github.com/")));
});

NodeTest.test("parseMirrorCliArgs rejects mirroring onto source-repo or invalid flags", () => {
  NodeAssert.throws(
    () =>
      parseMirrorCliArgs([
        "--source-repo", SAMPLE_SOURCE_REPO,
        "--target-repo", SAMPLE_SOURCE_REPO,
        "--tag", "goat2-v1.0.0",
        "--version", "1.0.0",
        "--channel", "stable",
        "--sha", SAMPLE_SHA,
      ]),
    MirrorPublicReleaseError,
  );
  NodeAssert.throws(
    () =>
      parseMirrorCliArgs([
        "--source-repo", SAMPLE_SOURCE_REPO,
        "--target-repo", SAMPLE_TARGET_REPO,
        "--tag", "goat2-v0.1.0-nightly.20261223.3",
        "--version", "0.1.0-nightly.20261223.3",
        "--channel", "nightly",
        "--stage", "rc",
        "--sha", SAMPLE_SHA,
      ]),
    MirrorPublicReleaseError,
  );
});

NodeTest.test("release, promote, and rollback workflows isolate public mirroring in a dedicated contents:write job", () => {
  for (const [file, requiredNeeds] of [
    ["goat2-release.yml", "needs: [prepare, publish]"],
    ["goat2-promote.yml", "needs: [publish_promotion]"],
    ["goat2-rollback.yml", "needs: [execute_rollback]"],
  ] as const) {
    const workflow = NodeFS.readFileSync(
      new URL(`../../.github/workflows/${file}`, import.meta.url),
      "utf8",
    );
    const mirrorIdx = workflow.indexOf("\n  mirror_public:\n");
    NodeAssert.ok(mirrorIdx > 0, `${file} must define isolated mirror_public job`);
    const beforeMirror = workflow.slice(0, mirrorIdx);
    const mirrorJob = workflow.slice(mirrorIdx);

    // Canonical publish/promote/rollback jobs must NOT gain contents: write.
    NodeAssert.doesNotMatch(
      beforeMirror,
      /permissions:\n\s+contents: write/,
      `${file} canonical publish job must keep contents: read`,
    );
    NodeAssert.ok(mirrorJob.includes(requiredNeeds), `${file} mirror_public must declare ${requiredNeeds}`);
    NodeAssert.match(mirrorJob, /timeout-minutes:\s*10/);
    NodeAssert.match(mirrorJob, /permissions:\n\s+contents: write\n/);
    NodeAssert.match(mirrorJob, /continue-on-error:\s*true/);
    NodeAssert.match(mirrorJob, /GITHUB_TOKEN:\s*\$\{\{\s*github\.token\s*\}\}/);
    NodeAssert.doesNotMatch(mirrorJob, /GOAT_RELEASES_TOKEN|GOAT_RELEASES_APP_PRIVATE_KEY|app_token/);
    NodeAssert.match(mirrorJob, /scripts\/release\/mirror-public-release\.ts/);
    NodeAssert.match(mirrorJob, /--source-repo goat-si\/goat2-releases/);
    NodeAssert.match(mirrorJob, /--target-repo goat-si\/goat/);
  }
});
