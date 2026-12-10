import * as NodeAssert from "node:assert/strict";
import * as NodeFS from "node:fs";
import * as NodeTest from "node:test";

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

NodeTest.test("Windows signing workflow is dispatch-only and contains no self-hosted references", () => {
  const workflow = NodeFS.readFileSync(".github/workflows/goat2-windows-release.yml", "utf8");
  NodeAssert.doesNotMatch(workflow, /self-hosted|lidge|mac-studio/iu);
  NodeAssert.match(workflow, /^on:\s*\n\s+workflow_dispatch:/mu);
  NodeAssert.doesNotMatch(workflow, /^\s+(?:workflow_call|push|pull_request):/mu);
  NodeAssert.match(workflow, /^permissions:\s*\n\s+contents:\s*read\s*$/mu);
});

NodeTest.test("the mixed release workflow cannot submit SignPath requests", () => {
  const workflow = NodeFS.readFileSync(".github/workflows/goat2-release.yml", "utf8");
  NodeAssert.equal(/signpath\/github-action-submit-signing-request/iu.test(workflow), false, "SignPath submission remains in the mixed workflow");
  NodeAssert.equal(/SIGNPATH_API_TOKEN/u.test(workflow), false, "SignPath token remains in the mixed workflow");
});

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

// SignPath Foundation's "require GitHub-hosted runners" policy rejected every Windows signing request of release run
// 48600638482: the Windows legs packaged Rust host binaries that host_xbuild had cross-built on self-hosted lidge.
// These helpers evaluate the workflow's own if/runs-on/env expressions (the small subset it uses) for each setting.
type ReleaseVars = { LIDGE_RUNNERS: string; GOAT2_SIGNPATH_ENABLED: string };
type MatrixLeg = Record<string, string | boolean>;

