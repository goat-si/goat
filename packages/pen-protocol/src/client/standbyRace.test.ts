// Standby relays in both races on the manual clock: never dialed while a primary relay may still answer, dialed at once
// when every primary failed, and left alone for a node that was just offline there.
import { describe, expect, it } from "vite-plus/test";
import vector from "../../vectors/session.json" with { type: "json" };
import { fromHex } from "./bytes.ts";
import { generateX25519, type KeyPair, x25519PublicKey } from "./crypto.ts";
import { Kind } from "./noise.ts";
import { STANDBY_PEN_RELAYS, withStandbyRelays } from "./pairing.ts";
import {
  openSession,
  type SessionOptions,
  type StandbyBackoffStore,
  type StandbyEntry,
} from "./race.ts";
import { fakeFactory, type FakeSocket } from "./testing/fakeRelay.ts";
import { ManualClock } from "./testing/manualClock.ts";
import { respond } from "./testing/noiseResponder.ts";

const NODE = vector.responder.nodeId;
const P = "wss://primary.example";
const Q = "wss://second.example";
const S = "wss://standby.example";
const serverKey: KeyPair = (() => {
  const privateKey = fromHex(vector.responder.noisePriv);
  return { privateKey, publicKey: x25519PublicKey(privateKey) };
})();
let seed = 1;
const random = (n: number) => new Uint8Array(n).fill(seed++ & 255);
const phone = generateX25519(random);
const psk = fromHex(vector.ikpsk2.psk);

const RACES = [
  {
    race: "handshake",
    session: { kind: Kind.Session, payload: { v: 1, stream: "service", name: "goat" } },
  },
  {
    race: "ping",
    session: { kind: Kind.Join, psk, payload: { v: 1, stream: "join", invite: "x", name: "p" } },
  },
] as const;

/** Pages of one browser: its storage outlives them, and every page opened gets its own view of it. */
function browser(session: Partial<SessionOptions> = RACES[0].session) {
  const clock = new ManualClock(1_000_000_000);
  const items = new Map<string, string>();
  const state = { full: false };
  const page = () => ({
    getItem: (key: string) => items.get(key) ?? null,
    setItem: (key: string, value: string) => {
      if (state.full) throw new Error("QuotaExceededError");
      items.set(key, value);
    },
    removeItem: (key: string) => void items.delete(key),
  });
  const open = (overrides: Partial<SessionOptions> = {}) => {
    const fake = fakeFactory();
    const result = openSession({
      relays: [P],
      standbyRelays: [S],
      standbyStore: page(),
      nodeId: NODE,
      serverNoisePub: serverKey.publicKey,
      kind: Kind.Session,
      payload: {},
      localStatic: phone,
      factory: fake.factory,
      clock,
      random,
      ...session,
      ...overrides,
    });
    // The test awaits `result` itself; until then a rejection is not an unhandled one.
    result.catch(() => undefined);
    const dials = (relay: string) => fake.sockets.filter((s) => s.url.startsWith(relay + "/"));
    return { fake, result, dials };
  };
  /** The one saved wait, in seconds from now. */
  const saved = () => {
    const entries = JSON.parse([...items.values()][0] ?? "[]") as Array<StandbyEntry>;
    return entries.map((e) => e.nextAllowedUnixSecs - clock.now() / 1000);
  };
  return { clock, items, state, page, open, saved };
}

/** The node answers over `socket`. */
async function answer(socket: FakeSocket, race: "handshake" | "ping", kind: Kind) {
  socket.open();
  await socket.whenSent(1);
  if (race === "ping") {
    socket.receive("pong");
    await socket.whenSent(2);
  }
  const message1 = socket.binarySent()[0] ?? new Uint8Array();
  const reply = respond({
    kind,
    nodeId: NODE,
    localStatic: serverKey,
    message1,
    psk: () => (kind === Kind.Join ? psk : undefined),
    random,
  });
  socket.receive(reply.message2);
}

async function offline(socket: FakeSocket) {
  socket.open();
  await socket.whenSent(1);
  socket.remoteClose(4404);
}

