// @vitest-environment jsdom
// Settings > Bots & Channels on another machine of the fleet: with host_status.remoteBots the page lists and changes that
// machine's bots through its host (list_bots and the bot frames with machine); an older home host shows a notice for that
// machine and sends no bot frame for it.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { BotProfile, ClientFrame, FleetSnapshot, HostFrame, MachineRef } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { remoteBotsClient } from "../host/remoteBotsClient.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { RemoteBotsScope } from "./bot/RemoteBotsScope.tsx";
import { createBotChannelHostPort } from "./botChannelHostAdapter.ts";
import { BotsChannelsSettingsMain } from "./BotsChannelsSettingsPage.tsx";
import { SETTINGS_BOTS_CHANNELS_PATH } from "./SettingsMode.tsx";
import { SettingsScopeProvider } from "./settingsScope.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
window.matchMedia ??= ((query: string) => ({
  matches: false, media: query, onchange: null,
  addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {}, dispatchEvent: () => false,
})) as unknown as typeof window.matchMedia;

const MAC_A: MachineRef = { nodeId: "node-mac-a", name: "Mac A" };
const MAC_B: MachineRef = { nodeId: "node-mac-b", name: "Mac B" };
const owner = { nodeId: MAC_B.nodeId, generation: "2", rosterRevision: "3", clusterId: "pool" };
const FLEET: FleetSnapshot = {
  machines: [
    { status: { machine: MAC_A, state: "online", path: null, directRoute: null, lastSeenAt: null }, cached: false },
    { status: { machine: MAC_B, state: "online", path: "direct", directRoute: null, lastSeenAt: "2026-12-08T00:00:00.000Z" }, cached: false },
  ],
};
const flush = async () => { for (let i = 0; i < 30; i += 1) await Promise.resolve(); };

function bot(botId: string, name: string, role: "main" | "member" = "member"): BotProfile {
  return {
    botId, name, purpose: "Release notes", role, sessionThreadId: "thr_" + botId,
    face: { shape: "round", color: "#10A37F", goat: true },
    defaultModelSelection: { instanceId: "codex", model: "gpt-6" },
    createdAt: "2026-12-08T00:00:00.000Z",
  } as unknown as BotProfile;
}

/** remoteSettings null: the host has not answered yet; false: an older host. */
function makeHost(remoteBots: boolean, loseResetReply = false, remoteSettings: boolean | null = true) {
  const frameCbs = new Set<(frame: HostFrame) => void>();
  const stateCbs = new Set<(state: ConnectionState) => void>();
  const sent: ClientFrame[] = [];
  const emit = (frame: HostFrame) => { for (const cb of [...frameCbs]) cb(frame); };
  // Mac B's bots.
  const macB: BotProfile[] = [bot("bot_b_main", "Goat on Mac B", "main"), bot("bot_b_scribe", "Scribe on Mac B")];
  const reply = (reqId: string, value: Record<string, unknown>) =>
    queueMicrotask(() => emit({ type: "command_result", reqId, ok: true, value } as unknown as HostFrame));
  const transport: Transport = {
    state: "open",
    onFrame(cb) { frameCbs.add(cb); return () => frameCbs.delete(cb); },
    onState(cb) { stateCbs.add(cb); return () => stateCbs.delete(cb); },
    close() { for (const cb of stateCbs) cb("closed"); },
    send(frame: ClientFrame) {
      sent.push(frame);
      const machine = (frame as { machine?: MachineRef }).machine;
      const reqId = (frame as { reqId?: string }).reqId ?? "";
      if (frame.type === "subscribe_host_status") {
        if (remoteSettings === null) return;
        queueMicrotask(() => emit({
          type: "host_status", subId: frame.subId,
          pressure: { level: "ok", since: "2026-12-08T00:00:00.000Z", reasons: [] },
          disk: { level: "ok", availableBytes: 100_000_000_000, totalBytes: 500_000_000_000 },
          admission: { running: 0, waiting: 0, maxRuns: null },
          ...(remoteSettings ? { remoteSettings: true } : {}), botChannels: true,
          poolMain: { nodeId: MAC_B.nodeId, botId: "bot_b_main" },
          poolOwner: { v: 1, ...owner, phase: "ready", roster: { "hub/main": "bot_b_main", "hub/scribe": "bot_b_scribe" } },
          ...(remoteBots ? { remoteBots: true } : {}),
        } as unknown as HostFrame));
        return;
      }
      if (frame.type === "subscribe_fleet_summary") {
        queueMicrotask(() => emit({ type: "error", subId: frame.subId, code: "unknown_frame", message: "unknown variant `subscribe_fleet_summary`" } as unknown as HostFrame));
        return;
      }
      if (frame.type === "subscribe_fleet") {
        queueMicrotask(() => emit({ type: "fleet", subId: frame.subId, snapshot: FLEET }));
        return;
      }
      if (machine?.nodeId !== MAC_B.nodeId) return;
      if (frame.type === "bot_channel") reply(reqId, { botChannel: { kind: "connections", connections: [] } });
      if (frame.type === "reset_bot_memory") {
        if (loseResetReply) {
          loseResetReply = false;
          queueMicrotask(() => emit({ type: "command_result", reqId, ok: false,
            error: { code: "unknown_outcome", reason: "unknown_outcome", message: "Reply lost", retryable: true } }));
        } else reply(reqId, { botMemoryReset: { botId: frame.botId } });
      }
      if (frame.type === "list_bots") reply(reqId, { bots: macB });
      if (frame.type === "update_bot") {
        const target = macB.find((b) => b.botId === (frame as { botId: string }).botId);
        if (target) Object.assign(target, { name: (frame as { name?: string }).name ?? target.name });
        const runtimeMode = (frame as { runtimeMode?: string }).runtimeMode;
        if (target && runtimeMode) Object.assign(target, { runtimeMode });
        reply(reqId, { bot: target });
      }
      if (frame.type === "get_machine_new_thread_options") reply(reqId, { machineNewThreadOptions: { providers: [] } });
    },
  };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
  return { client, transport, sent, macB };
}