function releaseJobBlock(releaseYml: string, id: string): string {
  const jobs = releaseYml.slice(releaseYml.indexOf("\njobs:\n"));
  const block = jobs.split(/\n(?=  [a-z0-9_]+:\n)/).find((candidate) => candidate.startsWith("  " + id + ":\n"));
  NodeAssert.ok(block, "goat2-release.yml has no job " + id);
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
  context: { vars: ReleaseVars; matrix?: MatrixLeg },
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
    .replace(/fromJSON\(/g, "JSON.parse(")
    .replace(/ == /g, " === ")
    .replace(/ != /g, " !== ")
    .replace(/\bneeds\.prepare\.result\b/g, "'success'")
    .replace(/\bvars\.([A-Z0-9_]+)/g, (_, name: string) => JSON.stringify((context.vars as Record<string, string>)[name] ?? ""))
    .replace(/\bmatrix\.([a-z_]+)/g, (_, name: string) => JSON.stringify(context.matrix?.[name] ?? ""));
  NodeAssert.doesNotMatch(js, /\b(?:env|github|secrets|steps|runner|inputs)\./, "unsupported context in " + source);
  return new Function("return (" + js + ");")();
}

function jobField(block: string, indent: string, field: string): string {
  const value = new RegExp("\\n" + indent + field + ": (.+)\\n").exec(block)?.[1];
  NodeAssert.ok(value, "missing " + field);
  return value;
}

const GITHUB_HOSTED_LABELS = new Set(["ubuntu-24.04", "ubuntu-24.04-arm", "windows-2025", "windows-11-arm"]);

function isGithubHosted(runsOn: unknown): boolean {
  return typeof runsOn === "string" && GITHUB_HOSTED_LABELS.has(runsOn);
}

const RELEASE_VAR_SETTINGS: ReleaseVars[] = ["on", "off", ""].flatMap((lidge) =>
  ["on", "off", ""].map((signpath) => ({ LIDGE_RUNNERS: lidge, GOAT2_SIGNPATH_ENABLED: signpath })),
);

NodeTest.test("goat2-release.yml: with SignPath on, every job behind a Windows artifact runs on a GitHub-hosted runner", () => {
  const releaseYml = NodeFS.readFileSync(new URL("../.github/workflows/goat2-release.yml", import.meta.url), "utf8");
  const prepare = releaseJobBlock(releaseYml, "prepare");
  const xbuild = releaseJobBlock(releaseYml, "host_xbuild");
  const desktop = releaseJobBlock(releaseYml, "desktop_other");
  const xbuildLegs = matrixInclude(xbuild);
  const desktopLegs = matrixInclude(desktop);
  NodeAssert.equal(jobField(prepare, "    ", "runs-on"), "ubuntu-24.04");
  NodeAssert.match(jobField(desktop, "    ", "needs"), /^\[prepare\]$/, "desktop_other may need only the hosted prepare job");
  // The leg waits for its cross-build by job name; the names must line up.
  NodeAssert.equal(jobField(xbuild, "    ", "name"), "Cross-build host \${{ matrix.key }}");
  NodeAssert.equal(jobField(desktop, "          ", "XBUILD_JOB"), "Cross-build host \${{ matrix.key }}");

  for (const vars of RELEASE_VAR_SETTINGS) {
    const label = JSON.stringify(vars);
    const xbuildScheduled = evalWorkflowExpression(jobField(xbuild, "    ", "if"), { vars }, true) === true;
    for (const leg of desktopLegs) {
      const key = String(leg.key);
      const prebuilt = evalWorkflowExpression(jobField(desktop, "      ", "HOST_PREBUILT"), { vars, matrix: leg });
      const xbuildLeg = xbuildLegs.find((candidate) => candidate.key === key);
      // Never wait for a cross-build that is not scheduled, and never cross-build a leg that then builds natively.
      NodeAssert.equal(prebuilt === "true", xbuildScheduled && xbuildLeg !== undefined, key + " " + label);
      const desktopRunsOn = evalWorkflowExpression(jobField(desktop, "    ", "runs-on"), { vars, matrix: leg });
      if (leg.platform === "windows") {
        NodeAssert.ok(isGithubHosted(desktopRunsOn), key + " desktop leg must be GitHub-hosted " + label);
      }
      if (prebuilt !== "true" || !xbuildLeg) continue;
      const xbuildRunsOn = evalWorkflowExpression(jobField(xbuild, "    ", "runs-on"), { vars, matrix: xbuildLeg });
      // The leg waits at least as long as its cross-build may run.
      const xbuildTimeout = Number(evalWorkflowExpression(jobField(xbuild, "    ", "timeout-minutes"), { vars, matrix: xbuildLeg }));
      const waitMinutes = Number(evalWorkflowExpression(jobField(desktop, "          ", "XBUILD_WAIT_MINUTES"), { vars, matrix: leg }));
      NodeAssert.ok(xbuildTimeout > 0 && waitMinutes >= xbuildTimeout, key + " waits " + waitMinutes + " min for a " + xbuildTimeout + "-min cross-build " + label);
      if (leg.platform === "windows" && vars.GOAT2_SIGNPATH_ENABLED === "on") {
        NodeAssert.equal(xbuildRunsOn, "ubuntu-24.04", key + " cross-build must be GitHub-hosted when signing " + label);
      } else {
        NodeAssert.deepEqual(xbuildRunsOn, ["self-hosted", "linux", "x64", "lidge"], key + " cross-build stays on lidge " + label);
      }
    }
  }
  // linux-arm64 keeps its lidge cross-build whenever lidge is on, signing or not.
  for (const signpath of ["on", "off"]) {
    const vars = { LIDGE_RUNNERS: "on", GOAT2_SIGNPATH_ENABLED: signpath };
    const leg = xbuildLegs.find((candidate) => candidate.key === "linux-arm64");
    NodeAssert.ok(leg);
    NodeAssert.deepEqual(evalWorkflowExpression(jobField(xbuild, "    ", "runs-on"), { vars, matrix: leg }), [
      "self-hosted",
      "linux",
      "x64",
      "lidge",
    ]);
  }
  // Lidge-only workspace and job-count setup must not run on a hosted cross-build.
  const slotStep = xbuild.slice(xbuild.indexOf("- name: Prepare the lidge slot"));
  NodeAssert.match(slotStep, /^- name: Prepare the lidge slot\n        if: \$\{\{ runner\.environment == 'self-hosted' \}\}\n/);
  NodeAssert.doesNotMatch(xbuild.slice(0, xbuild.indexOf("    steps:\n")), /CARGO_BUILD_JOBS/);
});