describe.each(RACES)("standby relays in the $race race", ({ race, session }) => {
  it("a primary that answers in 600 ms leaves the standby undialed, wherever it is listed", async () => {
    for (const relays of [[P], [S, P]]) {
      const p = browser(session);
      const t = p.open({ relays });
      p.clock.advance(600);
      await answer(t.fake.socketFor(P), race, session.kind);
      expect((await t.result).relay).toBe(P);
      p.clock.advance(20_000);
      expect(t.dials(S)).toHaveLength(0);
    }
  });

  it.each(["refused", "4404", "4429"])(
    "every primary failing (%s) hands over to the standby at once",
    async (how) => {
      const p = browser(session);
      const t = p.open({ relays: [P, Q] });
      const fail = async (socket: FakeSocket) => {
        if (how === "refused") {
          socket.remoteClose(1006);
          return;
        }
        socket.open();
        await socket.whenSent(1);
        socket.remoteClose(Number(how));
      };
      await fail(t.fake.socketFor(P));
      expect(t.dials(S)).toHaveLength(0);
      await fail(t.fake.socketFor(Q));
      const standby = await t.fake.whenSocket(3);
      expect(p.clock.now()).toBe(1_000_000_000);
      await answer(standby, race, session.kind);
      expect((await t.result).relay).toBe(S);
    },
  );

  it("a silent primary gives way after 3.5 s, not before", async () => {
    const p = browser(session);
    const t = p.open();
    p.clock.advance(3_499);
    expect(t.dials(S)).toHaveLength(0);
    p.clock.advance(1);
    expect(t.dials(S)).toHaveLength(1);
    await answer(t.fake.socketFor(S), race, session.kind);
    expect((await t.result).relay).toBe(S);
  });

  it("standby relays alone are dialed at once", async () => {
    const p = browser(session);
    const t = p.open({ relays: [] });
    await answer(t.fake.socketFor(S), race, session.kind);
    expect((await t.result).relay).toBe(S);
  });

  it("a primary 4404 does not wake the standby during its wait, a reload included, and reaching the node ends it", async () => {
    const p = browser(session);
    const first = p.open();
    await offline(first.fake.socketFor(P));
    await offline(await first.fake.whenSocket(2));
    await expect(first.result).rejects.toMatchObject({ closeCode: 4404 });

    p.clock.advance(59_999);
    const during = p.open();
    await offline(during.fake.socketFor(P));
    await expect(during.result).rejects.toMatchObject({ closeCode: 4404 });
    expect(during.dials(S)).toHaveLength(0);

    p.clock.advance(1);
    const after = p.open();
    await offline(after.fake.socketFor(P));
    await offline(await after.fake.whenSocket(2));
    await expect(after.result).rejects.toMatchObject({ closeCode: 4404 });
    expect(p.saved()).toEqual([120]);

    const back = p.open();
    await answer(back.fake.socketFor(P), race, session.kind);
    await back.result;
    expect(p.items.size).toBe(0);
  });

  it("while the primaries are down only 30 s of the wait hold", async () => {
    const p = browser(session);
    const first = p.open();
    first.fake.socketFor(P).remoteClose(1006);
    await offline(await first.fake.whenSocket(2));
    await expect(first.result).rejects.toMatchObject({ closeCode: 4404 });

    p.clock.advance(29_999);
    const early = p.open();
    early.fake.socketFor(P).remoteClose(1006);
    await expect(early.result).rejects.toMatchObject({ closeCode: 4404 });
    expect(early.dials(S)).toHaveLength(0);

    p.clock.advance(1);
    const later = p.open();
    later.fake.socketFor(P).remoteClose(1006);
    await answer(await later.fake.whenSocket(2), race, session.kind);
    expect((await later.result).relay).toBe(S);
  });
});

