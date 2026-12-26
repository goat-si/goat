import type { ProviderCapabilities, ServerProviderEntry } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import { buildQuotaView, conciseDetail, signInDetail, splitWindowLabel } from "./limits.ts";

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

  it("populates QuietProvider detail and message for unavailable, sign_in, and no_reading reasons", () => {
    const longDetail = `agy quota endpoint failed: ${"x".repeat(120)}`;
    const entries: ServerProviderEntry[] = [
      // unavailable: explicit statusDetail takes precedence over probe.message
      makeProvider("antigravity", "antigravity", {
        probe: {
          installed: true,
          version: "1.5.11",
          status: "ready",
          auth: { status: "authenticated" },
          models: [],
          checkedAt: CHECKED_AT,
          message: "Probe fallback should not win",
        },
        usage: {
          providerInstanceId: "antigravity",
          checkedAt: CHECKED_AT,
          status: "unavailable",
          statusDetail: "agy 1.5.11 < 1.5.20 — run agy update",
          windows: [],
        },
      }),
      // unavailable: falls back to probe.message when statusDetail is absent
      makeProvider("acp-probe-msg", "acpRegistry", {
        displayName: "Registry Fallback",
        probe: {
          installed: true,
          version: "1.0.0",
          status: "warning",
          auth: { status: "authenticated" },
          models: [],
          checkedAt: CHECKED_AT,
          message: "Agent bridge returned HTTP 503",
        },
        usage: {
          providerInstanceId: "acp-probe-msg",
          checkedAt: CHECKED_AT,
          status: "unavailable",
          windows: [],
        },
      }),
      // unavailable: neither statusDetail nor probe.message -> null detail + default message
      makeProvider("acp-default", "acpRegistry", {
        displayName: "Registry Silent",
        usage: {
          providerInstanceId: "acp-default",
          checkedAt: CHECKED_AT,
          status: "unavailable",
          windows: [],
        },
      }),
      // unavailable: truncates long statusDetail cleanly with ellipsis while keeping full message
      makeProvider("acp-long", "acpRegistry", {
        displayName: "Registry Long",
        usage: {
          providerInstanceId: "acp-long",
          checkedAt: CHECKED_AT,
          status: "unavailable",
          statusDetail: longDetail,
          windows: [],
        },
      }),
      // sign_in: generic prompt -> detail null, full message preserved
      makeProvider("claude-generic", "claudeAgent", {
        displayName: "Generic",
        probe: {
          installed: true,
          version: "1.0.0",
          status: "warning",
          auth: { status: "unauthenticated" },
          models: [],
          checkedAt: CHECKED_AT,
          message: "Not signed in. Run `claude login` to authenticate.",
        },
      }),
      // sign_in: specific failures -> detail populated + full message
      makeProvider("cursor-keychain", "cursor", {
        displayName: "Keychain",
        probe: {
          installed: true,
          version: "1.0.0",
          status: "warning",
          auth: { status: "unauthenticated" },
          models: [],
          checkedAt: CHECKED_AT,
          message: "Keychain access denied",
        },
      }),
      makeProvider("codex-rejected", "codex", {
        displayName: "Rejected",
        probe: {
          installed: true,
          version: "1.0.0",
          status: "warning",
          auth: { status: "unauthenticated" },
          models: [],
          checkedAt: CHECKED_AT,
          message: "Codex rejected this API key",
        },
      }),
      makeProvider("grok-expired", "grok", {
        displayName: "Expired",
        probe: {
          installed: true,
          version: "1.0.0",
          status: "warning",
          auth: { status: "unauthenticated" },
          models: [],
          checkedAt: CHECKED_AT,
          message: "Token expired",
        },
      }),
      // sign_in: blank probe.message -> null detail + default message
      makeProvider("opencode-blank-signin", "opencode", {
        displayName: "Blank Signin",
        probe: {
          installed: true,
          version: "1.0.0",
          status: "warning",
          auth: { status: "unauthenticated" },
          models: [],
          checkedAt: CHECKED_AT,
          message: "   ",
        },
      }),
      // no_reading: CLI not installed
      makeProvider("opencode-missing", "opencode", {
        displayName: "Missing CLI",
        probe: {
          installed: false,
          version: null,
          status: "error",
          auth: { status: "unknown" },
          models: [],
          checkedAt: CHECKED_AT,
        },
      }),
      // no_reading: custom proxy endpoint
      makeProvider("codex-proxy", "codex", {
        displayName: "Proxy",
        probe: {
          installed: true,
          version: "1.0.0",
          status: "ready",
          auth: { status: "authenticated", endpoint: "http://127.0.0.1:10100" },
          models: [],
          checkedAt: CHECKED_AT,
        },
      }),
      // no_reading: auth.status === "unknown" with probe.message
      makeProvider("claude-unknown-msg", "claudeAgent", {
        displayName: "Unknown With Msg",
        probe: {
          installed: true,
          version: "1.0.0",
          status: "warning",
          auth: { status: "unknown" },
          models: [],
          checkedAt: CHECKED_AT,
          message: "Status probe timed out",
        },
      }),
      // no_reading: auth.status === "unknown" without probe.message
      makeProvider("claude-unknown-empty", "claudeAgent", {
        displayName: "Unknown Empty",
        probe: {
          installed: true,
          version: "1.0.0",
          status: "warning",
          auth: { status: "unknown" },
          models: [],
          checkedAt: CHECKED_AT,
        },
      }),
      // no_reading: normal authenticated provider -> null detail + default message
      makeProvider("grok-normal", "grok", {
        displayName: "Normal",
      }),
    ];

    const view = buildQuotaView(entries, NOW);
    const byId = new Map(view.quiet.map((q) => [q.instanceId, q]));

    expect(byId.get("antigravity")).toMatchObject({
      reason: "unavailable",
      detail: "agy 1.5.11 < 1.5.20 — run agy update",
      message: "agy 1.5.11 < 1.5.20 — run agy update",
    });
    expect(byId.get("acp-probe-msg")).toMatchObject({
      reason: "unavailable",
      detail: "Agent bridge returned HTTP 503",
      message: "Agent bridge returned HTTP 503",
    });
    expect(byId.get("acp-default")).toMatchObject({
      reason: "unavailable",
      detail: null,
      message: "Usage limits unavailable from this provider.",
    });

    const longQuiet = byId.get("acp-long");
    expect(longQuiet?.reason).toBe("unavailable");
    expect(longQuiet?.detail).toHaveLength(96);
    expect(longQuiet?.detail?.endsWith("…")).toBe(true);
    expect(longQuiet?.message).toBe(longDetail);

    expect(byId.get("claude-generic")).toMatchObject({
      reason: "sign_in",
      detail: null,
      message: "Not signed in. Run `claude login` to authenticate.",
    });
    expect(byId.get("cursor-keychain")).toMatchObject({
      reason: "sign_in",
      detail: "Keychain access denied",
      message: "Keychain access denied",
    });
    expect(byId.get("codex-rejected")).toMatchObject({
      reason: "sign_in",
      detail: "Codex rejected this API key",
      message: "Codex rejected this API key",
    });
    expect(byId.get("grok-expired")).toMatchObject({
      reason: "sign_in",
      detail: "Token expired",
      message: "Token expired",
    });
    expect(byId.get("opencode-blank-signin")).toMatchObject({
      reason: "sign_in",
      detail: null,
      message: "Sign in to view live rate limits.",
    });

    expect(byId.get("opencode-missing")).toMatchObject({
      reason: "no_reading",
      detail: "CLI not installed",
      message: "Provider CLI is not installed.",
    });
    expect(byId.get("codex-proxy")).toMatchObject({
      reason: "no_reading",
      detail: "custom endpoint http://127.0.0.1:10100",
      message: "Native quota skipped for custom endpoint (http://127.0.0.1:10100).",
    });
    expect(byId.get("claude-unknown-msg")).toMatchObject({
      reason: "no_reading",
      detail: "Status probe timed out",
      message: "Status probe timed out",
    });
    expect(byId.get("claude-unknown-empty")).toMatchObject({
      reason: "no_reading",
      detail: "sign-in not confirmed",
      message: "Sign in or check provider status to see limits.",
    });
    expect(byId.get("grok-normal")).toMatchObject({
      reason: "no_reading",
      detail: null,
      message: "No rate-limit reading reported yet.",
    });
  });
});

