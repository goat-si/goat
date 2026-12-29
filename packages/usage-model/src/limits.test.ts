import type { ProviderCapabilities, ServerProviderEntry } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import { buildQuotaView, conciseDetail, signInDetail } from "./limits.ts";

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
        email: `${instanceId}@example.com`,
      },
      models: [],
      checkedAt: CHECKED_AT,
    },
    ...overrides,
  };
}

describe("buildQuotaView", () => {
  it("shows Antigravity's Gemini windows only, in base-id then kind order", () => {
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
    ]);
    expect(section?.groups.map((g) => g.heading)).toEqual([
      "Gemini Flash",
      "Gemini Pro",
    ]);
    expect(section?.groups[1]?.windows.map((w) => w.label)).toEqual(["5-hour", "Weekly"]);
  });

  it("calls Antigravity exhausted by its Gemini windows only, and quiet when it reports none", () => {
    const claude = { id: "3p-weekly", kind: "weekly" as const, label: "Claude and GPT models · Weekly", usedPercent: 100, exhausted: true };
    const gemini = { id: "gemini-weekly", kind: "weekly" as const, label: "Gemini Models · Weekly", usedPercent: 14 };
    const view = (driver: string, ...windows: Array<typeof claude | typeof gemini>) =>
      buildQuotaView([makeProvider(driver, driver, { usage: { providerInstanceId: driver, checkedAt: CHECKED_AT, windows } })], NOW);
    expect(view("antigravity", gemini, claude).sections[0]).toMatchObject({ status: "live", windows: [{ id: "gemini-weekly", remainingPercent: 86 }] });
    expect(view("codex", gemini, claude).sections[0]?.status).toBe("exhausted");
    expect(view("antigravity", claude).sections).toEqual([]);
    expect(view("antigravity", claude).quiet).toMatchObject([{ instanceId: "antigravity", reason: "no_reading" }]);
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

  it("distinguishes an unavailable reading from a signed-out or unprobed account", () => {
    const base = makeProvider("cursor", "cursor");
    const entries = [
      makeProvider("antigravity", "antigravity", {
        usage: {
          providerInstanceId: "antigravity",
          checkedAt: CHECKED_AT,
          status: "unavailable",
          statusDetail: "Update required",
          windows: [],
        },
      }),
      { ...base, probe: { ...base.probe, auth: { status: "unauthenticated" as const }, message: "Keychain access denied" } },
      makeProvider("grok", "grok"),
    ];
    const byId = new Map(buildQuotaView(entries, NOW).quiet.map((q) => [q.instanceId, q]));
    expect(byId.get("antigravity")).toMatchObject({ reason: "unavailable", detail: "Update required" });
    expect(byId.get("cursor")).toMatchObject({ reason: "sign_in", detail: "Keychain access denied" });
    expect(byId.get("grok")?.reason).toBe("no_reading");
  });
});

