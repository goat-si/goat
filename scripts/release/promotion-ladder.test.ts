import * as NodeAssert from "node:assert/strict";
import { sign } from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodeTest from "node:test";
import {
  assertManifestChannelConsistency,
  assertManifestNotExpired,
  createCanonicalManifestPayload,
  verifyDetachedSignatureBytes,
} from "../../apps/desktop/src/updates/updateIntegrity.ts";
import { assertManifestSerialMonotonic } from "../../apps/desktop/src/updates/feedSerial.ts";
import { buildMockReleaseBundle, generateReleaseKeypairs } from "./promotion-test-fixtures.ts";
import {
  computeMonotonicFeedSerial,
  createLivePromotionPorts,
  executePromotion,
  isStableHoldActive,
  parseElectronBuilderYamlFeed,
  parsePromotionCliArgs,
  planPromotion,
  REQUIRED_CI_JOBS,
  SOAK_MIN_HOURS,
  verifyElectronBuilderYamlFeed,
  verifyNoRebuildArtifacts,
  verifySoakAge,
  type PromotionGatePorts,
  type PromotionInput,
} from "./promotion-ladder.ts";

const KEYS = generateReleaseKeypairs();
const COMMIT_SHA = "11223344556677889900aabbccddeeff00112233";
const PUBLISHED_AT = "2026-12-12T10:00:00.000Z";
const NOW_AFTER_25H = "2026-12-13T11:00:00.000Z";
const NOW_AFTER_12H = "2026-12-12T22:00:00.000Z";

