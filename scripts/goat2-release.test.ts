import * as NodeAssert from "node:assert/strict";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeTest from "node:test";

import {
  computeBaseVersionFromReleases,
  computeNextNightlyVersion,
  createLiveReleaseGatePorts,
  DEFAULT_RELEASES_REPO,
  DEFAULT_SOURCE_REPO,
  FULL_CI_HINT,
  LOCAL_RELEASE_GATES,
  parseReleaseCliArgs,
  parseTagSpec,
  planReleaseCut,
  REQUIRED_CI_JOBS,
  runReleaseCut,
  validateReleaseGates,
  type LocalGateSpec,
  type PublishedReleaseSummary,
  type ReleaseCutInput,
  type ReleaseGatePorts,
} from "./goat2-release.ts";
import type { VerifiedPromotedNightly } from "./release/promoted-nightly.ts";
import { createLivePromotionPorts } from "./release/promotion-ladder.ts";

const TARGET_SHA = "d23021ae6611223344556677889900aabbccddee";
const SHORT_SHA = TARGET_SHA.slice(0, 12);

function makePassingPorts(overrides: Partial<ReleaseGatePorts> = {}): {
  readonly ports: ReleaseGatePorts;
  readonly ranGates: string[];
  readonly createdTags: Array<{ tag: string; sha: string; message: string }>;
  readonly pushedTags: string[];
} {
  const ranGates: string[] = [];
  const createdTags: Array<{ tag: string; sha: string; message: string }> = [];
  const pushedTags: string[] = [];

  const defaultReleases: PublishedReleaseSummary[] = [
    {
      tagName: "goat2-v0.1.0-nightly.20261203.1",
      name: `GOAT 2 Nightly 0.1.0-nightly.20261203.1 (${SHORT_SHA})`,
      draft: false,
      prerelease: true,
    },
  ];

  const ports: ReleaseGatePorts = {
    resolveCommit: async () => TARGET_SHA,
    compareWithGoat2: async () => ({ status: "identical", aheadBy: 0, behindBy: 0 }),
    isLocalAncestorOfOriginGoat2: async () => true,
    listCiRunsForSha: async () => [
      { id: 9001, headSha: TARGET_SHA, status: "completed", conclusion: "success" },
    ],
    listJobsForRun: async () =>
      REQUIRED_CI_JOBS.map((name) => ({
        name,
        status: "completed",
        conclusion: "success",
      })),
    getLocalCheckoutState: async () => ({ headSha: TARGET_SHA, dirty: false }),
    runLocalGate: async (gate: LocalGateSpec) => {
      ranGates.push(gate.id);
      return { ok: true };
    },
    listPublishedReleases: async () => defaultReleases,
    verifyPromotedNightly: async (tag): Promise<VerifiedPromotedNightly> => ({
      tagName: tag,
      baseVersion: "0.1.0",
      shortSha: SHORT_SHA,
      commit: TARGET_SHA,
      manifestName: `goat2-release-manifest-nightly-0.1.0-nightly.20261203.1-${SHORT_SHA}.json`,
      release: {
        id: 1,
        tagName: tag,
        name: `GOAT 2 Nightly 0.1.0-nightly.20261203.1 (${SHORT_SHA})`,
        draft: false,
        prerelease: true,
        assets: [],
      },
      verifiedAssetDigests: new Map(),
      files: new Map(),
    }),
    listExistingTags: async () => ["goat2-v0.1.0-nightly.20261203.1"],
    getRepoVariable: async () => null,
    countOpenReleaseBlockers: async () => 0,
    tagExistsLocally: async () => false,
    tagExistsOnOrigin: async () => false,
    createAnnotatedTag: async (tag, sha, message) => {
      createdTags.push({ tag, sha, message });
    },
    pushTag: async (tag) => {
      pushedTags.push(tag);
    },
    nowUtc: () => new Date(Date.UTC(2026, 11, 3, 9, 0, 0)),
    ...overrides,
  };

  return { ports, ranGates, createdTags, pushedTags };
}

function makeInput(overrides: Partial<ReleaseCutInput> = {}): ReleaseCutInput {
  return {
    sha: TARGET_SHA,
    channel: "nightly",
    dryRun: false,
    push: false,
    checkOnly: false,
    repo: DEFAULT_SOURCE_REPO,
    releasesRepo: DEFAULT_RELEASES_REPO,
    ...overrides,
  };
}

NodeTest.test("parseTagSpec parses nightly, stable, and dry-run tags and rejects invalid tags", () => {
  NodeAssert.deepEqual(parseTagSpec("goat2-v0.1.0-nightly.20261203.1"), {
    tag: "goat2-v0.1.0-nightly.20261203.1",
    channel: "nightly",
    feedChannel: "nightly",
    version: "0.1.0-nightly.20261203.1",
    baseVersion: "0.1.0",
    dryRun: false,
  });

  NodeAssert.deepEqual(parseTagSpec("goat2-v0.1.0-nightly.7"), {
    tag: "goat2-v0.1.0-nightly.7",
    channel: "nightly",
    feedChannel: "nightly",
    version: "0.1.0-nightly.7",
    baseVersion: "0.1.0",
    dryRun: false,
  });

  NodeAssert.deepEqual(parseTagSpec("goat2-v0.1.0"), {
    tag: "goat2-v0.1.0",
    channel: "stable",
    feedChannel: "latest",
    version: "0.1.0",
    baseVersion: "0.1.0",
    dryRun: false,
  });

  NodeAssert.deepEqual(parseTagSpec("goat2-dryrun-v0.1.0-nightly.20261203.2"), {
    tag: "goat2-dryrun-v0.1.0-nightly.20261203.2",
    channel: "nightly",
    feedChannel: "nightly",
    version: "0.1.0-nightly.20261203.2",
    baseVersion: "0.1.0",
    dryRun: true,
  });

  NodeAssert.deepEqual(parseTagSpec("goat2-dryrun-v0.1.0"), {
    tag: "goat2-dryrun-v0.1.0",
    channel: "stable",
    feedChannel: "latest",
    version: "0.1.0",
    baseVersion: "0.1.0",
    dryRun: true,
  });

  for (const invalid of [
    "v0.1.0",
    "goat-v0.1.0",
    "goat2-v0.1.0-alpha.1",
    "goat2-v01.0.0",
    "goat2-v0.1.0;whoami",
    "",
  ]) {
    NodeAssert.equal(parseTagSpec(invalid), null, `expected ${invalid} to be rejected`);
  }
});