describe("buildQuotaView reconciles accounts and reading age like GOAT 1 (goat2_ts_p6_usage_reconcile U5/U6)", () => {
  const usage = (instanceId: string, checkedAt: string, usedPercent: number, extra: Record<string, unknown> = {}) => ({
    providerInstanceId: instanceId,
    checkedAt,
    windows: [{ id: "weekly", kind: "weekly" as const, label: "Weekly", usedPercent, ...extra }],
  });
  const signedIn = (email: string, workspaceId?: string) => ({
    installed: true,
    version: "1.0.0",
    status: "ready" as const,
    auth: { status: "authenticated" as const, email, ...(workspaceId ? { workspaceId } : {}) },
    models: [],
    checkedAt: CHECKED_AT,
  });

  it("shows one section per account with the fresher reading and names the other instance", () => {
    const view = buildQuotaView(
      [
        makeProvider("codex", "codex", { probe: signedIn("Dev@Example.com"), usage: usage("codex", "2026-12-01T11:56:00.000Z", 40) }),
        makeProvider("codex-work", "codex", {
          displayName: "Work",
          probe: signedIn("dev@example.com"),
          usage: usage("codex-work", "2026-12-01T11:59:00.000Z", 55),
        }),
      ],
      NOW,
    );
    expect(view.sections).toHaveLength(1);
    expect(view.sections[0]).toMatchObject({ instanceId: "codex-work", title: "Codex · Work", alsoVia: ["Codex"] });
    expect(view.sections[0]?.windows[0]?.remainingPercent).toBe(45);
    expect(view.reportingCount).toBe(1);
  });

  it("keeps different accounts, and the same e-mail in two workspaces, apart", () => {
    const view = buildQuotaView(
      [
        makeProvider("codex", "codex", { probe: signedIn("a@example.com"), usage: usage("codex", CHECKED_AT, 10) }),
        makeProvider("codex-2", "codex", { probe: signedIn("b@example.com"), usage: usage("codex-2", CHECKED_AT, 20) }),
        makeProvider("codex-3", "codex", { probe: signedIn("a@example.com", "ws-2"), usage: usage("codex-3", CHECKED_AT, 30) }),
        makeProvider("codex-4", "codex", { probe: signedIn("a@example.com", "ws-3"), usage: usage("codex-4", CHECKED_AT, 40) }),
      ],
      NOW,
    );
    expect(view.sections.map((s) => s.instanceId).sort()).toEqual(["codex", "codex-2", "codex-3", "codex-4"]);
  });

  it("lists a login without a reading only once, under the account that has one", () => {
    const view = buildQuotaView(
      [
        makeProvider("claudeAgent", "claudeAgent", { probe: signedIn("dev@example.com"), usage: usage("claudeAgent", CHECKED_AT, 30) }),
        makeProvider("claude-2", "claudeAgent", { displayName: "Second", probe: signedIn("dev@example.com") }),
      ],
      NOW,
    );
    expect(view.sections.map((s) => s.instanceId)).toEqual(["claudeAgent"]);
    expect(view.sections[0]?.alsoVia).toEqual(["Claude Code · Second"]);
    expect(view.quiet).toHaveLength(0);
  });

  it("counts a reading older than 5 minutes as no current reading unless it proves exhaustion", () => {
    const old = "2026-12-01T11:54:00.000Z";
    const view = buildQuotaView(
      [
        makeProvider("codex", "codex", { usage: usage("codex", old, 40) }),
        makeProvider("claudeAgent", "claudeAgent", { usage: usage("claudeAgent", old, 100) }),
        // A window's own observation time wins over when the snapshot was assembled.
        makeProvider("grok", "grok", { usage: usage("grok", old, 10, { observedAt: "2026-12-01T11:59:00.000Z" }) }),
      ],
      NOW,
    );
    const status = Object.fromEntries(view.sections.map((s) => [s.instanceId, s.status]));
    expect(status).toEqual({ codex: "stale", claudeAgent: "exhausted", grok: "live" });
  });
});

describe("buildQuotaView merge with an unreadable check time", () => {
  it("lets a valid reading beat a missing or unreadable one in either order", () => {
    const entry = (instanceId: string, checkedAt: string, usedPercent: number): ServerProviderEntry =>
      makeProvider(instanceId, "codex", {
        probe: { installed: true, version: "1.0.0", status: "ready", auth: { status: "authenticated", email: "dev@example.com" }, models: [], checkedAt: CHECKED_AT },
        usage: { providerInstanceId: instanceId, checkedAt, windows: [{ id: "weekly", kind: "weekly", label: "Weekly", usedPercent, exhausted: false }] },
      });
    for (const order of [["bad", "good"], ["good", "bad"]] as const) {
      const entries = order.map((which) => (which === "bad" ? entry("codex-bad", "not a time", 90) : entry("codex-good", "2026-12-01T11:58:00.000Z", 20)));
      const view = buildQuotaView(entries, NOW);
      expect(view.sections).toHaveLength(1);
      expect(view.sections[0]?.instanceId).toBe("codex-good");
    }
  });

  it("excludes Aside built-in subscription windows from sections and quiet list", () => {
    const view = buildQuotaView(
      [
        makeProvider("aside", "aside", {
          usage: {
            providerInstanceId: "aside",
            checkedAt: CHECKED_AT,
            windows: [{ id: "weekly", kind: "weekly", label: "Free · Weekly", usedPercent: 100, exhausted: true }],
          },
        }),
        makeProvider("codex", "codex", {
          usage: {
            providerInstanceId: "codex",
            checkedAt: CHECKED_AT,
            windows: [{ id: "weekly", kind: "weekly", label: "Weekly", usedPercent: 40, exhausted: false }],
          },
        }),
      ],
      NOW,
    );
    expect(view.sections.map((s) => s.instanceId)).toEqual(["codex"]);
    expect(view.quiet).toEqual([]);
  });
});

it("places an exhausted account ahead of a healthy account", () => {
  const account = (id: string, usedPercent: number) => makeProvider(id, "codex", {
    usage: {
      providerInstanceId: id,
      checkedAt: CHECKED_AT,
      windows: [{ id: "session", kind: "session", label: "5-hour", usedPercent, exhausted: usedPercent === 100 }],
    },
  });
  const view = buildQuotaView([account("a", 20), account("b", 100)], NOW);
  expect(view.sections.map((section) => section.instanceId)).toEqual(["b", "a"]);
  expect(view.sections[0]?.status).toBe("exhausted");
});

it("truncates complete code points and distinguishes real authentication failures", () => {
  expect(conciseDetail("🔒".repeat(12), 10)).toBe("🔒".repeat(9) + "…");
  expect(signInDetail("Run `codex login` to sign in")).toBeNull();
  expect(signInDetail("Keychain access denied")).toBe("Keychain access denied");
});
