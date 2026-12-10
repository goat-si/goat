import * as NodeAssert from "node:assert/strict";
import * as NodeChild from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeTest from "node:test";
import * as NodeURL from "node:url";

import {
  computeBaseVersionFromReleases,
  computeNextNightlyVersion,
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
        conclusion: name === "Mobile" ? "failure" : "success",
      })),
  });
  await NodeAssert.rejects(
    () =>
      validateReleaseGates({ sha: TARGET_SHA, channel: "nightly", dryRun: false }, failedJob.ports),
    /missing passing required job\(s\): Mobile/,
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

  NodeAssert.deepEqual(resolvedRefs, [SHORT_SHA]);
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
      NodeAssert.match(message, /missing passing required job\(s\): Rust, Cross-platform, Pen \(Go\), Web & Desktop, Web browser, Mobile\./);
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
      // Every event except a push whose head commit is a PR merge (it already passed fast CI on its exact head).
      NodeAssert.equal(
        condition,
        // Double-quoted: in a plain YAML scalar " #" would start a comment and cut the expression.
        "\"${{ (github.event_name != 'push' || github.event.forced == true || (!contains(github.event.head_commit.message, '(#') && !startsWith(github.event.head_commit.message, 'Merge pull request #'))) }}\"",
        "Repo Hygiene runs on every event but a PR merge push",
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
  // Owner rule: the PR Fast Gate and every job it waits on run on hosted ubuntu-latest. The one exception is the
  // FAST_CI_LIDGE switch (#4511), which moves them to lidge only for same-repository PRs; fork PRs stay hosted.
  const fastLidgeRunsOn =
    "\n    runs-on: ${{ vars.LIDGE_RUNNERS == 'on' && vars.FAST_CI_LIDGE == 'on' && (github.event_name != 'pull_request' || github.event.pull_request.head.repo.full_name == github.repository) && fromJSON('[\"self-hosted\",\"linux\",\"x64\",\"lidge\"]') || 'ubuntu-latest' }}\n";
  const gate = jobs.get("PR Fast Gate");
  NodeAssert.ok(gate, "ci.yml has no job named PR Fast Gate");
  const gateNeeds = /\n    needs: \[(.+)\]\n/.exec(gate)?.[1]?.split(",").map((id) => id.trim()) ?? [];
  NodeAssert.ok(gateNeeds.includes("fast-windows"), "PR Fast Gate must wait on fast-windows");
  for (const id of [...gateNeeds, "ci-pr-gate"]) {
    const block = blocks.find((candidate) => candidate.startsWith(`  ${id}:\n`));
    NodeAssert.ok(block, `ci.yml has no job id ${id}`);
    NodeAssert.ok(
      block.includes("\n    runs-on: ubuntu-latest\n") || block.includes(fastLidgeRunsOn),
      `${id} must run on ubuntu-latest (or lidge only behind FAST_CI_LIDGE for same-repository PRs)`,
    );
  }
  NodeAssert.match(ciYml, /group: .*github\.event_name == 'workflow_dispatch' && github\.run_id/);

  const releaseYml = NodeFS.readFileSync(new URL("../.github/workflows/goat2-release.yml", import.meta.url), "utf8");
  const jqList = `[${REQUIRED_CI_JOBS.map((name) => JSON.stringify(name)).join(", ")}]`;
  NodeAssert.ok(releaseYml.includes(jqList), `goat2-release.yml prepare must require ${jqList}`);
});

// SignPath Foundation signs only when every job of the workflow run that submits the request ran on a GitHub-hosted
// runner ("For OSS projects: All jobs of the GitHub workflow leading up to the signing request were executed on
// GitHub-hosted agents", docs.signpath.io/trusted-build-systems/github). Release run 48600638482 had every Windows
// request refused, and goat2-release.yml keeps self-hosted jobs (macOS on mac-studio, Linux on lidge), so with signing
// on the Windows legs are built and signed in a run of goat2-windows-release.yml of their own.
// These helpers evaluate the workflows' own if/runs-on/env expressions (the small subset they use).
type ReleaseVars = { LIDGE_RUNNERS: string; GOAT2_SIGNPATH_ENABLED: string; GOAT2_WINDOWS_HOSTED_XBUILD?: string };
type MatrixLeg = Record<string, string | boolean>;
type ExpressionContext = {
  vars: ReleaseVars;
  matrix?: MatrixLeg;
  outputs?: Record<string, string>;
  results?: Record<string, string>;
};

const RELEASE_YML_URL = new URL("../.github/workflows/goat2-release.yml", import.meta.url);
const WINDOWS_YML_URL = new URL("../.github/workflows/goat2-windows-release.yml", import.meta.url);
const SIGNPATH_SUBMIT_ACTION = "signpath/github-action-submit-signing-request@a2c5b60d9c75f073142b653c354b632eedce097b";