describe("conciseDetail and signInDetail", () => {
  it("normalizes whitespace and truncates cleanly with ellipsis", () => {
    expect(conciseDetail(undefined)).toBeNull();
    expect(conciseDetail("   \n\t  ")).toBeNull();
    expect(conciseDetail("  line one\n\t line two  ")).toBe("line one line two");
    expect(conciseDetail("abcdefghij", 10)).toBe("abcdefghij");
    expect(conciseDetail("abcdefghijk", 10)).toBe("abcdefghi…");
    expect(conciseDetail("hello world extra", 12)).toBe("hello world…");
    // Astral / surrogate-pair characters must never be split into lone surrogates.
    const emojis = "🔒".repeat(12);
    const truncatedEmojis = conciseDetail(emojis, 10);
    expect(truncatedEmojis).toBe(`${"🔒".repeat(9)}…`);
    expect(Array.from(truncatedEmojis ?? "")).toHaveLength(10);
  });

  it("distinguishes specific sign-in failure diagnostics from generic login prompts", () => {
    expect(signInDetail(undefined)).toBeNull();
    expect(signInDetail("   ")).toBeNull();
    expect(signInDetail("Run `codex login` to sign in")).toBeNull();
    expect(signInDetail("Keychain access denied")).toBe("Keychain access denied");
    expect(signInDetail("Auth check timed out after 5s")).toBe("Auth check timed out after 5s");
    expect(signInDetail("OAuth refresh failed: revoked token")).toBe(
      "OAuth refresh failed: revoked token",
    );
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
});