function makeCanaryToStableFixture(overrides: {
  readonly nowIso?: string;
  readonly stableHold?: string | null;
  readonly openBlockers?: number;
  readonly liveStableSerial?: number;
  readonly sourceSerial?: number;
  readonly includeMldsa65?: boolean;
  readonly includeLinuxAppImageAndDeb?: boolean;
  readonly includeLatestYml?: boolean;
  readonly publishedAt?: string | null;
  readonly ciJobs?: readonly string[];
  readonly tamperAsset?: string;
} = {}) {
  const sourceSerial = overrides.sourceSerial ?? 1_797_100_000;
  const bundle = buildMockReleaseBundle({
    tag: "goat2-v1.0.0",
    version: "1.0.0",
    channel: "stable",
    sha: COMMIT_SHA,
    builtAt: PUBLISHED_AT,
    serial: sourceSerial,
    keys: KEYS,
    includeMldsa65: overrides.includeMldsa65 ?? true,
    includeLinuxAppImageAndDeb: overrides.includeLinuxAppImageAndDeb ?? true,
    includeLatestYml: overrides.includeLatestYml ?? true,
  });

  if (overrides.tamperAsset) {
    bundle.files.set(overrides.tamperAsset, Buffer.from("corrupted-tampered-bytes", "utf8"));
  }

  const syncedFiles: Array<{ repoPath: string; bytes: Uint8Array; tag: string }> = [];
  const releasePatches: Array<{ tag: string; prerelease: boolean; makeLatest: "true" | "false" }> = [];
  const liveSerial = overrides.liveStableSerial ?? 1_797_050_000;

  const ports: PromotionGatePorts = {
    getReleaseByTag: async (tag) => {
      if (tag !== bundle.tag) return null;
      return {
        id: 501,
        tagName: bundle.tag,
        name: bundle.releaseName,
        draft: false,
        prerelease: true,
        publishedAt: overrides.publishedAt === undefined ? PUBLISHED_AT : overrides.publishedAt,
        assets: [...bundle.files.entries()].map(([name, bytes], idx) => ({
          id: idx + 1,
          name,
          size: bytes.byteLength,
        })),
      };
    },
    downloadReleaseAsset: async (_releaseId, assetName) => {
      const bytes = bundle.files.get(assetName);
      if (!bytes) throw new Error(`Missing mock asset ${assetName}`);
      return bytes;
    },
    listPublishedReleases: async () => [
      {
        id: 400,
        tagName: "goat2-v0.9.0",
        name: "GOAT 2 0.9.0 (aaaaaaaaaaaa)",
        draft: false,
        prerelease: false,
        publishedAt: "2026-12-01T00:00:00.000Z",
        assets: [],
      },
      {
        id: 501,
        tagName: bundle.tag,
        name: bundle.releaseName,
        draft: false,
        prerelease: true,
        publishedAt: overrides.publishedAt === undefined ? PUBLISHED_AT : overrides.publishedAt,
        assets: [],
      },
    ],
    compareWithGoat2: async () => ({ status: "identical", aheadBy: 0, behindBy: 0 }),
    listCiRunsForSha: async () => [
      { id: 777, headSha: COMMIT_SHA, status: "completed", conclusion: "success" },
    ],
    listJobsForRun: async () =>
      (overrides.ciJobs ?? REQUIRED_CI_JOBS).map((name) => ({
        name,
        status: "completed",
        conclusion: "success",
      })),
    getRepoVariable: async (name) => {
      if (name === "GOAT2_STABLE_HOLD") return overrides.stableHold ?? null;
      return null;
    },
    countOpenReleaseBlockers: async () => overrides.openBlockers ?? 0,
    getLiveFeedJson: async (repoPath) => {
      if (repoPath === "feeds/latest.json") {
        return JSON.stringify({
          version: "0.9.0",
          channel: "latest",
          serial: liveSerial,
        });
      }
      if (repoPath === "feeds/canary.json") {
        return JSON.stringify({
          version: "1.0.0",
          channel: "latest",
          serial: sourceSerial,
        });
      }
      return null;
    },
    patchRelease: async (patch) => {
      releasePatches.push(patch);
    },
    syncRepoFile: async (repoPath, bytes, tag) => {
      syncedFiles.push({ repoPath, bytes, tag });
    },
    nowUtc: () => new Date(overrides.nowIso ?? NOW_AFTER_25H),
  };

  const input: PromotionInput = {
    fromStage: "canary",
    toStage: "stable",
    sourceTag: bundle.tag,
    repo: "goat-si/goat",
    releasesRepo: "goat-si/goat2-releases",
    trustedPublicKeyPem: KEYS.ed25519PublicPem,
    trustedMldsa65PublicKeyPem: KEYS.mldsa65PublicPem,
    signingPrivateKeyPem: KEYS.ed25519PrivatePem,
    execute: false,
  };

  return { bundle, ports, input, syncedFiles, releasePatches };
}

NodeTest.test("isStableHoldActive fails closed on true and unrecognized non-empty values", () => {
  NodeAssert.equal(isStableHoldActive(null), false);
  NodeAssert.equal(isStableHoldActive(undefined), false);
  NodeAssert.equal(isStableHoldActive(""), false);
  NodeAssert.equal(isStableHoldActive("false"), false);
  NodeAssert.equal(isStableHoldActive("FALSE"), false);
  NodeAssert.equal(isStableHoldActive("0"), false);
  NodeAssert.equal(isStableHoldActive("off"), false);

  NodeAssert.equal(isStableHoldActive("true"), true);
  NodeAssert.equal(isStableHoldActive("TRUE"), true);
  NodeAssert.equal(isStableHoldActive(" True "), true);
  NodeAssert.equal(isStableHoldActive("1"), true);
  NodeAssert.equal(isStableHoldActive("yes"), true);
  NodeAssert.equal(isStableHoldActive("hold-incident-123"), true);
});

NodeTest.test("GOAT2_STABLE_HOLD=true blocks Stable promotion fail-closed even with hotfix override", async () => {
  for (const holdValue of ["true", "TRUE", "1", "yes"]) {
    const fixture = makeCanaryToStableFixture({ stableHold: holdValue });
    await NodeAssert.rejects(
      () =>
        planPromotion(
          { ...fixture.input, hotfixOverride: "INC-20261213-01 critical security fix" },
          fixture.ports,
        ),
      /GOAT2_STABLE_HOLD/,
    );
  }
});

