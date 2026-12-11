import {
  EnvironmentId,
  USAGE_CONTRACT_VERSION,
  UsageDay,
  type UsageSummary,
} from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import {
  GOAT2_SNAPSHOT_PRICING_SOURCE,
  isGoat2PendingEnvironments,
  isGoat2SnapshotSummary,
} from "./snapshotUsage";

function makeSummary(source: string): UsageSummary {
  return {
    contractVersion: USAGE_CONTRACT_VERSION,
    readAt: "2026-12-01T16:00:00.000Z",
    timeZone: "UTC",
    sinceDay: UsageDay.make("2026-11-01"),
    untilDay: UsageDay.make("2026-12-01"),
    buckets: [],
    sources: [],
    pricing: {
      status: "fresh",
      source,
      fetchedAt: "2026-12-01T16:00:00.000Z",
      knownModels: 1,
    },
    scanDurationMs: 0,
  };
}

function makePresentation(tag: string) {
  return {
    entry: {
      target: {
        _tag: tag,
      },
    },
  };
}

describe("isGoat2SnapshotSummary", () => {
  it("returns true for a single GOAT 2 thread-snapshot summary", () => {
    expect(
      isGoat2SnapshotSummary([{ summary: makeSummary(GOAT2_SNAPSHOT_PRICING_SOURCE) }]),
    ).toBe(true);
  });

  it("returns true when all answered environments are GOAT 2 snapshots", () => {
    expect(
      isGoat2SnapshotSummary([
        { summary: makeSummary(GOAT2_SNAPSHOT_PRICING_SOURCE) },
        { summary: makeSummary(GOAT2_SNAPSHOT_PRICING_SOURCE) },
      ]),
    ).toBe(true);
    expect(
      isGoat2SnapshotSummary([
        { summary: makeSummary(GOAT2_SNAPSHOT_PRICING_SOURCE) },
        { summary: null },
      ]),
    ).toBe(true);
  });

  it("returns false for an empty or pending-only list", () => {
    expect(isGoat2SnapshotSummary([])).toBe(false);
    expect(isGoat2SnapshotSummary([{ summary: null }])).toBe(false);
    expect(isGoat2SnapshotSummary([{ summary: null }, { summary: null }])).toBe(false);
  });

  it("returns false for v1 transcript summaries", () => {
    expect(isGoat2SnapshotSummary([{ summary: makeSummary("bundled") }])).toBe(false);
    expect(isGoat2SnapshotSummary([{ summary: makeSummary("litellm") }])).toBe(false);
  });

  it("returns false for mixed GOAT 2 and v1 summaries", () => {
    expect(
      isGoat2SnapshotSummary([
        { summary: makeSummary(GOAT2_SNAPSHOT_PRICING_SOURCE) },
        { summary: makeSummary("bundled") },
      ]),
    ).toBe(false);
    expect(
      isGoat2SnapshotSummary([
        { summary: makeSummary("litellm") },
        { summary: makeSummary(GOAT2_SNAPSHOT_PRICING_SOURCE) },
      ]),
    ).toBe(false);
  });
});

describe("isGoat2PendingEnvironments", () => {
  const envA = EnvironmentId.make("env-a");
  const envB = EnvironmentId.make("env-b");

  it("returns true when all pending environments are GOAT 2 Pen targets", () => {
    const presentations = new Map([
      [envA, makePresentation("Goat2PenConnectionTarget")],
      [envB, makePresentation("Goat2PenConnectionTarget")],
    ]);
    expect(
      isGoat2PendingEnvironments([{ environmentId: envA, summary: null }], presentations),
    ).toBe(true);
    expect(
      isGoat2PendingEnvironments(
        [
          { environmentId: envA, summary: null },
          { environmentId: envB, summary: null },
        ],
        presentations,
      ),
    ).toBe(true);
  });

  it("returns false when the environment list is empty", () => {
    const presentations = new Map([[envA, makePresentation("Goat2PenConnectionTarget")]]);
    expect(isGoat2PendingEnvironments([], presentations)).toBe(false);
  });

  it("returns false once any environment has a summary", () => {
    const presentations = new Map([
      [envA, makePresentation("Goat2PenConnectionTarget")],
      [envB, makePresentation("Goat2PenConnectionTarget")],
    ]);
    expect(
      isGoat2PendingEnvironments(
        [
          { environmentId: envA, summary: makeSummary(GOAT2_SNAPSHOT_PRICING_SOURCE) },
          { environmentId: envB, summary: null },
        ],
        presentations,
      ),
    ).toBe(false);
  });

  it("returns false when any pending environment is a non-GOAT2 target or missing presentation", () => {
    const mixedPresentations = new Map([
      [envA, makePresentation("Goat2PenConnectionTarget")],
      [envB, makePresentation("ServerConnectionTarget")],
    ]);
    expect(
      isGoat2PendingEnvironments(
        [
          { environmentId: envA, summary: null },
          { environmentId: envB, summary: null },
        ],
        mixedPresentations,
      ),
    ).toBe(false);
    expect(
      isGoat2PendingEnvironments(
        [{ environmentId: envB, summary: null }],
        mixedPresentations,
      ),
    ).toBe(false);
    expect(
      isGoat2PendingEnvironments([{ environmentId: envA, summary: null }], new Map()),
    ).toBe(false);
  });
});
