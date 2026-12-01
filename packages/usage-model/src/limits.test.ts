import type { ProviderCapabilities, ServerProviderEntry } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import { buildQuotaView, splitWindowLabel } from "./limits.ts";

const NOW = Date.parse("2026-12-01T12:00:00.000Z");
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
      auth: {
        status: "authenticated",
        label: `${driver} Pro`,
        email: `${driver}@example.com`,
      },
      models: [],
      checkedAt: CHECKED_AT,
    },
    ...overrides,
  };
}

describe("splitWindowLabel", () => {
  it("splits on the first middle-dot separator when both sides are non-empty", () => {
    expect(splitWindowLabel("Gemini 3 Pro · 5-hour")).toEqual({
      group: "Gemini 3 Pro",
      label: "5-hour",
    });
    expect(splitWindowLabel("  Gemini 3 Pro · Weekly · Extra  ")).toEqual({
      group: "Gemini 3 Pro",
      label: "Weekly · Extra",
    });
  });

  it("keeps label ungrouped when separator is absent or either side is blank", () => {
    expect(splitWindowLabel("5-hour")).toEqual({ group: null, label: "5-hour" });
    expect(splitWindowLabel("  Weekly  ")).toEqual({ group: null, label: "Weekly" });
    expect(splitWindowLabel(" · 5-hour")).toEqual({ group: null, label: "· 5-hour" });
    expect(splitWindowLabel("Gemini · ")).toEqual({ group: null, label: "Gemini ·" });
  });
});

