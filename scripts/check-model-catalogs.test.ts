import assert from "node:assert/strict";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import {
  classifyModelStability,
  discoverBundledManifestPaths,
  parseBundledManifest,
  parseCatalogFeed,
  parseStrictSemver,
  parseStrictTimestampMs,
  runCli,
  verifyModelCatalog,
} from "./check-model-catalogs.ts";

const NOW_MS = Date.parse("2027-01-02T00:00:00Z");
const FRESH_AT = "2027-01-01T12:00:00Z";
const EXPIRES_FUTURE = "2027-01-05T00:00:00Z";
const REPO_ROOT = NodePath.resolve(fileURLToPath(new URL(".", import.meta.url)), "..");

function sampleManifest(overrides: Record<string, unknown> = {}) {
  const raw = {
    defaults: { chat: "claude-opus-5-6" },
    profiles: {
      "opus-5-6": {
        capabilities: {
          optionDescriptors: [
            {
              id: "effort",
              label: "Reasoning",
              type: "select",
              options: [
                { id: "high", label: "High", isDefault: true },
                { id: "ultracode", label: "Ultracode" },
                { id: "ultrathink", label: "Ultrathink" },
              ],
            },
            { id: "fastMode", label: "Fast Mode", type: "boolean" },
          ],
        },
        adapter: { claudeCode: { fixedContextWindowTokens: 1_000_000 } },
      },
    },
    models: [
      {
        slug: "claude-opus-5-6",
        name: "Claude Opus 5.6",
        aliases: ["opus"],
        status: "current",
        profile: "opus-5-6",
        adapter: { claudeCode: { minVersion: "2.1.280" } },
      },
      {
        slug: "claude-sonnet-5-6",
        name: "Claude Sonnet 5.6",
        aliases: ["sonnet"],
        status: "current",
        profile: "opus-5-6",
        adapter: { claudeCode: { minVersion: "2.1.284" } },
      },
    ],
    ...overrides,
  };
  const parsed = parseBundledManifest(raw, "fixtures/model-manifest.claudeAgent.json");
  assert.equal(parsed.findings.length, 0, JSON.stringify(parsed.findings));
  assert.ok(parsed.manifest);
  return parsed.manifest;
}

test("rejects malformed and truncated catalog fixtures fail-closed", () => {
  for (const [label, raw, expectedCode] of [
    ["empty", "", "truncated_catalog"],
    ["corrupt json", "{not-json", "malformed_catalog"],
    ["array root", "[]", "malformed_catalog"],
    ["zero models", JSON.stringify({ fetchedAt: FRESH_AT, models: [] }), "truncated_catalog"],
    ["missing slug", JSON.stringify({ fetchedAt: FRESH_AT, models: [{ name: "No Slug" }] }), "malformed_catalog"],
  ] as const) {
    const parsed = parseCatalogFeed(raw, `fixture:${label}`);
    assert.ok(parsed.findings.some((f) => f.code === expectedCode), `${label}: ${JSON.stringify(parsed.findings)}`);
  }
});

test("rejects expired, stale, missing, invalid, bare-numeric, and future feed timestamps", () => {
  assert.equal(parseStrictTimestampMs("0"), null);
  assert.equal(parseStrictTimestampMs("-1"), null);
  assert.ok(parseStrictTimestampMs("Thu, 01 Jan 2027 12:00:00 GMT") !== null);

  const manifest = sampleManifest();
  const baseModels = [
    { id: "claude-opus-5-6", status: "active" },
    { id: "claude-sonnet-5-6", status: "active" },
  ];
  const cases: readonly [string, Record<string, unknown>, string][] = [
    ["missing timestamp", { models: baseModels }, "missing_feed_timestamp"],
    ["bare numeric expiresAt", { expiresAt: "0", models: baseModels }, "invalid_feed_timestamp"],
    ["invalid expiresAt", { expiresAt: "not-a-date", models: baseModels }, "invalid_feed_timestamp"],
    ["expired expiresAt", { expiresAt: "2027-01-01T23:59:59Z", models: baseModels }, "expired_feed"],
    ["stale fetchedAt", { fetchedAt: "2026-12-20T00:00:00Z", models: baseModels }, "expired_feed"],
    ["future fetchedAt", { fetchedAt: "2027-01-02T01:00:00Z", models: baseModels }, "invalid_feed_timestamp"],
  ];
  for (const [label, payload, code] of cases) {
    const { feed } = parseCatalogFeed(JSON.stringify(payload), `fixture:${label}`);
    assert.ok(feed);
    const report = verifyModelCatalog([manifest], feed, { nowMs: NOW_MS });
    assert.equal(report.ok, false, label);
    assert.ok(report.findings.some((f) => f.code === code), `${label}: ${JSON.stringify(report.findings)}`);
  }
});