it("ping race: a primary that pongs and then ends the handshake 4404 counts as offline for the standby's wait", async () => {
  const p = browser(RACES[1].session);
  await seekNode(p);
  // past the 30 s that hold in an outage, inside the 60 s that hold here
  p.clock.advance(40_000);
  const t = p.open();
  const socket = t.fake.socketFor(P);
  socket.open();
  await socket.whenSent(1);
  socket.receive("pong");
  await socket.whenSent(2);
  socket.remoteClose(4404);
  await expect(t.result).rejects.toMatchObject({ closeCode: 4404 });
  expect(t.dials(S)).toHaveLength(0);
});

it("ping race: the race after a lost winner does not wait again for primaries that failed before it", async () => {
  const p = browser(RACES[1].session);
  const t = p.open({ relays: [P, Q] });
  await offline(t.fake.socketFor(P));
  const q = t.fake.socketFor(Q);
  q.open();
  await q.whenSent(1);
  q.receive("pong");
  await q.whenSent(2);
  q.remoteClose(4404);
  // P is asked once more and stays silent; the standby relay is dialed beside it.
  const again = [await t.fake.whenSocket(3), await t.fake.whenSocket(4)];
  expect(again.map((s) => s.url.split("/v1/")[0])).toEqual([P, S]);
  expect(p.clock.now()).toBe(1_000_000_000);
  await answer(t.fake.socketFor(S), "ping", Kind.Join);
  expect((await t.result).relay).toBe(S);
});

it("ping race: a standby relay that lost to a primary takes over when the primary's handshake fails", async () => {
  const p = browser(RACES[1].session);
  const t = p.open();
  p.clock.advance(3_500);
  const [primary, standby] = [t.fake.socketFor(P), t.fake.socketFor(S)];
  standby.open();
  await standby.whenSent(1);
  primary.open();
  await primary.whenSent(1);
  primary.receive("pong");
  await standby.whenClosed();
  await primary.whenSent(2);
  primary.remoteClose(4429);
  await answer(await t.fake.whenSocket(3), "ping", Kind.Join);
  expect((await t.result).relay).toBe(S);
});

/** One session to a node that is off: every relay dialed answers 4404. Whether that reached the standby relay. */
async function seekNode(p: ReturnType<typeof browser>, overrides: Partial<SessionOptions> = {}) {
  const t = p.open(overrides);
  await offline(t.fake.socketFor(P));
  // The race ends without a second socket when the node's wait holds.
  const second = await Promise.race([
    t.fake.whenSocket(2),
    t.result.then(
      () => undefined,
      () => undefined,
    ),
  ]);
  if (second !== undefined) await offline(second);
  await expect(t.result).rejects.toMatchObject({ closeCode: 4404 });
  return second !== undefined;
}