NodeTest.test("computeNextNightlyVersion and computeBaseVersionFromReleases increment cleanly", () => {
  NodeAssert.equal(
    computeNextNightlyVersion({
      baseVersion: "0.1.0",
      dateUtc: "20261203",
      existingTags: [],
    }),
    "0.1.0-nightly.20261203.1",
  );

  NodeAssert.equal(
    computeNextNightlyVersion({
      baseVersion: "0.1.0",
      dateUtc: "20261203",
      existingTags: [
        "goat2-v0.1.0-nightly.20261202.9",
        "goat2-v0.1.0-nightly.20261203.1",
        "goat2-dryrun-v0.1.0-nightly.20261203.3",
      ],
    }),
    "0.1.0-nightly.20261203.4",
  );

  NodeAssert.equal(computeBaseVersionFromReleases([]), "0.1.0");
  NodeAssert.equal(
    computeBaseVersionFromReleases([
      { tagName: "goat2-v0.1.0", name: "GOAT 2 0.1.0 (aaa)", draft: false, prerelease: false },
      { tagName: "goat2-v0.1.2", name: "GOAT 2 0.1.2 (bbb)", draft: false, prerelease: false },
      { tagName: "goat2-v0.2.0", name: "GOAT 2 0.2.0 (ccc)", draft: true, prerelease: false },
    ]),
    "0.1.3",
  );
});

NodeTest.test("validateReleaseGates refuses commits not on goat2 (compare and local ancestry)", async () => {
  const ahead = makePassingPorts({
    compareWithGoat2: async () => ({ status: "ahead", aheadBy: 1, behindBy: 0 }),
  });
  await NodeAssert.rejects(
    () => validateReleaseGates({ sha: TARGET_SHA, channel: "nightly", dryRun: false }, ahead.ports),
    /is not on goat2/,
  );

  const diverged = makePassingPorts({
    compareWithGoat2: async () => ({ status: "diverged", aheadBy: 2, behindBy: 3 }),
  });
  await NodeAssert.rejects(
    () =>
      validateReleaseGates({ sha: TARGET_SHA, channel: "nightly", dryRun: false }, diverged.ports),
    /is not on goat2/,
  );

  const notLocalAncestor = makePassingPorts({
    isLocalAncestorOfOriginGoat2: async () => false,
  });
  await NodeAssert.rejects(
    () =>
      validateReleaseGates(
        { sha: TARGET_SHA, channel: "nightly", dryRun: false },
        notLocalAncestor.ports,
      ),
    /not an ancestor of local origin\/goat2/,
  );

  // Behind goat2 with aheadBy=0 IS valid (releasing an earlier commit on goat2).
  const behind = makePassingPorts({
    compareWithGoat2: async () => ({ status: "behind", aheadBy: 0, behindBy: 4 }),
  });
  const ok = await validateReleaseGates(
    { sha: TARGET_SHA, channel: "nightly", dryRun: false },
    behind.ports,
  );
  NodeAssert.equal(ok.resolvedSha, TARGET_SHA);
});

NodeTest.test("validateReleaseGates refuses missing or incomplete CI runs", async () => {
  const noRuns = makePassingPorts({
    listCiRunsForSha: async () => [],
  });
  await NodeAssert.rejects(
    () => validateReleaseGates({ sha: TARGET_SHA, channel: "nightly", dryRun: false }, noRuns.ports),
    /No green GitHub Actions CI/,
  );

  const failedJob = makePassingPorts({
    listJobsForRun: async () =>
      REQUIRED_CI_JOBS.map((name) => ({
        name,
        status: "completed",
        conclusion: name === "Web browser" ? "failure" : "success",
      })),
  });
  await NodeAssert.rejects(
    () =>
      validateReleaseGates({ sha: TARGET_SHA, channel: "nightly", dryRun: false }, failedJob.ports),
    /missing passing required job\(s\): Web browser/,
  );

  const missingJob = makePassingPorts({
    listJobsForRun: async () =>
      REQUIRED_CI_JOBS.filter((name) => name !== "Repo Hygiene").map((name) => ({
        name,
        status: "completed",
        conclusion: "success",
      })),
  });
  await NodeAssert.rejects(
    () =>
      validateReleaseGates(
        { sha: TARGET_SHA, channel: "nightly", dryRun: false },
        missingJob.ports,
      ),
    /missing passing required job\(s\): Repo Hygiene/,
  );
});

