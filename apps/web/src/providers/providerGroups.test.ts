import { describe, expect, it } from "vitest";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { webT } from "../i18n/index.ts";
import "../i18n/groups/providers.ts";
import { accountIndexOf, accountsOf, type AccountView } from "./accounts.ts";
import { groupMatches, groupStatus, moveGroup, primaryAccount, providerGroups } from "./providerGroups.ts";
import { addedProviders } from "./view.ts";
import type { ServerProviderEntry } from "./wire.ts";

const NOW = Date.parse("2026-12-23T00:00:00.000Z");
const demo = () => demoProviderEntries("2026-12-22T00:00:00.000Z");
const BY_ORDER: AccountView = { order: [] };
type Change = Partial<ServerProviderEntry>;
const changed = (list: ServerProviderEntry[], changes: Readonly<Record<string, Change>>) => list.map((e) => ({ ...e, ...changes[e.instanceId] }));
const groupsOf = (entries: ServerProviderEntry[], view: AccountView = BY_ORDER, hidden: string[] = []) => providerGroups(entries, addedProviders(entries, [], hidden, view.order), view);
const codexOf = (entries: ServerProviderEntry[], view: AccountView = BY_ORDER, hidden: string[] = []) => {
  const group = groupsOf(entries, view, hidden).find((g) => g.key === "codex");
  if (!group) throw new Error("no codex");
  return group;
};
const status = (entries: ServerProviderEntry[], view: AccountView = BY_ORDER) => groupStatus(webT as never, codexOf(entries, view), view, NOW);
const probeOf = (list: ServerProviderEntry[], id: string) => list.find((e) => e.instanceId === id)!.probe;
const signedOut = (list: ServerProviderEntry[], id: string): Change => ({ probe: { ...probeOf(list, id), status: "warning", auth: { status: "unauthenticated" } } });

describe("provider rows", () => {
  it("puts the accounts of a provider in one row and keeps every registry agent in its own", () => {
    const groups = groupsOf(demo());
    expect(groups.map((g) => g.key)).toEqual(["codex", "claudeAgent", "cursor", "opencode", "antigravity", "pi", "omo", "acp-kimi-code", "acp-kilo"]);
    expect(groups.map((g) => g.name)).toEqual(["Codex", "Claude", "Cursor", "OpenCode", "Antigravity", "Pi", "OmO", "Kimi Code", "Kilo"]);
    for (const g of groups) if (!g.key.startsWith("acp-")) expect(g.members).toEqual(accountsOf(demo(), g.members[0]!, BY_ORDER, { withBuiltIn: true }));
  });

  it("does not count a removed account, but still knows its card", () => {
    const entries = changed(demo(), { codex: { enabled: false } });
    const group = codexOf(entries, BY_ORDER, ["codex"]);
    expect(group.accounts.map((e) => e.instanceId)).toEqual(["codex-2"]);
    expect(group.members.map((e) => e.instanceId)).toEqual(["codex-2", "codex"]);
    expect(group.name).toBe("Codex \u00b7 Work");
  });

  it("opens the first account that takes work", () => {
    const accounts = { defaults: { codex: "codex-2" }, order: {}, paused: {} };
    expect(primaryAccount(codexOf(demo()), BY_ORDER)?.instanceId).toBe("codex");
    const chosen: AccountView = { order: [], accounts };
    expect(primaryAccount(codexOf(demo(), chosen), chosen)?.instanceId).toBe("codex-2");
    const paused: AccountView = { order: [], accounts: { ...accounts, paused: { codex: ["codex-2"] } } };
    expect(primaryAccount(codexOf(demo(), paused), paused)?.instanceId).toBe("codex");
  });

  it("finds a provider by the alias, plan or e-mail of any of its accounts", () => {
    const list = demo();
    const group = codexOf(changed(list, { "codex-2": { probe: { ...probeOf(list, "codex-2"), auth: { status: "authenticated", label: "ChatGPT Team", email: "side@studio.example" } } } }));
    for (const query of ["", "codex", "WORK", " team ", "side@studio"]) expect(groupMatches(group, query), query).toBe(true);
    expect(groupMatches(group, "gemini")).toBe(false);
  });
});

describe("a row's state", () => {
  it("is ready while any account that is on is ready", () => {
    const list = demo();
    expect(status(list)).toEqual({ dot: "green", word: "Ready", count: 2 });
    expect(status(changed(list, { codex: signedOut(list, "codex") }))).toEqual({ dot: "green", word: "Ready", count: 2 });
    expect(status(changed(list, { codex: { enabled: false } }))).toEqual({ dot: "green", word: "Ready", count: 2 });
  });

  it("says what the first account needs when none is ready, whatever a paused one says", () => {
    const list = demo();
    const limit = { status: "cooldown", closedReason: "quota_exhausted", cooldownUntil: "2026-12-23T03:00:00.000Z" } as NonNullable<ServerProviderEntry["accountHealth"]>;
    expect(status(changed(list, { codex: signedOut(list, "codex"), "codex-2": { accountHealth: limit } }))).toEqual({ dot: "needs", word: "Needs sign-in", count: 2 });
    expect(status(changed(list, { codex: { enabled: false }, "codex-2": { accountHealth: limit } }))).toEqual({ dot: "amber", word: "At its limit", count: 2 });
  });

  it("is paused when every account is", () => {
    const off = { enabled: false };
    expect(status(changed(demo(), { codex: off, "codex-2": off }))).toEqual({ dot: "grey", word: "Paused", count: 2 });
    const view: AccountView = { order: [], accounts: { defaults: {}, order: {}, paused: { codex: ["codex", "codex-2"] } } };
    expect(status(demo(), view)).toEqual({ dot: "grey", word: "Paused", count: 2 });
  });

  it("keeps a single account's own line", () => {
    expect(status(demo().filter((e) => e.instanceId !== "codex-2"))).toEqual({ dot: "green", word: "Ready \u00b7 ChatGPT Pro", count: null });
  });
});

describe("moving a row", () => {
  it("moves every account as one block and keeps their saved order, so an older host's numbers stay", () => {
    const entries = demo();
    const order = ["codex-2", "claudeAgent", "codex", "cursor"];
    const view = { order };
    const moved = moveGroup(groupsOf(entries, view), entries, order, "codex", 1);
    expect(moved?.order.slice(0, 4)).toEqual(["claudeAgent", "codex-2", "codex", "cursor"]);
    expect(moved?.position).toBe(2);
    for (const id of ["codex", "codex-2"]) expect(accountIndexOf(entries, id, { order: moved!.order })).toBe(accountIndexOf(entries, id, view));
  });

  it("gathers split accounts when another row moves, and keeps the place of one that is off and removed", () => {
    const entries = changed(demo(), { codex: { enabled: false } });
    const order = ["codex", "claudeAgent", "codex-2", "cursor"];
    const moved = moveGroup(groupsOf(entries, { order }, ["codex"]), entries, order, "cursor", 0);
    expect(moved?.order.slice(0, 4)).toEqual(["cursor", "claudeAgent", "codex", "codex-2"]);
  });

  it("answers null when the row stays in its place", () => {
    const entries = demo();
    expect(moveGroup(groupsOf(entries), entries, [], "codex", 0)).toBeNull();
    expect(moveGroup(groupsOf(entries), entries, [], "acp-kilo", 99)).toBeNull();
  });
});
