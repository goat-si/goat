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
    [
      "missing slug",
      JSON.stringify({ fetchedAt: FRESH_AT, models: [{ name: "No Slug" }] }),
      "malformed_catalog",
    ],
  ] as const) {
    const parsed = parseCatalogFeed(raw, `fixture:${label}`);
    assert.ok(
      parsed.findings.some((f) => f.code === expectedCode),
      `${label}: expected ${expectedCode}, got ${JSON.stringify(parsed.findings)}`,
    );
  }
});

test("rejects expired, stale, missing, invalid, and future feed timestamps", () => {
  const manifest = sampleManifest();
  const baseModels = [
    { id: "claude-opus-5-6", name: "Claude Opus 5.6", status: "active" },
    { id: "claude-sonnet-5-6", name: "Claude Sonnet 5.6", status: "active" },
  ];
  const cases: readonly [string, Record<string, unknown>, string][] = [
    ["missing timestamp", { models: baseModels }, "missing_feed_timestamp"],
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
    assert.ok(
      report.findings.some((f) => f.code === code),
      `${label}: expected ${code}, got ${JSON.stringify(report.findings)}`,
    );
  }
});

test("rejects >50% release drops while accepting exactly 50% retention", () => {
  const manifest = sampleManifest();
  const makeModels = (count: number) =>
    Array.from({ length: count }, (_, idx) => ({ id: `model-${idx}`, status: "active" }));

  const dropped = parseCatalogFeed(
    JSON.stringify({ fetchedAt: FRESH_AT, expiresAt: EXPIRES_FUTURE, models: makeModels(4) }),
    "fixture:drop",
  );
  assert.ok(dropped.feed);
  const droppedReport = verifyModelCatalog([manifest], dropped.feed, {
    nowMs: NOW_MS,
    baselineReleaseCount: 10,
  });
  assert.equal(droppedReport.ok, false);
  assert.ok(droppedReport.findings.some((f) => f.code === "release_drop_exceeded"));

  const boundary = parseCatalogFeed(
    JSON.stringify({ fetchedAt: FRESH_AT, expiresAt: EXPIRES_FUTURE, models: makeModels(5) }),
    "fixture:boundary",
  );
  assert.ok(boundary.feed);
  const boundaryReport = verifyModelCatalog([manifest], boundary.feed, {
    nowMs: NOW_MS,
    baselineReleaseCount: 10,
  });
  assert.equal(boundaryReport.ok, true, JSON.stringify(boundaryReport.findings));
});

test("rejects malformed minVersion and major-version jumps while allowing minor/patch bumps", () => {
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

  const minorBump = parseCatalogFeed(
    JSON.stringify({
      fetchedAt: FRESH_AT,
      models: [
        { id: "claude-opus-5-6", status: "active", minVersion: "2.2.0" },
        { id: "claude-sonnet-5-6", status: "active", minVersion: "2.2.1" },
      ],
    }),
    "fixture:minor-bump",
  );
  assert.ok(minorBump.feed);
  const okReport = verifyModelCatalog([manifest], minorBump.feed, { nowMs: NOW_MS });
  assert.equal(okReport.ok, true, JSON.stringify(okReport.findings));
});

test("rejects contradictory duplicate slugs and alias collisions", () => {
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
  assert.ok(gaWithModes.speedTierModes.includes("fast"));
  assert.ok(gaWithModes.speedTierModes.includes("ultrafast"));
  assert.ok(gaWithModes.speedTierModes.includes("priority"));
  assert.ok(gaWithModes.speedTierModes.includes("fastmode"));

  const realExperimental = classifyModelStability("gpt-6-preview", { status: "active" });
  assert.equal(realExperimental.stability, "experimental");

  const manifest = sampleManifest();
  const feedWithSpeedModes = parseCatalogFeed(
    JSON.stringify({
      fetchedAt: FRESH_AT,
      providers: {
        anthropic: {
          id: "anthropic",
          models: {
            "claude-opus-5-6": {
              id: "claude-opus-5-6",
              status: "active",
              additionalSpeedTiers: ["fast", "priority"],
              limit: { context: 1_000_000 },
            },
            "claude-sonnet-5-6": {
              id: "claude-sonnet-5-6",
              status: "active",
              serviceTier: "ultrafast",
              limit: { context: 1_000_000 },
            },
          },
        },
      },
    }),
    "fixture:models-dev",
  );
  assert.ok(feedWithSpeedModes.feed);
  const okReport = verifyModelCatalog([manifest], feedWithSpeedModes.feed, { nowMs: NOW_MS });
  assert.equal(okReport.ok, true, JSON.stringify(okReport.findings));

  const driftedExp = parseCatalogFeed(
    JSON.stringify({
      fetchedAt: FRESH_AT,
      models: [{ id: "claude-opus-5-6", status: "experimental", experimental: true }],
    }),
    "fixture:exp-drift",
  );
  assert.ok(driftedExp.feed);
  const driftReport = verifyModelCatalog([manifest], driftedExp.feed, { nowMs: NOW_MS });
  assert.equal(driftReport.ok, false);
  assert.ok(driftReport.findings.some((f) => f.code === "stability_drift"));
});

test("validates bundled repository manifests via CLI offline mode", async () => {
  const paths = discoverBundledManifestPaths(REPO_ROOT);
  assert.ok(paths.some((p) => p.endsWith("model-manifest.claudeAgent.json")));

  const tmpDir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat-catalog-test-"));
  try {
    const catalogPath = NodePath.join(tmpDir, "catalog.json");
    NodeFS.writeFileSync(
      catalogPath,
      JSON.stringify({
        fetchedAt: FRESH_AT,
        expiresAt: EXPIRES_FUTURE,
        models: [
          { id: "claude-opus-5-6", status: "active", additionalSpeedTiers: ["fast"] },
          { id: "claude-sonnet-5-6", status: "active", serviceTier: "priority" },
          { id: "claude-haiku-5-5", status: "active" },
        ],
      }),
    );
    const report = await runCli(
      ["--catalog", catalogPath, "--now", "2027-01-02T00:00:00Z"],
      REPO_ROOT,
    );
    assert.equal(report.ok, true, JSON.stringify(report.findings));
    assert.ok(report.manifestsChecked >= 1);
    assert.equal(report.catalogModelsChecked, 3);
  } finally {
    NodeFS.rmSync(tmpDir, { recursive: true, force: true });
  }
});
