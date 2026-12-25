import * as NodeAssert from "node:assert/strict";
import { sign } from "node:crypto";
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
  executeStableRollback,
  parseRollbackCliArgs,
  planStableRollback,
  type RollbackInput,
  type RollbackPorts,
} from "./rollback-stable.ts";

const KEYS = generateReleaseKeypairs();
const PKG_SHA = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BROKEN_SHA = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const PKG_BUILT_AT = "2026-12-01T10:00:00.000Z";
const BROKEN_BUILT_AT = "2026-12-13T09:00:00.000Z";
const ROLLBACK_NOW = "2026-12-13T10:15:00.000Z";

function makeRollbackFixture(overrides: {
  readonly pkgVersion?: string;
  readonly brokenVersion?: string;
  readonly pkgSerial?: number;
  readonly brokenLiveSerial?: number;
  readonly pkgIncludeMldsa65?: boolean;
  readonly brokenIncludeMldsa65?: boolean;
  readonly pkgDraft?: boolean;
  readonly pkgPrerelease?: boolean;
  readonly tamperPkgAsset?: string;
  readonly mode?: "rollback" | "freeze-only";
} = {}) {
  const pkgVersion = overrides.pkgVersion ?? "1.0.0";
  const brokenVersion = overrides.brokenVersion ?? "1.0.1";
  const pkgSerial = overrides.pkgSerial ?? 1_796_119_200;
  const brokenLiveSerial = overrides.brokenLiveSerial ?? 1_797_152_400;

  const pkgBundle = buildMockReleaseBundle({
    tag: `goat2-v${pkgVersion}`,
    version: pkgVersion,
    channel: "stable",
    sha: PKG_SHA,
    builtAt: PKG_BUILT_AT,
    serial: pkgSerial,
    keys: KEYS,
    includeMldsa65: overrides.pkgIncludeMldsa65 ?? true,
  });
  const brokenBundle = buildMockReleaseBundle({
    tag: `goat2-v${brokenVersion}`,
    version: brokenVersion,
    channel: "stable",
    sha: BROKEN_SHA,
    builtAt: BROKEN_BUILT_AT,
    serial: brokenLiveSerial,
    keys: KEYS,
    includeMldsa65: overrides.brokenIncludeMldsa65 ?? true,
  });

  if (overrides.tamperPkgAsset) {
    pkgBundle.files.set(overrides.tamperPkgAsset, Buffer.from("tampered-pkg-bytes", "utf8"));
  }

  const events: string[] = [];
  const syncedFiles = new Map<string, Uint8Array>();

  const ports: RollbackPorts = {
    getReleaseByTag: async (tag) => {
      if (tag === pkgBundle.tag) {
        return {
          id: 100,
          tagName: pkgBundle.tag,
          name: pkgBundle.releaseName,
          body: "Known good release notes",
          draft: overrides.pkgDraft ?? false,
          prerelease: overrides.pkgPrerelease ?? false,
          publishedAt: PKG_BUILT_AT,
          assets: [...pkgBundle.files.entries()].map(([name, bytes], idx) => ({
            id: idx + 1,
            name,
            size: bytes.byteLength,
          })),
        };
      }
      if (tag === brokenBundle.tag) {
        return {
          id: 101,
          tagName: brokenBundle.tag,
          name: brokenBundle.releaseName,
          body: "Broken release notes",
          draft: false,
          prerelease: false,
          publishedAt: BROKEN_BUILT_AT,
          assets: [...brokenBundle.files.entries()].map(([name, bytes], idx) => ({
            id: idx + 100,
            name,
            size: bytes.byteLength,
          })),
        };
      }
      return null;
    },
    downloadReleaseAsset: async (releaseId, assetName) => {
      const source = releaseId === 100 ? pkgBundle : brokenBundle;
      const bytes = source.files.get(assetName);
      if (!bytes) throw new Error(`Missing mock asset ${assetName}`);
      return bytes;
    },
    getLiveFeedJson: async (repoPath) => {
      if (repoPath === "feeds/latest.json") {
        return JSON.stringify({
          version: brokenVersion,
          channel: "latest",
          serial: brokenLiveSerial,
        });
      }
      return null;
    },
    setStableHoldTrue: async () => {
      events.push("set:GOAT2_STABLE_HOLD=true");
    },
    patchRelease: async (patch) => {
      events.push(`patch:${patch.tag}:prerelease=${String(patch.prerelease)}:makeLatest=${patch.makeLatest}`);
    },
    syncRepoFile: async (repoPath, bytes) => {
      events.push(`sync:${repoPath}`);
      syncedFiles.set(repoPath, bytes);
    },
    deleteRepoFile: async (repoPath) => {
      events.push(`delete:${repoPath}`);
      syncedFiles.delete(repoPath);
    },
    nowUtc: () => new Date(ROLLBACK_NOW),
  };

  const mode = overrides.mode ?? "rollback";
  const input: RollbackInput = {
    mode,
    incident: "INC-20261213-75M",
    brokenTag: brokenBundle.tag,
    ...(mode === "rollback" ? { targetTag: pkgBundle.tag } : {}),
    repo: "goat-si/goat",
    releasesRepo: "goat-si/goat2-releases",
    trustedPublicKeyPem: KEYS.ed25519PublicPem,
    trustedMldsa65PublicKeyPem: KEYS.mldsa65PublicPem,
    signingPrivateKeyPem: KEYS.ed25519PrivatePem,
    execute: false,
  };

  return { pkgBundle, brokenBundle, ports, input, events, syncedFiles };
}