NodeTest.test("validateReleaseGates refuses mismatched HEAD, dirty tree, and failing local gates", async () => {
  const wrongHead = makePassingPorts({
    getLocalCheckoutState: async () => ({
      headSha: "1111111111111111111111111111111111111111",
      dirty: false,
    }),
  });
  await NodeAssert.rejects(
    () =>
      validateReleaseGates({ sha: TARGET_SHA, channel: "nightly", dryRun: false }, wrongHead.ports),
    /does not match target commit/,
  );

  const dirtyTree = makePassingPorts({
    getLocalCheckoutState: async () => ({ headSha: TARGET_SHA, dirty: true }),
  });
  await NodeAssert.rejects(
    () =>
      validateReleaseGates({ sha: TARGET_SHA, channel: "nightly", dryRun: false }, dirtyTree.ports),
    /uncommitted changes/,
  );

  for (const failingGate of LOCAL_RELEASE_GATES) {
    const failedLocal = makePassingPorts({
      runLocalGate: async (gate) =>
        gate.id === failingGate.id ? { ok: false, detail: "boom" } : { ok: true },
    });
    await NodeAssert.rejects(
      () =>
        validateReleaseGates(
          { sha: TARGET_SHA, channel: "nightly", dryRun: false },
          failedLocal.ports,
        ),
      new RegExp(`Required local gate "${failingGate.id}"`),
    );
  }
});

NodeTest.test("validateReleaseGates and planReleaseCut enforce all stable promotion gates", async () => {
  const holdSet = makePassingPorts({
    getRepoVariable: async (name) => (name === "GOAT2_STABLE_HOLD" ? "true" : null),
  });
  await NodeAssert.rejects(
    () => planReleaseCut(makeInput({ channel: "stable" }), holdSet.ports),
    /GOAT2_STABLE_HOLD is 'true'/,
  );

  const withBlocker = makePassingPorts({
    countOpenReleaseBlockers: async () => 2,
  });
  await NodeAssert.rejects(
    () => planReleaseCut(makeInput({ channel: "stable" }), withBlocker.ports),
    /2 open release-blocker issue/,
  );

  const noNightly = makePassingPorts({
    listPublishedReleases: async () => [
      {
        tagName: "goat2-v0.1.0-nightly.20261203.1",
        name: `GOAT 2 Nightly 0.1.0-nightly.20261203.1 (${SHORT_SHA})`,
        draft: true,
        prerelease: true,
      },
    ],
  });
  await NodeAssert.rejects(
    () => planReleaseCut(makeInput({ channel: "stable" }), noNightly.ports),
    /no published nightly release found/,
  );

  const mismatchedBase = makePassingPorts();
  await NodeAssert.rejects(
    () => planReleaseCut(makeInput({ channel: "stable", version: "0.2.0" }), mismatchedBase.ports),
    /does not match promoted nightly base version "0.1.0"/,
  );

  const unverifiedAutoNightly = makePassingPorts({ verifyPromotedNightly: undefined });
  await NodeAssert.rejects(
    () => planReleaseCut(makeInput({ channel: "stable" }), unverifiedAutoNightly.ports),
    /requires a release verifier that checks the Nightly manifest and signed SHA256SUMS/,
  );

  const mismatchedVerifiedNightly = makePassingPorts({
    verifyPromotedNightly: async (tag) => ({
      tagName: tag,
      baseVersion: "0.1.0",
      shortSha: SHORT_SHA,
      commit: "f".repeat(40),
      manifestName: "fixture.json",
      release: {} as VerifiedPromotedNightly["release"],
      verifiedAssetDigests: new Map(),
      files: new Map(),
    }),
  });
  await NodeAssert.rejects(
    () => planReleaseCut(makeInput({ channel: "stable" }), mismatchedVerifiedNightly.ports),
    /binds to .* expected Stable commit/,
  );
});

NodeTest.test("planReleaseCut refuses existing local, remote, or published tag collisions", async () => {
  const localExists = makePassingPorts({ tagExistsLocally: async () => true });
  await NodeAssert.rejects(
    () => planReleaseCut(makeInput(), localExists.ports),
    /already exists locally/,
  );

  const remoteExists = makePassingPorts({ tagExistsOnOrigin: async () => true });
  await NodeAssert.rejects(
    () => planReleaseCut(makeInput(), remoteExists.ports),
    /already exists on origin/,
  );

  const alreadyPublished = makePassingPorts({
    listPublishedReleases: async () => [
      {
        tagName: "goat2-v0.1.0-nightly.20261203.2",
        name: `GOAT 2 Nightly 0.1.0-nightly.20261203.2 (${SHORT_SHA})`,
        draft: false,
        prerelease: true,
      },
    ],
  });
  await NodeAssert.rejects(
    () =>
      planReleaseCut(
        makeInput({ version: "0.1.0-nightly.20261203.2" }),
        alreadyPublished.ports,
      ),
    /already published/,
  );
});

