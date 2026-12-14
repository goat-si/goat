// W2-Pool Step 3: rows outside the workspace follow the Pool's main bot on another desktop (host_status.poolMain). The
// tray's main row is that bot (with its machine), opening it lands in the Bot home as the main bot, a notification of
// its session thread opens there and counts as on screen there, and the tray shows the failover line. With the Pool off
// (no Pool main, no failover) every output is what it was.
import { describe, expect, it } from "vitest";
import type { BotProfile, PoolFailoverNotice, ThreadCard } from "@goat2/contracts-rs";
import { emptyState, type HostState } from "../host/store.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { BotChatTestTransport, makeBotCard } from "../bot-home/botChatTestHarness.tsx";
import { poolMainReaderFor, type PoolMain } from "../bot-home/poolMainBot.ts";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { HostFrame } from "../host/wire.ts";
import { openThreadPatch } from "../notifications/openThreadPatch.ts";
import { threadsOnScreen } from "../notifications/ThreadNotifications.tsx";
import type { UiState } from "../ui-state/uiState.ts";
import { deriveTrayMenu, routeTrayAction, trayPoolNotice } from "./trayMenuFeed.ts";

const HOME = { nodeId: "m-home", name: "Home Mac" };

function profile(patch: Partial<BotProfile> = {}): BotProfile {
  return {
    botId: "goat",
    name: "GOAT",
    purpose: "Your main bot",
    face: { shape: "goat", color: "#0169CC", goat: false },
    role: "main",
    sessionThreadId: "thr-home-main",
    ...patch,
  } as BotProfile;
}

const MAIN: PoolMain = { machine: { nodeId: HOME.nodeId, name: HOME.nodeId }, profile: profile() };
const HOME_KEY = threadKey("thr-home-main", HOME);

/** A travel desktop in a Pool: its former main archived, the home main's session card in its remote cards. */
function travel(): HostState {
  const archived = profile({ name: "GOAT archive", role: "member", sessionThreadId: "thr-local", archivedAt: "2026-12-10T00:00:00Z" });
  return {
    ...emptyState(),
    bots: { goat: archived },
    cards: {
      "thr-local": makeBotCard("thr-local", { botId: "goat" }),
      [HOME_KEY]: makeBotCard("thr-home-main", { botId: "goat", machine: HOME }),
    },
  };
}

/** A desktop with the Pool off: its own main bot. */
function standalone(): HostState {
  return { ...emptyState(), bots: { goat: profile({ sessionThreadId: "thr-local" }) }, cards: { "thr-local": makeBotCard("thr-local", { botId: "goat" }) } };
}

const cardsOf = (state: HostState) => Object.values(state.cards).filter((c): c is ThreadCard => c !== undefined);
const ui = (patch: Partial<UiState>) => ({ mode: "bots", botId: null, panelOpen: false, panelThreadId: null, splitThreadId: null, ...patch }) as unknown as UiState;

describe("tray rows", () => {
  it("make the Pool main on another desktop the tray's main bot, keyed on its machine and named by it", () => {
    const state = travel();
    const menu = deriveTrayMenu(cardsOf(state), 0, { bots: state.bots, poolMain: MAIN });
    expect(menu.bots?.[0]).toEqual({ botId: "goat", threadId: HOME_KEY, name: "GOAT", role: "main", machine: "Home Mac" });
    expect(menu.bots?.filter((b) => b.botId === "goat")).toHaveLength(1);
  });

  it("show the failover line, worded with the machines' names", () => {
    const state = travel();
    const notice: PoolFailoverNotice = { id: "m-home:4", sleepingMachine: "m-home", answeredBy: "m-travel" };
    const line = trayPoolNotice(notice, cardsOf(state));
    expect(line).toBe("Home Mac asleep · m-travel answers");
    expect(deriveTrayMenu(cardsOf(state), 0, { bots: state.bots, poolNotice: line }).poolNotice).toBe(line);
    expect(trayPoolNotice({ id: "m-home:5", sleepingMachine: "m-home" }, cardsOf(state))).toBe("Home Mac asleep · main bot waits");
    expect(trayPoolNotice(null, cardsOf(state))).toBeNull();
  });

  it("Pool off: the menu is exactly what it was without the Pool options", () => {
    const state = standalone();
    const before = deriveTrayMenu(cardsOf(state), 1, { bots: state.bots });
    expect(deriveTrayMenu(cardsOf(state), 1, { bots: state.bots, poolMain: null, poolNotice: null })).toEqual(before);
    expect(before.bots?.[0]).toEqual({ botId: "goat", threadId: "thr-local", name: "GOAT", role: "main" });
    expect("poolNotice" in before).toBe(false);
  });
});

