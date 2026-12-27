// @vitest-environment jsdom
// Which account a new chat starts on when nobody picks one. The chat names it, so the host's own rules do not apply: it must
// never be one that bills per use, spends credits or has no room, and it must not change while the settings arrive.
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HostSettings } from "@goat2/contracts-rs";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import type { ThreadCard } from "../host/wire.ts";
import { __resetNewThreadDraftForTests, firstHealthyProviderSelection, readPersistedLastUsedModel, writePersistedLastUsedModel } from "../newThreadDraft.ts";
import { useThreadModelSelection } from "../threads/thread-mode/useThreadSelectionModes.ts";
import { accountsTestHost } from "./__tests__/accountsTestHost.tsx";
import { nextOpenAccount } from "./accountChanges.ts";
import { accountIndexOf, accountsOf, modelLimited, UNKNOWN_ACCOUNT_VIEW, type AccountView } from "./accounts.ts";
import { useProviderEntries } from "./context.tsx";
import { onDefaultAccount, takenForThread, unaskedSelection } from "./newChatAccount.ts";
import type { ServerProviderEntry } from "./wire.ts";

vi.mock("../onboarding/useWelcomeDefault.ts", () => ({ useWelcomeDefault: () => null }));
vi.mock("./lock.ts", async (original) => ({ ...(await original<object>()), useProviderLock: () => null }));
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.parse("2026-12-23T00:00:00.000Z");
const MODEL = "gpt-6.1-sol";
const all = demoProviderEntries("2026-12-22T00:00:00.000Z");
const entry = (id: string) => { const e = all.find((x) => x.instanceId === id); if (!e) throw new Error(id); return e; };
const personal = entry("codex");
const work = entry("codex-2");
const keyed = (e: ServerProviderEntry): ServerProviderEntry => ({ ...e, probe: { ...e.probe, auth: { ...e.probe.auth, type: "apiKey" } } });
const unread = (e: ServerProviderEntry): ServerProviderEntry => ({ ...e, probe: { ...e.probe, status: "warning", auth: { status: "unknown" }, message: "Could not verify authentication status." } });
const health = (e: ServerProviderEntry, accountHealth: object) => ({ ...e, accountHealth }) as ServerProviderEntry;
const view = (accounts: object = {}): AccountView => ({ order: [], accounts: { defaults: {}, order: {}, paused: {}, ...accounts } });

let host: ReturnType<typeof accountsTestHost>;
let seen: ReturnType<typeof useThreadModelSelection>;
const NEW_CHAT = { machine: null, selectionMachineKey: "", projectId: "p", modelSelection: null } as never;
function Column({ card = null }: { readonly card?: ThreadCard | null }) {
  seen = useThreadModelSelection({ card, newTarget: NEW_CHAT, providerEntries: useProviderEntries() });
  return null;
}
const open = (entries: ServerProviderEntry[], options: { readonly late?: boolean } = {}) => { host = accountsTestHost(entries, { keepsAccounts: true, ...options }); return host; };
const set = (patch: Partial<HostSettings>) => act(async () => { await host.updateSettings(patch); });
beforeEach(() => { localStorage.clear(); __resetNewThreadDraftForTests(); writePersistedLastUsedModel({ instanceId: "codex", model: MODEL }); });
afterEach(() => { host?.unmount(); localStorage.clear(); __resetNewThreadDraftForTests(); });

describe("a new chat whose last account cannot be used", () => {
  it.each(["needs_reauth", "account_deactivated", "org_disabled", "paused"])("asks for a model instead of starting on a paid key (%s)", async (closedReason) => {
    open([health(personal, { status: "closed", closedReason }), keyed(work)]);
    host.render(<Column />);
    if (closedReason === "paused") await set({ pausedAccounts: { codex: ["codex"] } });
    expect(seen.newSelection).toBeNull();
    await set({ automaticAccountSwitching: false });
    expect(seen.newSelection).toBeNull();
    await set({ excludeApiKeysFromAutoSwitch: false });
    expect(seen.newSelection).toBeNull();
  });

  it("starts on another account signed in with a plan, or on the paid one the person made the default", async () => {
    open([health(personal, { status: "closed", closedReason: "needs_reauth" }), keyed(work), { ...personal, instanceId: "codex-3" }]);
    host.render(<Column />);
    expect(seen.newSelection?.instanceId).toBe("codex-3");
    await set({ driverDefaultAccounts: { codex: "codex-2" } });
    expect(seen.newSelection?.instanceId).toBe("codex-2");
  });

  it("skips accounts without room, spending credits or not checked, and keeps a key that is all there is", () => {
    const closed = health(personal, { status: "closed", closedReason: "needs_reauth" });
    for (const other of [health(work, { status: "credits_active" }), health(work, { status: "closed", closedReason: "credits_protected" }), unread(work)]) {
      expect(firstHealthyProviderSelection([closed, other], view())).toBeNull();
    }
    expect(firstHealthyProviderSelection([closed, work], view())?.instanceId).toBe("codex-2");
    // At a limit without credits the account stays selected, so the chat shows the limit and when it ends.
    expect(firstHealthyProviderSelection([closed, health(work, { status: "cooldown", closedReason: "quota_exhausted" })], view())?.instanceId).toBe("codex-2");
    expect(firstHealthyProviderSelection([keyed(personal)], view())?.instanceId).toBe("codex");
    expect(firstHealthyProviderSelection([keyed(personal), keyed(work)], view())?.instanceId).toBe("codex");
    expect(firstHealthyProviderSelection([unread(personal)], view())?.instanceId).toBe("codex");
  });
});