NodeTest.test("open release-blocker issues block Stable promotion fail-closed even with hotfix override", async () => {
  const fixture = makeCanaryToStableFixture({ openBlockers: 2 });
  await NodeAssert.rejects(
    () =>
      planPromotion(
        { ...fixture.input, hotfixOverride: "INC-20261213-01 critical security fix" },
        fixture.ports,
      ),
    /release-blocker/i,
  );
});

NodeTest.test("24-hour soak age blocks <24h releases and allows explicit audited hotfix override", async () => {
  NodeAssert.equal(SOAK_MIN_HOURS, 24);
  const tooYoung = makeCanaryToStableFixture({ nowIso: NOW_AFTER_12H });
  await NodeAssert.rejects(() => planPromotion(tooYoung.input, tooYoung.ports), /24h soak/i);

  // Blank or too-short hotfix override must still fail closed.
  await NodeAssert.rejects(
    () => planPromotion({ ...tooYoung.input, hotfixOverride: "   " }, tooYoung.ports),
    /hotfix/i,
  );
  await NodeAssert.rejects(
    () => planPromotion({ ...tooYoung.input, hotfixOverride: "ok" }, tooYoung.ports),
    /hotfix/i,
  );

  // Valid explicit hotfix override passes soak check and records waiver in plan.
  const waived = await planPromotion(
    { ...tooYoung.input, hotfixOverride: "INC-9001: emergency crash fix for macOS 15" },
    tooYoung.ports,
  );
  NodeAssert.equal(waived.soak.waivedByHotfix, true);
  NodeAssert.equal(waived.soak.hotfixOverride, "INC-9001: emergency crash fix for macOS 15");
  NodeAssert.equal(waived.rebuiltBinaries, false);

  // Missing or future publishedAt must fail closed even with normal soak logic.
  NodeAssert.throws(
    () => verifySoakAge({ publishedAt: null, nowMs: Date.parse(NOW_AFTER_25H) }),
    /publishedAt/i,
  );
  NodeAssert.throws(
    () =>
      verifySoakAge({
        publishedAt: "2026-12-14T00:00:00.000Z",
        nowMs: Date.parse(NOW_AFTER_25H),
      }),
    /future|clock/i,
  );
});

NodeTest.test("promotion ladder enforces strict stage transitions and rejects nightly -> stable no-rebuild", async () => {
  const fixture = makeCanaryToStableFixture();

  // nightly -> stable is refused in no-rebuild mode (bundle ID / stamped version mismatch).
  await NodeAssert.rejects(
    () => planPromotion({ ...fixture.input, fromStage: "nightly", toStage: "stable" }, fixture.ports),
    /no-rebuild.*bundle ID|nightly -> stable/i,
  );

  // rc -> stable without hotfix override is refused (must soak through canary).
  await NodeAssert.rejects(
    () => planPromotion({ ...fixture.input, fromStage: "rc", toStage: "stable" }, fixture.ports),
    /canary|hotfix/i,
  );

  // rc -> stable WITH explicit hotfix override is permitted (still enforces hold, blockers, CI, checksums, serial).
  const hotfixPlan = await planPromotion(
    {
      ...fixture.input,
      fromStage: "rc",
      toStage: "stable",
      hotfixOverride: "INC-9002: P0 security hotfix direct RC to Stable",
    },
    fixture.ports,
  );
  NodeAssert.equal(hotfixPlan.fromStage, "rc");
  NodeAssert.equal(hotfixPlan.toStage, "stable");

  // Reverse transition stable -> canary is refused.
  await NodeAssert.rejects(
    () => planPromotion({ ...fixture.input, fromStage: "stable", toStage: "canary" }, fixture.ports),
    /transition/i,
  );
});