NodeTest.test("T+75m rollback dry-run validates PKG integrity, monotonic serial bump, and performs zero mutations", async () => {
  const fixture = makeRollbackFixture();
  const plan = await planStableRollback(fixture.input, fixture.ports);

  NodeAssert.equal(plan.mode, "rollback");
  NodeAssert.equal(plan.incident, "INC-20261213-75M");
  NodeAssert.equal(plan.brokenTag, "goat2-v1.0.1");
  NodeAssert.equal(plan.targetTag, "goat2-v1.0.0");
  NodeAssert.equal(plan.stableHoldCommand.includes("GOAT2_STABLE_HOLD"), true);
  NodeAssert.ok(plan.updaterSerial.rollbackNext > plan.updaterSerial.brokenLive);
  NodeAssert.ok(plan.updaterSerial.rollbackNext > (plan.updaterSerial.pkgOriginal ?? 0));
  NodeAssert.equal(plan.steps[0]?.phase, "T+0..T+5m");
  NodeAssert.match(plan.steps[0]?.action ?? "", /GOAT2_STABLE_HOLD=true/);
  NodeAssert.match(plan.downgradeNote, /allowDowngrade/i);
  NodeAssert.equal(fixture.events.length, 0, "dry-run must perform zero mutations");

  // Signed rollback desktop feed must pass Desktop client integrity & serial monotonicity checks.
  NodeAssert.ok(plan.signedDesktopFeedJson);
  const parsedFeed = JSON.parse(plan.signedDesktopFeedJson) as Record<string, unknown>;
  assertManifestSerialMonotonic({
    serial: parsedFeed.serial,
    lastSeenSerial: fixture.brokenBundle.serial,
    required: true,
  });
  assertManifestNotExpired(parsedFeed.expiresAt, Date.parse(ROLLBACK_NOW), { required: true });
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
    offerVersion: "1.0.0",
    allowPrerelease: false,
    manifestChannel: parsedFeed.channel,
    artifactChannel: undefined,
    targetFileName: String(darwinPlatform.fileName),
    artifactUrl: new URL(String(darwinPlatform.url)),
  });
});

