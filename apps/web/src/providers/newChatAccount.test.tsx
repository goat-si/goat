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
import { accountsOf, modelLimited, onDefaultAccount, type AccountView } from "./accounts.ts";
import { useProviderEntries } from "./context.tsx";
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
    for (const other of [health(work, { status: "credits_active" }), health(work, { status: "closed", closedReason: "credits_protected" }), health(work, { status: "cooldown", closedReason: "quota_exhausted" }), unread(work)]) {
      expect(firstHealthyProviderSelection([closed, other], view())).toBeNull();
    }
    expect(firstHealthyProviderSelection([closed, work], view())?.instanceId).toBe("codex-2");
    expect(firstHealthyProviderSelection([keyed(personal)], view())?.instanceId).toBe("codex");
    expect(firstHealthyProviderSelection([keyed(personal), keyed(work)], view())?.instanceId).toBe("codex");
    expect(firstHealthyProviderSelection([unread(personal)], view())?.instanceId).toBe("codex");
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

describe("before the settings arrive", () => {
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
  it("is signed in with a plan as far as the host knows, and spends no credits", () => {
    const offered = (e: ServerProviderEntry) => nextOpenAccount(accountsOf([personal, e], personal, view()), "codex", MODEL, NOW, view())?.instanceId;
    expect(offered(work)).toBe("codex-2");
    expect(offered(unread(work))).toBeUndefined();
    expect(offered(health(work, { status: "credits_active" }))).toBeUndefined();
    expect(offered(keyed(work))).toBeUndefined();
  });
});
