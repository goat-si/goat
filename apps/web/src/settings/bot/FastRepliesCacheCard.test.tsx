// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { BotProfile, ServerProviderEntry } from "@goat2/contracts-rs";
import { BotChatTestTransport, installTimelineDomShims } from "../../bot-home/botChatTestHarness.tsx";
import { HostProvider } from "../../host/HostProvider.tsx";
import { HostClient } from "../../host/client.ts";
import { demoProviderEntries } from "../../host/fakeProviders.ts";
import { memoryStorage } from "../../host/outbox.ts";
import type { HostFrame } from "../../host/wire.ts";
import { ProvidersProvider } from "../../providers/context.tsx";
import type { HostProviderPort } from "../../providers/hostProviderPort.ts";
import { FastRepliesCacheCard } from "./FastRepliesCacheCard.tsx";
import { CardCommandsProvider } from "./ui.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const remoteScope = vi.hoisted(() => ({ value: null as unknown }));
vi.mock("./RemoteBotsScope.tsx", () => ({ useRemoteBots: () => remoteScope.value }));
const capabilityCalls = vi.hoisted(() => [] as Array<[unknown, string]>);
vi.mock("../../host/hostCapabilityHook.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../host/hostCapabilityHook.ts")>();
  return {
    ...actual,
    useHostCapability: (client: Parameters<typeof actual.useHostCapability>[0], field: Parameters<typeof actual.useHostCapability>[1]) => {
      capabilityCalls.push([client ?? null, field]);
      return actual.useHostCapability(client, field);
    },
  };
});

const SCOUT: BotProfile = {
  botId: "scout", name: "Scout", purpose: "Finds things",
  face: { shape: "round", color: "slate", goat: false }, role: "member", sessionThreadId: "t-scout",
  defaultModelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
};

const providerPort = (entries: ReadonlyArray<ServerProviderEntry>): HostProviderPort => ({
  subscribe: (listener: (list: ReadonlyArray<ServerProviderEntry>) => void) => { listener(entries); return () => {}; },
  onRefused: () => () => {},
  watchState: () => () => {},
  call: vi.fn().mockResolvedValue(undefined),
}) as unknown as HostProviderPort;

let cleanup: (() => void) | null = null;
let restore: (() => void) | null = null;
beforeEach(() => { restore = installTimelineDomShims(); });
afterEach(() => { cleanup?.(); cleanup = null; restore?.(); restore = null; remoteScope.value = null; capabilityCalls.length = 0; });

async function flush() {
  await act(async () => { for (let i = 0; i < 4; i++) await new Promise((resolve) => setTimeout(resolve, 0)); });
}

async function mount(status: Record<string, unknown>, bot: BotProfile = SCOUT, entries = demoProviderEntries("2026-12-01T10:00:00.000Z")) {
  const transport = new BotChatTestTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root: Root = createRoot(host);
  act(() => root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <ProvidersProvider port={providerPort(entries)}>
        <CardCommandsProvider><FastRepliesCacheCard bot={bot} editable /></CardCommandsProvider>
      </ProvidersProvider>
    </HostProvider>,
  ));
  act(() => {
    for (const frame of transport.sent.filter((frame) => frame.type === "subscribe_host_status")) {
      if (frame.type === "subscribe_host_status") {
        transport.emit({
          type: "host_status", subId: frame.subId,
          pressure: { level: "normal" }, disk: { totalBytes: 1, freeBytes: 1 }, admission: { running: 0, starting: 0 },
          ...status,
        } as unknown as HostFrame);
      }
    }
  });
  await flush();
  cleanup = () => { act(() => root.unmount()); host.remove(); client.close(); };
  return { host, transport };
}

const card = (host: HTMLElement) => host.querySelector<HTMLElement>('[data-bot-card="fast-replies-cache"]');
const section = (host: HTMLElement, name: "fast" | "cache") => card(host)?.querySelector<HTMLElement>(`[data-economy-section="${name}"]`) ?? null;
const button = (scope: HTMLElement | null, label: string) =>
  [...(scope?.querySelectorAll<HTMLButtonElement>("button") ?? [])].find((candidate) => candidate.textContent === label);
const updates = (transport: BotChatTestTransport) => transport.sent.filter((frame) => frame.type === "update_bot");

function clickSwitch(scope: HTMLElement | null, label: string) {
  const control = scope?.querySelector<HTMLButtonElement>(`[role="switch"][aria-label="${label}"]`);
  if (!control) throw new Error("Missing switch: " + label);
  act(() => control.click());
}

