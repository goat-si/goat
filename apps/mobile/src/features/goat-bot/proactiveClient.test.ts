import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { DEFAULT_PROACTIVE_BOT_SETTINGS, sha256HexUtf8 } from "@goat2/client";
import type { BotProfile, EnvironmentId } from "@goat2/contracts";
import { threadBotChat } from "./mobilePoolOwner";
import { attachTestSocket } from "./proactiveSocket.test-support";
import type * as Socket from "effect/socket/Socket";

let seq = 0;
vi.mock("../../lib/uuid", () => ({
  uuidv4: () => `test-id-${++seq}`,
}));

import {
  attachMobileProactiveSocket,
  getProactiveEnvState,
  hasActiveProactiveSocket,
  prepareProactiveDraftSend,
  resetProactiveClientForTests,
  runProactiveAction,
  sendProactiveDraftConfirmed,
  updateProactiveBotSettings,
  type ProactiveStatusSnapshot,
} from "./proactiveClient";

class FakeSocket implements Socket.WebSocketLike {
  readyState = 1;
  readonly sent: string[] = [];
  private readonly listeners = new Map<string, Set<(event: Socket.WebSocketEvent) => void>>();

  addEventListener(type: string, listener: (event: Socket.WebSocketEvent) => void): void {
    let set = this.listeners.get(type);
    if (!set) {
      set = new Set();
      this.listeners.set(type, set);
    }
    set.add(listener);
  }

  removeEventListener(type: string, listener: (event: Socket.WebSocketEvent) => void): void {
    this.listeners.get(type)?.delete(listener);
  }

  send(data: string | Uint8Array): void {
    this.sent.push(typeof data === "string" ? data : new TextDecoder().decode(data));
  }

  close(code = 1000, reason = ""): void {
    this.readyState = 3;
    for (const cb of this.listeners.get("close") ?? []) {
      cb({ type: "close", code, reason, wasClean: true } as Socket.WebSocketEvent);
    }
  }

  emitMessage(frame: unknown): void {
    const payload = JSON.stringify(frame);
    for (const cb of this.listeners.get("message") ?? []) {
      cb({ type: "message", data: payload } as Socket.WebSocketEvent);
    }
  }
}

const ENV_ID = "env-proactive-test" as EnvironmentId;

afterEach(() => {
  seq = 0;
  resetProactiveClientForTests();
});