NodeTest.test("SHA-256 mismatch, latest*.yml mismatch, and missing ML-DSA-65 are rejected fail-closed", async () => {
  // Tampered Windows SignPath-signed exe fails SHA-256 re-verification.
  const winTampered = makeCanaryToStableFixture({
    tamperAsset: `GOAT-2-stable-1.0.0-${COMMIT_SHA.slice(0, 12)}-win-x64-setup.exe`,
  });
  await NodeAssert.rejects(() => planPromotion(winTampered.input, winTampered.ports), /SHA-256 mismatch/i);

  // Tampered Linux AppImage fails SHA-256 re-verification.
  const linuxTampered = makeCanaryToStableFixture({
    tamperAsset: `GOAT-2-stable-1.0.0-${COMMIT_SHA.slice(0, 12)}-linux-x64.AppImage`,
  });
  await NodeAssert.rejects(() => planPromotion(linuxTampered.input, linuxTampered.ports), /SHA-256 mismatch/i);

  // Missing ML-DSA-65 signature on Stable fails closed.
  const noPq = makeCanaryToStableFixture({ includeMldsa65: false });
  await NodeAssert.rejects(() => planPromotion(noPq.input, noPq.ports), /SHA256SUMS\.mldsa65\.sig/);

  // Tampered latest.yml sha512 is rejected.
  const fixture = makeCanaryToStableFixture();
  const badYml = [
    "version: 1.0.0",
    "files:",
    `  - url: GOAT-2-stable-1.0.0-${COMMIT_SHA.slice(0, 12)}-win-x64-setup.exe`,
    `    sha512: ${"A".repeat(86)}==`,
    "    size: 12",
    `path: GOAT-2-stable-1.0.0-${COMMIT_SHA.slice(0, 12)}-win-x64-setup.exe`,
    `sha512: ${"A".repeat(86)}==`,
  ].join("\n");
  const parsed = parseElectronBuilderYamlFeed(badYml);
  NodeAssert.equal(parsed.version, "1.0.0");
  NodeAssert.throws(
    () => verifyElectronBuilderYamlFeed("latest.yml", badYml, "1.0.0", fixture.bundle.files),
    /SHA-512|size mismatch/i,
  );
});

NodeTest.test("monotonic updater feed serial verification bumps past live serial and rejects regressions", async () => {
  // Normal bump when current live serial is higher than source serial (e.g. after a rollback).
  const bumped = computeMonotonicFeedSerial({
    currentTargetSerial: 1_800_000_000,
    sourceFeedSerial: 1_797_100_000,
    nowIso: NOW_AFTER_25H,
  });
  NodeAssert.ok(bumped.nextSerial > 1_800_000_000);
  NodeAssert.equal(bumped.bumpedAboveSource, true);

  // Explicit requestedSerial <= currentTargetSerial fails closed.
  NodeAssert.throws(
    () =>
      computeMonotonicFeedSerial({
        currentTargetSerial: 1_800_000_000,
        sourceFeedSerial: 1_797_100_000,
        nowIso: NOW_AFTER_25H,
        requestedSerial: 1_800_000_000,
      }),
    /monotonic|serial/i,
  );

  // Full dry-run + execute promotion emits signed Desktop feed that passes updateIntegrity.ts & feedSerial.ts!
  const fixture = makeCanaryToStableFixture({ liveStableSerial: 1_800_000_500, sourceSerial: 1_797_100_000 });
  const dryPlan = await planPromotion(fixture.input, fixture.ports);
  NodeAssert.ok(dryPlan.updaterSerial.nextSerial > 1_800_000_500);
  NodeAssert.equal(fixture.syncedFiles.length, 0);
  NodeAssert.equal(fixture.releasePatches.length, 0);

  const executed = await executePromotion({ ...fixture.input, execute: true }, fixture.ports);
  NodeAssert.equal(executed.executed, true);
  NodeAssert.equal(fixture.releasePatches.length, 1);
  NodeAssert.deepEqual(fixture.releasePatches[0], {
    tag: "goat2-v1.0.0",
    prerelease: false,
    makeLatest: "true",
  });

  const latestFeedSync = fixture.syncedFiles.find((f) => f.repoPath === "feeds/latest.json");
  NodeAssert.ok(latestFeedSync, "feeds/latest.json must be synced");
  const parsedFeed = JSON.parse(Buffer.from(latestFeedSync.bytes).toString("utf8")) as Record<string, unknown>;
  NodeAssert.equal(parsedFeed.serial, dryPlan.updaterSerial.nextSerial);
  assertManifestSerialMonotonic({
    serial: parsedFeed.serial,
    lastSeenSerial: 1_800_000_500,
    required: true,
  });
  assertManifestNotExpired(parsedFeed.expiresAt, Date.parse(NOW_AFTER_25H), { required: true });
  NodeAssert.equal(
    verifyDetachedSignatureBytes(
      createCanonicalManifestPayload(parsedFeed),
      Buffer.from(String(parsedFeed.manifestSignature), "base64"),
      [KEYS.ed25519PublicPem],
      "ed25519",
    ),
    true,
  );
  const darwinPlatform = (parsedFeed.platforms as Record<string, Record<string, unknown>>)["darwin-arm64"];
  NodeAssert.ok(darwinPlatform);
  assertManifestChannelConsistency({
    activeChannel: "latest",
    offerVersion: String(parsedFeed.version),
    allowPrerelease: false,
    manifestChannel: parsedFeed.channel,
    artifactChannel: undefined,
    targetFileName: String(darwinPlatform.fileName),
    artifactUrl: new URL(String(darwinPlatform.url)),
  });

  // Host feed must be synced byte-for-byte verbatim from the signed release (matches SHA256SUMS).
  const hostFeedSync = fixture.syncedFiles.find((f) => f.repoPath === "feeds/host-latest.json");
  NodeAssert.ok(hostFeedSync);
  NodeAssert.deepEqual(
    Buffer.from(hostFeedSync.bytes),
    Buffer.from(fixture.bundle.files.get("host-latest.json") ?? new Uint8Array()),
  );
});