NodeTest.test("runReleaseCut computes plans cleanly and only tags/pushes when --push is set", async () => {
  // Nightly preview without --push: runs all gates, mutates nothing.
  const preview = makePassingPorts();
  const previewResult = await runReleaseCut(makeInput({ push: false }), preview.ports);
  NodeAssert.equal(previewResult.pushed, false);
  NodeAssert.equal(previewResult.plan.version, "0.1.0-nightly.20261203.2");
  NodeAssert.equal(previewResult.plan.tag, "goat2-v0.1.0-nightly.20261203.2");
  NodeAssert.equal(
    previewResult.plan.releaseName,
    `GOAT 2 Nightly 0.1.0-nightly.20261203.2 (${SHORT_SHA})`,
  );
  NodeAssert.deepEqual(
    preview.ranGates,
    LOCAL_RELEASE_GATES.map((g) => g.id),
  );
  NodeAssert.equal(preview.createdTags.length, 0);
  NodeAssert.equal(preview.pushedTags.length, 0);

  // Dry-run with --push: uses goat2-dryrun-v* tag prefix.
  const dryRunPush = makePassingPorts();
  const dryRunResult = await runReleaseCut(
    makeInput({ dryRun: true, push: true }),
    dryRunPush.ports,
  );
  NodeAssert.equal(dryRunResult.pushed, true);
  NodeAssert.equal(dryRunResult.plan.tag, "goat2-dryrun-v0.1.0-nightly.20261203.2");
  NodeAssert.deepEqual(dryRunPush.pushedTags, ["goat2-dryrun-v0.1.0-nightly.20261203.2"]);
  NodeAssert.match(dryRunPush.createdTags[0]?.message ?? "", /dry-run/);

  // Stable promotion with --push: infers 0.1.0 from nightly, pushes goat2-v0.1.0.
  const stablePush = makePassingPorts();
  const stableResult = await runReleaseCut(
    makeInput({ channel: "stable", push: true }),
    stablePush.ports,
  );
  NodeAssert.equal(stableResult.pushed, true);
  NodeAssert.equal(stableResult.plan.version, "0.1.0");
  NodeAssert.equal(stableResult.plan.tag, "goat2-v0.1.0");
  NodeAssert.equal(stableResult.plan.feedChannel, "latest");
  NodeAssert.equal(stableResult.plan.releaseName, `GOAT 2 0.1.0 (${SHORT_SHA})`);
  NodeAssert.equal(stableResult.plan.promotedNightlyTag, "goat2-v0.1.0-nightly.20261203.1");
  NodeAssert.equal(stableResult.plan.promotedFromNightlyTag, "goat2-v0.1.0-nightly.20261203.1");
  NodeAssert.deepEqual(stablePush.pushedTags, ["goat2-v0.1.0"]);
  NodeAssert.match(
    stablePush.createdTags[0]?.message ?? "",
    new RegExp(
      `^GOAT 2 stable 0\\.1\\.0 \\(${SHORT_SHA}\\), promoted from goat2-v0\\.1\\.0-nightly\\.20261203\\.1`,
    ),
  );
  NodeAssert.match(
    stablePush.createdTags[0]?.message ?? "",
    /^Promoted-From: goat2-v0\.1\.0-nightly\.20261203\.1$/m,
  );
});

NodeTest.test("parseReleaseCliArgs rejects gate-bypass flags and conflicting options", () => {
  NodeAssert.throws(
    () =>
      parseReleaseCliArgs([
        "--sha",
        TARGET_SHA,
        "--channel",
        "nightly",
        "--allow-local-only",
      ]),
    /Unknown argument/,
  );

  NodeAssert.throws(
    () =>
      parseReleaseCliArgs([
        "--sha",
        TARGET_SHA,
        "--channel",
        "nightly",
        "--check-only",
        "--push",
      ]),
    /--check-only cannot be combined with --push/,
  );

  const parsed = parseReleaseCliArgs([
    "--sha",
    TARGET_SHA,
    "--channel",
    "stable",
    "--check-only",
  ]);
  NodeAssert.equal(parsed.channel, "stable");
  NodeAssert.equal(parsed.checkOnly, true);
  NodeAssert.equal(parsed.push, false);
});

NodeTest.test("parseReleaseCliArgs supports promote <nightly-tag> syntax and rejects invalid targets", () => {
  const withToStable = parseReleaseCliArgs([
    "promote",
    "goat2-v0.1.0-nightly.20261203.1",
    "to",
    "stable",
    "--dry-run",
    "--push",
  ]);
  NodeAssert.equal(withToStable.channel, "stable");
  NodeAssert.equal(withToStable.promoteFromNightlyTag, "goat2-v0.1.0-nightly.20261203.1");
  NodeAssert.equal(withToStable.sha, undefined);
  NodeAssert.equal(withToStable.dryRun, true);
  NodeAssert.equal(withToStable.push, true);

  const withFlagTo = parseReleaseCliArgs([
    "promote",
    "goat2-v0.1.0-nightly.20261203.1",
    "--to",
    "stable",
    "--version",
    "0.2.0",
    "--check-only",
  ]);
  NodeAssert.equal(withFlagTo.channel, "stable");
  NodeAssert.equal(withFlagTo.promoteFromNightlyTag, "goat2-v0.1.0-nightly.20261203.1");
  NodeAssert.equal(withFlagTo.version, "0.2.0");
  NodeAssert.equal(withFlagTo.checkOnly, true);

  const defaultTarget = parseReleaseCliArgs(["promote", "goat2-v0.1.0-nightly.20261203.1"]);
  NodeAssert.equal(defaultTarget.channel, "stable");
  NodeAssert.equal(defaultTarget.promoteFromNightlyTag, "goat2-v0.1.0-nightly.20261203.1");
  NodeAssert.equal(defaultTarget.dryRun, false);
  NodeAssert.equal(defaultTarget.push, false);

  NodeAssert.throws(
    () => parseReleaseCliArgs(["promote", "goat2-v0.1.0-nightly.20261203.1", "to", "nightly"]),
    /Only promotion to "stable" is supported/,
  );
  NodeAssert.throws(
    () => parseReleaseCliArgs(["promote", "goat2-v0.1.0-nightly.20261203.1", "--to", "beta"]),
    /Only promotion to "stable" is supported/,
  );
  NodeAssert.throws(
    () => parseReleaseCliArgs(["promote", "goat2-dryrun-v0.1.0-nightly.20261203.1", "to", "stable"]),
    /must be a non-dry-run nightly tag/,
  );
  NodeAssert.throws(
    () => parseReleaseCliArgs(["promote", "goat2-v0.1.0", "to", "stable"]),
    /must be a non-dry-run nightly tag/,
  );
  NodeAssert.throws(
    () =>
      parseReleaseCliArgs([
        "promote",
        "goat2-v0.1.0-nightly.20261203.1",
        "to",
        "stable",
        "--sha",
        TARGET_SHA,
      ]),
    /--sha cannot be combined with promote/,
  );
  NodeAssert.throws(
    () =>
      parseReleaseCliArgs([
        "promote",
        "goat2-v0.1.0-nightly.20261203.1",
        "to",
        "stable",
        "--check-only",
        "--push",
      ]),
    /--check-only cannot be combined with --push/,
  );
});