describe("mobile proactiveClient", () => {
  it("never sends a command to an unadopted socket even after hello, settings and cards", async () => {
    const socket = new FakeSocket();
    attachMobileProactiveSocket(socket, ENV_ID);
    socket.emitMessage({ type: "phone_hello", environmentId: ENV_ID });
    socket.emitMessage({ type: "settings", settings: {} });
    socket.emitMessage({ type: "cards_caught_up" });
    const result = runProactiveAction(ENV_ID, { action: "get_status" });
    socket.close();
    expect(socket.sent).toHaveLength(0);
    expect(await result).toMatchObject({ ok: false, code: "not_connected" });
  });

  it("does not decode high-volume cards, replies and fleet frames again for bot settings", () => {
    const socket = new FakeSocket();
    const session = attachTestSocket(socket, ENV_ID);
    session.apply(["orchestration:read"]);
    const parse = vi.spyOn(JSON, "parse");
    try {
      for (const type of ["card_changed", "cards_changed", "thread_event", "thread_event_batch", "fleet_delta", "page"]) {
        socket.emitMessage({ type, subId: "a", rows: [{ type: "settings" }] });
      }
      expect(parse).not.toHaveBeenCalled();
      // JSON member ordering is not part of the protocol.
      socket.emitMessage({ subId: "settings", type: "settings", settings: {} });
      expect(parse).toHaveBeenCalledOnce();
    } finally {
      parse.mockRestore();
      session.retire();
    }
  });

  it("tracks phone_hello scopes, settings.proactiveBot, and live proactive_changed frames", () => {
    const socket = new FakeSocket();
    const session = attachTestSocket(socket, ENV_ID);

    expect(hasActiveProactiveSocket(ENV_ID)).toBe(false);

    session.apply(["orchestration:read", "orchestration:operate", "settings:write"]);
    expect(hasActiveProactiveSocket(ENV_ID)).toBe(true);
    expect(getProactiveEnvState(ENV_ID)).toMatchObject({
      connected: true,
      canWriteSettings: true,
      canOperate: true,
    });

    socket.emitMessage({
      type: "settings",
      subId: "sub-settings",
      settings: {
        proactiveBot: {
          ...DEFAULT_PROACTIVE_BOT_SETTINGS,
          enabled: true,
          proactivityLevel: "proactive",
        },
      },
    });
    expect(getProactiveEnvState(ENV_ID).settings).toMatchObject({
      enabled: true,
      proactivityLevel: "proactive",
    });

    const status: ProactiveStatusSnapshot = {
      enabled: true,
      paused: false,
      unreadBriefings: 1,
      pendingDrafts: 0,
      dailyTokensUsed: 120,
      dailyTokenBudget: 50_000,
      discordTokenConfigured: true,
    };
    socket.emitMessage({
      type: "proactive_changed",
      subId: "sub-cards",
      status,
    });
    expect(getProactiveEnvState(ENV_ID).status).toEqual(status);

    socket.close();
    expect(hasActiveProactiveSocket(ENV_ID)).toBe(false);
    expect(getProactiveEnvState(ENV_ID).connected).toBe(false);
  });

  it("sends proactive_action frames, binds SHA-256 on confirmed draft send, and updates settings", async () => {
    const socket = new FakeSocket();
    const session = attachTestSocket(socket, ENV_ID);
    session.apply(["orchestration:read", "orchestration:operate", "settings:write"]);

    const prepPromise = prepareProactiveDraftSend(ENV_ID, "drf_1");
    expect(socket.sent).toHaveLength(1);
    const prepSent = JSON.parse(socket.sent[0]!) as {
      type: string;
      reqId: string;
      action: { action: string; draftId: string };
    };
    expect(prepSent.type).toBe("proactive_action");
    expect(prepSent.action).toEqual({ action: "prepare_draft_send", draftId: "drf_1" });

    socket.emitMessage({
      type: "command_result",
      reqId: prepSent.reqId,
      ok: true,
      value: {
        proactive: {
          draftChallenge: {
            draftId: "drf_1",
            approvalNonce: "nonce-xyz",
            expiresAtMs: 9_999_999_999_999,
            channelId: "C123",
            threadTs: "1700.1",
          },
        },
      },
    });
    const prepResult = await prepPromise;
    expect(prepResult.ok).toBe(true);
    if (prepResult.ok) {
      expect(prepResult.data.draftChallenge?.approvalNonce).toBe("nonce-xyz");
    }

    const sendPromise = sendProactiveDraftConfirmed(ENV_ID, {
      draftId: "drf_1",
      approvalNonce: "nonce-xyz",
      expectedChannelId: "C123",
      expectedThreadTs: "1700.1",
      text: "Looks good to ship.",
    });
    const sendSent = JSON.parse(socket.sent[1]!) as {
      type: string;
      reqId: string;
      action: {
        action: string;
        draftId: string;
        approvalNonce: string;
        expectedChannelId: string;
        expectedThreadTs?: string;
        text: string;
        approvedTextSha256: string;
      };
    };
    expect(sendSent.type).toBe("proactive_action");
    expect(sendSent.action).toEqual({
      action: "send_draft",
      draftId: "drf_1",
      approvalNonce: "nonce-xyz",
      expectedChannelId: "C123",
      expectedThreadTs: "1700.1",
      text: "Looks good to ship.",
      approvedTextSha256: sha256HexUtf8("Looks good to ship."),
    });
    socket.emitMessage({
      type: "command_result",
      reqId: sendSent.reqId,
      ok: true,
      value: { proactive: {} },
    });
    expect((await sendPromise).ok).toBe(true);

    const nextSettings = {
      ...DEFAULT_PROACTIVE_BOT_SETTINGS,
      enabled: true,
      morningBriefingTime: "09:15",
    };
    const settingsPromise = updateProactiveBotSettings(ENV_ID, nextSettings);
    const settingsSent = JSON.parse(socket.sent[2]!) as {
      type: string;
      reqId: string;
      proactiveBot: unknown;
    };
    expect(settingsSent.type).toBe("update_settings");
    expect(settingsSent.proactiveBot).toEqual(nextSettings);
    socket.emitMessage({
      type: "command_result",
      reqId: settingsSent.reqId,
      ok: true,
      value: {},
    });
    expect((await settingsPromise).ok).toBe(true);
    expect(getProactiveEnvState(ENV_ID).settings?.morningBriefingTime).toBe("09:15");
  });

  it("rejects in-flight requests cleanly when the socket closes", async () => {
    const socket = new FakeSocket();
    const session = attachTestSocket(socket, ENV_ID);
    session.apply();

    const pending = runProactiveAction(ENV_ID, { action: "get_status" });
    socket.close();
    const res = await pending;
    expect(res).toEqual({
      ok: false,
      code: "connection_closed",
      message: "Connection closed before the computer answered.",
    });
  });
});