test("rejects >50% release drops while accepting 50% retention and consistent multi-provider counts", () => {
  const manifest = sampleManifest();
  const makeModels = (count: number) => Array.from({ length: count }, (_, idx) => ({ id: `model-${idx}`, status: "active" }));

  const dropped = parseCatalogFeed(JSON.stringify({ fetchedAt: FRESH_AT, expiresAt: EXPIRES_FUTURE, models: makeModels(4) }), "fixture:drop");
  assert.ok(dropped.feed);
  const droppedReport = verifyModelCatalog([manifest], dropped.feed, { nowMs: NOW_MS, baselineReleaseCount: 10 });
  assert.equal(droppedReport.ok, false);
  assert.ok(droppedReport.findings.some((f) => f.code === "release_drop_exceeded"));

  const boundary = parseCatalogFeed(JSON.stringify({ fetchedAt: FRESH_AT, expiresAt: EXPIRES_FUTURE, models: makeModels(5) }), "fixture:boundary");
  assert.ok(boundary.feed);
  const boundaryReport = verifyModelCatalog([manifest], boundary.feed, { nowMs: NOW_MS, baselineReleaseCount: 10 });
  assert.equal(boundaryReport.ok, true, JSON.stringify(boundaryReport.findings));
});

test("rejects malformed minVersion and major-version jumps while scoping per provider", () => {
  assert.deepEqual(parseStrictSemver("2.1.280"), { major: 2, minor: 1, patch: 280 });
  assert.equal(parseStrictSemver("2.1"), null);
  assert.equal(parseStrictSemver("3.0.0-beta"), null);

  const manifest = sampleManifest();
  const jumped = parseCatalogFeed(
    JSON.stringify({
      fetchedAt: FRESH_AT,
      models: [
        { id: "claude-opus-5-6", status: "active", minVersion: "3.0.0" },
        { id: "claude-sonnet-5-6", status: "active", minVersion: "2.2.0" },
      ],
    }),
    "fixture:major-jump",
  );
  assert.ok(jumped.feed);
  const jumpReport = verifyModelCatalog([manifest], jumped.feed, { nowMs: NOW_MS });
  assert.equal(jumpReport.ok, false);
  assert.ok(jumpReport.findings.some((f) => f.code === "min_version_major_jump"));

  const crossProvider = parseCatalogFeed(
    JSON.stringify({
      fetchedAt: FRESH_AT,
      providers: {
        openai: { id: "openai", models: { "gpt-6-astra": { id: "gpt-6-astra", status: "active", minVersion: "0.180.0" } } },
        anthropic: { id: "anthropic", models: { "claude-opus-5-6": { id: "claude-opus-5-6", status: "active", minVersion: "2.2.0" } } },
      },
    }),
    "fixture:cross-provider-semver",
  );
  assert.ok(crossProvider.feed);
  const crossReport = verifyModelCatalog([manifest], crossProvider.feed, { nowMs: NOW_MS });
  assert.equal(crossReport.ok, true, JSON.stringify(crossReport.findings));
});

