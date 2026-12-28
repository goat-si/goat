import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { CloseCode } from "@goat2/pen-protocol/wire";
import type { Env } from "../src/limits.ts";
import { Room } from "../src/room.ts";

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