function workflowJobs(yml: string): Map<string, string> {
  const jobs = yml.slice(yml.indexOf("\njobs:\n"));
  const blocks = new Map<string, string>();
  for (const block of jobs.split(/\n(?=  [a-z0-9_]+:\n)/).slice(1)) {
    const id = /^  ([a-z0-9_]+):\n/.exec(block)?.[1];
    if (id) blocks.set(id, block);
  }
  return blocks;
}

function releaseJobBlock(yml: string, id: string): string {
  const block = workflowJobs(yml).get(id);
  NodeAssert.ok(block, "workflow has no job " + id);
  return block;
}

function matrixInclude(block: string): MatrixLeg[] {
  const lines = block.slice(block.indexOf("\n        include:\n") + 1).split("\n").slice(1);
  const legs: MatrixLeg[] = [];
  for (const line of lines) {
    if (/^\s*#/.test(line) || line.trim() === "") continue;
    const entry = /^          (- |  )([a-z_]+): (.*)$/.exec(line);
    if (!entry) break;
    if (entry[1] === "- ") legs.push({});
    const raw = (entry[3] ?? "").trim();
    const value = raw === "true" ? true : raw === "false" ? false : raw.replace(/^"(.*)"$/, "$1");
    (legs[legs.length - 1] as MatrixLeg)[entry[2] as string] = value;
  }
  NodeAssert.ok(legs.length > 0, "no matrix include list");
  return legs;
}

function evalWorkflowExpression(
  source: string,
  context: ExpressionContext,
  // An if: is always an expression, with or without the ${{ }} wrapper.
  isCondition = false,
): unknown {
  const expression = /^\$\{\{ (.+) \}\}$/.exec(source.trim())?.[1] ?? (isCondition ? source.trim() : undefined);
  if (expression === undefined) {
    // A literal: a YAML flow list of labels, or a plain string.
    const list = /^\[(.*)\]$/.exec(source.trim())?.[1];
    return list === undefined ? source.trim() : list.split(",").map((item) => item.trim());
  }
  const js = expression
    .replace(/!cancelled\(\)/g, "true")
    .replace(/fromJSON\(/g, "JSON.parse(")
    .replace(/ == /g, " === ")
    .replace(/ != /g, " !== ")
    .replace(/\bneeds\.prepare\.outputs\.([a-z_]+)/g, (_, name: string) => JSON.stringify(context.outputs?.[name] ?? ""))
    .replace(/\bneeds\.([a-z_]+)\.result\b/g, (_, job: string) => JSON.stringify(context.results?.[job] ?? "success"))
    .replace(/\bvars\.([A-Z0-9_]+)/g, (_, name: string) => JSON.stringify((context.vars as Record<string, string>)[name] ?? ""))
    .replace(/\bmatrix\.([a-z_]+)/g, (_, name: string) => JSON.stringify(context.matrix?.[name] ?? ""));
  NodeAssert.doesNotMatch(js, /\b(?:env|github|secrets|steps|runner|inputs|needs)\./, "unsupported context in " + source);
  return new Function("return (" + js + ");")();
}

function jobField(block: string, indent: string, field: string): string {
  const value = new RegExp("\\n" + indent + field + ": (.+)\\n").exec(block)?.[1];
  NodeAssert.ok(value, "missing " + field);
  return value;
}

/** The steps of a job by name: each step's text from its "- name:" line, without the comments that follow it. */
function jobSteps(block: string): Map<string, string> {
  const steps = new Map<string, string>();
  const body = block.slice(block.indexOf("\n    steps:\n") + "\n    steps:\n".length);
  for (const chunk of body.split(/\n(?=      - name: )/)) {
    const name = /^      - name: (.+)$/m.exec(chunk)?.[1];
    if (!name || !chunk.startsWith("      - name: ")) continue;
    const lines = chunk.split("\n");
    while (lines.length > 0 && /^\s*(#.*)?$/.test(lines[lines.length - 1] ?? "")) lines.pop();
    NodeAssert.ok(!steps.has(name), "duplicate step name " + name);
    steps.set(name, lines.join("\n"));
  }
  return steps;
}

const GITHUB_HOSTED_LABELS = new Set(["ubuntu-24.04", "ubuntu-24.04-arm", "windows-2025", "windows-11-arm"]);
const LIDGE_LABELS = ["self-hosted", "linux", "x64", "lidge"];

function isGithubHosted(runsOn: unknown): boolean {
  return typeof runsOn === "string" && GITHUB_HOSTED_LABELS.has(runsOn);
}

const RELEASE_VAR_SETTINGS: ReleaseVars[] = ["on", "off", ""].flatMap((lidge) =>
  ["on", "off", ""].map((signpath) => ({ LIDGE_RUNNERS: lidge, GOAT2_SIGNPATH_ENABLED: signpath })),
);

/** Runs prepare's "Choose this run's build legs" step with jq, as the hosted runner does, and returns its outputs. */
function chooseReleaseLegs(releaseYml: string, signpathEnabled: string): Record<string, string> {
  const step = jobSteps(releaseJobBlock(releaseYml, "prepare")).get("Choose this run's build legs");
  NodeAssert.ok(step, "prepare has no step \"Choose this run's build legs\"");
  const env: Record<string, string> = {};
  for (const name of ["DESKTOP_OTHER_LEGS", "HOST_XBUILD_LEGS"]) {
    const folded = new RegExp("\\n          " + name + ": >-\\n((?:            .*\\n?)+)").exec(step + "\n")?.[1];
    NodeAssert.ok(folded, "missing folded JSON env " + name);
    env[name] = folded.split("\n").map((line) => line.trim()).filter(Boolean).join(" ");
    JSON.parse(env[name] as string);
  }
  NodeAssert.match(step, /\n          GOAT2_SIGNPATH_ENABLED: \$\{\{ vars\.GOAT2_SIGNPATH_ENABLED \}\}\n/);
  const run = /\n        run: \|\n((?:          .*\n?|\n)+)$/.exec(step + "\n")?.[1];
  NodeAssert.ok(run, "missing run block");
  const script = run.split("\n").map((line) => line.replace(/^          /, "")).join("\n");
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-release-legs-"));
  try {
    const outFile = NodePath.join(dir, "out");
    NodeFS.writeFileSync(outFile, "");
    const result = NodeChild.spawnSync("bash", ["-c", script], {
      env: { PATH: process.env["PATH"] ?? "", GITHUB_OUTPUT: outFile, GOAT2_SIGNPATH_ENABLED: signpathEnabled, ...env },
      encoding: "utf8",
    });
    NodeAssert.equal(result.status, 0, result.stderr);
    const outputs: Record<string, string> = {};
    for (const line of NodeFS.readFileSync(outFile, "utf8").split("\n").filter(Boolean)) {
      const eq = line.indexOf("=");
      outputs[line.slice(0, eq)] = line.slice(eq + 1);
    }
    return outputs;
  } finally {
    NodeFS.rmSync(dir, { recursive: true, force: true });
  }
}

const HAS_JQ = NodeChild.spawnSync("jq", ["--version"]).status === 0;

NodeTest.test("goat2-release.yml: the Windows legs leave this run exactly when SignPath is on", { skip: HAS_JQ ? false : "jq is not installed" }, () => {
  const releaseYml = NodeFS.readFileSync(RELEASE_YML_URL, "utf8");
  const prepare = releaseJobBlock(releaseYml, "prepare");
  const xbuild = releaseJobBlock(releaseYml, "host_xbuild");
  const desktop = releaseJobBlock(releaseYml, "desktop_other");
  const windows = releaseJobBlock(releaseYml, "windows_signpath");
  NodeAssert.equal(jobField(prepare, "    ", "runs-on"), "ubuntu-24.04");
  for (const output of ["windows_route", "desktop_other_legs", "host_xbuild_legs"]) {
    NodeAssert.match(prepare, new RegExp("\\n      " + output + ": \\$\\{\\{ steps\\.legs\\.outputs\\." + output + " \\}\\}\\n"));
  }
  NodeAssert.match(desktop, /\n        include: \$\{\{ fromJSON\(needs\.prepare\.outputs\.desktop_other_legs\) \}\}\n/);
  NodeAssert.match(xbuild, /\n        include: \$\{\{ fromJSON\(needs\.prepare\.outputs\.host_xbuild_legs\) \}\}\n/);
  NodeAssert.match(jobField(desktop, "    ", "needs"), /^\[prepare\]$/, "desktop_other may need only the hosted prepare job");
  // The leg waits for its cross-build by job name; the names must line up.
  NodeAssert.equal(jobField(xbuild, "    ", "name"), "Cross-build host ${{ matrix.key }}");
  NodeAssert.equal(jobField(desktop, "          ", "XBUILD_JOB"), "Cross-build host ${{ matrix.key }}");

  for (const vars of RELEASE_VAR_SETTINGS) {
    const label = JSON.stringify(vars);
    const outputs = chooseReleaseLegs(releaseYml, vars.GOAT2_SIGNPATH_ENABLED);
    const signing = vars.GOAT2_SIGNPATH_ENABLED === "on";
    NodeAssert.equal(outputs["windows_route"], signing ? "windows-run" : "release-run", label);
    const desktopLegs = JSON.parse(outputs["desktop_other_legs"] ?? "") as MatrixLeg[];
    const xbuildLegs = JSON.parse(outputs["host_xbuild_legs"] ?? "") as MatrixLeg[];
    const windowsKeys = desktopLegs.filter((leg) => leg.platform === "windows").map((leg) => leg.key);
    NodeAssert.deepEqual(windowsKeys, signing ? [] : ["win-x64", "win-arm64"], label);
    NodeAssert.deepEqual(desktopLegs.filter((leg) => leg.platform === "linux").map((leg) => leg.key), ["linux-x64", "linux-arm64"], label);
    NodeAssert.ok(!xbuildLegs.some((leg) => leg.platform === "windows") || !signing, "no Windows cross-build in this run while signing " + label);
    NodeAssert.ok(xbuildLegs.some((leg) => leg.key === "linux-arm64"), label);

    const context = { vars, outputs };
    NodeAssert.equal(evalWorkflowExpression(jobField(windows, "    ", "if"), context, true), signing, "windows_signpath runs exactly when signing " + label);
    const xbuildScheduled = evalWorkflowExpression(jobField(xbuild, "    ", "if"), context, true) === true;
    for (const leg of desktopLegs) {
      const key = String(leg.key);
      const prebuilt = evalWorkflowExpression(jobField(desktop, "      ", "HOST_PREBUILT"), { vars, matrix: leg });
      const xbuildLeg = xbuildLegs.find((candidate) => candidate.key === key);
      // Never wait for a cross-build that is not scheduled, and never cross-build a leg that then builds natively.
      NodeAssert.equal(prebuilt === "true", xbuildScheduled && xbuildLeg !== undefined, key + " " + label);
      const desktopRunsOn = evalWorkflowExpression(jobField(desktop, "    ", "runs-on"), { vars, matrix: leg });
      if (leg.platform === "windows") NodeAssert.ok(isGithubHosted(desktopRunsOn), key + " desktop leg must be GitHub-hosted " + label);
      if (prebuilt !== "true" || !xbuildLeg) continue;
      const xbuildRunsOn = evalWorkflowExpression(jobField(xbuild, "    ", "runs-on"), { vars, matrix: xbuildLeg });
      NodeAssert.deepEqual(xbuildRunsOn, LIDGE_LABELS, key + " cross-build runs on lidge in the release run " + label);
      const xbuildTimeout = Number(evalWorkflowExpression(jobField(xbuild, "    ", "timeout-minutes"), { vars, matrix: xbuildLeg }));
      const waitMinutes = Number(evalWorkflowExpression(jobField(desktop, "      ", "XBUILD_WAIT_MINUTES"), { vars, matrix: leg }));
      NodeAssert.ok(xbuildTimeout > 0 && waitMinutes >= xbuildTimeout, key + " waits " + waitMinutes + " min for a " + xbuildTimeout + "-min cross-build " + label);
    }
  }
});

NodeTest.test("goat2-release.yml cannot submit SignPath requests: its run has self-hosted jobs", () => {
  const releaseYml = NodeFS.readFileSync(RELEASE_YML_URL, "utf8");
  NodeAssert.doesNotMatch(releaseYml, /signpath\/github-action-submit-signing-request/iu);
  NodeAssert.doesNotMatch(releaseYml, /SIGNPATH_API_TOKEN/u);
  NodeAssert.doesNotMatch(releaseYml, /windows-signing\.ts/u);
  NodeAssert.doesNotMatch(releaseYml, /--windows-stage-dir/u);
  // And it does have them: the reason for the separate run.
  NodeAssert.match(releaseJobBlock(releaseYml, "desktop_mac"), /\n    runs-on: \[self-hosted, macOS, ARM64, goat, mac-studio\]\n/);
});

NodeTest.test("goat2-windows-release.yml: dispatch-only, and every job runs on a GitHub-hosted runner", () => {
  const windowsYml = NodeFS.readFileSync(WINDOWS_YML_URL, "utf8");
  NodeAssert.doesNotMatch(windowsYml, /self-hosted|lidge|mac-studio/iu, "no self-hosted runner, label or step anywhere in the file");
  const on = windowsYml.slice(windowsYml.indexOf("\non:\n") + 1, windowsYml.indexOf("\npermissions:\n"));
  NodeAssert.match(on, /^on:\n  workflow_dispatch:\n    inputs:\n/);
  NodeAssert.deepEqual([...on.matchAll(/^  ([a-z_]+):$/gmu)].map((m) => m[1]), ["workflow_dispatch"], "workflow_dispatch is the only trigger (no push, pull_request or workflow_call)");
  const inputs = [...on.matchAll(/\n      ([a-z_]+):\n/g)].map((m) => m[1]);
  NodeAssert.deepEqual(inputs, ["sha", "tag", "version", "channel", "dry_run", "parent_run_id", "request_id"]);
  NodeAssert.match(windowsYml, /\npermissions:\n  contents: read\n\njobs:\n/);
  NodeAssert.match(windowsYml, /\nrun-name: GOAT 2 Windows \$\{\{ inputs\.tag \}\} \[\$\{\{ inputs\.request_id \}\}\]\n/);
  NodeAssert.doesNotMatch(windowsYml, /: write\b/u, "no job of the signing run gets a write permission");

  const jobs = workflowJobs(windowsYml);
  NodeAssert.deepEqual([...jobs.keys()], ["prepare", "host_xbuild", "desktop_windows"]);
  NodeAssert.match(jobField(jobs.get("prepare") ?? "", "    ", "if"), /^github\.repository == 'goat-si\/goat'$/);
  for (const [id, block] of jobs) {
    const runsOn = jobField(block, "    ", "runs-on");
    const legs = block.includes("\n        include:\n") ? matrixInclude(block) : [{}];
    for (const leg of legs) {
      for (const hosted of ["on", "off", ""]) {
        const vars = { LIDGE_RUNNERS: "on", GOAT2_SIGNPATH_ENABLED: "on", GOAT2_WINDOWS_HOSTED_XBUILD: hosted };
        NodeAssert.ok(isGithubHosted(evalWorkflowExpression(runsOn, { vars, matrix: leg })), id + " " + JSON.stringify(leg) + " must run on a GitHub-hosted runner");
      }
    }
    // Every job's run-time steps come from this repository at the dispatched commit or from pinned actions.
    for (const uses of block.matchAll(/\n\s+uses: (\S+)/g)) NodeAssert.match(uses[1] ?? "", /^(?:\.\/|[\w.-]+\/[\w.-]+@[0-9a-f]{40}$)/, id + " " + uses[1]);
  }
  const xbuild = jobs.get("host_xbuild") ?? "";
  const desktop = jobs.get("desktop_windows") ?? "";
  NodeAssert.equal(jobField(xbuild, "    ", "runs-on"), "ubuntu-24.04");
  NodeAssert.deepEqual(matrixInclude(xbuild).map((leg) => leg.key), ["win-x64", "win-arm64"]);
  NodeAssert.deepEqual(matrixInclude(desktop).map((leg) => [leg.key, leg.runner]), [["win-x64", "windows-2025"], ["win-arm64", "windows-11-arm"]]);
  NodeAssert.match(jobField(desktop, "    ", "needs"), /^\[prepare\]$/);
  NodeAssert.equal(jobField(xbuild, "    ", "name"), "Cross-build host ${{ matrix.key }}");
  NodeAssert.equal(jobField(desktop, "          ", "XBUILD_JOB"), "Cross-build host ${{ matrix.key }}");
  for (const hosted of ["on", "off", ""]) {
    const vars = { LIDGE_RUNNERS: "", GOAT2_SIGNPATH_ENABLED: "on", GOAT2_WINDOWS_HOSTED_XBUILD: hosted };
    const scheduled = evalWorkflowExpression(jobField(xbuild, "    ", "if"), { vars }, true) === true;
    NodeAssert.equal(scheduled, hosted !== "off");
    for (const leg of matrixInclude(desktop)) {
      NodeAssert.equal(evalWorkflowExpression(jobField(desktop, "      ", "HOST_PREBUILT"), { vars, matrix: leg }) === "true", scheduled, hosted);
    }
    const xbuildTimeout = Number(jobField(xbuild, "    ", "timeout-minutes"));
    NodeAssert.ok(Number(jobField(desktop, "      ", "XBUILD_WAIT_MINUTES")) >= xbuildTimeout);
  }

  // The three SignPath requests, each pinned, and the evidence after them: count, handoff, uploads, then the gate.
  const steps = [...jobSteps(desktop).entries()];
  const names = steps.map(([name]) => name);
  const submits = steps.filter(([, text]) => text.includes("uses: " + SIGNPATH_SUBMIT_ACTION));
  NodeAssert.deepEqual(submits.map(([, text]) => /artifact-configuration-slug: (\S+)/.exec(text)?.[1]), ["windows-binaries", "windows-desktop-exe", "windows-installer"]);
  for (const [, text] of submits) NodeAssert.match(text, /\n          api-token: \$\{\{ secrets\.SIGNPATH_API_TOKEN \}\}\n/);
  NodeAssert.equal((windowsYml.match(/SIGNPATH_API_TOKEN/g) ?? []).length, 4, "the token reaches the three submit steps and the plan's presence check only");
  const tail = names.slice(names.indexOf("Verify platform desktop and server release"));
  NodeAssert.deepEqual(tail, [
    "Verify platform desktop and server release",
    "Count the SignPath signatures",
    "Write the Windows handoff manifest",
    "Upload platform release assets",
    "Upload platform verification reports",
    "Upload the Windows handoff manifest",
    "Fail when SignPath did not sign every part",
  ]);
  const gate = jobSteps(desktop).get("Fail when SignPath did not sign every part") ?? "";
  NodeAssert.match(gate, /\n        if: steps\.signpath_result\.outputs\.blocking == 'true'\n/);
  NodeAssert.doesNotMatch(gate, /continue-on-error/);
  const result = jobSteps(desktop).get("Count the SignPath signatures") ?? "";
  NodeAssert.match(result, /\n        id: signpath_result\n/);
  NodeAssert.match(result, /node scripts\/release\/windows-signing\.ts result/);
  NodeAssert.match(result, /\n          GOAT2_SIGNPATH_REQUIRED: \$\{\{ vars\.GOAT2_SIGNPATH_REQUIRED \}\}\n/);
});

// The Windows legs exist twice (release run with signing off, Windows run with it on). Shared steps must not drift:
// a step whose name both jobs use carries the same text, except the few that differ for a stated reason.
const SHARED_STEP_EXCEPTIONS = new Map<string, string>([
  ["Package platform desktop and server release", "the Windows run keeps the NSIS stage for signing (--windows-stage-dir)"],
  ["Verify platform desktop and server release", "the Windows run checks Authenticode on the parts SignPath signed"],
]);

NodeTest.test("goat2-windows-release.yml: shared steps stay identical to goat2-release.yml's", () => {
  const releaseJobs = workflowJobs(NodeFS.readFileSync(RELEASE_YML_URL, "utf8"));
  const windowsJobs = workflowJobs(NodeFS.readFileSync(WINDOWS_YML_URL, "utf8"));
  const pairs: Array<[string, string, string[]]> = [
    ["desktop_other", "desktop_windows", [
      "Checkout tagged commit", "Install workspace dependencies", "Build Rust host binaries", "Build Pen 2 node (goat2-pen)",
      "Build web, desktop, and stage helpers", "Fetch server runtime", "Fetch pinned cua-driver",
      "Wait for the cross-built host binaries", "Download the cross-built host binaries", "Unpack the cross-built host binaries",
      "Probe the staged speech engine", "Upload platform release assets", "Upload platform verification reports",
    ]],
    ["host_xbuild", "host_xbuild", [
      "Checkout tagged commit", "Install pinned cargo-xwin and the LLVM tools path", "Windows target flags (static CRT, clang-cl prefix maps)",
      "Compile aarch64 Windows C with the clang driver", "Build Rust host binaries", "Check and bundle the host binaries", "Upload the host binaries",
    ]],
  ];
  for (const [releaseId, windowsId, required] of pairs) {
    const releaseSteps = jobSteps(releaseJobs.get(releaseId) ?? "");
    const windowsSteps = jobSteps(windowsJobs.get(windowsId) ?? "");
    for (const name of required) {
      NodeAssert.ok(releaseSteps.has(name) && windowsSteps.has(name), releaseId + "/" + windowsId + " both need step " + name);
    }
    for (const [name, text] of windowsSteps) {
      const counterpart = releaseSteps.get(name);
      if (counterpart === undefined || (releaseId === "desktop_other" && SHARED_STEP_EXCEPTIONS.has(name))) continue;
      NodeAssert.equal(text, counterpart, windowsId + " step \"" + name + "\" drifted from " + releaseId);
    }
  }
  for (const name of SHARED_STEP_EXCEPTIONS.keys()) {
    NodeAssert.ok(jobSteps(releaseJobs.get("desktop_other") ?? "").has(name) && jobSteps(windowsJobs.get("desktop_windows") ?? "").has(name), name);
  }
});

NodeTest.test("goat2-release.yml: windows_signpath dispatches, checks and hands the Windows run to assemble", () => {
  const releaseYml = NodeFS.readFileSync(RELEASE_YML_URL, "utf8");
  const windows = releaseJobBlock(releaseYml, "windows_signpath");
  const assemble = releaseJobBlock(releaseYml, "assemble");
  NodeAssert.equal(jobField(windows, "    ", "runs-on"), "ubuntu-24.04");
  NodeAssert.match(jobField(windows, "    ", "needs"), /^\[prepare\]$/);
  NodeAssert.match(windows, /\n    permissions:\n      contents: read\n(?:      #.*\n)*      actions: write\n    outputs:\n/);
  NodeAssert.match(windows, /\n      signpath_signed_count: \$\{\{ steps\.count\.outputs\.signpath_signed_count \}\}\n/);
  NodeAssert.ok(Number(jobField(windows, "    ", "timeout-minutes")) <= 360, "within a hosted job's 6-hour limit");
  const steps = jobSteps(windows);
  const dispatch = steps.get("Dispatch the GitHub-hosted Windows run") ?? "";
  NodeAssert.match(dispatch, /return_run_details: true/);
  NodeAssert.match(dispatch, /actions\/workflows\/goat2-windows-release\.yml\/dispatches/);
  NodeAssert.match(steps.get("Choose the Windows run's ref") ?? "", /node scripts\/release\/windows-handoff\.ts dispatch-ref/);
  NodeAssert.match(steps.get("Check the Windows run") ?? "", /node scripts\/release\/windows-handoff\.ts check-child/);
  NodeAssert.match(steps.get("Verify the Windows handoff manifests") ?? "", /node scripts\/release\/windows-handoff\.ts verify/);
  NodeAssert.match(steps.get("Count the SignPath signatures") ?? "", /node scripts\/release\/windows-handoff\.ts count/);
  NodeAssert.match(steps.get("Fail when SignPath did not sign all six parts") ?? "", /\n        if: steps\.count\.outputs\.blocking == 'true'\n/);
  NodeAssert.match(steps.get("Cancel the Windows run") ?? "", /\n        if: \$\{\{ !success\(\) && steps\.dispatch\.outputs\.run_id != '' \}\}\n/);
  for (const key of ["win-x64", "win-arm64"]) {
    for (const kind of ["assets", "reports", "handoff"]) {
      const download = [...steps.values()].find((text) => text.includes("\n          name: " + key + "-" + kind + "\n") && text.includes("download-artifact"));
      NodeAssert.ok(download, "downloads " + key + "-" + kind);
      NodeAssert.match(download, /\n          run-id: \$\{\{ steps\.dispatch\.outputs\.run_id \}\}(?:\n|$)/);
      NodeAssert.match(download, /\n          github-token: \$\{\{ github\.token \}\}(?:\n|$)/);
    }
    for (const kind of ["assets", "reports"]) {
      NodeAssert.ok([...steps.values()].some((text) => text.includes("upload-artifact") && text.includes("\n          name: " + key + "-" + kind + "\n")), "hands " + key + "-" + kind + " to assemble");
    }
  }
  // The gate runs before the hand-over: a refused dry run never offers Windows files to assemble.
  const names = [...steps.keys()];
  NodeAssert.ok(names.indexOf("Fail when SignPath did not sign all six parts") < names.findIndex((name) => name.startsWith("Hand ")), names.join(" | "));

  NodeAssert.match(jobField(assemble, "    ", "needs"), /\bwindows_signpath\b/);
  const condition = jobField(assemble, "    ", "if");
  // A plain YAML scalar cannot start with "!" (a tag), so the condition is wrapped in ${{ }}.
  NodeAssert.match(condition, /^\$\{\{ !cancelled\(\) && /);
  const vars = { LIDGE_RUNNERS: "on", GOAT2_SIGNPATH_ENABLED: "on" };
  const cases: Array<[string, string, Record<string, string>, boolean]> = [
    ["windows-run", "success", {}, true],
    ["windows-run", "skipped", {}, false],
    ["windows-run", "failure", {}, false],
    ["windows-run", "cancelled", {}, false],
    ["release-run", "skipped", {}, true],
    ["release-run", "success", {}, true],
    ["release-run", "skipped", { desktop_other: "failure" }, false],
    ["windows-run", "success", { desktop_mac: "failure" }, false],
    ["windows-run", "success", { verify_linux_old_distro: "skipped" }, false],
  ];
  for (const [route, result, others, expected] of cases) {
    const value = evalWorkflowExpression(condition, { vars, outputs: { windows_route: route }, results: { windows_signpath: result, ...others } }, true);
    NodeAssert.equal(value, expected, route + " windows_signpath=" + result + " " + JSON.stringify(others));
  }
});

NodeTest.test("the Windows run signs only what a waiting goat2-release.yml run asked for (request record, live parent job)", () => {
  const releaseYml = NodeFS.readFileSync(RELEASE_YML_URL, "utf8");
  const windowsYml = NodeFS.readFileSync(WINDOWS_YML_URL, "utf8");
  const signpathJob = releaseJobBlock(releaseYml, "windows_signpath");
  // The child looks for the parent's job by this name (scripts/release/windows-handoff.ts WINDOWS_SIGNPATH_JOB_NAME).
  const handoffSource = NodeFS.readFileSync(new URL("./release/windows-handoff.ts", import.meta.url), "utf8");
  const jobName = /export const WINDOWS_SIGNPATH_JOB_NAME = "([^"]+)";/.exec(handoffSource)?.[1];
  NodeAssert.equal(jobField(signpathJob, "    ", "name"), jobName);

  const parentSteps = [...jobSteps(signpathJob).keys()];
  const record = parentSteps.indexOf("Record the Windows signing request");
  const upload = parentSteps.indexOf("Upload the Windows signing request");
  const dispatch = parentSteps.indexOf("Dispatch the GitHub-hosted Windows run");
  NodeAssert.ok(record >= 0 && record < upload && upload < dispatch, parentSteps.join(" | "));
  const uploadStep = jobSteps(signpathJob).get("Upload the Windows signing request") ?? "";
  NodeAssert.match(uploadStep, /\n          name: windows-signing-request-\$\{\{ github\.run_id \}\}-\$\{\{ github\.run_attempt \}\}\n/);
  NodeAssert.match(signpathJob, /\n      REQUEST_ID: \$\{\{ github\.run_id \}\}-\$\{\{ github\.run_attempt \}\}\n/);

  const prepare = workflowJobs(windowsYml).get("prepare") ?? "";
  const prepareSteps = jobSteps(prepare);
  const download = prepareSteps.get("Download the release run's signing request") ?? "";
  NodeAssert.match(download, /\n          name: windows-signing-request-\$\{\{ steps\.request\.outputs\.request_id \}\}\n/);
  NodeAssert.match(download, /\n          run-id: \$\{\{ steps\.request\.outputs\.parent_run_id \}\}\n/);
  const check = prepareSteps.get("Check the requesting release run") ?? "";
  NodeAssert.match(check, /check-parent --run-json "\$RUNNER_TEMP\/parent-run\.json" \\\n\s+--jobs-json "\$RUNNER_TEMP\/parent-jobs\.json" --request-json "\$RUNNER_TEMP\/request\/windows-signing-request\.json"/);
  const prepareNames = [...prepareSteps.keys()];
  NodeAssert.ok(prepareNames.indexOf("Check the request") < prepareNames.indexOf("Download the release run's signing request"));

  // Each leg asks SignPath only while the parent still waits.
  const legNames = [...jobSteps(workflowJobs(windowsYml).get("desktop_windows") ?? "").keys()];
  const recheck = legNames.indexOf("Check the release run still waits for this build");
  NodeAssert.ok(recheck >= 0 && recheck < legNames.indexOf("Plan Windows signing"), legNames.join(" | "));
  // And again before each later request: between two SignPath submissions there is a fresh re-check.
  const legSteps = [...jobSteps(workflowJobs(windowsYml).get("desktop_windows") ?? "").entries()];
  let lastCheck = -1;
  let lastSubmit = -1;
  legSteps.forEach(([name, text], index) => {
    if (name.startsWith("Check the release run still waits")) lastCheck = index;
    if (text.includes("uses: " + SIGNPATH_SUBMIT_ACTION)) {
      NodeAssert.ok(lastCheck > lastSubmit, name + " needs a re-check of the release run after the previous request");
      lastSubmit = index;
    }
  });

  // A failed Windows run is counted before this job fails; a leg may be missing only then.
  const steps = jobSteps(signpathJob);
  NodeAssert.match(steps.get("Check the Windows run") ?? "", /\n        id: check\n/);
  for (const [name, text] of steps) {
    if (name.startsWith("Download Windows ")) NodeAssert.match(text, /\n        continue-on-error: \$\{\{ steps\.check\.outputs\.conclusion != 'success' \}\}\n/, name);
    else NodeAssert.doesNotMatch(text, /continue-on-error/, name);
  }
  NodeAssert.match(steps.get("Count the SignPath signatures") ?? "", /elif \[ "\$CHILD_CONCLUSION" != "success" \]; then\n\s+legs\+=\(--missing "\$key"\)/);
  NodeAssert.match(steps.get("Fail when the Windows run failed") ?? "", /\n        if: steps\.check\.outputs\.conclusion != 'success'\n/);
  const names = [...steps.keys()];
  NodeAssert.ok(names.indexOf("Count the SignPath signatures") < names.indexOf("Fail when the Windows run failed"));
  NodeAssert.ok(names.indexOf("Fail when the Windows run failed") < names.findIndex((name) => name.startsWith("Hand ")));
});

const ACTIONLINT = NodeChild.spawnSync("actionlint", ["-version"]).status === 0;

NodeTest.test("actionlint reports nothing on the release workflows", { skip: ACTIONLINT ? false : "actionlint is not installed" }, () => {
  const result = NodeChild.spawnSync("actionlint", [NodeURL.fileURLToPath(RELEASE_YML_URL), NodeURL.fileURLToPath(WINDOWS_YML_URL)], {
    cwd: NodeURL.fileURLToPath(new URL("..", import.meta.url)),
    encoding: "utf8",
  });
  NodeAssert.equal(result.status, 0, result.stdout + result.stderr);
  NodeAssert.equal(result.stdout.trim(), "");
});
