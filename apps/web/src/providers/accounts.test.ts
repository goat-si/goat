import { describe, expect, it } from "vitest";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { accountCredits, accountResetCredits, duplicateAccountOf, editLanded, nextOpenAccount, orderWithDefault, orderWithMove, withAccountEdits, withoutRefused } from "./accountChanges.ts";
import { accountIndexOf, accountRemaining, accountsOf } from "./accounts.ts";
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
describe("accounts of a provider", () => {
  it("numbers accounts in the saved order and leaves a single account without a number", () => {
    const entries = demo();
    expect(accountIndexOf(entries, "codex", BY_ORDER)).toBe(1);
    expect(accountIndexOf(entries, "codex-2", BY_ORDER)).toBe(2);
    expect(accountIndexOf(entries, "codex-2", { order: ["codex-2", "codex"] })).toBe(1);
    expect(accountIndexOf(entries, "cursor", BY_ORDER)).toBeUndefined();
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
    expect(orderWithDefault(entries, "codex-2", ["cursor", "codex", "codex-2"]).slice(0, 3)).toEqual(["cursor", "codex-2", "codex"]);
    expect(orderWithMove(entries, "codex", -1, [])).toBeNull();
    expect(orderWithMove(entries, "codex-2", 1, [])).toBeNull();
  });

  it("reports the tightest limit, and nothing when the number is old or missing", () => {
    const e = byId(demo(), "codex");
    expect(accountRemaining(e, NOW)).toBeNull();
    expect(accountRemaining({ ...e, usage: usage(16, 40) }, NOW)).toBe(60);
    expect(accountRemaining({ ...e, usage: { ...usage(16), status: "stale" } }, NOW)).toBeNull();
    expect(accountRemaining({ ...e, usage: usage(100) }, Date.parse("2026-12-23T04:00:00.000Z"))).toBeNull();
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