NodeTest.test("ci:full gate rejects fast-only or incomplete CI runs on exact SHA", async () => {
  const missingWeb = makeCanaryToStableFixture({
    ciJobs: REQUIRED_CI_JOBS.filter((j) => j !== "Web & Desktop"),
  });
  await NodeAssert.rejects(() => planPromotion(missingWeb.input, missingWeb.ports), /missing passing required job.*Web & Desktop/i);
});

NodeTest.test("parsePromotionCliArgs defaults to dry-run and parses explicit hotfix override", () => {
  const dry = parsePromotionCliArgs([
    "--from",
    "canary",
    "--to",
    "stable",
    "--source-tag",
    "goat2-v1.0.0",
    "--trusted-public-key-file",
    "/tmp/pub.pem",
  ]);
  NodeAssert.equal(dry.execute, false);
  NodeAssert.equal(dry.fromStage, "canary");
  NodeAssert.equal(dry.toStage, "stable");

  const exec = parsePromotionCliArgs([
    "--from",
    "rc",
    "--to",
    "stable",
    "--source-tag",
    "goat2-v1.0.0",
    "--trusted-public-key-file",
    "/tmp/pub.pem",
    "--hotfix-override",
    "INC-42: urgent patch",
    "--execute",
  ]);
  NodeAssert.equal(exec.execute, true);
  NodeAssert.equal(exec.hotfixOverride, "INC-42: urgent patch");
});