describe("a person with accounts of several providers", () => {
  const claude: ServerProviderEntry = { ...entry("claudeAgent"), probe: { ...entry("claudeAgent").probe, status: "ready", message: undefined, auth: { status: "authenticated", type: "claude.ai" } } } as unknown as ServerProviderEntry;
  const claudeKey = keyed(claude);
  const limited = (e: ServerProviderEntry) => health(e, { status: "cooldown", closedReason: "quota_exhausted", cooldownUntil: "2026-12-23T02:00:00.000Z" });
  const signedOut = (e: ServerProviderEntry): ServerProviderEntry => ({ ...e, probe: { ...e.probe, status: "warning", auth: { status: "unauthenticated" } } });
  const first = (entries: ServerProviderEntry[], remembered: string | null = null, v = view()) => unaskedSelection(entries, v, remembered)?.instanceId;

  it("never lands on another provider's paid key in place of a plan", () => {
    for (const closedReason of ["needs_reauth", "account_deactivated", "org_disabled"]) {
      const closed = health(personal, { status: "closed", closedReason });
      expect(first([closed, claudeKey], "codex")).toBeUndefined();
      expect(first([claudeKey, closed])).toBeUndefined();
      expect(first([closed, claudeKey], null, view({ defaults: { claudeAgent: "claudeAgent" } }))).toBeUndefined();
    }
    expect(first([signedOut(personal), claudeKey], "codex")).toBeUndefined();
    expect(first([claudeKey, personal])).toBe("codex");
    // A chosen paid default counts for its own provider only.
    const second = { ...claudeKey, instanceId: "claude-2" };
    expect(first([health(personal, { status: "closed", closedReason: "needs_reauth" }), claude, second], "codex", view({ defaults: { claudeAgent: "claude-2" } }))).toBe("claudeAgent");
    // The key is used by a person who has nothing else, and not before the other accounts are checked.
    expect(first([signedOut(personal), claudeKey])).toBe("claudeAgent");
    const checking: ServerProviderEntry = { ...personal, probe: { ...personal.probe, status: "warning", auth: { status: "unknown" }, message: "Checking status\u2026" } };
    expect(first([claudeKey, checking])).toBe("codex");
  });

  it("stays with the provider at a limit, and goes to another plan when the account is closed", () => {
    expect(first([limited(personal), claudeKey])).toBe("codex");
    expect(first([limited(personal), claude])).toBe("codex");
    expect(first([health(personal, { status: "closed", closedReason: "needs_reauth" }), claude], "codex")).toBe("claudeAgent");
    expect(first([health(personal, { status: "credits_active" }), claude])).toBeUndefined();
  });

  it("does not change provider while the composer is open", async () => {
    writePersistedLastUsedModel(null);
    open([personal, claudeKey]);
    host.render(<Column />);
    const usage = (over: object = {}) => ({ providerInstanceId: "codex", checkedAt: "2026-12-23T00:00:00.000Z", windows: [{ id: "session", kind: "session", label: "5h", usedPercent: 100, resetsAt: "2099-01-01T00:00:00.000Z" }], ...over }) as unknown as ServerProviderEntry["usage"];
    act(() => host.fake.setUsage("codex", usage()));
    expect(seen.newSelection?.instanceId).toBe("codex");
    // With credits it would go on paid, so the person decides.
    act(() => host.fake.setUsage("codex", usage({ credits: { hasCredits: true, unlimited: false } })));
    expect(seen.newSelection).toBeNull();
  });

  it("passes a limited account only while automatic switching is on", () => {
    const policy = (on: boolean) => view({ policy: { automaticAccountSwitching: on, excludeApiKeysFromAutoSwitch: true, codexAllowExtraCredits: false, claudeOAuthUsageChecks: false, runningSessionSwitchPolicy: "ask" } });
    expect(first([limited(personal), work], null, policy(true))).toBe("codex-2");
    expect(first([limited(personal), work], null, policy(false))).toBe("codex");
    expect(first([health(personal, { status: "closed", closedReason: "credits_protected" }), work], null, policy(false))).toBeUndefined();
    expect(first([unread(personal), work], null, policy(true))).toBe("codex-2");
    expect(first([unread(personal), work], null, policy(false))).toBeUndefined();
    // A closed account is passed over either way.
    expect(first([health(personal, { status: "closed", closedReason: "needs_reauth" }), work], null, policy(false))).toBe("codex-2");
  });

  it("takes a model with room, and a key beside accounts that are off or were never signed in", () => {
    const models = claude.probe.models.map((m, i) => ({ ...m, slug: ["claude-opus-5-6", "claude-sonnet-5"][i] ?? m.slug }));
    const opusSpent = health({ ...claude, probe: { ...claude.probe, models } }, { status: "open", cooldownBucket: "seven_day_opus" });
    expect(unaskedSelection([opusSpent], view())).toEqual({ instanceId: "claudeAgent", model: "claude-sonnet-5" });
    expect(first([{ ...personal, enabled: false }, keyed(work)])).toBe("codex-2");
    expect(first([signedOut(personal), keyed(work)])).toBe("codex-2");
  });
});