describe("opening and notifications", () => {
  it("open the Pool main's session thread in the Bot home as the main bot", () => {
    const state = travel();
    expect(openThreadPatch(HOME_KEY, state, MAIN)).toEqual({ mode: "bots", botId: "goat", panelThreadId: null });
    // Without the Pool main it stays a remote thread, as before.
    expect(openThreadPatch(HOME_KEY, state)).toEqual({ mode: "threads", threadId: HOME_KEY });
    // The remote owner takes precedence even before the old main is archived.
    const ownMain = { ...state, bots: { goat: profile({ sessionThreadId: "thr-local" }) } };
    expect(openThreadPatch(HOME_KEY, ownMain, MAIN)).toEqual({ mode: "bots", botId: "goat", panelThreadId: null });
  });

  it("route a tray open-thread of the Pool main's thread to the Bot home once the shared reader knows the main", async () => {
    const state = travel();
    let patch: Partial<UiState> | null = null;
    const store = { set: (p: Partial<UiState>) => { patch = p; } } as unknown as Parameters<typeof routeTrayAction>[1];
    const transport = new BotChatTestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const tray = { getSnapshot: () => ({ ...client.getSnapshot(), state }), watchHostStatus: client.watchHostStatus.bind(client), command: client.command.bind(client) };
    const route = () => routeTrayAction({ kind: "open-thread", threadId: HOME_KEY }, store, tray as unknown as Parameters<typeof routeTrayAction>[2]);
    const stop = poolMainReaderFor(tray).subscribe(() => {});
    route();
    expect(patch).toEqual({ mode: "threads", threadId: HOME_KEY });

    const sub = transport.sent.find((f) => f.type === "subscribe_host_status");
    if (sub?.type !== "subscribe_host_status") throw new Error("no host_status subscription");
    transport.emit({ type: "host_status", subId: sub.subId, remoteBots: true, poolMain: { botId: "goat", nodeId: HOME.nodeId } } as unknown as HostFrame);
    const read = transport.sent.find((f) => f.type === "list_bots");
    if (read?.type !== "list_bots") throw new Error("no list_bots");
    transport.emit({ type: "command_result", reqId: read.reqId, ok: true, value: { bots: [profile()] } } as unknown as HostFrame);
    await new Promise<void>((resolve) => queueMicrotask(resolve));
    route();
    expect(patch).toEqual({ mode: "bots", botId: "goat", panelThreadId: null });
    stop();
  });

  it("count the Pool main's thread as on screen in the Bot home under its machine-scoped key", () => {
    const state = travel();
    expect(threadsOnScreen(ui({ botId: "goat" }), state, MAIN)).toEqual([HOME_KEY]);
    // A bot id with no row falls back to the main row, which is the Pool main here.
    expect(threadsOnScreen(ui({ botId: "gone" }), state, MAIN)).toEqual([HOME_KEY]);
  });

  it("Pool off: what is on screen and where a thread opens are unchanged", () => {
    const state = standalone();
    expect(threadsOnScreen(ui({ botId: "goat" }), state, null)).toEqual(threadsOnScreen(ui({ botId: "goat" }), state));
    expect(threadsOnScreen(ui({ botId: "goat" }), state)).toEqual(["thr-local"]);
    expect(openThreadPatch("thr-local", state, null)).toEqual(openThreadPatch("thr-local", state));
  });
});

it("routes only the Hub's member, ignoring a stale local member and a colliding third peer", () => {
  const state = standalone();
  const ops = profile({ botId: "ops", role: "member", name: "Hub Ops", sessionThreadId: "ops-chat" });
  const main = { ...MAIN, members: [ops] };
  state.bots.ops = { ...ops, name: "Stale Ops" };
  const key = threadKey("ops-chat", HOME);
  const third = { nodeId: "third", name: "Elsewhere" };
  const peer = threadKey("ops-chat", third);
  state.cards["ops-chat"] = makeBotCard("ops-chat", { botId: "ops" });
  state.cards[HOME_KEY] = makeBotCard("thr-home-main", { botId: "goat", machine: HOME });
  state.cards[key] = makeBotCard("ops-chat", { botId: "ops", machine: HOME });
  state.cards[peer] = makeBotCard("ops-chat", { botId: "ops", machine: third });
  expect(deriveTrayMenu(cardsOf(state), 0, { bots: state.bots, pinnedBotIds: ["ops"], poolMain: main }).bots).toContainEqual({ botId: "ops", name: "Hub Ops", pinned: true, role: "member", threadId: key, machine: HOME.name });
  expect(openThreadPatch(key, state, main)).toEqual({ mode: "bots", botId: "ops", panelThreadId: null });
  for (const threadId of [peer, "ops-chat"]) expect(openThreadPatch(threadId, state, main)).toEqual({ mode: "threads", threadId });
  expect(threadsOnScreen(ui({ botId: "ops" }), state, main)).toEqual([key]);
});
