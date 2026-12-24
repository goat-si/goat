// @vitest-environment jsdom
// The synced main bot on another machine (Auto-Hub: this desktop is a secondary, the bot answers on the Hub): the bot
// chat's model picker lists the Hub's own models and changes the bot there (update_bot naming the Hub, host_status
// remoteBots), Switch now stops the Hub's run there first, the Hub roster is read again after the change, and the picker
// stays locked with its reason when this host cannot forward update_bot or the Hub cannot be reached.
import { act, createElement } from "react";
import { beforeAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ModelPicker as DeferredModelPicker } from "../providers/deferredModelPicker.ts";

vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: { readonly data: ReadonlyArray<unknown>; readonly renderItem: (info: { readonly item: unknown; readonly index: number }) => unknown }) => {
    const { createElement: h, Fragment } = require("react");
    return h("div", { "data-mock-legend-list": "" }, props.data.map((item, index) => h(Fragment, { key: String(index) }, props.renderItem({ item, index }))));
  },
}));

import { BotChat } from "../app/BotChat.tsx";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import type { BotProfile, ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { __resetFavoritesCacheForTests } from "../providers/favorites.ts";
import { MACHINE_PROVIDERS_RETRY_MS } from "../providers/machineProviders.ts";
import type { ServerProviderEntry } from "../providers/wire.ts";
import { botRow, connectedClient, installTimelineDomShims, makeBotCard, mountWithHost, type BotChatTestTransport } from "./botChatTestHarness.tsx";
import { poolMainReaderFor, poolMainRows } from "./poolMainBot.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const HUB = { nodeId: "m-hub", name: "Hub Mac" };
const THREAD = "thr-hub-main";
let teardown: Array<() => void> = [];
const origScrollIntoView = HTMLElement.prototype.scrollIntoView;

beforeEach(() => {
  setWebLocaleForTest("en");
  localStorage.removeItem("goat2.favoriteModels");
  __resetFavoritesCacheForTests();
  HTMLElement.prototype.scrollIntoView = vi.fn();
});
afterEach(() => {
  for (const fn of teardown.reverse()) fn();
  teardown = [];
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  HTMLElement.prototype.scrollIntoView = origScrollIntoView;
});

async function flush() {
  await act(async () => {
    for (let i = 0; i < 10; i += 1) await Promise.resolve();
  });
}

/** The Hub's own catalog (Claude signed in there, so a cross-provider switch is offered). */
function hubCatalog(): ServerProviderEntry[] {
  return demoProviderEntries("2026-11-30T11:55:00.000Z").map((entry): ServerProviderEntry => {
    if (entry.instanceId !== "claudeAgent") return entry;
    const { message: _signInHint, ...probe } = entry.probe;
    return { ...entry, probe: { ...probe, status: "ready", auth: { status: "authenticated" } } };
  });
}

const sentOf = <T extends ClientFrame["type"]>(transport: BotChatTestTransport, type: T) =>
  transport.sent.filter((f): f is Extract<ClientFrame, { type: T }> => f.type === type);

function reply(transport: BotChatTestTransport, reqId: string, value: Record<string, unknown>) {
  act(() => transport.emit({ type: "command_result", reqId, ok: true, value } as unknown as HostFrame));
}

function refuse(transport: BotChatTestTransport, reqId: string, reason: string, message: string) {
  act(() => transport.emit({ type: "command_result", reqId, ok: false, error: { code: "unavailable", reason, message, retryable: true } } as unknown as HostFrame));
}

const hubProfile = (patch: Partial<BotProfile> = {}): BotProfile => ({
  botId: "goat", name: "GOAT", purpose: "Your main bot", face: { shape: "round", color: "zinc", goat: false },
  role: "main", sessionThreadId: THREAD, defaultModelSelection: { instanceId: "codex", model: "gpt-6.1-sol" }, ...patch,
} as BotProfile);

/** A secondary whose Pool main answers on the Hub: the real reader and BotChat, the Hub's model list answered. */
async function openHubBot(options: { readonly card?: Partial<ThreadCard>; readonly catalog?: "ok" | "offline"; readonly hub?: ReturnType<typeof hubCatalog> } = {}) {
  teardown.push(installTimelineDomShims());
  const card = makeBotCard(THREAD, { botId: "goat", machine: HUB, engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" }, runtimeMode: "full-access", cwd: "/repo" }, ...options.card });
  const { transport, client } = connectedClient(card);
  teardown.push(() => client.close());
  const reader = poolMainReaderFor(client);
  teardown.push(reader.subscribe(() => {}));
  const status = sentOf(transport, "subscribe_host_status")[0]!;
  transport.emit({ type: "host_status", subId: status.subId, remoteBots: true, remoteThreadCommands: true, poolMain: { nodeId: HUB.nodeId, botId: "goat" } } as unknown as HostFrame);
  const read = sentOf(transport, "list_bots")[0]!;
  reply(transport, read.reqId, { bots: [hubProfile()] });
  await flush();
  const row = poolMainRows(client.getSnapshot().state.cards, reader.get()!)[0]!;
  const mounted = mountWithHost(client, createElement(BotChat, { bot: row, onOpenTask: vi.fn() }));
  teardown.push(mounted.unmount);
  await flush();
  const options_ = sentOf(transport, "get_machine_new_thread_options");
  expect(options_).toEqual([expect.objectContaining({ machine: expect.objectContaining({ nodeId: HUB.nodeId }) })]);
  if (options.catalog === "offline") refuse(transport, options_[0]!.reqId, "remote_unreachable", "Hub Mac is offline or unreachable");
  else reply(transport, options_[0]!.reqId, { machineNewThreadOptions: { providers: options.hub ?? hubCatalog(), projects: [], worktreeProjectIds: [] } });
  await flush();
  return { transport, client, host: mounted.host };
}

const trigger = (host: HTMLElement) => host.querySelector<HTMLButtonElement>("[data-goat2-composer] button[data-model-chip-trigger]")
  ?? host.querySelector<HTMLButtonElement>("button[data-model-chip-trigger]");

function pickRow(name: string, tab: string) {
  act(() => document.querySelector<HTMLButtonElement>(`button[aria-label="${tab}"]`)?.click());
  const row = [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]")].find((b) => b.textContent?.includes(name));
  if (!row) throw new Error("no model row " + name);
  act(() => row.click());
}

beforeAll(() => DeferredModelPicker.preload()); // The picker panel is its own chunk: loaded first, as the idle preload does.
describe("BotChat model picker for the Hub's bot on another machine", () => {
  it("offers the auto-compact window of the Hub's Claude account, never of this machine's entry with the same id", async () => {
    const claude = { ...hubCatalog()[0]!, instanceId: "work", driver: "claudeAgent" };
    const { host } = await openHubBot({
      card: { engine: { providerInstanceId: "work", modelSelection: { instanceId: "work", model: "claude-opus-5-6" }, runtimeMode: "full-access", cwd: "/repo" } as ThreadCard["engine"] },
      hub: [claude],
    });
    act(() => host.querySelector<HTMLButtonElement>("[data-context-usage-btn]")!.click());
    expect(document.querySelector("[data-context-auto-compact]")).not.toBeNull();
  });

  it("lists the Hub's models, changes the bot there with update_bot naming the Hub, and reads the Hub roster again", async () => {
    const { transport, host } = await openHubBot();
    const chip = trigger(host);
    expect(chip?.disabled).toBe(false);
    act(() => chip!.click());
    pickRow("GPT-6.1 Terra", "Codex");
    await flush();
    const updates = sentOf(transport, "update_bot");
    expect(updates).toEqual([expect.objectContaining({
      botId: "goat",
      machine: expect.objectContaining({ nodeId: HUB.nodeId }),
      defaultModelSelection: expect.objectContaining({ instanceId: "codex", model: "gpt-6.1-terra" }),
    })]);
    expect(sentOf(transport, "list_bots")).toHaveLength(1);
    reply(transport, updates[0]!.reqId, { botId: "goat", threadId: THREAD, bot: hubProfile({ defaultModelSelection: { instanceId: "codex", model: "gpt-6.1-terra" } }) });
    await flush();
    // The Hub's answer shows at once, and the roster that holds the Hub's profile is read again.
    expect(trigger(host)?.textContent).toContain("Terra");
    const reads = sentOf(transport, "list_bots");
    expect(reads).toHaveLength(2);
    expect(reads[1]).toMatchObject({ machine: { nodeId: HUB.nodeId } });
  });

  it("Switch now during a run stops the Hub's run there, then changes the bot there", async () => {
    const { transport, host } = await openHubBot({ card: { status: "running", activeRun: { runId: "r-1", startedAt: "2026-11-30T00:00:00Z" } } as Partial<ThreadCard> });
    act(() => trigger(host)!.click());
    pickRow("Claude Opus 5.5", "Claude");
    await flush();
    // A cross-provider pick waits for the turn: nothing reaches either machine yet.
    expect(sentOf(transport, "update_bot")).toHaveLength(0);
    expect(sentOf(transport, "stop_thread")).toHaveLength(0);
    const now = host.querySelector<HTMLButtonElement>("[data-deferred-switch-now]");
    expect(now).not.toBeNull();
    act(() => now!.click());
    await flush();
    const stops = sentOf(transport, "stop_thread");
    expect(stops).toEqual([expect.objectContaining({ threadId: THREAD, machine: expect.objectContaining({ nodeId: HUB.nodeId }) })]);
    expect(sentOf(transport, "update_bot")).toHaveLength(0);
    reply(transport, stops[0]!.reqId, {});
    await flush();
    expect(sentOf(transport, "update_bot")).toEqual([expect.objectContaining({
      botId: "goat",
      machine: expect.objectContaining({ nodeId: HUB.nodeId }),
      defaultModelSelection: expect.objectContaining({ instanceId: "claudeAgent", model: "claude-opus-5-5" }),
    })]);
  });

  it("stays locked with the Hub's refusal while its models cannot be read, sends nothing, and unlocks once it answers", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    teardown.push(() => vi.useRealTimers());
    const { transport, host } = await openHubBot({ catalog: "offline" });
    const chip = trigger(host);
    expect(chip?.disabled).toBe(true);
    act(() => chip!.click());
    expect(document.querySelector("[data-model-chip-popup]")).toBeNull();
    expect(sentOf(transport, "update_bot")).toHaveLength(0);
    // The Hub is back: the list is read again and the picker unlocks without a reconnect.
    act(() => { vi.advanceTimersByTime(MACHINE_PROVIDERS_RETRY_MS); });
    const reads = sentOf(transport, "get_machine_new_thread_options");
    expect(reads).toHaveLength(2);
    reply(transport, reads[1]!.reqId, { machineNewThreadOptions: { providers: hubCatalog(), projects: [], worktreeProjectIds: [] } });
    await flush();
    expect(trigger(host)?.disabled).toBe(false);
  });

  it("stays locked when this host does not forward update_bot (no host_status.remoteBots): never changes a same-id local bot", async () => {
    teardown.push(installTimelineDomShims());
    const card = makeBotCard(THREAD, { machine: HUB });
    const { transport, client } = connectedClient(card);
    teardown.push(() => client.close());
    const status = sentOf(transport, "subscribe_host_status")[0]!;
    transport.emit({ type: "host_status", subId: status.subId, remoteThreadCommands: true } as unknown as HostFrame);
    const mounted = mountWithHost(client, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn() }));
    teardown.push(mounted.unmount);
    await flush();
    const options = sentOf(transport, "get_machine_new_thread_options")[0]!;
    reply(transport, options.reqId, { machineNewThreadOptions: { providers: hubCatalog(), projects: [], worktreeProjectIds: [] } });
    await flush();
    expect(trigger(mounted.host)?.disabled).toBe(true);
    expect(sentOf(transport, "update_bot")).toHaveLength(0);
  });
});