NodeTest.test("runReleaseCut promotes a published nightly tag end-to-end with gates and tag message", async () => {
  const resolvedRefs: string[] = [];
  const happy = makePassingPorts({
    resolveCommit: async (ref) => {
      resolvedRefs.push(ref);
      return TARGET_SHA;
    },
  });

  const input = parseReleaseCliArgs([
    "promote",
    "goat2-v0.1.0-nightly.20261203.1",
    "to",
    "stable",
    "--push",
  ]);
  const result = await runReleaseCut(input, happy.ports);

  NodeAssert.deepEqual(resolvedRefs, [TARGET_SHA]);
  NodeAssert.equal(result.pushed, true);
  NodeAssert.equal(result.plan.sha, TARGET_SHA);
  NodeAssert.equal(result.plan.shortSha, SHORT_SHA);
  NodeAssert.equal(result.plan.channel, "stable");
  NodeAssert.equal(result.plan.version, "0.1.0");
  NodeAssert.equal(result.plan.tag, "goat2-v0.1.0");
  NodeAssert.equal(result.plan.releaseName, `GOAT 2 0.1.0 (${SHORT_SHA})`);
  NodeAssert.equal(result.plan.promotedFromNightlyTag, "goat2-v0.1.0-nightly.20261203.1");
  NodeAssert.deepEqual(
    happy.ranGates,
    LOCAL_RELEASE_GATES.map((g) => g.id),
  );
  NodeAssert.deepEqual(happy.pushedTags, ["goat2-v0.1.0"]);
  NodeAssert.equal(happy.createdTags.length, 1);
  NodeAssert.equal(happy.createdTags[0]?.sha, TARGET_SHA);
  NodeAssert.match(
    happy.createdTags[0]?.message ?? "",
    new RegExp(
      `^GOAT 2 stable 0\\.1\\.0 \\(${SHORT_SHA}\\), promoted from goat2-v0\\.1\\.0-nightly\\.20261203\\.1\\n`,
    ),
  );
  NodeAssert.match(
    happy.createdTags[0]?.message ?? "",
    /^Promoted-From: goat2-v0\.1\.0-nightly\.20261203\.1$/m,
  );

  // Explicit --version override with --dry-run (no --push mutates nothing; with --push uses dryrun tag).
  const dryRun = makePassingPorts();
  const dryRunInput = parseReleaseCliArgs([
    "promote",
    "goat2-v0.1.0-nightly.20261203.1",
    "to",
    "stable",
    "--version",
    "0.2.0",
    "--dry-run",
  ]);
  const dryRunResult = await runReleaseCut(dryRunInput, dryRun.ports);
  NodeAssert.equal(dryRunResult.pushed, false);
  NodeAssert.equal(dryRunResult.plan.version, "0.2.0");
  NodeAssert.equal(dryRunResult.plan.tag, "goat2-dryrun-v0.2.0");
  NodeAssert.equal(dryRunResult.plan.promotedFromNightlyTag, "goat2-v0.1.0-nightly.20261203.1");
  NodeAssert.equal(dryRun.createdTags.length, 0);
  NodeAssert.equal(dryRun.pushedTags.length, 0);

  const dryRunPush = makePassingPorts();
  const dryRunPushResult = await runReleaseCut(
    parseReleaseCliArgs([
      "promote",
      "goat2-v0.1.0-nightly.20261203.1",
      "to",
      "stable",
      "--dry-run",
      "--push",
    ]),
    dryRunPush.ports,
  );
  NodeAssert.equal(dryRunPushResult.pushed, true);
  NodeAssert.equal(dryRunPushResult.plan.tag, "goat2-dryrun-v0.1.0");
  NodeAssert.match(
    dryRunPush.createdTags[0]?.message ?? "",
    new RegExp(
      `^GOAT 2 stable 0\\.1\\.0 \\(${SHORT_SHA}\\), promoted from goat2-v0\\.1\\.0-nightly\\.20261203\\.1`,
    ),
  );
  NodeAssert.match(
    dryRunPush.createdTags[0]?.message ?? "",
    /^Promoted-From: goat2-v0\.1\.0-nightly\.20261203\.1$/m,
  );
  NodeAssert.match(dryRunPush.createdTags[0]?.message ?? "", /Mode: dry-run/);
});