it("a secondary resolves only a live paired owner with the same applied roster", async () => {
  const { pickMobileGoatBotHomeEnvironment } = await import("./goatBotHomeMode");
  const secondary = new FakeSocket();
  const hub = new FakeSocket();
  const id = "paired-hub" as EnvironmentId;
  const entries = [ENV_ID, id].map((environmentId) => ({
    environmentId, connected: true, supportsChannelLedger: true, primary: false,
  }));
  const pick = () => pickMobileGoatBotHomeEnvironment(entries, null, ENV_ID)?.environmentId;
  const owner = { v: 1, phase: "ready", clusterId: "cluster", nodeId: "paired-hub",
    generation: "9007199254740993", rosterRevision: "2", roster: { "a/goat": "goat-b" } };
  const remote = { type: "host_status", poolOwner: owner, poolMain: { nodeId: "paired-hub", botId: "goat-b" } };
  const source = attachTestSocket(secondary, ENV_ID);
  const target = attachTestSocket(hub, id);
  try {
    source.apply();
    target.apply();
    source.status(remote);
    expect(pick()).toBeUndefined();
    target.status({ type: "host_status", poolOwner: { ...owner, rosterRevision: "1" } });
    expect(pick()).toBeUndefined();
    target.status({ type: "host_status", poolOwner: owner });
    expect(pick()).toBe(id);
    const threadId = "goat2-remote:paired-hub:home";
    const chat = () => threadBotChat(entries, ENV_ID, threadId, owner);
    const bots = [{ environmentId: ENV_ID, role: "main", state: "active",
      botId: "goat-b", sessionThreadId: threadId } as BotProfile];
    expect(chat()).toBeNull();
    source.status({ ...remote, remoteBots: true });
    const fence = chat();
    expect(fence?.accepts(bots)).toBe(true);
    target.status({ type: "host_status", poolOwner: { ...owner, rosterRevision: "3" } });
    expect(fence?.accepts(bots)).toBe(false);
    expect(chat()).toBeNull();
    target.status({ type: "host_status", poolOwner: owner });
    entries[1]!.connected = false;
    expect(pick()).toBeUndefined();
    entries[1]!.connected = true;
    for (const change of [{ phase: "preparing" }, { phase: "unavailable" }, { v: 2 }, { phase: "future" }]) {
      source.status({ ...remote, poolOwner: { ...owner, ...change } });
      expect(pick()).toBeUndefined();
    }
    source.status(remote);
    hub.close();
    expect(pick()).toBeUndefined();
  } finally {
    secondary.close();
    hub.close();
  }
});

it("ignores superseded socket frames and refuses an unpaired, denied or conflicting owner", async () => {
  const { pickMobileGoatBotHomeEnvironment } = await import("./goatBotHomeMode");
  const id = "live-hub" as EnvironmentId;
  const paired = { environmentId: id, connected: true, supportsChannelLedger: true, primary: false };
  const older = new FakeSocket();
  const active = new FakeSocket();
  const owner = {
    v: 1, phase: "ready", clusterId: "cluster", nodeId: id,
    generation: "3", rosterRevision: "1", roster: { "a/goat": "mapped" },
  };
  const ready = { type: "host_status", poolOwner: owner };
  const pick = () => pickMobileGoatBotHomeEnvironment([paired], null, id);
  const oldSession = attachTestSocket(older, id);
  const current = attachTestSocket(active, id);
  oldSession.apply();
  current.apply();
  oldSession.retire();
  try {
    current.status(ready);
    expect(pick()).toBe(paired);
    expect(pickMobileGoatBotHomeEnvironment([{ ...paired, refused: true }], null, id)).toBeNull();
    current.status({ ...ready, poolOwner: { ...owner, generation: "0" } });
    oldSession.status(ready);
    expect(pick()).toBeNull();
    current.status({ ...ready, poolMain: { nodeId: "third", botId: "mapped" } });
    expect(pick()).toBeNull();
    current.status(ready);
    older.close();
    expect(pick()).toBe(paired);
  } finally {
    active.close();
    older.close();
  }
});

it("keeps command results, grants and settings on the applied session through handover", async () => {
  const active = new FakeSocket();
  const candidate = new FakeSocket();
  const first = attachTestSocket(active, ENV_ID);
  const next = attachTestSocket(candidate, ENV_ID);
  first.apply(["orchestration:operate"]);
  candidate.emitMessage({ type: "phone_hello", environmentId: ENV_ID });
  candidate.emitMessage({ type: "settings", settings: { proactiveBot: DEFAULT_PROACTIVE_BOT_SETTINGS } });
  const pending = runProactiveAction(ENV_ID, { action: "get_status" });
  expect(active.sent).toHaveLength(1);
  expect(candidate.sent).toHaveLength(0);
  expect(getProactiveEnvState(ENV_ID).settings).toBeNull();
  const { reqId } = JSON.parse(active.sent[0]!);
  candidate.emitMessage({ type: "command_result", reqId, ok: true, value: {} });
  next.apply([]);
  first.retire();
  expect(await pending).toMatchObject({ ok: false, code: "connection_closed" });
  expect(getProactiveEnvState(ENV_ID)).toMatchObject({ connected: true, canOperate: false });
  candidate.close();
  expect(hasActiveProactiveSocket(ENV_ID)).toBe(false);
  active.close();
});