NodeTest.test("rollback fails closed on missing incident, non-older PKG, corrupted SHA-256, and ML-DSA-65 downgrade", async () => {
  const base = makeRollbackFixture();

  // Missing incident ID fails closed.
  await NodeAssert.rejects(
    () => planStableRollback({ ...base.input, incident: "  " }, base.ports),
    /incident/i,
  );

  // Rolling back to same or newer version fails closed.
  const newerPkg = makeRollbackFixture({ pkgVersion: "1.0.2", brokenVersion: "1.0.1" });
  await NodeAssert.rejects(() => planStableRollback(newerPkg.input, newerPkg.ports), /strictly older/i);

  // Draft or prerelease PKG fails closed.
  const draftPkg = makeRollbackFixture({ pkgDraft: true });
  await NodeAssert.rejects(() => planStableRollback(draftPkg.input, draftPkg.ports), /draft/i);
  const prePkg = makeRollbackFixture({ pkgPrerelease: true });
  await NodeAssert.rejects(() => planStableRollback(prePkg.input, prePkg.ports), /prerelease/i);

  // Tampered PKG binary fails SHA-256 verification.
  const tampered = makeRollbackFixture({
    tamperPkgAsset: `GOAT-2-stable-1.0.0-${PKG_SHA.slice(0, 12)}-darwin-arm64.dmg`,
  });
  await NodeAssert.rejects(() => planStableRollback(tampered.input, tampered.ports), /SHA-256 mismatch/i);

  // ML-DSA-65 continuity: refusing rollback to a PKG without ML-DSA-65 when broken release had it.
  const pqDowngrade = makeRollbackFixture({ pkgIncludeMldsa65: false, brokenIncludeMldsa65: true });
  await NodeAssert.rejects(
    () => planStableRollback(pqDowngrade.input, pqDowngrade.ports),
    /ML-DSA-65|SHA256SUMS\.mldsa65\.sig/i,
  );
});

NodeTest.test("rollback --execute requires exact --confirm-rollback token and mutates in safe T+75m order", async () => {
  const fixture = makeRollbackFixture();

  await NodeAssert.rejects(
    () => executeStableRollback({ ...fixture.input, execute: true }, fixture.ports),
    /confirm/i,
  );
  await NodeAssert.rejects(
    () =>
      executeStableRollback(
        { ...fixture.input, execute: true, confirmRollback: "wrong-confirmation" },
        fixture.ports,
      ),
    /confirm/i,
  );
  NodeAssert.equal(fixture.events.length, 0);

  const result = await executeStableRollback(
    {
      ...fixture.input,
      execute: true,
      confirmRollback: "goat2-v1.0.1-to-goat2-v1.0.0",
    },
    fixture.ports,
  );
  NodeAssert.equal(result.executed, true);
  NodeAssert.deepEqual(fixture.events, [
    "set:GOAT2_STABLE_HOLD=true",
    "patch:goat2-v1.0.1:prerelease=true:makeLatest=false",
    "patch:goat2-v1.0.0:prerelease=false:makeLatest=true",
    "sync:feeds/latest.json",
    "sync:feeds/host-latest.json",
    "sync:install-goat2-server.sh",
    "sync:install-goat2-server.ps1",
    "sync:latest",
  ]);

  // Verify host-latest.json synced byte-for-byte verbatim from PKG (so Rust host verify_signed_sums_once passes!).
  NodeAssert.deepEqual(
    Buffer.from(fixture.syncedFiles.get("feeds/host-latest.json") ?? new Uint8Array()),
    Buffer.from(fixture.pkgBundle.files.get("host-latest.json") ?? new Uint8Array()),
  );
  NodeAssert.equal(
    Buffer.from(fixture.syncedFiles.get("latest") ?? new Uint8Array()).toString("utf8"),
    "goat2-v1.0.0\n",
  );
});

