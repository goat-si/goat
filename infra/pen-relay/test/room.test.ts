import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { CloseCode } from "@goat2/pen-protocol/wire";
import type { Env } from "../src/limits.ts";
import { Room } from "../src/room.ts";
import { STATE_KEY, type StandbyState } from "../src/standbyGate.ts";

const NODE_ID = "a".repeat(26);
const NOW = Date.UTC(2027, 0, 15, 12);

/** The server half of a WebSocketPair, as far as a Room uses it. */
class FakeSocket {
  readyState = 1;
  accepted = false;
  closedWith: number | null = null;
  private attachment: unknown = null;
  accept() {
    this.accepted = true;
  }
  send() {}
  close(code: number) {
    this.closedWith = code;
    this.readyState = 2;
  }
  serializeAttachment(value: unknown) {
    this.attachment = structuredClone(value);
  }
  deserializeAttachment() {
    return structuredClone(this.attachment);
  }
}

/** A Room over in-memory state, and the sockets it handed to the Hibernation API. */
function makeRoom(env: Partial<Env> = {}) {
  const hibernatable: Array<{ ws: FakeSocket; tags: Array<string> }> = [];
  const kv = new Map<string, unknown>();
  let alarm: number | null = null;
  const ctx = {
    acceptWebSocket: (ws: FakeSocket, tags: Array<string> = []) =>
      void hibernatable.push({ ws, tags }),
    getWebSockets: (tag?: string) =>
      hibernatable.filter((s) => tag === undefined || s.tags.includes(tag)).map((s) => s.ws),
    setWebSocketAutoResponse: () => {},
    getWebSocketAutoResponseTimestamp: () => null,
    waitUntil: () => {},
    storage: {
      getAlarm: async () => alarm,
      setAlarm: async (at: number) => void (alarm = at),
      kv: { get: (key: string) => kv.get(key), put: (key: string, value: unknown) => kv.set(key, value) },
      sql: { exec: () => ({ toArray: () => [] }) },
    },
  };
  const room = new Room(ctx as unknown as DurableObjectState, env as Env);
  /** Runs the alarm as the runtime does: it is no longer set while the handler runs. */
  const fire = async () => {
    alarm = null;
    await room.alarm();
  };
  return { room, hibernatable, alarm: () => alarm, fire };
}

const dial = (room: Room, kind: "node" | "client") =>
  room.fetch(new Request(`https://relay.example/v1/${kind}/${NODE_ID}`));

/** Marks the newest uplink authenticated, as a correct challenge answer does. */
function authenticate(ws: FakeSocket) {
  ws.serializeAttachment({
    ...(ws.deserializeAttachment() as object),
    authed: true,
    deadline: 0,
    challenge: "",
  });
}

const pairs: Array<FakeSocket> = [];

beforeEach(() => {
  vi.useFakeTimers({ now: NOW });
  pairs.length = 0;
  vi.stubGlobal(
    "WebSocketPair",
    class {
      0 = new FakeSocket();
      1 = new FakeSocket();
      constructor() {
        pairs.push(this[1]);
      }
    },
  );
  vi.stubGlobal("WebSocketRequestResponsePair", class {});
  // Node's Response refuses status 101.
  vi.stubGlobal(
    "Response",
    class {
      readonly status: number;
      constructor(_body: unknown, init: { status: number }) {
        this.status = init.status;
      }
    },
  );
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("Room refusing a client whose node is offline", () => {
  it("hands the socket to the Hibernation API before closing it 4404, so an unfinished close cannot keep the Room in memory", async () => {
    const { room, hibernatable } = makeRoom();
    expect((await dial(room, "client")).status).toBe(101);
    const server = pairs[0]!;
    expect(server.accepted).toBe(false);
    expect(hibernatable.map((s) => s.ws)).toEqual([server]);
    expect(server.closedWith).toBe(CloseCode.Offline);
  });

  it("ignores later events of the refused socket and never counts it as a session", async () => {
    const { room, hibernatable, alarm, fire } = makeRoom();
    await dial(room, "client");
    const refused = hibernatable[0]!.ws as unknown as WebSocket;
    await room.webSocketMessage(refused, "ping?");
    await room.webSocketClose(refused, 1006);
    await fire();
    expect(hibernatable[0]!.ws.closedWith).toBe(CloseCode.Offline);
    expect(alarm()).toBeNull();
  });
});

describe("Room sockets that outlive the standby gate", () => {
  const closedState: StandbyState = {
    checkedAtMs: NOW,
    primaryHealthy: false,
    consecutiveFailures: 90,
    gateOpen: false,
    gateClosedAtMs: NOW,
    outageActiveMinutes: 79,
    monthKey: "2027-01",
    estimatedGbSecondsUsed: 303_360,
    budgetTripped: true,
  };

  async function roomWithSession(stored: () => Promise<string | null>, env: Partial<Env> = {}) {
    const made = makeRoom({
      STANDBY_GATE_ENABLED: "true",
      STANDBY_STATE: {
        get: (key: string) => (key === STATE_KEY ? stored() : Promise.resolve(null)),
      } as unknown as KVNamespace,
      ...env,
    });
    await dial(made.room, "node");
    authenticate(pairs[0]!);
    await dial(made.room, "client");
    return { ...made, uplink: pairs[0]!, client: pairs[1]! };
  }

  it("close 1013 on the next alarm once the outage budget is reached, and leave no alarm behind", async () => {
    const { fire, alarm, uplink, client } = await roomWithSession(async () =>
      JSON.stringify(closedState),
    );
    await fire();
    expect([uplink.closedWith, client.closedWith]).toEqual([1013, 1013]);
    expect(alarm()).toBeNull();
  });

  it("close 1013 when the primary has been back for five minutes, and stay open until then", async () => {
    let closedAt = NOW - 4 * 60_000;
    const { fire, uplink, client } = await roomWithSession(async () =>
      JSON.stringify({
        ...closedState,
        primaryHealthy: true,
        consecutiveFailures: 0,
        budgetTripped: false,
        estimatedGbSecondsUsed: 3840,
        gateClosedAtMs: closedAt,
      }),
    );
    await fire();
    expect([uplink.closedWith, client.closedWith]).toEqual([null, null]);
    closedAt = NOW - 5 * 60_000;
    await fire();
    expect([uplink.closedWith, client.closedWith]).toEqual([1013, 1013]);
  });

  it("stay open when the gate state cannot be read, is missing or is stale: only a definite closed state ends sessions", async () => {
    for (const stored of [
      async () => null,
      async () => "{",
      async () => JSON.stringify({ ...closedState, checkedAtMs: NOW - 4 * 60_000 }),
      async () => Promise.reject(new Error("KV unavailable")),
    ]) {
      pairs.length = 0;
      const { fire, uplink, client } = await roomWithSession(stored);
      await fire();
      expect([uplink.closedWith, client.closedWith]).toEqual([null, null]);
    }
  });

  it("stay open in standalone mode whatever the state says", async () => {
    const { fire, uplink } = await roomWithSession(async () => JSON.stringify(closedState), {
      STANDBY_GATE_ENABLED: "false",
    });
    await fire();
    expect(uplink.closedWith).toBeNull();
  });
});