NodeTest.test("rc -> canary signs with channel canary (never latest) and rejects demoted rollback releases", async () => {
  const canaryFixture = makeCanaryToStableFixture();
  const canaryExec = await executePromotion(
    { ...canaryFixture.input, fromStage: "rc", toStage: "canary", execute: true },
    canaryFixture.ports,
  );
  NodeAssert.equal(canaryExec.executed, true);
  const canaryFeedSync = canaryFixture.syncedFiles.find((f) => f.repoPath === "feeds/canary.json");
  NodeAssert.ok(canaryFeedSync);
  const canaryFeed = JSON.parse(Buffer.from(canaryFeedSync.bytes).toString("utf8")) as Record<string, unknown>;
  NodeAssert.equal(canaryFeed.channel, "canary", "Canary feed must never be signed with Stable channel 'latest'");
  NodeAssert.ok(canaryFixture.syncedFiles.some((f) => f.repoPath === "feeds/stage-canary.json"));

  // Demoted rollback release cannot be promoted as an RC/Canary source.
  const demotedFixture = makeCanaryToStableFixture();
  const origGet = demotedFixture.ports.getReleaseByTag;
  demotedFixture.ports.getReleaseByTag = async (tag) => {
    const rel = await origGet(tag);
    return rel ? { ...rel, body: "> **EMERGENCY ROLLBACK NOTICE (INC-1)**\n..." } : null;
  };
  await NodeAssert.rejects(() => planPromotion(demotedFixture.input, demotedFixture.ports), /emergency rollback/i);
});

NodeTest.test("verifyNoRebuildArtifacts rejects missing ML-DSA-65 trusted key and forged per-platform signatures", () => {
  const fixture = makeCanaryToStableFixture();
  // Missing trustedMldsa65PublicKeyPem when SHA256SUMS.mldsa65.sig is present must fail closed.
  NodeAssert.throws(
    () =>
      verifyNoRebuildArtifacts({
        sourceTag: fixture.bundle.tag,
        expectedSha: COMMIT_SHA,
        expectedChannel: "stable",
        expectedVersion: "1.0.0",
        files: fixture.bundle.files,
        trustedPublicKeyPem: KEYS.ed25519PublicPem,
        requireMldsa65: true,
        nowMs: Date.parse(NOW_AFTER_25H),
      }),
    /trusted ML-DSA-65 public key/i,
  );
  // Spoofed release-public-key.pem must fail closed.
  const otherKeys = generateReleaseKeypairs();
  NodeAssert.throws(
    () =>
      verifyNoRebuildArtifacts({
        sourceTag: fixture.bundle.tag,
        expectedSha: COMMIT_SHA,
        expectedChannel: "stable",
        expectedVersion: "1.0.0",
        files: fixture.bundle.files,
        trustedPublicKeyPem: otherKeys.ed25519PublicPem,
        trustedMldsa65PublicKeyPem: KEYS.mldsa65PublicPem,
        requireMldsa65: true,
        nowMs: Date.parse(NOW_AFTER_25H),
      }),
    /public key|signature/i,
  );
});