NodeTest.test("promote refuses missing, draft, non-prerelease, or unparseable nightly releases", async () => {
  const input = parseReleaseCliArgs([
    "promote",
    "goat2-v0.1.0-nightly.20261203.1",
    "to",
    "stable",
  ]);

  const missing = makePassingPorts({ listPublishedReleases: async () => [] });
  await NodeAssert.rejects(() => planReleaseCut(input, missing.ports), /was not found/);

  const draft = makePassingPorts({
    listPublishedReleases: async () => [
      {
        tagName: "goat2-v0.1.0-nightly.20261203.1",
        name: `GOAT 2 Nightly 0.1.0-nightly.20261203.1 (${SHORT_SHA})`,
        draft: true,
        prerelease: true,
      },
    ],
  });
  await NodeAssert.rejects(() => planReleaseCut(input, draft.ports), /is a draft/);

  const notPrerelease = makePassingPorts({
    listPublishedReleases: async () => [
      {
        tagName: "goat2-v0.1.0-nightly.20261203.1",
        name: `GOAT 2 Nightly 0.1.0-nightly.20261203.1 (${SHORT_SHA})`,
        draft: false,
        prerelease: false,
      },
    ],
  });
  await NodeAssert.rejects(
    () => planReleaseCut(input, notPrerelease.ports),
    /not marked as a prerelease/,
  );

  const badTitle = makePassingPorts({
    listPublishedReleases: async () => [
      {
        tagName: "goat2-v0.1.0-nightly.20261203.1",
        name: "GOAT 2 Nightly 0.1.0-nightly.20261203.1",
        draft: false,
        prerelease: true,
      },
    ],
  });
  await NodeAssert.rejects(
    () => planReleaseCut(input, badTitle.ports),
    /Could not extract 12-character commit SHA/,
  );

  // Also still enforces stable gates (hold, blockers, tag collision).
  const held = makePassingPorts({
    getRepoVariable: async (name) => (name === "GOAT2_STABLE_HOLD" ? "true" : null),
  });
  await NodeAssert.rejects(() => planReleaseCut(input, held.ports), /GOAT2_STABLE_HOLD/);
});

// ci.yml since lane goat2_ci_fast: a push (or pull request) run has only these jobs; the full jobs are skipped.
const FAST_RUN_JOBS = [
  { name: "Repo Hygiene", status: "completed", conclusion: "success" },
  { name: "Fast TypeScript checks", status: "completed", conclusion: "success" },
  { name: "Fast Rust check", status: "completed", conclusion: "success" },
  ...REQUIRED_CI_JOBS.filter((name) => name !== "Repo Hygiene").map((name) => ({
    name,
    status: "completed",
    conclusion: "skipped",
  })),
];

NodeTest.test("validateReleaseGates rejects a green fast-only push run and points to the full dispatch", async () => {
  const fastOnly = makePassingPorts({
    listJobsForRun: async () => FAST_RUN_JOBS,
  });
  await NodeAssert.rejects(
    () => validateReleaseGates({ sha: TARGET_SHA, channel: "nightly", dryRun: false }, fastOnly.ports),
    (error: unknown) => {
      const message = error instanceof Error ? error.message : String(error);
      NodeAssert.match(message, /missing passing required job\(s\): Rust, Cross-platform, Web & Desktop, Web browser\./);
      NodeAssert.ok(message.includes(FULL_CI_HINT), message);
      NodeAssert.match(message, /scripts\/ci-full\.sh/);
      return true;
    },
  );
  NodeAssert.deepEqual(fastOnly.ranGates, []);
});

NodeTest.test("validateReleaseGates accepts the dispatched full run beside a fast push run on the same commit", async () => {
  const both = makePassingPorts({
    listCiRunsForSha: async () => [
      { id: 101, headSha: TARGET_SHA, status: "completed", conclusion: "success" },
      { id: 202, headSha: TARGET_SHA, status: "completed", conclusion: "success" },
    ],
    listJobsForRun: async (runId: number) =>
      runId === 101
        ? FAST_RUN_JOBS
        : [
            ...FAST_RUN_JOBS.slice(0, 3),
            ...REQUIRED_CI_JOBS.map((name) => ({ name, status: "completed", conclusion: "success" })),
          ],
  });
  const ok = await validateReleaseGates({ sha: TARGET_SHA, channel: "nightly", dryRun: false }, both.ports);
  NodeAssert.equal(ok.resolvedSha, TARGET_SHA);
});

