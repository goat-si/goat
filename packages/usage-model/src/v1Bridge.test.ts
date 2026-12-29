import type { ProviderCapabilities, ServerProviderEntry } from "@goat2/contracts-rs";
import { ServerProviderUsageLimits } from "@goat2/contracts";
import * as Schema from "effect/Schema";
import { describe, expect, it } from "vitest";
import { mapProviderUsageWindowToV1, providerUsageToV1Limits } from "./v1Bridge.ts";

const CHECKED_AT = "2026-12-01T11:55:00.000Z";
const EMPTY_CAPS = {} as ProviderCapabilities;

function makeProvider(
  instanceId: string,
  driver: string,
  overrides: Partial<ServerProviderEntry> = {},
): ServerProviderEntry {
  return {
    instanceId,
    driver,
    enabled: true,
    capabilities: EMPTY_CAPS,
    probe: {
      installed: true,
      version: "1.0.0",
      status: "ready",
      auth: { status: "authenticated" },
      models: [],
      checkedAt: CHECKED_AT,
    },
    ...overrides,
  };
}

describe("mapProviderUsageWindowToV1 and providerUsageToV1Limits", () => {
  it("clamps percentages, sanitizes fields, and rejects malformed windows", () => {
    expect(
      mapProviderUsageWindowToV1({
        id: "  session  ",
        kind: "session",
        label: "  5-hour  ",
        usedPercent: 145,
        resetsAt: "2026-12-01T15:00:00.000Z",
        windowDurationMins: 299.6,
        exhausted: false,
        modelIds: [" gpt-6 ", ""],
      }),
    ).toEqual({
      id: "session",
      kind: "session",
      label: "5-hour",
      usedPercent: 100,
      resetsAt: "2026-12-01T15:00:00.000Z",
      windowDurationMins: 300,
      exhausted: false,
      modelIds: ["gpt-6"],
    });

    expect(
      mapProviderUsageWindowToV1({
        id: "custom",
        kind: "unknown-kind",
        label: "Custom",
        usedPercent: -15,
        resetsAt: "not-a-date",
        windowDurationMins: -5,
      }),
    ).toEqual({
      id: "custom",
      kind: "other",
      label: "Custom",
      usedPercent: 0,
    });

    expect(
      mapProviderUsageWindowToV1({
        id: "   ",
        kind: "session",
        label: "5-hour",
        usedPercent: 50,
      }),
    ).toBeNull();

    expect(
      mapProviderUsageWindowToV1({
        id: "w1",
        kind: "session",
        label: "5-hour",
        usedPercent: Number.NaN,
      }),
    ).toBeNull();
  });

  it("maps provider usage to schema-valid ServerProviderUsageLimits and rejects mismatched instanceId", () => {
    const mismatched = makeProvider("codex", "codex", {
      usage: {
        providerInstanceId: "other",
        checkedAt: CHECKED_AT,
        windows: [{ id: "session", kind: "session", label: "5-hour", usedPercent: 20 }],
      },
    });
    expect(providerUsageToV1Limits(mismatched)).toBeNull();

    const unavailableEntry = makeProvider("opencode", "opencode", {
      usage: {
        providerInstanceId: "opencode",
        checkedAt: CHECKED_AT,
        status: "unavailable",
        windows: [],
      },
    });
    const unavailLimits = providerUsageToV1Limits(unavailableEntry);
    expect(unavailLimits).not.toBeNull();
    const decodedUnavail = Schema.decodeUnknownSync(ServerProviderUsageLimits)(unavailLimits);
    expect(decodedUnavail.unavailable).toEqual({ reason: "probeFailed" });

    const unavailableBlankDetail = makeProvider("opencode-blank", "opencode", {
      usage: {
        providerInstanceId: "opencode-blank",
        checkedAt: CHECKED_AT,
        status: "unavailable",
        statusDetail: "   \n  ",
        windows: [],
      },
    });
    const blankDetailLimits = providerUsageToV1Limits(unavailableBlankDetail);
    const decodedBlankDetail =
      Schema.decodeUnknownSync(ServerProviderUsageLimits)(blankDetailLimits);
    expect(decodedBlankDetail.unavailable).toEqual({ reason: "probeFailed" });

    const unavailableWithDetail = makeProvider("antigravity", "antigravity", {
      usage: {
        providerInstanceId: "antigravity",
        checkedAt: CHECKED_AT,
        status: "unavailable",
        statusDetail: "  agy 1.5.11 < 1.5.20 — run agy update  ",
        windows: [],
      },
    });
    const detailLimits = providerUsageToV1Limits(unavailableWithDetail);
    const decodedDetail = Schema.decodeUnknownSync(ServerProviderUsageLimits)(detailLimits);
    expect(decodedDetail.unavailable).toEqual({
      reason: "probeFailed",
      message: "agy 1.5.11 < 1.5.20 — run agy update",
    });

    const liveEntry = makeProvider("codex", "codex", {
      usage: {
        providerInstanceId: "codex",
        checkedAt: CHECKED_AT,
        windows: [
          {
            id: "session",
            kind: "session",
            label: "5-hour",
            usedPercent: 42,
            resetsAt: "2026-12-01T15:00:00.000Z",
            windowDurationMins: 300,
          },
          {
            id: "session",
            kind: "session",
            label: "Duplicate",
            usedPercent: 90,
          },
        ],
      },
    });
    const limits = providerUsageToV1Limits(liveEntry);
    const decoded = Schema.decodeUnknownSync(ServerProviderUsageLimits)(limits);
    expect(decoded.windows).toHaveLength(1);
    expect(decoded.windows[0]?.usedPercent).toBe(42);

    // Aside built-in subscription windows (including empty modelIds: [] that normalize to undefined)
    // are suppressed across primary and numbered/named Aside accounts.
    for (const instanceId of ["aside", "aside-2", "aside-work"]) {
      const asideEntry = makeProvider(instanceId, "aside", {
        usage: {
          providerInstanceId: instanceId,
          checkedAt: CHECKED_AT,
          windows: [
            {
              id: "weekly",
              kind: "weekly",
              label: "Free · Weekly",
              usedPercent: 100,
              exhausted: true,
              modelIds: [],
              resetsAt: "2027-01-01T00:00:00.000Z",
            },
          ],
        },
      });
      const asideLimits = providerUsageToV1Limits(asideEntry);
      expect(asideLimits?.windows).toEqual([]);
    }
  });
});