NodeTest.test("freeze-only mode for first-ever v1.0.0 demotes broken release and signs monotonic empty-platforms hold feed", async () => {
  const fixture = makeRollbackFixture({ mode: "freeze-only", brokenVersion: "1.0.0" });
  const result = await executeStableRollback(
    {
      ...fixture.input,
      execute: true,
      confirmRollback: "goat2-v1.0.0-freeze-only",
    },
    fixture.ports,
  );
  NodeAssert.equal(result.executed, true);
  NodeAssert.deepEqual(fixture.events, [
    "set:GOAT2_STABLE_HOLD=true",
    "patch:goat2-v1.0.0:prerelease=true:makeLatest=false",
    "sync:feeds/latest.json",
    "delete:feeds/host-latest.json",
    "delete:latest",
  ]);
  const holdFeedBytes = fixture.syncedFiles.get("feeds/latest.json");
  NodeAssert.ok(holdFeedBytes);
  const holdFeed = JSON.parse(Buffer.from(holdFeedBytes).toString("utf8")) as Record<string, unknown>;
  NodeAssert.deepEqual(holdFeed.platforms, {});
  assertManifestSerialMonotonic({
    serial: holdFeed.serial,
    lastSeenSerial: fixture.brokenBundle.serial,
    required: true,
  });
  NodeAssert.equal(
    verifyDetachedSignatureBytes(
      createCanonicalManifestPayload(holdFeed),
      Buffer.from(String(holdFeed.manifestSignature), "base64"),
      [KEYS.ed25519PublicPem],
      "ed25519",
    ),
    true,
  );

  // Even if live feeds/latest.json is missing, rollback must exceed broken release's own latest.json asset serial.
  const missingLive = makeRollbackFixture({ brokenLiveSerial: 1_900_000_000 });
  missingLive.ports.getLiveFeedJson = async () => null;
  const planMissingLive = await planStableRollback(missingLive.input, missingLive.ports);
  NodeAssert.ok(planMissingLive.updaterSerial.rollbackNext > 1_900_000_000);
});

NodeTest.test("parseRollbackCliArgs defaults to dry-run and enforces mode constraints", () => {
  const dry = parseRollbackCliArgs([
    "--incident",
    "INC-1",
    "--broken-tag",
    "goat2-v1.0.1",
    "--target-tag",
    "goat2-v1.0.0",
    "--trusted-public-key-file",
    "/tmp/pub.pem",
  ]);
  NodeAssert.equal(dry.execute, false);
  NodeAssert.equal(dry.mode, "rollback");

  NodeAssert.throws(
    () =>
      parseRollbackCliArgs([
        "--mode",
        "freeze-only",
        "--incident",
        "INC-1",
        "--broken-tag",
        "goat2-v1.0.0",
        "--target-tag",
        "goat2-v0.9.0",
        "--trusted-public-key-file",
        "/tmp/pub.pem",
      ]),
    /target-tag/i,
  );
});

NodeTest.test("a rollback reaches every machine at once: no rollout window, not even a pre-signed one", async () => {
  const fixture = makeRollbackFixture();
  const plan = await planStableRollback(fixture.input, fixture.ports);
  NodeAssert.ok(plan.signedDesktopFeedJson);
  const { manifestSignature: _s, manifestSignatureAlgorithm: _a, ...fields } = JSON.parse(plan.signedDesktopFeedJson) as Record<string, unknown>;
  NodeAssert.equal("rollout" in fields, false);
  const ramped = { ...fields, rollout: { from: ROLLBACK_NOW, until: "2026-12-14T10:15:00.000Z" } };
  const manifestSignature = sign(null, createCanonicalManifestPayload(ramped), KEYS.ed25519PrivatePem).toString("base64");
  const { signingPrivateKeyPem: _none, ...input } = fixture.input;
  const preSignedFeedJson = JSON.stringify({ ...ramped, manifestSignature, manifestSignatureAlgorithm: "ed25519" });
  await NodeAssert.rejects(() => planStableRollback({ ...input, preSignedFeedJson }, makeRollbackFixture().ports), /rollout window/iu);
});