test("rejects contradictory duplicate slugs within a provider while allowing multi-provider feeds", () => {
  const manifest = sampleManifest();
  const contradictory = parseCatalogFeed(
    JSON.stringify({
      fetchedAt: FRESH_AT,
      models: [
        { id: "claude-opus-5-6", status: "active", contextWindowTokens: 1_000_000 },
        { id: "CLAUDE-OPUS-5-6", status: "deprecated", contextWindowTokens: 200_000 },
      ],
    }),
    "fixture:contradictory-dup",
  );
  assert.ok(contradictory.feed);
  const report = verifyModelCatalog([manifest], contradictory.feed, { nowMs: NOW_MS });
  assert.equal(report.ok, false);
  assert.ok(report.findings.some((f) => f.code === "contradictory_duplicate_slug"));

  const multiProvider = parseCatalogFeed(
    JSON.stringify({
      fetchedAt: FRESH_AT,
      providers: {
        openrouter: { id: "openrouter", models: { "claude-opus-5-6": { id: "claude-opus-5-6", status: "active" } } },
        anthropic: { id: "anthropic", models: { "claude-opus-5-6": { id: "claude-opus-5-6", status: "active", additionalSpeedTiers: ["fast"] } } },
      },
    }),
    "fixture:multi-provider",
  );
  assert.ok(multiProvider.feed);
  assert.equal(verifyModelCatalog([manifest], multiProvider.feed, { nowMs: NOW_MS }).ok, true);

  const shadowedDrift = parseCatalogFeed(
    JSON.stringify({
      fetchedAt: FRESH_AT,
      providers: {
        openrouter: { id: "openrouter", models: { "claude-opus-5-6": { id: "claude-opus-5-6", status: "active" } } },
        anthropic: { id: "anthropic", models: { "claude-opus-5-6": { id: "claude-opus-5-6", status: "public-preview" } } },
      },
    }),
    "fixture:shadowed-drift",
  );
  assert.ok(shadowedDrift.feed);
  const driftReport = verifyModelCatalog([manifest], shadowedDrift.feed, { nowMs: NOW_MS });
  assert.equal(driftReport.ok, false);
  assert.ok(driftReport.findings.some((f) => f.code === "stability_drift"));

  const aliasCollision = parseBundledManifest(
    {
      defaults: { chat: "claude-opus-5-6" },
      profiles: {},
      models: [
        { slug: "claude-opus-5-6", aliases: ["flagship"], status: "current" },
        { slug: "claude-sonnet-5-6", aliases: ["flagship"], status: "current" },
      ],
    },
    "fixture:alias-collision",
  );
  assert.ok(aliasCollision.manifest);
  const aliasReport = verifyModelCatalog([aliasCollision.manifest], null, { nowMs: NOW_MS });
  assert.equal(aliasReport.ok, false);
  assert.ok(aliasReport.findings.some((f) => f.code === "contradictory_alias"));
});

test("allows speed/tier modes without misclassifying GA models as experimental", () => {
  const gaWithModes = classifyModelStability("gpt-6-astra", {
    status: "active",
    additionalSpeedTiers: ["fast", "ultrafast"],
    serviceTiers: [{ id: "priority", name: "Priority" }],
    capabilities: { supportsFastMode: true },
  });
  assert.equal(gaWithModes.stability, "ga");
  assert.deepEqual(gaWithModes.speedTierModes, ["fast", "fastmode", "priority", "ultrafast"]);
  assert.equal(classifyModelStability("gpt-6-preview", { status: "active" }).stability, "experimental");
  assert.equal(classifyModelStability("gpt-6", { status: "public-preview" }).stability, "experimental");
  assert.equal(classifyModelStability("gpt-6", { stage: "beta-1" }).stability, "experimental");
});

test("CLI validates bundled manifests, fails closed on corrupt baselines, zero manifests, and bad args", async () => {
  const paths = discoverBundledManifestPaths(REPO_ROOT);
  assert.ok(paths.some((p) => p.endsWith("model-manifest.claudeAgent.json")));

  const tmpDir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat-catalog-test-"));
  try {
    const multiCatalogPath = NodePath.join(tmpDir, "multi.json");
    const badBaselinePath = NodePath.join(tmpDir, "bad-baseline.json");
    NodeFS.writeFileSync(
      multiCatalogPath,
      JSON.stringify({
        fetchedAt: FRESH_AT,
        expiresAt: EXPIRES_FUTURE,
        providers: {
          anthropic: { id: "anthropic", models: { "claude-opus-5-6": { id: "claude-opus-5-6", status: "active", additionalSpeedTiers: ["fast"] } } },
          openrouter: { id: "openrouter", models: { "claude-opus-5-6": { id: "claude-opus-5-6", status: "active" } } },
        },
      }),
    );
    NodeFS.writeFileSync(badBaselinePath, "{corrupt");

    const okSelf = await runCli(["--catalog", multiCatalogPath, "--baseline", multiCatalogPath, "--now", "2027-01-02T00:00:00Z"], REPO_ROOT);
    assert.equal(okSelf.ok, true, JSON.stringify(okSelf.findings));
    assert.equal(okSelf.catalogModelsChecked, 2);

    const badBase = await runCli(["--catalog", multiCatalogPath, "--baseline", badBaselinePath, "--now", "2027-01-02T00:00:00Z"], REPO_ROOT);
    assert.equal(badBase.ok, false);
    assert.ok(badBase.findings.some((f) => f.code === "malformed_catalog"));

    const zeroManifests = await runCli(["--manifests-only"], tmpDir);
    assert.equal(zeroManifests.ok, false);
    assert.ok(zeroManifests.findings.some((f) => f.code === "malformed_manifest"));

    await assert.rejects(() => runCli(["--max-age-hours", "nope", "--manifests-only"], REPO_ROOT));
  } finally {
    NodeFS.rmSync(tmpDir, { recursive: true, force: true });
  }
});