const mounted: Array<() => Promise<void>> = [];
afterEach(async () => { for (const end of mounted.splice(0)) await end(); });

async function mount(client: HostClient, transport: Transport, botId: string | null = null) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(createElement(HostProvider, {
      value: { client, now: () => new Date("2026-12-08T00:00:00.000Z"), send: (f: ClientFrame) => transport.send(f), transport, rawTransport: transport },
      children: createElement(SettingsScopeProvider, {
        pathname: SETTINGS_BOTS_CHANNELS_PATH, selectedMachineId: MAC_B.nodeId, onSelectMachine: () => {},
        children: createElement(BotsChannelsSettingsMain, {
          botId, channel: null, availableBots: [], onSelectBot: () => {}, onOpenChannel: () => {},
          onOpenSettings: () => {}, onBotDeleted: () => {},
        }),
      }),
    } as never));
    await flush();
  });
  await act(async () => { await flush(); });
  mounted.push(async () => { await act(async () => { root.unmount(); }); container.remove(); client.close(); });
  return container;
}

const forMacB = (sent: ClientFrame[]) => sent.filter((f) => (f as { machine?: MachineRef }).machine?.nodeId === MAC_B.nodeId);

describe("Settings > Bots & Channels on another machine", () => {
  it("loads unified channels through the selected machine", async () => {
    const { client, sent } = makeHost(true);
    await flush();
    const scoped = remoteBotsClient(client, MAC_B, () => {});
    const result = await createBotChannelHostPort(scoped).load("discord");
    client.close();
    expect(result).toEqual({ kind: "ready", connections: [] });
    expect(sent.filter((f) => f.type === "bot_channel")).toMatchObject([
      { machine: MAC_B, request: { op: "list_connections", platform: "discord" } },
    ]);
  });

  it("retries a lost reset reply with the original confirmation key and Hub owner", async () => {
    const { client, transport, sent } = makeHost(true, true);
    const container = await mount(client, transport, "bot_b_scribe");
    const reset = [...container.querySelectorAll("button")].find((button) => /reset.*memory/i.test(button.textContent ?? ""));
    await act(async () => { reset!.click(); await flush(); });
    const dialog = document.querySelector('[data-reset-bot-memory-dialog="bot_b_scribe"]');
    expect(sent.some((f) => f.type === "reset_bot_memory")).toBe(false);
    expect(document.activeElement, "the question opens on Cancel").toBe(dialog!.querySelectorAll("button")[0]);
    await act(async () => { dialog!.querySelectorAll("button")[1]!.click(); await flush(); });
    expect(dialog!.textContent).toContain("Reply lost");
    await act(async () => { dialog!.querySelectorAll("button")[1]!.click(); await flush(); });
    const resets = sent.filter((f) => f.type === "reset_bot_memory");
    const expected = { machine: MAC_B, botId: "bot_b_scribe", expectedPoolOwner: owner };
    expect(resets).toMatchObject([expected, expected]);
    expect(resets[0]!.clientRequestId).toBeTruthy();
    expect(resets[1]!.clientRequestId).toBe(resets[0]!.clientRequestId);
    expect(resets[1]!.reqId).not.toBe(resets[0]!.reqId);
  });

  it("lists Mac B's bots from this window: they come from Mac B, not from this machine", async () => {
    const { client, transport, sent } = makeHost(true);
    const container = await mount(client, transport);
    expect(container.querySelector("[data-bots-remote-unavailable]")).toBeNull();
    expect(container.querySelector("[data-bots-remote-on]")?.textContent).toContain("Mac B");
    expect(forMacB(sent).some((f) => f.type === "list_bots")).toBe(true);
    const rows = [...container.querySelectorAll("[data-bot-row]")].map((row) => row.getAttribute("data-bot-row"));
    expect(rows).toEqual(expect.arrayContaining(["bot_b_main", "bot_b_scribe"]));
  });

  it("an older home host shows a notice for Mac B and sends no bot frame for it", async () => {
    const { client, transport, sent } = makeHost(false);
    const container = await mount(client, transport);
    expect(container.querySelector("[data-bots-remote-unavailable]")?.textContent).toContain("Mac B");
    expect(container.querySelector("[data-bots-list]")).toBeNull();
    expect(forMacB(sent)).toHaveLength(0);
    const direct = await client.command({ type: "list_bots", machine: MAC_B } as never);
    expect(direct.ok).toBe(false);
    expect(direct.error?.reason).toBe("remote_outdated");
  });

  it.each([
    { state: "the selection still loads", remoteSettings: null, marker: "[data-bots-scope-pending]" },
    { state: "an older host can't open the selection", remoteSettings: false, marker: "[data-bots-scope-unavailable]" },
  ])("never shows this machine's bots in place of Mac B while $state", async ({ remoteSettings, marker }) => {
    const { client, transport, sent } = makeHost(true, false, remoteSettings);
    const container = await mount(client, transport);
    expect(container.querySelector(marker)).not.toBeNull();
    expect(container.querySelector("h1")).toBeNull();
    expect([...container.querySelectorAll("button")]).toHaveLength(0);
    expect(sent.filter((f) => f.type === "list_bots" || f.type === "bot_channel")).toHaveLength(0);
  });

  it("sets Mac B's bot runtime mode from its settings page", async () => {
    const { client, transport, sent, macB } = makeHost(true);
    const container = await mount(client, transport, "bot_b_scribe");
    const select = container.querySelector<HTMLSelectElement>('select[aria-label="Runtime mode"]');
    expect(select?.value).toBe("full-access");
    await act(async () => {
      select!.value = "auto";
      select!.dispatchEvent(new Event("change", { bubbles: true }));
      await flush();
    });
    expect(forMacB(sent).find((f) => f.type === "update_bot")).toMatchObject({ botId: "bot_b_scribe", runtimeMode: "auto", machine: MAC_B });
    expect(macB.find((b) => b.botId === "bot_b_scribe")).toMatchObject({ runtimeMode: "auto" });
  });

  it("scopes bot commands to Mac B, reads its bots again after a change, and refuses anything else here", async () => {
    const { client, transport, sent, macB } = makeHost(true);
    await flush();
    let changed = 0;
    const scoped = remoteBotsClient(client, MAC_B, () => { changed += 1; });
    const before = sent.length;
    const mismatch = await scoped.command({ type: "reset_bot_memory", machine: MAC_A, botId: "bot_b_scribe" });
    expect(mismatch.ok).toBe(false);
    const other = await scoped.command({ type: "start_thread", text: "hi" } as never);
    expect(other.ok).toBe(false);
    expect(sent.length).toBe(before);
    const res = await scoped.command({ type: "update_bot", botId: "bot_b_scribe", name: "Scribe 2" } as never);
    expect(res.ok).toBe(true);
    expect(sent.slice(before).find((f) => f.type === "update_bot")).toMatchObject({ machine: MAC_B });
    expect(macB.find((b) => b.botId === "bot_b_scribe")?.name).toBe("Scribe 2");
    expect(changed).toBe(1);
    client.close();
  });

  it("rebinds RemoteBotsScope to the new host client when HostProvider swaps clients", async () => {
    const hostA = makeHost(true);
    const hostB = makeHost(true);
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    mounted.push(async () => {
      await act(async () => { root.unmount(); });
      container.remove();
      hostA.client.close();
      hostB.client.close();
    });

    const renderHost = async (host: ReturnType<typeof makeHost>) => {
      await act(async () => {
        root.render(createElement(HostProvider, {
          value: { client: host.client, now: () => new Date("2026-12-08T00:00:00.000Z"), send: (f: ClientFrame) => host.transport.send(f), transport: host.transport, rawTransport: host.transport },
          children: createElement(RemoteBotsScope, {
            machine: MAC_B,
            children: createElement("div", { "data-remote-bots-child": "" }),
          }),
        } as never));
        await flush();
      });
    };

    await renderHost(hostA);
    expect(forMacB(hostA.sent).some((f) => f.type === "list_bots")).toBe(true);
    const sentA = forMacB(hostA.sent).filter((f) => f.type === "list_bots").length;

    await renderHost(hostB);
    expect(forMacB(hostB.sent).some((f) => f.type === "list_bots")).toBe(true);
    expect(forMacB(hostA.sent).filter((f) => f.type === "list_bots").length).toBe(sentA);
  });

  it("does not show an infinite loading state when offline on cold start", async () => {
    const frameCbs = new Set<(frame: HostFrame) => void>();
    const stateCbs = new Set<(state: ConnectionState) => void>();
    const transport: Transport = {
      state: "closed",
      onFrame(cb) { frameCbs.add(cb); return () => frameCbs.delete(cb); },
      onState(cb) { stateCbs.add(cb); cb("closed"); return () => stateCbs.delete(cb); },
      close() {},
      send() {},
    };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    mounted.push(async () => {
      await act(async () => { root.unmount(); });
      container.remove();
      client.close();
    });

    await act(async () => {
      root.render(createElement(HostProvider, {
        value: { client, now: () => new Date("2026-12-08T00:00:00.000Z"), desktop: false, build: null } as never,
        children: createElement(BotsChannelsSettingsMain, {
          botId: "bot_missing", channel: null, availableBots: [], onSelectBot: () => {}, onOpenChannel: () => {},
          onOpenSettings: () => {}, onBotDeleted: () => {},
        }),
      }));
      await flush();
    });
    expect(container.querySelector("[data-offline-banner]")).not.toBeNull();
    expect(container.querySelector("[data-bot-settings-loading]")).toBeNull();
  });

  it("defaults Settings > Bots & Channels to the Fleet Hub owner when no machine is explicitly selected (#6827)", async () => {
    const { client, transport, sent } = makeHost(true);
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    mounted.push(async () => {
      await act(async () => { root.unmount(); });
      container.remove();
      client.close();
    });
    await act(async () => {
      root.render(createElement(HostProvider, {
        value: { client, now: () => new Date("2026-12-08T00:00:00.000Z"), send: (f: ClientFrame) => transport.send(f), transport, rawTransport: transport },
        children: createElement(SettingsScopeProvider, {
          pathname: SETTINGS_BOTS_CHANNELS_PATH, selectedMachineId: null, onSelectMachine: () => {},
          children: createElement(BotsChannelsSettingsMain, {
            botId: null, channel: null, availableBots: [], onSelectBot: () => {}, onOpenChannel: () => {},
            onOpenSettings: () => {}, onBotDeleted: () => {},
          }),
        }),
      } as never));
      await flush();
    });
    await act(async () => { await flush(); });
    expect(container.querySelector("[data-bots-remote-on]")?.textContent).toContain("Mac B");
    expect(forMacB(sent).some((f) => f.type === "list_bots")).toBe(true);
  });
});