describe("buildQuotaView", () => {
  it("orders exhausted sections first, then PROVIDER_ORDER, title, and instanceId", () => {
    const entries: ServerProviderEntry[] = [
      makeProvider("codex-b", "codex", {
        displayName: "Work",
        usage: {
          providerInstanceId: "codex-b",
          checkedAt: CHECKED_AT,
          windows: [
            {
              id: "session",
              kind: "session",
              label: "5-hour",
              usedPercent: 30,
              resetsAt: "2026-12-01T15:00:00.000Z",
              windowDurationMins: 300,
            },
          ],
        },
      }),
      makeProvider("codex-a", "codex", {
        displayName: "Personal",
        usage: {
          providerInstanceId: "codex-a",
          checkedAt: CHECKED_AT,
          windows: [
            {
              id: "session",
              kind: "session",
              label: "5-hour",
              usedPercent: 20,
              resetsAt: "2026-12-01T15:00:00.000Z",
              windowDurationMins: 300,
            },
          ],
        },
      }),
      makeProvider("grok", "grok", {
        usage: {
          providerInstanceId: "grok",
          checkedAt: CHECKED_AT,
          windows: [
            {
              id: "daily",
              kind: "other",
              label: "Daily",
              usedPercent: 100,
              resetsAt: "2026-12-02T00:00:00.000Z",
            },
          ],
        },
      }),
      makeProvider("claudeAgent", "claudeAgent", {
        displayName: "Claude Code",
        usage: {
          providerInstanceId: "claudeAgent",
          checkedAt: CHECKED_AT,
          windows: [
            {
              id: "session",
              kind: "session",
              label: "5-hour",
              usedPercent: 45,
              resetsAt: "2026-12-01T14:30:00.000Z",
              windowDurationMins: 300,
            },
          ],
        },
      }),
    ];

    const view = buildQuotaView(entries, NOW);
    expect(view.sections.map((s) => s.instanceId)).toEqual([
      "grok",
      "codex-a",
      "codex-b",
      "claudeAgent",
    ]);
    expect(view.sections[0]?.status).toBe("exhausted");
    expect(view.sections[1]?.title).toBe("Codex · Personal");
    expect(view.sections[2]?.title).toBe("Codex · Work");
    // displayName matching driverLabel case-insensitively is not duplicated
    expect(view.sections[3]?.title).toBe("Claude Code");
    expect(view.reportingCount).toBe(4);
    expect(view.eligibleCount).toBe(4);
  });

  it("sorts and groups Antigravity windows with gemini-* first and base-id then kind order", () => {
    const entry = makeProvider("antigravity", "antigravity", {
      usage: {
        providerInstanceId: "antigravity",
        checkedAt: CHECKED_AT,
        windows: [
          {
            id: "claude-sonnet-5h",
            kind: "session",
            label: "Claude Sonnet · 5-hour",
            usedPercent: 40,
            resetsAt: "2026-12-01T16:00:00.000Z",
            windowDurationMins: 300,
          },
          {
            id: "gemini-pro-weekly",
            kind: "weekly",
            label: "Gemini Pro · Weekly",
            usedPercent: 25,
            resetsAt: "2026-12-06T12:00:00.000Z",
            windowDurationMins: 10080,
          },
          {
            id: "gemini-flash-5h",
            kind: "session",
            label: "Gemini Flash · 5-hour",
            usedPercent: 10,
            resetsAt: "2026-12-01T15:00:00.000Z",
            windowDurationMins: 300,
          },
          {
            id: "gemini-pro-5h",
            kind: "session",
            label: "Gemini Pro · 5-hour",
            usedPercent: 60,
            resetsAt: "2026-12-01T15:00:00.000Z",
            windowDurationMins: 300,
          },
        ],
      },
    });

    const view = buildQuotaView([entry], NOW);
    const section = view.sections[0];
    expect(section?.windows.map((w) => w.id)).toEqual([
      "gemini-flash-5h",
      "gemini-pro-5h",
      "gemini-pro-weekly",
      "claude-sonnet-5h",
    ]);
    expect(section?.groups.map((g) => g.heading)).toEqual([
      "Gemini Flash",
      "Gemini Pro",
      "Claude Sonnet",
    ]);
    expect(section?.groups[1]?.windows.map((w) => w.label)).toEqual(["5-hour", "Weekly"]);
  });

  it("hides Cursor totalPercentUsed when both autoPercentUsed and apiPercentUsed exist and sorts canonically", () => {
    const withBoth = makeProvider("cursor-1", "cursor", {
      usage: {
        providerInstanceId: "cursor-1",
        checkedAt: CHECKED_AT,
        windows: [
          { id: "apiPercentUsed", kind: "monthly", label: "Other Models", usedPercent: 15 },
          { id: "totalPercentUsed", kind: "monthly", label: "Overall", usedPercent: 55 },
          { id: "autoPercentUsed", kind: "monthly", label: "Cursor Models", usedPercent: 40 },
        ],
      },
    });
    const withOnlyTotalAndAuto = makeProvider("cursor-2", "cursor", {
      usage: {
        providerInstanceId: "cursor-2",
        checkedAt: CHECKED_AT,
        windows: [
          { id: "autoPercentUsed", kind: "monthly", label: "Cursor Models", usedPercent: 40 },
          { id: "totalPercentUsed", kind: "monthly", label: "Overall", usedPercent: 55 },
        ],
      },
    });

    const withDuplicateTotal = makeProvider("cursor-3", "cursor", {
      usage: {
        providerInstanceId: "cursor-3",
        checkedAt: CHECKED_AT,
        windows: [
          { id: "autoPercentUsed", kind: "monthly", label: "Cursor Models", usedPercent: 40, resetsAt: "2026-12-20T00:00:00.000Z" },
          { id: "totalPercentUsed", kind: "monthly", label: "Overall", usedPercent: 40, resetsAt: "2026-12-20T00:00:00.000Z" },
        ],
      },
    });

    const view = buildQuotaView([withBoth, withOnlyTotalAndAuto, withDuplicateTotal], NOW);
    const first = view.sections.find((s) => s.instanceId === "cursor-1");
    const second = view.sections.find((s) => s.instanceId === "cursor-2");
    const third = view.sections.find((s) => s.instanceId === "cursor-3");
    expect(first?.windows.map((w) => w.id)).toEqual(["autoPercentUsed", "apiPercentUsed"]);
    expect(second?.windows.map((w) => w.id)).toEqual(["totalPercentUsed", "autoPercentUsed"]);
    expect(third?.windows.map((w) => w.id)).toEqual(["autoPercentUsed"]);
  });

  it("omits Pi, Muse, OmO, and unknown drivers with no windows while conditionally including acpRegistry", () => {
    const entries: ServerProviderEntry[] = [
      makeProvider("pi", "pi"),
      makeProvider("muse", "muse"),
      makeProvider("omo", "omo"),
      makeProvider("custom", "customDriver"),
      // acpRegistry without usage -> omitted
      makeProvider("acp-quiet", "acpRegistry"),
      // acpRegistry WITH matching usage (unavailable) -> included in quiet
      makeProvider("acp-with-usage", "acpRegistry", {
        displayName: "Registry Agent",
        usage: {
          providerInstanceId: "acp-with-usage",
          checkedAt: CHECKED_AT,
          status: "unavailable",
          windows: [],
        },
      }),
      // Limit-reporting drivers without windows -> included in quiet with reasons
      makeProvider("codex", "codex", {
        probe: {
          installed: true,
          version: "1.0.0",
          status: "warning",
          auth: { status: "unauthenticated" },
          models: [],
          checkedAt: CHECKED_AT,
        },
      }),
      makeProvider("claudeAgent", "claudeAgent"),
      makeProvider("opencode", "opencode", {
        usage: {
          providerInstanceId: "opencode",
          checkedAt: CHECKED_AT,
          status: "unavailable",
          windows: [],
        },
      }),
    ];

    const view = buildQuotaView(entries, NOW);
    expect(view.sections).toHaveLength(0);
    expect(view.quiet.map((q) => [q.instanceId, q.reason])).toEqual([
      ["codex", "sign_in"],
      ["claudeAgent", "no_reading"],
      ["opencode", "unavailable"],
      ["acp-with-usage", "unavailable"],
    ]);
    expect(view.reportingCount).toBe(0);
    expect(view.eligibleCount).toBe(4);
  });

  it("skips disabled entries, hidden providers, and mismatched usage providerInstanceId", () => {
    const entries: ServerProviderEntry[] = [
      makeProvider("codex-disabled", "codex", {
        enabled: false,
        usage: {
          providerInstanceId: "codex-disabled",
          checkedAt: CHECKED_AT,
          windows: [{ id: "session", kind: "session", label: "5-hour", usedPercent: 10 }],
        },
      }),
      makeProvider("claudeAgent", "claudeAgent", {
        usage: {
          providerInstanceId: "claudeAgent",
          checkedAt: CHECKED_AT,
          windows: [{ id: "session", kind: "session", label: "5-hour", usedPercent: 10 }],
        },
      }),
      makeProvider("grok", "grok", {
        usage: {
          providerInstanceId: "other-instance",
          checkedAt: CHECKED_AT,
          windows: [{ id: "daily", kind: "other", label: "Daily", usedPercent: 50 }],
        },
      }),
    ];

    const view = buildQuotaView(entries, NOW, new Set(["claude"]));
    expect(view.sections).toHaveLength(0);
    // grok had mismatched usage, so it falls into quiet as a limit-reporting driver
    expect(view.quiet.map((q) => [q.instanceId, q.reason])).toEqual([["grok", "no_reading"]]);
  });

  it("marks stale readings, expired windows, pace metrics, and deduplicated windows accurately", () => {
    const entries: ServerProviderEntry[] = [
      makeProvider("codex", "codex", {
        usage: {
          providerInstanceId: "codex",
          checkedAt: CHECKED_AT,
          status: "stale",
          windows: [
            {
              id: "session",
              kind: "session",
              label: "5-hour",
              usedPercent: 80,
              resetsAt: "2026-12-01T14:30:00.000Z", // 150m left of 300m -> 50% elapsed, 80% used -> ahead
              windowDurationMins: 300,
            },
            {
              id: "session",
              kind: "session",
              label: "Duplicate",
              usedPercent: 10,
            },
          ],
        },
      }),
      makeProvider("claudeAgent", "claudeAgent", {
        usage: {
          providerInstanceId: "claudeAgent",
          checkedAt: CHECKED_AT,
          windows: [
            {
              id: "expired-full",
              kind: "session",
              label: "5-hour",
              usedPercent: 100,
              resetsAt: "2026-12-01T11:00:00.000Z", // already reset before NOW -> expired, not exhausted
              windowDurationMins: 300,
            },
          ],
        },
      }),
      makeProvider("cursor", "cursor", {
        usage: {
          providerInstanceId: "cursor",
          checkedAt: CHECKED_AT,
          windows: [
            {
              id: "totalPercentUsed",
              kind: "monthly",
              label: "Overall",
              usedPercent: 100,
              exhausted: false, // explicit false overrides 100%
              resetsAt: "2026-12-20T00:00:00.000Z",
            },
          ],
        },
      }),
    ];

    const view = buildQuotaView(entries, NOW);
    const byId = new Map(view.sections.map((s) => [s.instanceId, s]));

    const codex = byId.get("codex");
    expect(codex?.status).toBe("stale");
    expect(codex?.windows).toHaveLength(1);
    expect(codex?.windows[0]?.remainingPercent).toBe(20);
    expect(codex?.windows[0]?.paceRemainingPercent).toBe(50);
    expect(codex?.windows[0]?.pace).toBe("ahead");
    expect(codex?.windows[0]?.resetsIn).toBe("resets in 2h 30m");

    const claude = byId.get("claudeAgent");
    expect(claude?.status).toBe("stale");
    expect(claude?.windows[0]?.expired).toBe(true);
    expect(claude?.windows[0]?.exhausted).toBe(false);
    expect(claude?.windows[0]?.resetsIn).toBe("resets now");

    const cursor = byId.get("cursor");
    expect(cursor?.status).toBe("live");
    expect(cursor?.windows[0]?.exhausted).toBe(false);
  });
});