describe("Settings > Bots > Advanced > Fast replies and cache (B-13)", () => {
  it.each([{}, { botTurnEconomy: false }])("stays absent and sends nothing without botTurnEconomy (%o)", async (status) => {
    const { host, transport } = await mount(status);
    expect(card(host)).toBeNull();
    expect(updates(transport)).toEqual([]);
  });

  it("stays hidden for another machine's bot, whose host support this host cannot read", async () => {
    remoteScope.value = { machine: { nodeId: "node-b", name: "Studio" }, bots: {}, loaded: true, error: null };
    const { host, transport } = await mount({ botTurnEconomy: true, botCacheKeepwarm: true });
    expect(card(host)).toBeNull();
    expect(updates(transport)).toEqual([]);
    // The card never asks the home host's capabilities for another machine's bot.
    expect(capabilityCalls.length).toBeGreaterThan(0);
    expect(capabilityCalls.every(([client]) => client === null)).toBe(true);
  });

  it("shows fast replies without the cache section until an engine serves cache requests", async () => {
    const { host } = await mount({ botTurnEconomy: true });
    expect(section(host, "fast")).not.toBeNull();
    expect(section(host, "cache")).toBeNull();
  });

  it("renders collapsed with safe defaults when the host advertises botTurnEconomy", async () => {
    const { host } = await mount({ botTurnEconomy: true, botCacheKeepwarm: true });
    expect(card(host)).not.toBeNull();
    expect(card(host)?.querySelector<HTMLDetailsElement>("details")?.open).toBe(false);
    expect(card(host)?.textContent).toContain("Fast replies off · Keepwarm off");
    expect(section(host, "fast")?.querySelector('[role="switch"][aria-label="Fast replies"]')?.getAttribute("aria-checked")).toBe("false");
    expect(section(host, "fast")?.querySelector("select")).toBeNull();
    expect([...section(host, "cache")!.querySelectorAll('[role="radio"]')].map((radio) => radio.textContent)).toEqual(["Off", "3h", "6h", "12h", "24h"]);
  });

  it("lists Automatic and only models from the bot's own provider instance", async () => {
    const entries = demoProviderEntries("2026-12-01T10:00:00.000Z").map((entry) => {
      const model = entry.probe.models[0];
      return entry.instanceId === "codex-2" && model
        ? { ...entry, probe: { ...entry.probe, models: [{ ...model, slug: "work-fast", name: "Work Fast" }] } }
        : entry;
    });
    const bot: BotProfile = { ...SCOUT, defaultModelSelection: { instanceId: "codex-2", model: "work-main" } };
    const { host } = await mount({ botTurnEconomy: true, botCacheKeepwarm: true }, bot, entries);
    clickSwitch(section(host, "fast"), "Fast replies");
    const options = [...section(host, "fast")!.querySelectorAll<HTMLOptionElement>("select option")];
    expect(options.map((option) => [option.value, option.textContent])).toEqual([["", "Automatic"], ["work-fast", "Work Fast"]]);
  });

  it("saves only fastRouting with the selected same-instance model and effort downgrade", async () => {
    const bot: BotProfile = { ...SCOUT, fastRouting: { enabled: true, fastModel: "gpt-6.1-terra" } };
    const { host, transport } = await mount({ botTurnEconomy: true, botCacheKeepwarm: true }, bot);
    const select = section(host, "fast")?.querySelector<HTMLSelectElement>("select");
    expect(select).not.toBeNull();
    act(() => {
      select!.value = "gpt-6-luna";
      select!.dispatchEvent(new Event("change", { bubbles: true }));
    });
    clickSwitch(section(host, "fast"), "Allow lower reasoning effort");
    act(() => button(section(host, "fast"), "Save")?.click());
    const sent = updates(transport).at(-1);
    expect(sent).toMatchObject({
      type: "update_bot", botId: "scout",
      fastRouting: { enabled: true, fastModel: "gpt-6-luna", allowEffortDowngrade: true },
    });
    expect(sent).not.toHaveProperty("cachePolicy");
  });

  it("maps Automatic to an absent fastModel", async () => {
    const bot: BotProfile = { ...SCOUT, fastRouting: { enabled: true, fastModel: "gpt-6.1-terra" } };
    const { host, transport } = await mount({ botTurnEconomy: true, botCacheKeepwarm: true }, bot);
    const select = section(host, "fast")?.querySelector<HTMLSelectElement>("select");
    act(() => {
      select!.value = "";
      select!.dispatchEvent(new Event("change", { bubbles: true }));
    });
    act(() => button(section(host, "fast"), "Save")?.click());
    const sent = updates(transport).at(-1) as unknown as { fastRouting: Record<string, unknown> };
    expect(sent.fastRouting).toEqual({ enabled: true, allowEffortDowngrade: false });
    expect(sent.fastRouting).not.toHaveProperty("fastModel");
  });

  it.each([
    { label: "Off", minutes: undefined },
    { label: "3h", minutes: 180 },
    { label: "6h", minutes: 360 },
    { label: "12h", minutes: 720 },
    { label: "24h", minutes: 1440 },
  ])("maps $label to $minutes and saves only cachePolicy", async ({ label, minutes }) => {
    const bot: BotProfile = { ...SCOUT, cachePolicy: { keepwarmWindowMinutes: 60, expiryCompactionEnabled: true } };
    const { host, transport } = await mount({ botTurnEconomy: true, botCacheKeepwarm: true }, bot);
    const radio = [...section(host, "cache")!.querySelectorAll<HTMLButtonElement>('[role="radio"]')].find((candidate) => candidate.textContent === label);
    act(() => radio?.click());
    act(() => button(section(host, "cache"), "Save")?.click());
    const sent = updates(transport).at(-1) as unknown as { cachePolicy: Record<string, unknown> };
    const expected = minutes === undefined ? {} : { keepwarmWindowMinutes: minutes };
    expect(sent.cachePolicy).toEqual({ ...expected, expiryCompactionEnabled: true });
    expect(sent).not.toHaveProperty("fastRouting");
    if (minutes === undefined) expect(sent.cachePolicy).not.toHaveProperty("keepwarmWindowMinutes");
  });

  it("saves the expiry-compaction switch independently of keepwarm", async () => {
    const { host, transport } = await mount({ botTurnEconomy: true, botCacheKeepwarm: true });
    clickSwitch(section(host, "cache"), "Compact before the cache expires");
    act(() => button(section(host, "cache"), "Save")?.click());
    expect(updates(transport).at(-1)).toMatchObject({
      type: "update_bot", botId: "scout", cachePolicy: { expiryCompactionEnabled: true },
    });
  });
});