describe("the wait for a node that was offline on a standby relay", () => {
  it("doubles from a minute to an hour across reloads", async () => {
    const b = browser();
    for (const want of [60, 120, 240, 480, 960, 1920, 3600, 3600]) {
      expect(await seekNode(b)).toBe(true);
      expect(b.saved()).toEqual([want]);
      b.clock.advance(want * 1000 - 1);
      expect(await seekNode(b)).toBe(false);
      b.clock.advance(1);
    }
  });

  it("drops a 4404 older than the node's return in another tab, also after a newer dial", async () => {
    const b = browser();
    const old = b.open();
    await offline(old.fake.socketFor(P));
    const late = await old.fake.whenSocket(2);
    late.open();
    await late.whenSent(1);
    const back = b.open();
    await answer(back.fake.socketFor(P), "handshake", Kind.Session);
    await back.result;
    // The next session to the node is under way when the old 4404 arrives.
    const next = b.open();
    await offline(next.fake.socketFor(P));
    const newer = await next.fake.whenSocket(2);
    late.remoteClose(4404);
    await expect(old.result).rejects.toMatchObject({ closeCode: 4404 });
    expect(b.saved()).toEqual([0]);
    await offline(newer);
    await expect(next.result).rejects.toMatchObject({ closeCode: 4404 });
    expect(b.saved()).toEqual([60]);
  });

  it("lasts at most one wait when the clock is set back, however often the page reloads", async () => {
    const b = browser();
    await seekNode(b);
    const entries = JSON.parse([...b.items.values()][0] ?? "[]") as Array<StandbyEntry>;
    const ahead = entries.map((e) => ({
      ...e,
      nextAllowedUnixSecs: e.nextAllowedUnixSecs + 5 * 86_400,
    }));
    for (const key of b.items.keys()) b.items.set(key, JSON.stringify(ahead));
    for (let i = 0; i < 3; i++) {
      expect(await seekNode(b)).toBe(false);
      b.clock.advance(20_000);
    }
    expect(await seekNode(b)).toBe(true);
  });

  it("is bounded in a damaged or exaggerated store, and so is the number of nodes", async () => {
    const b = browser();
    await seekNode(b);
    const key = [...b.items.keys()][0] ?? "";
    b.items.set(key, "{oops");
    expect(await seekNode(b)).toBe(true);
    const entry = { peer: NODE, epoch: 1, waitSecs: 1e12, nextAllowedUnixSecs: 1e15 };
    b.items.set(key, JSON.stringify([null, { peer: "q" }, entry]));
    expect(await seekNode(b)).toBe(false);
    expect(b.saved()).toEqual([3600]);
    const many = Array.from({ length: 600 }, (_, i) => ({
      peer: "n" + i,
      epoch: i,
      waitSecs: 60,
      nextAllowedUnixSecs: b.clock.now() / 1000 + 50,
    }));
    b.items.set(key, JSON.stringify(many));
    expect(await seekNode(b)).toBe(true);
    expect(b.saved()).toHaveLength(512);
    expect(await seekNode(b)).toBe(false);
  });

  it("stays in its page, and grows there, while the storage takes no change, and never overwrites a later one", async () => {
    const b = browser();
    const standbyStore = b.page();
    b.state.full = true;
    for (const want of [60, 120]) {
      expect(await seekNode(b, { standbyStore })).toBe(true);
      b.clock.advance(want * 1000 - 1);
      expect(await seekNode(b, { standbyStore })).toBe(false);
      b.clock.advance(1);
    }
    expect(await seekNode(b, { standbyStore })).toBe(true);
    b.state.full = false;
    expect(await seekNode(b)).toBe(true);
    expect(await seekNode(b, { standbyStore })).toBe(false);
    expect(b.saved()).toEqual([60]);
  });

  it("is kept in the page without a store, and in any store it is given", async () => {
    let held: ReadonlyArray<StandbyEntry> = [];
    const own: StandbyBackoffStore = {
      load: () => held,
      save: (entries) => {
        held = entries;
        return true;
      },
    };
    for (const standbyStore of [undefined, own]) {
      const b = browser();
      expect(await seekNode(b, { standbyStore })).toBe(true);
      expect(await seekNode(b, { standbyStore })).toBe(false);
      expect(b.items.size).toBe(0);
    }
    expect(held).toMatchObject([{ peer: NODE, waitSecs: 60 }]);

    const broken = () => {
      throw new Error("no store");
    };
    const t = browser().open({ standbyStore: { load: broken, save: broken } });
    await answer(t.fake.socketFor(P), "handshake", Kind.Session);
    expect((await t.result).relay).toBe(P);
  });
});

it("a role follows the relay's origin, and no compiled relay stands by", async () => {
  expect(STANDBY_PEN_RELAYS).toEqual([]);
  expect(withStandbyRelays([P, Q])).toEqual({ relays: [P, Q], standbyRelays: [] });
  const tagged = withStandbyRelays([S, P], ["https://STANDBY.example:443/"]);
  expect(tagged).toEqual({ relays: [S, P], standbyRelays: [S] });
  const t = browser().open({ relays: [S, P], standbyRelays: ["https://STANDBY.example:443/"] });
  expect(t.fake.sockets.map((s) => s.url)).toEqual([P + "/v1/client/" + NODE]);
  await answer(t.fake.socketFor(P), "handshake", Kind.Session);
  await t.result;
});