// The gate and the workflows must agree: every required job except Repo Hygiene runs only in a dispatched full lane
// of ci.yml (so a push run can never carry it), and goat2-release.yml's prepare job demands the same names.
NodeTest.test("ci.yml runs every required job but Repo Hygiene only on a lane=full dispatch; goat2-release.yml requires the same jobs", () => {
  const ciYml = NodeFS.readFileSync(new URL("../.github/workflows/ci.yml", import.meta.url), "utf8");
  const blocks = ciYml.split(/\n(?=  [a-z0-9-]+:\n)/).slice(1);
  const jobs = new Map<string, string>();
  for (const block of blocks) {
    const name = /\n    name: (.+)\n/.exec(block)?.[1];
    if (name) jobs.set(name.trim(), block);
  }
  for (const required of REQUIRED_CI_JOBS) {
    const block = jobs.get(required);
    NodeAssert.ok(block, `ci.yml has no job named ${required}`);
    const condition = /\n    if: (.+)\n/.exec(block)?.[1] ?? "";
    if (required === "Repo Hygiene") {
      // Every event except a PR merge push (already passed fast CI on its exact head) and unopted/paused Dependabot PRs.
      NodeAssert.equal(
        condition,
        // Double-quoted: in a plain YAML scalar " #" would start a comment and cut the expression.
        "\"${{ (github.event_name != 'push' || github.event.forced == true || (!contains(github.event.head_commit.message, '(#') && !startsWith(github.event.head_commit.message, 'Merge pull request #'))) && !(github.event_name == 'pull_request' && github.event.pull_request.user.login == 'dependabot[bot]' && (vars.DEPENDABOT_PAUSED == 'true' || (!contains(github.event.pull_request.labels.*.name, 'ci:run') && !contains(github.event.pull_request.labels.*.name, 'ci:full')))) }}\"",
        "Repo Hygiene runs on every event except a PR merge push or skipped Dependabot PR",
      );
      continue;
    }
    // The exact shape, so an added "|| github.event_name == 'push'" cannot slip through.
    NodeAssert.match(
      condition,
      /^\$\{\{ (always\(\) && )?github\.event_name == 'workflow_dispatch' && \(inputs\.lane == 'full' \|\| inputs\.lane == '[a-z]+'\) \}\}$/,
      `${required}: ${condition}`,
    );
  }
  for (const fast of ["Fast TypeScript checks", "Fast Rust check", "Fast Windows Rust check"]) {
    NodeAssert.ok(jobs.has(fast), `ci.yml has no job named ${fast}`);
    NodeAssert.ok(!(REQUIRED_CI_JOBS as readonly string[]).includes(fast));
  }
  // Owner rule: the fast PR subset, wire-budget and pr-evidence ALWAYS run on hosted ubuntu-latest and NEVER use lidge
  // (or FAST_CI_LIDGE), keeping self-hosted lidge slots strictly reserved for CI lane=full and heavy opt-in/release jobs.
  const stripYamlComments = (yaml: string): string => yaml.replace(/^\s*#.*$/gm, "");
  const assertHostedOnlyJob = (workflowPath: string, workflowYml: string, jobId: string) => {
    const jobBlocks = workflowYml.split(/\n(?=  [a-z0-9-]+:\n)/).slice(1);
    const block = jobBlocks.find((candidate) => candidate.startsWith(`  ${jobId}:\n`));
    NodeAssert.ok(block, `${workflowPath} has no job id ${jobId}`);
    const body = stripYamlComments(block);
    NodeAssert.ok(body.includes("\n    runs-on: ubuntu-latest\n"), `${workflowPath}:${jobId} must run strictly on ubuntu-latest`);
    NodeAssert.doesNotMatch(body, /\blidge\b/i, `${workflowPath}:${jobId} must not reference lidge`);
    NodeAssert.doesNotMatch(body, /FAST_CI_LIDGE/, `${workflowPath}:${jobId} must not reference FAST_CI_LIDGE`);
    NodeAssert.doesNotMatch(body, /self-hosted/, `${workflowPath}:${jobId} must not reference self-hosted runners`);
  };

  const gate = jobs.get("PR Fast Gate");
  NodeAssert.ok(gate, "ci.yml has no job named PR Fast Gate");
  const gateNeeds = /\n    needs: \[(.+)\]\n/.exec(gate)?.[1]?.split(",").map((id) => id.trim()) ?? [];
  const fastPrJobIds = ["hygiene", "changes", "fast-typescript", "fast-rust", "fast-rust-more", "fast-rust-golden", "fast-windows", "fast-windows-more", "ci-pr-gate"] as const;
  for (const id of fastPrJobIds) {
    if (id !== "ci-pr-gate") {
      NodeAssert.ok(gateNeeds.includes(id), `PR Fast Gate must wait on ${id}`);
    }
    assertHostedOnlyJob(".github/workflows/ci.yml", ciYml, id);
  }
  NodeAssert.doesNotMatch(ciYml, /FAST_CI_LIDGE/, "ci.yml must not reference FAST_CI_LIDGE");

  const wireBudgetYml = NodeFS.readFileSync(new URL("../.github/workflows/wire-budget.yml", import.meta.url), "utf8");
  assertHostedOnlyJob(".github/workflows/wire-budget.yml", wireBudgetYml, "wire-budget");
  NodeAssert.doesNotMatch(wireBudgetYml, /FAST_CI_LIDGE/, "wire-budget.yml must not reference FAST_CI_LIDGE");

  const prEvidenceYml = NodeFS.readFileSync(new URL("../.github/workflows/pr-evidence.yml", import.meta.url), "utf8");
  assertHostedOnlyJob(".github/workflows/pr-evidence.yml", prEvidenceYml, "ui-screenshot");
  NodeAssert.doesNotMatch(prEvidenceYml, /FAST_CI_LIDGE/, "pr-evidence.yml must not reference FAST_CI_LIDGE");

  NodeAssert.match(ciYml, /group: .*github\.event_name == 'workflow_dispatch' && github\.run_id/);

  const releaseYml = NodeFS.readFileSync(new URL("../.github/workflows/goat2-release.yml", import.meta.url), "utf8");
  const jqList = `[${REQUIRED_CI_JOBS.map((name) => JSON.stringify(name)).join(", ")}]`;
  NodeAssert.ok(releaseYml.includes(jqList), `goat2-release.yml prepare must require ${jqList}`);
});

// Live ports read child stdout through spawnSync, whose default maxBuffer is 1 MiB. On 2026-12-18 the slurped
// goat2-releases list passed 2.39 MiB and every release cut died with ENOBUFS. These outputs are about 3 MiB.
const LARGE_OUTPUT_BYTES = 3 * 1024 * 1024;

/**
 * Runs `run` with a fresh temp folder first on PATH (for gh/git shims), then restores PATH and removes the folder.
 * The live ports spawn with that folder as cwd, so shims read their fixtures by relative name.
 */
function withShimDirOnPath<T>(run: (dir: string) => Promise<T>): Promise<T> {
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-release-test-"));
  const previousPath = process.env.PATH;
  process.env.PATH = previousPath === undefined ? dir : `${dir}${NodePath.delimiter}${previousPath}`;
  return run(dir).finally(() => {
    if (previousPath === undefined) delete process.env.PATH;
    else process.env.PATH = previousPath;
    NodeFS.rmSync(dir, { recursive: true, force: true });
  });
}

NodeTest.test("live listPublishedReleases reads a slurped gh api release list larger than 1 MiB", { skip: process.platform === "win32" ? "POSIX gh shim" : false }, async () => {
  const body = "x".repeat(10 * 1024);
  const count = Math.ceil(LARGE_OUTPUT_BYTES / body.length);
  const page = Array.from({ length: count }, (_, i) => ({
    tag_name: `goat2-v0.1.0-nightly.20261101.${i + 1}`,
    name: `GOAT 2 Nightly ${i + 1}`,
    draft: false,
    prerelease: true,
    body,
  }));
  const json = JSON.stringify([page]);
  NodeAssert.ok(json.length > LARGE_OUTPUT_BYTES);
  await withShimDirOnPath(async (dir) => {
    NodeFS.writeFileSync(NodePath.join(dir, "releases.json"), json);
    NodeFS.writeFileSync(NodePath.join(dir, "gh"), "#!/bin/sh\nexec /bin/cat releases.json\n", { mode: 0o755 });
    const ports = createLiveReleaseGatePorts({ repo: DEFAULT_SOURCE_REPO, releasesRepo: DEFAULT_RELEASES_REPO, cwd: dir });
    const releases = await ports.listPublishedReleases();
    NodeAssert.equal(releases.length, count);
    NodeAssert.deepEqual(releases[0], { tagName: "goat2-v0.1.0-nightly.20261101.1", name: "GOAT 2 Nightly 1", draft: false, prerelease: true });
  });
});

NodeTest.test("live listExistingTags reads git output larger than 1 MiB", { skip: process.platform === "win32" ? "POSIX git shim" : false }, async () => {
  const count = 60_000;
  const tags = Array.from({ length: count }, (_, i) => `goat2-v0.1.0-nightly.20261101.${i + 1}`).join("\n");
  NodeAssert.ok(tags.length > 1024 * 1024);
  await withShimDirOnPath(async (dir) => {
    NodeFS.writeFileSync(NodePath.join(dir, "tags.txt"), tags);
    NodeFS.writeFileSync(NodePath.join(dir, "git"), '#!/bin/sh\nif [ "$1" = tag ]; then exec /bin/cat tags.txt; fi\n', { mode: 0o755 });
    const ports = createLiveReleaseGatePorts({ repo: DEFAULT_SOURCE_REPO, releasesRepo: DEFAULT_RELEASES_REPO, cwd: dir });
    const existing = await ports.listExistingTags();
    NodeAssert.equal(existing.length, count);
  });
});

NodeTest.test("live runLocalGate passes a gate that prints more than 1 MiB", async () => {
  const ports = createLiveReleaseGatePorts({ repo: DEFAULT_SOURCE_REPO, releasesRepo: DEFAULT_RELEASES_REPO, cwd: process.cwd() });
  const result = await ports.runLocalGate({
    id: "large-output",
    command: process.execPath,
    args: ["-e", `process.stdout.write("x".repeat(${LARGE_OUTPUT_BYTES}))`],
  });
  NodeAssert.deepEqual(result, { ok: true });
});

NodeTest.test("a legacy hold blocks a Stable cut even when the canonical flag is off", async () => {
  const held = makePassingPorts({
    getRepoVariable: async (name) => name === "GOAT_STABLE_HOLD" ? "yes" : "off",
  });
  await NodeAssert.rejects(() => planReleaseCut(makeInput({ channel: "stable" }), held.ports), /GOAT_STABLE_HOLD/);
});

for (const path of ["cut", "promotion"] as const) {
  NodeTest.test(`local Stable ${path} requires a complete variable list before treating a hold as absent`, {
    skip: process.platform === "win32" && "POSIX gh shim",
  }, async (t) => {
    const actions = process.env.GITHUB_ACTIONS;
    delete process.env.GITHUB_ACTIONS;
    t.after(() => {
      if (actions !== undefined) process.env.GITHUB_ACTIONS = actions;
    });
    await withShimDirOnPath(async (dir) => {
      const options = { repo: DEFAULT_SOURCE_REPO, releasesRepo: DEFAULT_RELEASES_REPO, cwd: dir };
      const ports = path === "cut" ? createLiveReleaseGatePorts(options) : createLivePromotionPorts(options);
      const reply = (script: string) => NodeFS.writeFileSync(NodePath.join(dir, "gh"), "#!/bin/sh\n" + script + "\n", { mode: 0o755 });
      reply('echo "HTTP 404 Not Found" >&2; exit 1');
      for (const name of ["GOAT2_STABLE_HOLD", "GOAT_STABLE_HOLD"]) {
        await NodeAssert.rejects(ports.getRepoVariable(name), /404/);
      }
      reply(`echo '{"total_count":1,"variables":[]}'`);
      await NodeAssert.rejects(ports.getRepoVariable("GOAT_STABLE_HOLD"), /incomplete/i);
      reply(`echo '{"total_count":0,"variables":[]}'`);
      NodeAssert.equal(await ports.getRepoVariable("GOAT_STABLE_HOLD"), null);
      reply(`case "$2" in
        "repos/goat-si/goat/actions/variables?per_page=100&page=1") echo '{"total_count":2,"variables":[{"name":"GOAT2_STABLE_HOLD","value":"off"}]}' ;;
        "repos/goat-si/goat/actions/variables?per_page=100&page=2") echo '{"total_count":2,"variables":[{"name":"GOAT_STABLE_HOLD","value":"yes"}]}' ;;
        *) exit 1 ;;
      esac`);
      NodeAssert.equal(await ports.getRepoVariable("GOAT_STABLE_HOLD"), "yes");
    });
  });
}
