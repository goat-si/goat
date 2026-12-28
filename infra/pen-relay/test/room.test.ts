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
  pingedAt: number | null = null;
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
function makeRoom(env: Partial<Env> = {}, totalsWrittenAt?: number) {
  const hibernatable: Array<{ ws: FakeSocket; tags: Array<string> }> = [];
  const kv = new Map<string, unknown>();
  const trafficRows: Array<Array<unknown>> = [];
  const stored = { to_node: 0, from_node: 0, sessions: 0, unanswered: 0, since: 0, at: totalsWrittenAt };
  let alarm: number | null = null;
  const ctx = {
    acceptWebSocket: (ws: FakeSocket, tags: Array<string> = []) =>
      void hibernatable.push({ ws, tags }),
    getWebSockets: (tag?: string) =>
      hibernatable.filter((s) => tag === undefined || s.tags.includes(tag)).map((s) => s.ws),
    setWebSocketAutoResponse: () => {},
    getWebSocketAutoResponseTimestamp: (ws: FakeSocket) =>
      ws.pingedAt === null ? null : new Date(ws.pingedAt),
    waitUntil: () => {},
    storage: {
      getAlarm: async () => alarm,
      setAlarm: async (at: number) => void (alarm = at),
      kv: { get: (key: string) => kv.get(key), put: (key: string, value: unknown) => kv.set(key, value) },
      sql: {
        exec: (query: string, ...values: Array<unknown>) => {
          if (query.startsWith("INSERT INTO traffic")) trafficRows.push(values);
          const found = query.startsWith("SELECT") && totalsWrittenAt !== undefined;
          return { toArray: () => (found ? [stored] : []) };
        },
      },
    },
  };
  const room = new Room(ctx as unknown as DurableObjectState, env as Env);
  /** Runs the alarm as the runtime does: it is no longer set while the handler runs. */
  const fire = async () => {
    alarm = null;
    await room.alarm();
  };
  return { room, hibernatable, alarm: () => alarm, fire, trafficRows };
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

/** Keeps sockets clear of the idle timeout, so only the gate can end them. */
function keepAwake(...sockets: Array<FakeSocket>) {
  for (const ws of sockets) ws.pingedAt = Date.now();
}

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

  async function roomWithSession(
    stored: () => Promise<string | null>,
    env: Partial<Env> = {},
    totalsWrittenAt?: number,
  ) {
    const made = makeRoom(
      {
        STANDBY_GATE_ENABLED: "true",
        STANDBY_STATE: {
          get: (key: string) => (key === STATE_KEY ? stored() : Promise.resolve(null)),
        } as unknown as KVNamespace,
        ...env,
      },
      totalsWrittenAt,
    );
    await dial(made.room, "node");
    authenticate(pairs[0]!);
    await dial(made.room, "client");
    // Answered by the node, so no pending timeout applies.
    const client = pairs[1]!;
    client.serializeAttachment({
      ...(client.deserializeAttachment() as object),
      pending: false,
      deadline: 0,
    });
    return { ...made, uplink: pairs[0]!, client };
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

  it("stay open for a while when the gate state cannot be read, is missing or is stale, and close after 15 minutes of it", async () => {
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
      vi.setSystemTime(NOW + 14 * 60_000);
      keepAwake(uplink, client);
      await fire();
      expect([uplink.closedWith, client.closedWith]).toEqual([null, null]);
      vi.setSystemTime(NOW + 15 * 60_000);
      keepAwake(uplink, client);
      await fire();
      expect([uplink.closedWith, client.closedWith]).toEqual([1013, 1013]);
      vi.setSystemTime(NOW);
    }
  });

  it("count those 15 minutes from the last time the gate state was good, not from the connect", async () => {
    const at = (minute: number) => {
      vi.setSystemTime(NOW + minute * 60_000);
      keepAwake(uplink, client);
      return fire();
    };
    let stored: string | null = JSON.stringify({
      ...closedState,
      budgetTripped: false,
      gateOpen: true,
      gateClosedAtMs: null,
      estimatedGbSecondsUsed: 0,
      checkedAtMs: NOW + 20 * 60_000,
    });
    const { fire, uplink, client } = await roomWithSession(async () => stored);
    await at(20);
    stored = null;
    await at(34);
    expect([uplink.closedWith, client.closedWith]).toEqual([null, null]);
    await at(35);
    expect([uplink.closedWith, client.closedWith]).toEqual([1013, 1013]);
  });

  it("write the traffic they carry as they close, because the Room may hibernate before the next write is due", async () => {
    const { fire, trafficRows, uplink, client } = await roomWithSession(
      async () => JSON.stringify(closedState),
      { TRAFFIC_NODES: NODE_ID },
      NOW,
    );
    uplink.serializeAttachment({
      ...(uplink.deserializeAttachment() as object),
      carry: { toNode: 5, fromNode: 6, sessions: 1, unanswered: 0 },
    });
    client.serializeAttachment({
      ...(client.deserializeAttachment() as object),
      toNode: 10,
      fromNode: 20,
    });
    await fire();
    // to_node, from_node, sessions, unanswered of the last row written.
    expect(trafficRows.at(-1)?.slice(0, 4)).toEqual([15, 26, 2, 0]);
  });

  it("a new client does not extend those 15 minutes", async () => {
    const { room, fire, uplink, client } = await roomWithSession(async () => null);
    vi.setSystemTime(NOW + 14 * 60_000);
    await dial(room, "client");
    vi.setSystemTime(NOW + 15 * 60_000);
    keepAwake(uplink, client);
    await fire();
    expect(pairs.map((ws) => ws.closedWith)).toEqual([1013, 1013, 1013]);
  });

  it("stay open in standalone mode whatever the state says", async () => {
    const { fire, uplink } = await roomWithSession(async () => JSON.stringify(closedState), {
      STANDBY_GATE_ENABLED: "false",
    });
    await fire();
    expect(uplink.closedWith).toBeNull();
  });
});