describe("the model remembered for new chats", () => {
  it("leaves a chat nobody chose a model for on the account with room, and a chosen one where it is", async () => {
    writePersistedLastUsedModel(null);
    open([personal, work]);
    host.render(<Column />);
    expect(seen.newSelection?.instanceId).toBe("codex");
    const windows = [{ id: "session", kind: "session", label: "5h", usedPercent: 100, resetsAt: "2099-01-01T00:00:00.000Z" }];
    const usage = { providerInstanceId: "codex", checkedAt: "2026-12-23T00:00:00.000Z", windows } as unknown as ServerProviderEntry["usage"];
    act(() => host.fake.setUsage("codex", usage));
    expect(seen.newSelection?.instanceId).toBe("codex-2");
    act(() => seen.setNewSelection({ instanceId: "codex", model: MODEL }));
    expect(seen.newSelection?.instanceId).toBe("codex");
  });

  const card = { id: "t1", engine: { modelSelection: { instanceId: "codex", model: MODEL } } } as unknown as ThreadCard;

  it("does not take over a paid account picked for one thread, by a switch or by a message sent there", async () => {
    open([personal, keyed(work)]);
    host.command.mockResolvedValue({ ok: true, value: {} } as never);
    host.render(<Column card={card} />);
    await act(async () => { seen.handleThreadModelChange?.({ instanceId: "codex-2", model: MODEL }); });
    seen.rememberFromThread({ instanceId: "codex-2", model: MODEL });
    expect(readPersistedLastUsedModel()?.instanceId).toBe("codex");
    seen.rememberFromThread({ instanceId: "codex", model: "gpt-6-luna" });
    expect(readPersistedLastUsedModel()).toMatchObject({ instanceId: "codex", model: "gpt-6-luna" });
  });

  it("takes over an account with a plan, and a key without such an account beside it", () => {
    open([personal, work]);
    host.render(<Column card={card} />);
    seen.rememberFromThread({ instanceId: "codex-2", model: MODEL });
    expect(readPersistedLastUsedModel()?.instanceId).toBe("codex-2");
    host.unmount();
    open([keyed(personal), keyed(work)]);
    host.render(<Column card={card} />);
    seen.rememberFromThread({ instanceId: "codex", model: MODEL });
    expect(readPersistedLastUsedModel()?.instanceId).toBe("codex");
  });
});

describe("an account taken for one thread", () => {
  it("is one that costs money or cannot be looked up, unless it is the default", () => {
    const spending = health(work, { status: "credits_active" });
    expect(takenForThread([personal, spending], "codex-2", view())).toBe(true);
    expect(takenForThread([personal, spending], "codex-2", view({ defaults: { codex: "codex-2" } }))).toBe(false);
    expect(takenForThread([health(personal, { status: "credits_active" })], "codex", view())).toBe(false);
    expect(takenForThread([personal, keyed(work)], "codex-2", view({ defaults: { codex: "codex-2" } }))).toBe(false);
    expect(takenForThread(null, "codex-2", view())).toBe(true);
    expect(takenForThread([personal], "codex-2", view())).toBe(true);
  });
});

