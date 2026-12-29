import { describe, expect, it } from "vitest";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { accountCredits, accountResetCredits, duplicateAccountOf, editLanded, nextOpenAccount, orderWithDefault, orderWithMove, withAccountEdits, withoutRefused } from "./accountChanges.ts";
import { accountFull, accountIndexOf, accountRemaining, accountsOf, modelLimited } from "./accounts.ts";
import type { ServerProviderEntry } from "./wire.ts";

const NOW = Date.parse("2026-12-23T00:00:00.000Z");
const demo = () => demoProviderEntries("2026-12-22T00:00:00.000Z");
const byId = (list: ReadonlyArray<ServerProviderEntry>, id: string): ServerProviderEntry => {
  const e = list.find((x) => x.instanceId === id);
  if (!e) throw new Error("no " + id);
  return e;
};
const ids = (list: ReadonlyArray<ServerProviderEntry>) => list.map((e) => e.instanceId);
const usage = (...used: number[]): NonNullable<ServerProviderEntry["usage"]> => ({
  checkedAt: "2026-12-22T23:59:00.000Z",
  windows: used.map((usedPercent, i) => ({ id: "w" + i, kind: "session", label: "W" + i, usedPercent, resetsAt: "2026-12-23T03:00:00.000Z" })),
} as unknown as NonNullable<ServerProviderEntry["usage"]>);

const BY_ORDER = { order: [] };

const agyWindow = (id: string, usedPercent: number, extra: object = {}) => ({
  id, kind: id.endsWith("weekly") ? "weekly" : "session", label: id, usedPercent, resetsAt: "2026-12-23T03:00:00.000Z", ...extra,
});
/** Antigravity's four windows: the Gemini week and 5 hours, then the Claude and GPT ones. */
const agy = (windows: ReadonlyArray<object>, instanceId = "antigravity"): ServerProviderEntry => {
  const e = byId(demo(), "codex");
  const model = e.probe.models[0]!;
  const models = ["gemini-4-neon", "gemini-4-carbon", "claude-opus-5-5", "antigravity-default"].map((slug) => ({ ...model, slug, aliases: [] }));
  return { ...e, instanceId, driver: "antigravity", probe: { ...e.probe, models }, usage: { providerInstanceId: instanceId, checkedAt: "2026-12-22T23:59:00.000Z", windows } } as unknown as ServerProviderEntry;
};
const FOUR = [agyWindow("gemini-weekly", 14), agyWindow("gemini-5h", 57), agyWindow("3p-weekly", 96), agyWindow("3p-5h", 98)];

describe("the room left on an Antigravity account", () => {
  it("is the Gemini week, never the 5-hour window or the Claude and GPT pool", () => {
    expect(accountRemaining(agy(FOUR), NOW)).toBe(86);
    expect(accountRemaining(agy([...FOUR].reverse()), NOW)).toBe(86);
    expect(accountRemaining({ ...agy(FOUR), driver: "codex" }, NOW)).toBe(2);
  });

  it("falls back to another Gemini window only when no Gemini week is reported, and to nothing without Gemini", () => {
    expect(accountRemaining(agy(FOUR.slice(1)), NOW)).toBe(43);
    expect(accountRemaining(agy(FOUR.slice(2)), NOW)).toBeNull();
    const pastWeek = agyWindow("gemini-weekly", 14, { resetsAt: "2026-12-22T03:00:00.000Z" });
    expect(accountRemaining(agy([pastWeek, ...FOUR.slice(1)]), NOW)).toBeNull();
    // Another Gemini week that still runs is the number, as a limit whose reset has passed holds nothing back.
    expect(accountRemaining(agy([pastWeek, agyWindow("gemini-carbon-weekly", 10), ...FOUR.slice(1)]), NOW)).toBe(90);
  });

  it("decides whether a limited thread can move there by the windows that meter its model", () => {
    const can = (windows: ReadonlyArray<object>, model: string) =>
      nextOpenAccount([agy([]), agy(windows, "agy-2")], "antigravity", model, NOW)?.instanceId === "agy-2";
    const claudeOut = [agyWindow("gemini-weekly", 14), agyWindow("gemini-5h", 57), agyWindow("3p-weekly", 100), agyWindow("3p-5h", 98)];
    expect(can(claudeOut, "gemini-4-neon")).toBe(true);
    expect(can(claudeOut, "claude-opus-5-5")).toBe(false);
    const fiveHoursOut = [agyWindow("gemini-weekly", 14), agyWindow("gemini-5h", 100), agyWindow("3p-weekly", 10)];
    expect(can(fiveHoursOut, "gemini-4-neon")).toBe(false);
    expect(can(fiveHoursOut, "claude-opus-5-5")).toBe(true);
    // An alias can run on either pool. Carbon reads its own window when there is one, else the Gemini ones.
    expect(can(claudeOut, "antigravity-default")).toBe(false);
    expect(can(fiveHoursOut, "gemini-4-carbon")).toBe(false);
    expect(can([...fiveHoursOut, agyWindow("gemini-carbon-weekly", 20)], "gemini-4-carbon")).toBe(true);
    expect(can([agyWindow("gemini-5h", 100, { resetsAt: "2026-12-22T03:00:00.000Z" })], "gemini-4-neon")).toBe(true);
  });

  it("honors explicit modelIds in modelLimited even when window id family differs from the model family", () => {
    // Per-model window whose id does not start with "gemini" (quotaFamily -> "shared") still limits gemini-4-neon.
    const mismatchedGemini = agy([
      agyWindow("gemini-weekly", 10),
      agyWindow("model-quota-1", 100, { exhausted: true, modelIds: ["gemini-4-neon"] }),
    ]);
    expect(modelLimited(mismatchedGemini, "gemini-4-neon", NOW)).toBe(true);
    expect(modelLimited(mismatchedGemini, "gemini-4-carbon", NOW)).toBe(false);

    // Per-model window whose id is in the "gemini" family still limits an explicitly named 3P model,
    // and never falsely limits an unlisted Gemini model.
    const geminiIdForClaude = agy([
      agyWindow("gemini-weekly", 100, { exhausted: true, modelIds: ["claude-opus-5-5"] }),
    ]);
    expect(modelLimited(geminiIdForClaude, "claude-opus-5-5", NOW)).toBe(true);
    expect(modelLimited(geminiIdForClaude, "gemini-4-neon", NOW)).toBe(false);

    // Carbon account with its own account-level carbon window + a per-model window under a different family id.
    const carbonPerModel = agy([
      agyWindow("gemini-carbon-weekly", 20),
      agyWindow("gemini-weekly", 100, { exhausted: true, modelIds: ["gemini-4-carbon"] }),
    ]);
    expect(modelLimited(carbonPerModel, "gemini-4-carbon", NOW)).toBe(true);

    // Expired reset clears the limit.
    const expired = agy([
      agyWindow("model-quota-1", 100, {
        exhausted: true,
        modelIds: ["gemini-4-neon"],
        resetsAt: "2026-12-22T03:00:00.000Z",
      }),
    ]);
    expect(modelLimited(expired, "gemini-4-neon", NOW)).toBe(false);
  });
});

