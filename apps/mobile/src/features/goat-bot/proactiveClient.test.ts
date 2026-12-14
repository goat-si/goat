import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { DEFAULT_PROACTIVE_BOT_SETTINGS, sha256HexUtf8 } from "@goat2/client";
import type { EnvironmentId } from "@goat2/contracts";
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
  it("tracks phone_hello scopes, settings.proactiveBot, and live proactive_changed frames", () => {
    const socket = new FakeSocket();
    attachMobileProactiveSocket(socket, ENV_ID, "node-1");

    expect(hasActiveProactiveSocket(ENV_ID)).toBe(false);

    socket.emitMessage({
      type: "phone_hello",
      environmentId: ENV_ID,
      scopes: ["orchestration:read", "orchestration:operate", "settings:write"],
    });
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
    attachMobileProactiveSocket(socket, ENV_ID, "node-1");
    socket.emitMessage({
      type: "phone_hello",
      environmentId: ENV_ID,
      scopes: ["orchestration:read", "orchestration:operate", "settings:write"],
    });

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
    attachMobileProactiveSocket(socket, ENV_ID, "node-1");
    socket.emitMessage({ type: "phone_hello", environmentId: ENV_ID });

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
  attachMobileProactiveSocket(secondary, ENV_ID);
  attachMobileProactiveSocket(hub, id);
  try {
    secondary.emitMessage({ type: "phone_hello", environmentId: ENV_ID });
    hub.emitMessage({ type: "phone_hello", environmentId: id });
    secondary.emitMessage(remote);
    expect(pick()).toBeUndefined();
    hub.emitMessage({ type: "host_status", poolOwner: { ...owner, rosterRevision: "1" } });
    expect(pick()).toBeUndefined();
    hub.emitMessage({ type: "host_status", poolOwner: owner });
    expect(pick()).toBe(id);
    entries[1]!.connected = false;
    expect(pick()).toBeUndefined();
    entries[1]!.connected = true;
    for (const change of [{ phase: "preparing" }, { phase: "unavailable" }, { v: 2 }, { phase: "future" }]) {
      secondary.emitMessage({ ...remote, poolOwner: { ...owner, ...change } });
      expect(pick()).toBeUndefined();
    }
    secondary.emitMessage(remote);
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
  for (const socket of [older, active]) {
    attachMobileProactiveSocket(socket, id);
    socket.emitMessage({ type: "phone_hello", environmentId: id });
  }
  try {
    active.emitMessage(ready);
    expect(pick()).toBe(paired);
    expect(pickMobileGoatBotHomeEnvironment([{ ...paired, refused: true }], null, id)).toBeNull();
    active.emitMessage({ ...ready, poolOwner: { ...owner, generation: "0" } });
    older.emitMessage(ready);
    expect(pick()).toBeNull();
    active.emitMessage({ ...ready, poolMain: { nodeId: "third", botId: "mapped" } });
    expect(pick()).toBeNull();
    active.emitMessage(ready);
    older.close();
    expect(pick()).toBe(paired);
  } finally {
    active.close();
    older.close();
  }
});