describe("before the settings arrive", () => {
  it("shows no account number", () => {
    expect(accountIndexOf([personal, work], "codex-2", UNKNOWN_ACCOUNT_VIEW)).toBeUndefined();
    expect(accountIndexOf([personal, work], "codex-2", view())).toBe(2);
  });

  it("keeps the remembered account until both the settings and the host's status are known", async () => {
    writePersistedLastUsedModel({ instanceId: "codex-2", model: MODEL });
    open([personal, work], { late: true });
    await host.updateSettings({ driverDefaultAccounts: { codex: "codex-2" } });
    const shown: Array<string | undefined> = [];
    const Watch = () => { shown.push(useThreadModelSelection({ card: null, newTarget: NEW_CHAT, providerEntries: useProviderEntries() }).newSelection?.instanceId); return null; };
    host.render(<Watch />);
    host.arrive("settings");
    host.arrive("status");
    expect(new Set(shown.filter((id) => id !== undefined))).toEqual(new Set(["codex-2"]));
    expect(shown.at(-1)).toBe("codex-2");
  });

  it("moves to the default once it is known", async () => {
    writePersistedLastUsedModel({ instanceId: "codex-2", model: MODEL });
    open([personal, work], { late: true });
    host.render(<Column />);
    expect(seen.newSelection?.instanceId).toBe("codex-2");
    host.arrive("status");
    expect(seen.newSelection?.instanceId).toBe("codex-2");
    host.arrive("settings");
    expect(seen.newSelection?.instanceId).toBe("codex");
  });
});

describe("limits of one model family", () => {
  const offers = (e: ServerProviderEntry, slug: string): ServerProviderEntry => ({ ...e, probe: { ...e.probe, models: e.probe.models.map((m, i) => (i === 0 ? { ...m, slug } : m)) } });

  it.each([
    ["seven_day_opus", "claude-opus-5-6", true], ["seven_day_opus", "claude-sonnet-5", false],
    ["gemini", "gemini-4-neon", true], ["3p", "gemini-4-neon", false], ["3p", "claude-opus-5-6", true],
    ["provider:openai", "openai/gpt-6", true], ["provider:openai", "anthropic/claude", false], ["five_hour", "claude-opus-5-6", false],
  ])("%s stops %s: %s", (cooldownBucket, model, stops) => {
    const e = health(personal, { status: "open", cooldownBucket, cooldownUntil: "2026-12-23T02:00:00.000Z" });
    expect(modelLimited(e, model, NOW)).toBe(stops);
    expect(modelLimited(e, model, Date.parse("2026-12-23T03:00:00.000Z"))).toBe(false);
  });

  it("keeps a new chat and the limit bar off an account whose limit covers the model", () => {
    const opus = "claude-opus-5-6";
    const spent = offers(health(personal, { status: "open", cooldownBucket: "seven_day_opus", cooldownUntil: "2026-12-23T02:00:00.000Z" }), opus);
    const room = offers(work, opus);
    expect(onDefaultAccount({ instanceId: "codex-2", model: opus }, [spent, room], view()).instanceId).toBe("codex-2");
    expect(onDefaultAccount({ instanceId: "codex-2", model: opus }, [offers(personal, opus), room], view()).instanceId).toBe("codex");
    expect(nextOpenAccount([spent, room], "codex-2", opus, NOW, view())).toBeNull();
  });
});

describe("the account the limit bar offers", () => {
  it("reads the Antigravity windows that meter the model, also one whose reset has just passed", () => {
    const [neon, opus] = ["gemini-4-neon", "claude-opus-5-5"] as const;
    const agy = (used: Readonly<Record<string, number>>): ServerProviderEntry => ({
      ...personal, instanceId: "antigravity", driver: "antigravity",
      probe: { ...personal.probe, models: [neon, opus].map((slug) => ({ ...personal.probe.models[0]!, slug })) },
      usage: { providerInstanceId: "antigravity", checkedAt: "2026-12-22T23:59:00.000Z",
        windows: Object.entries(used).map(([id, usedPercent]) => ({ id, kind: "weekly" as const, label: id, usedPercent, resetsAt: "2026-12-22T23:59:30.000Z" })) },
    });
    const start = (used: Readonly<Record<string, number>>) => unaskedSelection([agy(used)], view())?.model;
    expect(start({ "gemini-weekly": 14, "gemini-5h": 57, "3p-weekly": 100 })).toBe(neon);
    expect(start({ "gemini-weekly": 14, "gemini-5h": 100, "3p-weekly": 10 })).toBe(opus);
    // Nothing has room: the chat keeps the first model and shows its limit.
    expect(start({ "gemini-weekly": 14, "gemini-5h": 100, "3p-weekly": 100 })).toBe(neon);
  });

  it("is signed in with a plan as far as the host knows, and spends no credits", () => {
    const offered = (e: ServerProviderEntry) => nextOpenAccount(accountsOf([personal, e], personal, view()), "codex", MODEL, NOW, view())?.instanceId;
    expect(offered(work)).toBe("codex-2");
    expect(offered(unread(work))).toBeUndefined();
    expect(offered(health(work, { status: "credits_active" }))).toBeUndefined();
    expect(offered(keyed(work))).toBeUndefined();
  });
});