NodeTest.test("promotion and rollback workflows enforce pinned actions, workflow_sha trust, shared concurrency, and fail-loudly hold", () => {
  const promoteYml = NodeFS.readFileSync(new URL("../../.github/workflows/goat2-promote.yml", import.meta.url), "utf8");
  const rollbackYml = NodeFS.readFileSync(new URL("../../.github/workflows/goat2-rollback.yml", import.meta.url), "utf8");
  const releaseYml = NodeFS.readFileSync(new URL("../../.github/workflows/goat2-release.yml", import.meta.url), "utf8");

  for (const [name, yml] of [
    ["goat2-promote.yml", promoteYml],
    ["goat2-rollback.yml", rollbackYml],
  ] as const) {
    NodeAssert.match(yml, /group:\s*goat2-release-publish/, `${name} must share goat2-release-publish concurrency group`);
    NodeAssert.match(yml, /ref:\s*\$\{\{\s*github\.workflow_sha\s*\}\}/, `${name} must check out trusted policy at github.workflow_sha`);
    NodeAssert.doesNotMatch(yml, /runs-on:.*self-hosted/, `${name} must run strictly on GitHub-hosted ubuntu-24.04 runners`);
    NodeAssert.match(yml, /runs-on:\s*ubuntu-24\.04/, `${name} must specify ubuntu-24.04 runner`);
    NodeAssert.doesNotMatch(yml, /apps\/desktop\/resources\/release-public-key\.pem\n\s+crates\//, `${name} cone-mode sparse-checkout must name directory apps/desktop/resources`);
    NodeAssert.match(yml, /vars\.GOAT2_RELEASES_PUBLISH == 'true'/, `${name} must gate publish on GOAT2_RELEASES_PUBLISH`);
  }
  NodeAssert.ok(
    promoteYml.indexOf("Recheck GOAT2_STABLE_HOLD") < promoteYml.indexOf("Create goat2-releases App token"),
    "goat2-promote.yml must check GOAT2_STABLE_HOLD before minting the write-scoped App token",
  );
  NodeAssert.match(releaseYml, /stage:/, "goat2-release.yml must expose workflow_dispatch stage input (stable|rc)");
  NodeAssert.match(releaseYml, /assemble_args\+=\(--stage rc\)/, "goat2-release.yml assemble must pass --stage rc so RC latest.json is signed with channel rc");
  NodeAssert.match(releaseYml, /publish_args\+=\(--stage rc\)/, "goat2-release.yml publish must pass --stage rc");

  // goat2-release.yml must check GOAT2_STABLE_HOLD fail-closed (case-insensitive) and never accept Hotfix-Override from git tag trailers.
  NodeAssert.doesNotMatch(releaseYml, /Hotfix-Override:/, "hotfix override must never come from a git tag trailer");
  NodeAssert.match(releaseYml, /hotfix_override:/, "goat2-release.yml must expose workflow_dispatch hotfix_override input");
  NodeAssert.doesNotMatch(
    releaseYml,
    /needs\.prepare\.outputs\.channel != 'stable' \|\| vars\.GOAT2_STABLE_HOLD != 'true'/,
    "publish job must fail loudly on GOAT2_STABLE_HOLD instead of silently skipping",
  );
});

NodeTest.test("a promotion to stable starts its own rollout window, and a pre-signed one is checked", async () => {
  const signedFeed = async (rolloutHours?: string) => {
    const fixture = makeCanaryToStableFixture();
    const plan = await planPromotion({ ...fixture.input, ...(rolloutHours === undefined ? {} : { rolloutHours }) }, fixture.ports);
    NodeAssert.ok(plan.signedDesktopFeedJson);
    return { json: plan.signedDesktopFeedJson, feed: JSON.parse(plan.signedDesktopFeedJson) as Record<string, unknown> };
  };
  NodeAssert.equal("rollout" in (await signedFeed()).feed, false);
  NodeAssert.equal("rollout" in (await signedFeed("0")).feed, false);
  const ramped = await signedFeed("24");
  NodeAssert.deepEqual(ramped.feed["rollout"], { from: NOW_AFTER_25H, until: "2026-12-14T11:00:00.000Z" });
  await NodeAssert.rejects(() => signedFeed("soon"), /GOAT2_DESKTOP_ROLLOUT_HOURS/u);

  const { signingPrivateKeyPem: _none, ...unsignedInput } = makeCanaryToStableFixture().input;
  const accept = async (json: string) => (await planPromotion({ ...unsignedInput, preSignedFeedJson: json }, makeCanaryToStableFixture().ports)).signedDesktopFeedJson;
  NodeAssert.equal(await accept(ramped.json), ramped.json);
  const { manifestSignature: _s, manifestSignatureAlgorithm: _a, ...fields } = ramped.feed;
  const resigned = { ...fields, rollout: { from: "2026-12-14T11:00:00.000Z", until: NOW_AFTER_25H } };
  const manifestSignature = sign(null, createCanonicalManifestPayload(resigned), KEYS.ed25519PrivatePem).toString("base64");
  await NodeAssert.rejects(() => accept(JSON.stringify({ ...resigned, manifestSignature, manifestSignatureAlgorithm: "ed25519" })), /rollout window/iu);
});

NodeTest.test("a legacy hold blocks a hotfix and a hold applied after planning stops all writes", async () => {
  for (const activeOnRead of [1, 2]) {
    const fixture = makeCanaryToStableFixture();
    let reads = 0;
    await NodeAssert.rejects(
      executePromotion({ ...fixture.input, execute: true, hotfixOverride: "INC-123 urgent fix" }, {
        ...fixture.ports,
        getRepoVariable: async (name) => name === "GOAT_STABLE_HOLD" && ++reads >= activeOnRead ? "unknown" : "0",
      }),
      /GOAT_STABLE_HOLD/,
    );
    NodeAssert.equal(reads, activeOnRead);
    NodeAssert.deepEqual(fixture.releasePatches, []);
    NodeAssert.deepEqual(fixture.syncedFiles, []);
  }
});

NodeTest.test("each forward workflow gate binds both repository holds and rechecks before token creation", () => {
  for (const name of ["release", "promote"]) {
    const yml = NodeFS.readFileSync(new URL(`../../.github/workflows/goat2-${name}.yml`, import.meta.url), "utf8");
    const steps = yml.split("\n      - name: ").filter((step) => step.includes("GOAT2_STABLE_HOLD:"));
    NodeAssert.equal(steps.length, name === "release" ? 5 : 4, name);
    for (const step of steps) {
      for (const key of ["GOAT2_STABLE_HOLD", "GOAT_STABLE_HOLD"]) {
        NodeAssert.ok(step.includes(key + ": ${{ vars." + key + " }}"), step.split("\n")[0]);
      }
    }
    const gate = name === "release" ? "node trusted-policy/scripts/release/stable-hold.ts" : "node scripts/release/stable-hold.ts";
    const live = gate + " --live";
    const mint = yml.indexOf("uses: actions/create-github-app-token@");
    NodeAssert.ok(yml.indexOf(live) >= 0 && yml.indexOf(live) < mint);
    if (name === "release") {
      NodeAssert.ok(yml.lastIndexOf(live) > mint && yml.lastIndexOf(live) < yml.indexOf("scripts/release/publish-release.ts"));
    }
  }
});

NodeTest.test("the Actions write boundary refuses a hold activated after the job started or an unreadable response", async (t) => {
  const env = { GITHUB_ACTIONS: "true", GOAT2_STABLE_HOLD: "off", GOAT_STABLE_HOLD: "", GOAT2_STABLE_HOLD_READ_TOKEN: "fixture" };
  const saved = Object.entries(env).map(([key]) => [key, process.env[key]] as const);
  t.after(() => {
    for (const [key, value] of saved) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  });
  Object.assign(process.env, env);
  const live = createLivePromotionPorts({ repo: "goat-si/goat", releasesRepo: "goat-si/goat2-releases" });
  const write = () => live.patchRelease({ tag: "goat2-v1.0.0", prerelease: false, makeLatest: "true" });
  const replies = [
    Response.json({ total_count: 2, variables: [{ name: "GOAT2_STABLE_HOLD", value: "false" }] }),
    Response.json({ total_count: 2, variables: [{ name: "GOAT_STABLE_HOLD", value: "true" }] }),
    Response.json({ total_count: 1, variables: [{ name: "GOAT2_STABLE_HOLD", value: "yes" }] }),
    new Response(null, { status: 403 }),
    Response.json({ total_count: 1, variables: [] }),
    Response.json({ total_count: 0, variables: [] }),
  ];
  const calls = t.mock.method(globalThis, "fetch", async (url: string) => {
    NodeAssert.match(url, /\/repos\/goat-si\/goat\/actions\/variables\?/);
    const reply = replies.shift();
    NodeAssert.ok(reply);
    return reply;
  });
  await NodeAssert.rejects(write(), /GOAT_STABLE_HOLD is active/);
  await NodeAssert.rejects(write(), /GOAT2_STABLE_HOLD is active/);
  await NodeAssert.rejects(write(), /403/);
  await NodeAssert.rejects(write(), /incomplete/i);
  await NodeAssert.rejects(write(), /GOAT_RELEASES_TOKEN is required/);
  NodeAssert.equal(calls.mock.callCount(), 6);
});
