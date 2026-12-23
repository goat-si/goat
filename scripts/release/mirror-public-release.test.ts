import * as NodeAssert from "node:assert/strict";
import * as NodeFS from "node:fs";
import * as NodeTest from "node:test";
import {
  MAX_CHANGELOG_ITEMS,
  MirrorPublicReleaseError,
  classifyChangelogCommits,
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

NodeTest.test("selectDesktopDownloads picks only primary desktop installers in platform order with MiB sizes", () => {
  const rows = selectDesktopDownloads(REALISTIC_NIGHTLY_ASSETS, SAMPLE_SOURCE_REPO);
  NodeAssert.deepEqual(
    rows.map((r) => [r.platform, r.name, r.sizeLabel]),
    [
      [
        "macOS (Apple Silicon)",
        "GOAT-2-nightly-0.1.0-nightly.20261223.3-e23388f9f145-darwin-arm64.dmg",
        "412.3 MiB",
      ],
      [
        "Windows (x64)",
        "GOAT-2-nightly-0.1.0-nightly.20261223.3-e23388f9f145-win-x64-setup.exe",
        "475.7 MiB",
      ],
      [
        "Windows (ARM64)",
        "GOAT-2-nightly-0.1.0-nightly.20261223.3-e23388f9f145-win-arm64-setup.exe",
        "439.0 MiB",
      ],
      [
        "Linux (x64)",
        "GOAT-2-nightly-0.1.0-nightly.20261223.3-e23388f9f145-linux-x64.tar.gz",
        "427.8 MiB",
      ],
      [
        "Linux (ARM64)",
        "GOAT-2-nightly-0.1.0-nightly.20261223.3-e23388f9f145-linux-arm64.tar.gz",
        "409.1 MiB",
      ],
    ],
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

NodeTest.test("classifyChangelogCommits categorizes Features/Fixes/Other, filters noise, deduplicates, and caps at 20", () => {
  const commits: CompareCommit[] = [
    { message: "Merge pull request #7100 from goat-si/feat/foo\n\nLong body" },
    { message: "Merge branch 'goat2' into feat/bar" },
    { message: "chore(deps): bump tokio to 1.54.2 (#7101)" },
    { message: "ci: increase Windows check timeout (#7159)" },
    { message: "test: add flake coverage (#7102)" },
    { message: "fixup! wip thing" },
    { message: "Bump agent-iphone to alpha.27 (#7161)" },
    { message: "feat(desktop): auto-bootstrap hidden agent tab host (#7099)\n\nDetailed commit body" },
    { message: "feat(desktop): auto-bootstrap hidden agent tab host (#7099)" }, // duplicate PR
    { message: "fix(provenance): block first-turn child leak (#7160)" },
    { message: "perf(memory): skip unchanged digest writes (#7150)" },
    { message: "Improve tray menu responsiveness (#7149)" },
    // Add 22 more fixes so total exceeds MAX_CHANGELOG_ITEMS (20).
    ...Array.from({ length: 22 }, (_, idx) => ({
      message: `fix(core): resolve edge case #${idx + 1} (#${7200 + idx})`,
    })),
  ];

  const classified = classifyChangelogCommits(commits);
  NodeAssert.equal(classified.features.length, 1);
  NodeAssert.equal(classified.features[0], "**desktop**: auto-bootstrap hidden agent tab host (#7099)");
  NodeAssert.equal(classified.fixes.length, 19);
  NodeAssert.equal(classified.fixes[0], "**provenance**: block first-turn child leak (#7160)");
  NodeAssert.equal(classified.other.length, 0);
  NodeAssert.equal(classified.totalShown, MAX_CHANGELOG_ITEMS);
  NodeAssert.equal(classified.totalFiltered, 26);

  // Small commit list preserves all three sections cleanly.
  const small = classifyChangelogCommits([
    { message: "feat(mobile): add offline reply queue (#7301)" },
    { message: "fix: avoid duplicate notification sound (#7302)" },
    { message: "perf(web): reduce timeline layout thrash (#7303)" },
    { message: "chore: cleanup unused script (#7304)" },
  ]);
  NodeAssert.deepEqual(small.features, ["**mobile**: add offline reply queue (#7301)"]);
  NodeAssert.deepEqual(small.fixes, ["avoid duplicate notification sound (#7302)"]);
  NodeAssert.deepEqual(small.other, ["**web**: reduce timeline layout thrash (#7303)"]);
  NodeAssert.equal(small.totalShown, 3);
  NodeAssert.equal(small.totalFiltered, 3);
});

NodeTest.test("findPreviousPublicTag picks the newest prior tag in the same channel and ignores v1 / drafts", () => {
  const releases: TargetRelease[] = [
    { id: 1, tag_name: "v0.1.21-nightly.20261207.445", draft: false, prerelease: true },
    { id: 2, tag_name: "goat2-v0.1.0-nightly.20261223.1", draft: false, prerelease: true },
    { id: 3, tag_name: "goat2-v0.1.0-nightly.20261223.2", draft: false, prerelease: true },
    { id: 4, tag_name: "goat2-v0.1.0-nightly.20261223.3", draft: false, prerelease: true },
    { id: 5, tag_name: "goat2-v0.1.0-nightly.20261223.4", draft: true, prerelease: true },
    { id: 6, tag_name: "goat2-v1.0.0", draft: false, prerelease: false },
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
  sourceRelease: SourceRelease | null;
  targetReleases: TargetRelease[];
  compareCommits?: CompareCommit[] | null;
}): {
  readonly client: MirrorGitHubClient;
  readonly calls: { readonly op: string; readonly payload?: unknown }[];
} {
  const calls: { readonly op: string; readonly payload?: unknown }[] = [];
  const client: MirrorGitHubClient = {
    async getSourceReleaseByTag(sourceRepo, tag) {
      calls.push({ op: "getSourceReleaseByTag", payload: { sourceRepo, tag } });
      return state.sourceRelease;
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

NodeTest.test("mirrorPublicRelease supports dry-run without mutating target repo, then idempotent create and update", async () => {
  const sourceRelease: SourceRelease = {
    id: 900,
    tag_name: "goat2-v0.1.0-nightly.20261223.3",
    name: "GOAT 2 Nightly 0.1.0-nightly.20261223.3 (e23388f9f145)",
    draft: false,
    prerelease: true,
    assets: REALISTIC_NIGHTLY_ASSETS,
  };
  const state = {
    sourceRelease,
    targetReleases: [
      { id: 10, tag_name: "goat2-v0.1.0-nightly.20261223.2", draft: false, prerelease: true },
    ] as TargetRelease[],
    compareCommits: [
      { message: "feat(desktop): hidden tab host (#7099)" },
      { message: "fix(provenance): linked reads (#7160)" },
    ],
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

  // 1. Dry run performs zero writes.
  const dry = await mirrorPublicRelease({ options: baseOptions, client });
  NodeAssert.equal(dry.outcome, "dry-run");
  NodeAssert.equal(dry.title, "GOAT 2 Nightly · 2026.12.23.3");
  NodeAssert.equal(dry.prerelease, true);
  NodeAssert.equal(dry.makeLatest, "false");
  NodeAssert.equal(dry.previousTag, "goat2-v0.1.0-nightly.20261223.2");
  NodeAssert.equal(dry.downloadCount, 5);
  NodeAssert.equal(
    calls.filter((c) => c.op === "createTargetRelease" || c.op === "updateTargetRelease").length,
    0,
  );

  // 2. First live run creates the prerelease.
  const liveOptions = { ...baseOptions, dryRun: false };
  const created = await mirrorPublicRelease({ options: liveOptions, client });
  NodeAssert.equal(created.outcome, "created");
  NodeAssert.equal(created.prerelease, true);
  NodeAssert.equal(created.makeLatest, "false");
  NodeAssert.equal(calls.filter((c) => c.op === "createTargetRelease").length, 1);

  // 3. Re-running with the same tag edits the existing release idempotently (no second create).
  const updated = await mirrorPublicRelease({ options: liveOptions, client });
  NodeAssert.equal(updated.outcome, "updated");
  NodeAssert.equal(calls.filter((c) => c.op === "createTargetRelease").length, 1);
  NodeAssert.equal(calls.filter((c) => c.op === "updateTargetRelease").length, 1);
});

NodeTest.test("mirrorPublicRelease marks RC as prerelease (make_latest=false) and stable as latest (make_latest=true)", async () => {
  const rcSource: SourceRelease = {
    id: 901,
    tag_name: "goat2-v1.0.0-rc.1",
    draft: false,
    prerelease: true,
    assets: [
      makeAsset("GOAT-2-stable-1.0.0-rc.1-e23388f9f145-darwin-arm64.dmg", 430_000_000, "goat2-v1.0.0-rc.1"),
    ],
  };
  const { client: rcClient } = makeFakeClient({ sourceRelease: rcSource, targetReleases: [] });
  const rcResult = await mirrorPublicRelease({
    options: parseMirrorCliArgs([
      "--source-repo", SAMPLE_SOURCE_REPO,
      "--target-repo", SAMPLE_TARGET_REPO,
      "--tag", "goat2-v1.0.0-rc.1",
      "--version", "1.0.0-rc.1",
      "--channel", "stable",
      "--stage", "rc",
      "--sha", SAMPLE_SHA,
    ]),
    client: rcClient,
  });
  NodeAssert.equal(rcResult.outcome, "created");
  NodeAssert.equal(rcResult.title, "GOAT 2 v1.0.0-rc.1");
  NodeAssert.equal(rcResult.prerelease, true);
  NodeAssert.equal(rcResult.makeLatest, "false");

  const stableSource: SourceRelease = {
    id: 902,
    tag_name: "goat2-v1.0.0",
    draft: false,
    prerelease: false,
    assets: [
      makeAsset("GOAT-2-stable-1.0.0-e23388f9f145-darwin-arm64.dmg", 430_000_000, "goat2-v1.0.0"),
    ],
  };
  const { client: stableClient } = makeFakeClient({ sourceRelease: stableSource, targetReleases: [] });
  const stableResult = await mirrorPublicRelease({
    options: parseMirrorCliArgs([
      "--source-repo", SAMPLE_SOURCE_REPO,
      "--target-repo", SAMPLE_TARGET_REPO,
      "--tag", "goat2-v1.0.0",
      "--version", "1.0.0",
      "--channel", "stable",
      "--sha", SAMPLE_SHA,
    ]),
    client: stableClient,
  });
  NodeAssert.equal(stableResult.outcome, "created");
  NodeAssert.equal(stableResult.title, "GOAT 2 v1.0.0");
  NodeAssert.equal(stableResult.prerelease, false);
  NodeAssert.equal(stableResult.makeLatest, "true");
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

NodeTest.test("goat2-release.yml publish job mirrors cleanly to goat-si/goat with contents: write, continue-on-error, and github.token only", () => {
  const workflow = NodeFS.readFileSync(
    new URL("../../.github/workflows/goat2-release.yml", import.meta.url),
    "utf8",
  );
  const publishIdx = workflow.indexOf("\n  publish:\n");
  NodeAssert.ok(publishIdx > 0, "goat2-release.yml must define publish job");
  const publishSection = workflow.slice(publishIdx);

  NodeAssert.match(
    publishSection,
    /permissions:\n\s+contents: write\n\s+issues: read/,
    "publish job must grant minimal contents: write (plus existing issues: read)",
  );

  const publishStepIdx = publishSection.indexOf("- name: Publish release and sync feeds");
  const mirrorStepIdx = publishSection.indexOf("- name: Mirror clean release to goat-si/goat");
  const summaryStepIdx = publishSection.indexOf("- name: Write release summary");
  NodeAssert.ok(publishStepIdx > 0 && mirrorStepIdx > publishStepIdx && summaryStepIdx > mirrorStepIdx);

  const mirrorBlock = publishSection.slice(mirrorStepIdx, summaryStepIdx);
  NodeAssert.match(mirrorBlock, /continue-on-error:\s*true/);
  NodeAssert.match(mirrorBlock, /GITHUB_TOKEN:\s*\$\{\{\s*github\.token\s*\}\}/);
  NodeAssert.doesNotMatch(mirrorBlock, /GOAT_RELEASES_TOKEN|app_token/);
  NodeAssert.match(mirrorBlock, /mirror-public-release\.ts/);
  NodeAssert.match(mirrorBlock, /--source-repo goat-si\/goat2-releases/);
  NodeAssert.match(mirrorBlock, /--target-repo goat-si\/goat/);
  NodeAssert.match(mirrorBlock, /mirror_args\+=\(--stage rc\)/);
});