describe("accounts of a provider", () => {
  it("numbers accounts in the saved order and leaves a single account without a number", () => {
    const entries = demo();
    expect(accountIndexOf(entries, "codex", BY_ORDER)).toBe(1);
    expect(accountIndexOf(entries, "codex-2", BY_ORDER)).toBe(2);
    expect(accountIndexOf(entries, "codex-2", { order: ["codex-2", "codex"] })).toBe(1);
    expect(accountIndexOf(entries, "opencode", BY_ORDER)).toBeUndefined();
  });

  it("never treats two registry agents as accounts of one provider", () => {
    const entries = demo();
    expect(ids(accountsOf(entries, byId(entries, "acp-kilo"), BY_ORDER))).toEqual(["acp-kilo"]);
  });

  it("puts a paused account after the ones that are on, so the default is always usable", () => {
    const entries = demo().map((e) => (e.instanceId === "codex" ? { ...e, enabled: false } : e));
    expect(ids(accountsOf(entries, byId(entries, "codex"), BY_ORDER))).toEqual(["codex-2", "codex"]);
    expect(accountIndexOf(entries, "codex-2", BY_ORDER)).toBe(1);
  });

  it("lists a switched-off built-in account only where it can be turned on again", () => {
    const entries = demo().map((e) => (e.instanceId === "codex" ? { ...e, enabled: false, probe: { ...e.probe, auth: { status: "unknown" as const } } } : e));
    expect(ids(accountsOf(entries, byId(entries, "codex-2"), BY_ORDER))).toEqual(["codex-2"]);
    expect(ids(accountsOf(entries, byId(entries, "codex-2"), BY_ORDER, { withBuiltIn: true }))).toEqual(["codex-2", "codex"]);
    expect(accountIndexOf(entries, "codex-2", BY_ORDER)).toBeUndefined();
  });

  it("makes an account the default without moving other providers", () => {
    const entries = demo();
    const before = orderWithMove(entries, "codex", 1, []) ?? [];
    const next = orderWithDefault(entries, "codex-2", []);
    expect(next.slice(0, 3)).toEqual(["codex-2", "codex", "claudeAgent"]);
    expect(before).toEqual(next);
    expect(orderWithDefault(entries, "codex-2", ["opencode", "codex", "codex-2"]).slice(0, 3)).toEqual(["opencode", "codex-2", "codex"]);
    expect(orderWithMove(entries, "codex", -1, [])).toBeNull();
    expect(orderWithMove(entries, "codex-2", 1, [])).toBeNull();
  });

  it("reports the tightest limit, and nothing when the number is old or missing", () => {
    const e = byId(demo(), "codex");
    expect(accountRemaining(e, NOW)).toBeNull();
    expect(accountRemaining({ ...e, usage: usage(16, 40) }, NOW)).toBe(60);
    expect(accountRemaining({ ...e, usage: { ...usage(16), status: "stale" } }, NOW)).toBeNull();
    expect(accountRemaining({ ...e, usage: usage(100) }, Date.parse("2026-12-23T04:00:00.000Z"))).toBeNull();
    for (const instanceId of ["aside", "aside-2", "aside-work"]) {
      const asideExhausted = {
        ...e,
        instanceId,
        driver: "aside",
        usage: {
          providerInstanceId: instanceId,
          checkedAt: "2026-12-22T11:55:00.000Z",
          windows: [{ id: "weekly", kind: "weekly", label: "Free · Weekly", usedPercent: 100, exhausted: true, resetsAt: "2027-01-01T00:00:00.000Z" }],
        },
      };
      expect(accountRemaining(asideExhausted, NOW)).toBeNull();
      expect(accountFull(asideExhausted, "anthropic/claude-opus-5-6", NOW)).toBe(false);
      expect(modelLimited({
        ...asideExhausted,
        usage: {
          ...asideExhausted.usage,
          windows: [{ ...asideExhausted.usage.windows[0]!, modelIds: ["anthropic/claude-opus-5-6"] }],
        },
      }, "anthropic/claude-opus-5-6", NOW)).toBe(false);
    }
  });

  it("offers the next account only when it is ready, has room and has the model", () => {
    const entries = demo();
    const accounts = accountsOf(entries, byId(entries, "codex"), BY_ORDER);
    expect(nextOpenAccount(accounts, "codex", "gpt-6.1-sol", NOW)?.instanceId).toBe("codex-2");
    expect(nextOpenAccount(accounts, "codex", "only-here", NOW)).toBeNull();
    const change = (patch: object) => accounts.map((e) => (e.instanceId === "codex-2" ? { ...e, ...patch } : e));
    expect(nextOpenAccount(change({ usage: usage(100) }), "codex", "gpt-6.1-sol", NOW)).toBeNull();
    const work = byId(entries, "codex-2");
    expect(nextOpenAccount(change({ probe: { ...work.probe, auth: { ...work.probe.auth, type: "apiKey" } } }), "codex", "gpt-6.1-sol", NOW)).toBeNull();
    expect(nextOpenAccount(change({ enabled: false }), "codex", "gpt-6.1-sol", NOW)).toBeNull();
    expect(nextOpenAccount(change({ accountHealth: { status: "cooldown" } }), "codex", "gpt-6.1-sol", NOW)).toBeNull();
  });

  it("finds a repeated sign-in, but not the same address on another plan", () => {
    const entries = demo();
    const work = byId(entries, "codex-2");
    expect(duplicateAccountOf(entries, work)).toBeNull();
    const same = { ...work, probe: { ...work.probe, auth: { ...byId(entries, "codex").probe.auth, email: "YOU@example.com" } } };
    expect(duplicateAccountOf(entries, same)).toMatchObject({ entry: { instanceId: "codex" }, certain: false });
    expect(duplicateAccountOf(entries, { ...work, accountHealth: { status: "open", duplicateOfInstanceId: "codex" } } as ServerProviderEntry)).toMatchObject({ entry: { instanceId: "codex" }, certain: true });
  });

  it("reads credits only when the host reports them", () => {
    const e = byId(demo(), "codex");
    expect(accountCredits(e)).toBeNull();
    expect(accountResetCredits(e)).toBe(0);
    const rich = { ...e, usage: { ...usage(10), credits: { hasCredits: true, unlimited: false, balance: "$5" }, resetCredits: { availableCount: 2 } } } as ServerProviderEntry;
    expect(accountCredits(rich)?.balance).toBe("$5");
    expect(accountResetCredits(rich)).toBe(2);
  });

  it("shows an edit until the host's entry carries it", () => {
    const entries = demo();
    const edited = withAccountEdits(entries, new Map([["codex-2", { edit: { displayName: "Team" }, waiting: 1, answered: null }]]));
    expect(byId(edited, "codex-2").displayName).toBe("Team");
    const work = byId(entries, "codex-2");
    const shown = { edit: { displayName: "Team" }, waiting: 1, answered: null };
    expect(editLanded(work, shown)).toBe(false);
    expect(editLanded({ ...work, displayName: "Team" }, { ...shown, waiting: 0 })).toBe(true);
    // Pause then Resume: the list still says "on" from before both, which answers neither.
    expect(editLanded(work, { edit: { enabled: true }, waiting: 2, answered: null })).toBe(false);
    // A refusal takes back only what was refused.
    expect(withoutRefused({ edit: { displayName: "Team", enabled: false }, waiting: 2, answered: null }, { displayName: "Team" }, work)).toEqual({ edit: { enabled: false }, waiting: 1, answered: work });
    // The host kept another name: once it answered, its next entry wins over the edit.
    expect(editLanded(work, { ...shown, waiting: 0, answered: work })).toBe(false);
    expect(editLanded({ ...work, displayName: "TEAM" }, { ...shown, waiting: 0, answered: work })).toBe(true);
    expect(byId(edited, "codex")).toBe(byId(entries, "codex"));
    expect(byId(withAccountEdits(entries, new Map([["codex", { edit: { displayName: "Personal" }, waiting: 1, answered: null }]])), "codex")).toBe(byId(entries, "codex"));
  });
});
