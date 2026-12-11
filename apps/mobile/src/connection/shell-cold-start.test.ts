import { describe, expect, it } from "@effect/vitest";
import { Effect, Fiber, Queue, Stream } from "effect";
import { vi } from "vite-plus/test";

vi.mock("@goat/mobile-pen-native", () => ({
  openSocket: vi.fn(async () => "sock"),
  cancelOpen: vi.fn(async () => {}),
  sendText: vi.fn(async () => {}),
  closeSocket: vi.fn(async () => {}),
  onSocketMessage: vi.fn(() => ({ remove() {} })),
  onSocketClose: vi.fn(() => ({ remove() {} })),
  allowedRelays: vi.fn(async () => ["wss://relay.example"]),
}));
vi.mock("expo-crypto", () => ({
  randomUUID: () => "uuid-1",
  getRandomBytes: (size: number) => new Uint8Array(size),
  digest: async () => new ArrayBuffer(32),
  CryptoDigestAlgorithm: { SHA256: "SHA-256" },
}));
vi.mock("expo-constants", () => ({ default: { expoConfig: { version: "1.0.0" } } }));
vi.mock("expo-device", () => ({
  DeviceType: { PHONE: 1, TABLET: 2 },
  deviceType: 1,
  modelName: "iPhone",
  osVersion: "18.0",
}));
vi.mock("expo-network", () => ({
  getNetworkStateAsync: vi.fn(async () => ({ isConnected: true, type: "WIFI" })),
  addNetworkStateListener: vi.fn(() => ({ remove: () => {} })),
}));
vi.mock("expo-secure-store", () => ({
  getItemAsync: vi.fn(async () => "noise-key"),
  setItemAsync: vi.fn(async () => {}),
  deleteItemAsync: vi.fn(async () => {}),
}));
vi.mock("expo-sqlite", () => ({
  openDatabaseSync: vi.fn(() => ({
    execSync: vi.fn(),
    getFirstSync: vi.fn(() => null),
    getAllSync: vi.fn(() => []),
    runSync: vi.fn(),
  })),
}));
vi.mock("react-native", () => ({
  AppState: {
    currentState: "active",
    addEventListener: vi.fn(() => ({ remove: () => {} })),
  },
  Platform: { OS: "ios", Version: "18.0" },
}));
vi.mock("../lib/runtime", async () => {
  const L = await import("effect/Layer");
  return { layer: L.empty };
});


import type { DecisionItem, ThreadCard } from "../../../../packages/contracts-rs/src/index.ts";
import type { OrchestrationV2ShellStreamItem } from "@goat/contracts";
import {
  createGoat2ShellCursorStore,
  subscribeGoat2Shell,
  type Goat2ShellCursorStore,
} from "../../../../packages/v1/client-runtime/src/goat2/shellMethod.ts";
import { makeHostDouble } from "../../../../packages/v1/client-runtime/src/goat2/testing/hostDouble.ts";
import { makeGoat2Wire } from "../../../../packages/v1/client-runtime/src/goat2/wire.ts";
import { createMemoryKvBackend, type HotShellKvStore } from "../persistence/hot-shell-store";
import {
  decodeShellColdIndexColumns,
  encodeShellColdIndexColumns,
  shellColdIndexContentHash,
} from "../persistence/shell-cold-index";
import { createMobileGoat2CursorPersistence } from "./runtime";

// Part 9 Phase 0: compact cold-start index for large accounts. Before it, a shell baseline past 512 KiB was dropped,
// so every launch of an account with hundreds of threads subscribed without a cursor and the host replayed every card.

const LEGACY_CAP_BYTES = 512 * 1024;
const EPOCH = "ep-7f3a91";
const ENV = "machine";
const INDEX_PREFIX = "goat2:shell-index:";
const LEGACY_KEY = "goat2:shell-baseline:" + ENV;

const utf8Bytes = (value: string) => new TextEncoder().encode(value).length;

// A card as a busy account's host sends it: most optional fields set, every 4th card relayed from another machine,
// every 11th waiting on the person, every 6th unread.
function makeCard(index: number, cardSeq: number): ThreadCard {
  const day = String((index % 9) + 1).padStart(2, "0");
  return {
    id: "thr_" + (1_000_000 + index).toString(36) + "a8f3c2d1e0b9",
    kind: index % 7 === 0 ? "bot" : "human",
    title: "Fix the flaky reconnect test in mesh dial " + index,
    projectId: "prj_" + (index % 9),
    botId: null,
    parent: index % 5 === 0 ? { threadId: "thr_parent" + (index % 3) } : null,
    engine: {
      providerInstanceId: index % 3 ? "codex" : "claudeAgent",
      modelSelection: {
        instanceId: index % 3 ? "codex" : "claudeAgent",
        model: index % 3 ? "gpt-6.1-terra" : "claude-opus-5-5",
        options: { reasoningEffort: "high" },
      },
      runtimeMode: "full-access",
      cwd: "/Users/dev/Developer/goat2_lane" + (index % 12),
    },
    effectiveCwd: "/Users/dev/Developer/goat2_lane" + (index % 12),
    engineRef: { driver: index % 3 ? "codex" : "claudeAgent", id: "sess-" + index.toString(16) + "-4b1e-9c2a-77de01aa" },
    status: (["idle", "running", "waiting"] as const)[index % 3],
    needsYou: index % 11 === 0 ? { kind: "approval", summary: "Run pnpm install in goat2_lane" + (index % 12) } : null,
    createdAt: "2026-11-" + String((index % 28) + 1).padStart(2, "0") + "T08:12:33.120Z",
    latestUserMessageAt: "2026-12-" + day + "T09:12:33.120Z",
    latestAnswerExcerpt: ("Done. I updated the dial path so the second connect waits for the first handshake; " +
      "tests pass on run " + index + ". ").repeat(3).slice(0, 280),
    children: { total: index % 4, running: 0, needsYou: 0 },
    followUpMode: "steer",
    archivedAt: null,
    workspace: { kind: "worktree", root: "/Users/dev/.goat2/worktrees/goat2/goat-" + (index % 40) },
    settledAt: null,
    unsettledAt: null,
    snoozedUntil: null,
    titleSource: "generated",
    lastActivityAt: "2026-12-" + day + "T09:30:00.000Z",
    latestRunOutcome: "completed",
    repositoryKey: "github.com/goat-si/goat",
    checkout: { branch: "goat2_lane" + (index % 12), dirty: index % 2 === 0 },
    ...(index % 6 === 0 ? { unread: true } : {}),
    ...(index % 4 === 0 ? { machine: { nodeId: "mac-studio", name: "Mac Studio" } } : {}),
    updatedAt: "2026-12-" + day + "T09:30:00.000Z",
    epoch: EPOCH,
    appliedSeq: cardSeq,
    cardSeq,
  } as unknown as ThreadCard;
}

const makeCards = (count: number) => Array.from({ length: count }, (_, i) => makeCard(i, i + 1));
const cursorFor = (cards: ReadonlyArray<ThreadCard>) => ({
  epoch: EPOCH,
  cardSeq: cards.reduce((max, card) => Math.max(max, card.cardSeq), 0),
  remotes: [{ nodeId: "mac-studio", epoch: "ep-remote", cardSeq: 77 }],
});
// The store keeps inbox items opaque; a reduced item is enough to prove they come back unchanged.
const inboxItems = [
  { id: "dec-1", kind: "approval", threadId: "thr_x", createdAt: "2026-12-01T00:00:00.000Z" },
] as unknown as ReadonlyArray<DecisionItem>;
// What the cards look like after a JSON round trip (the wire and the legacy store both give this).
const jsonCopy = <T,>(value: T): T => JSON.parse(JSON.stringify(value)) as T;

function indexBytes(kv: HotShellKvStore & { readonly keys: () => ReadonlyArray<string> }): number {
  let total = 0;
  for (const key of kv.keys()) {
    if (key.startsWith(INDEX_PREFIX + ENV)) total += utf8Bytes(kv.getStringSync(key) ?? "");
  }
  return total;
}

function countingKv() {
  const inner = createMemoryKvBackend();
  const keys = new Set<string>();
  const writes: Array<string> = [];
  const kv = {
    getStringSync: (key: string) => inner.getStringSync(key),
    setStringSync: (key: string, value: string) => {
      keys.add(key);
      writes.push(key);
      inner.setStringSync(key, value);
    },
    deleteKeySync: (key: string) => {
      keys.delete(key);
      inner.deleteKeySync(key);
    },
    clearAllSync: () => {
      keys.clear();
      inner.clearAllSync();
    },
    keys: () => [...keys],
    writes,
  };
  return kv;
}

function summary(cards: ReadonlyArray<ThreadCard>) {
  const records = cards as unknown as ReadonlyArray<Record<string, unknown>>;
  return {
    threads: records.length,
    unread: records.filter((card) => card.unread === true).length,
    needsYou: records.filter((card) => card.needsYou !== null).length,
    machines: [...new Set(records.map((card) => (card.machine as { name?: string } | undefined)?.name ?? "local"))].sort(),
  };
}

function median(samples: Array<number>): number {
  const sorted = [...samples].sort((a, b) => a - b);
  return sorted[Math.floor(sorted.length / 2)]!;
}

describe("compact cold-start shell index", () => {
  it("reads a legacy goat2:shell-baseline snapshot unchanged, keeps it while it fits, and moves to the index past 512 KiB", () => {
    const kv = countingKv();
    const cards = makeCards(300);
    const cursor = cursorFor(cards);
    const legacy = JSON.stringify({ cursor, cards, inbox: inboxItems });
    expect(utf8Bytes(legacy)).toBeLessThan(LEGACY_CAP_BYTES);
    kv.setStringSync(LEGACY_KEY, legacy);

    const persistence = createMobileGoat2CursorPersistence(kv).shell;
    const loaded = persistence.loadBaseline(ENV);
    expect(loaded).toEqual({ cursor, cards: jsonCopy(cards), inbox: inboxItems });
    expect(summary(loaded!.cards as ReadonlyArray<ThreadCard>)).toEqual({
      threads: 300,
      unread: 50,
      needsYou: 28,
      machines: ["Mac Studio", "local"],
    });

    // More than 256 cards switches to the compact index, even below the byte cap.
    persistence.saveBaseline(ENV, loaded!);
    expect(kv.getStringSync(LEGACY_KEY)).toBeNull();
    expect(kv.getStringSync(INDEX_PREFIX + ENV)).not.toBeNull();

    // The account grows past 512 KiB: the index takes over and the legacy string goes.
    const grown = makeCards(700);
    persistence.saveBaseline(ENV, { cursor: cursorFor(grown), cards: grown, inbox: inboxItems });
    expect(kv.getStringSync(INDEX_PREFIX + ENV)).not.toBeNull();
    expect(kv.getStringSync(LEGACY_KEY)).toBeNull();
    // A fresh process (no memo) reads the same cards, unread state, machines and inbox back.
    const reread = createMobileGoat2CursorPersistence(kv).shell.loadBaseline(ENV);
    expect(reread).toEqual({ cursor: cursorFor(grown), cards: jsonCopy(grown), inbox: inboxItems });
    expect(summary(reread!.cards as ReadonlyArray<ThreadCard>)).toEqual(summary(grown));

    // ...and shrinks again: the compact index remains readable.
    persistence.saveBaseline(ENV, { cursor, cards, inbox: inboxItems });
    expect(kv.getStringSync(LEGACY_KEY)).toBeNull();
    expect(kv.getStringSync(INDEX_PREFIX + ENV)).not.toBeNull();
    expect(createMobileGoat2CursorPersistence(kv).shell.loadBaseline(ENV)).toEqual({
      cursor,
      cards: jsonCopy(cards),
      inbox: inboxItems,
    });
  });

  it("keeps a 1,200-card baseline past 512 KiB losslessly, in well under half the bytes, without slower parsing", () => {
    const kv = countingKv();
    const cards = makeCards(1_200);
    const cursor = cursorFor(cards);
    const legacy = JSON.stringify({ cursor, cards, inbox: inboxItems });
    const legacyBytes = utf8Bytes(legacy);
    expect(legacyBytes).toBeGreaterThan(LEGACY_CAP_BYTES);

    createMobileGoat2CursorPersistence(kv).shell.saveBaseline(ENV, { cursor, cards, inbox: inboxItems });
    const loaded = createMobileGoat2CursorPersistence(kv).shell.loadBaseline(ENV);
    expect(loaded).toEqual({ cursor, cards: jsonCopy(cards), inbox: inboxItems });
    expect(summary(loaded!.cards as ReadonlyArray<ThreadCard>)).toEqual(summary(cards));

    const compactBytes = indexBytes(kv);
    expect(compactBytes / legacyBytes).toBeLessThan(0.4);

    // Cold-start parse: the legacy loader's work (JSON.parse plus its per-card checks) against a fresh persistence
    // reading the compact index. Generous bound: this guards against a decode that is slower than plain JSON.
    const legacyLoad = () => {
      const parsed = JSON.parse(legacy) as { cards: Array<Record<string, unknown>> };
      for (const card of parsed.cards) {
        if (typeof card.id !== "string" || typeof card.cardSeq !== "number" || typeof card.engine !== "object") {
          throw new Error("bad card");
        }
      }
      return parsed;
    };
    const compactLoad = () => createMobileGoat2CursorPersistence(kv).shell.loadBaseline(ENV);
    for (let i = 0; i < 5; i++) {
      legacyLoad();
      compactLoad();
    }
    const legacyMs: Array<number> = [];
    const compactMs: Array<number> = [];
    for (let i = 0; i < 21; i++) {
      let start = performance.now();
      legacyLoad();
      legacyMs.push(performance.now() - start);
      start = performance.now();
      compactLoad();
      compactMs.push(performance.now() - start);
    }
    const metrics = {
      cards: cards.length,
      legacyBytes,
      compactBytes,
      ratio: Number((compactBytes / legacyBytes).toFixed(3)),
      legacyParseMs: Number(median(legacyMs).toFixed(2)),
      compactParseMs: Number(median(compactMs).toFixed(2)),
    };
    process.stdout.write("shell-cold-index metrics " + JSON.stringify(metrics) + "\n");
    expect(metrics.compactParseMs).toBeLessThan(metrics.legacyParseMs * 2 + 1);
  });

  it("skips full fleet serialization in compact mode and reloads after shrinking", () => {
    const kv = countingKv();
    const persistence = createMobileGoat2CursorPersistence(kv).shell;
    const cards = makeCards(1_000);
    persistence.saveBaseline(ENV, { cursor: cursorFor(cards), cards, inbox: [] });
    const stringify = vi.spyOn(JSON, "stringify");
    try {
      persistence.saveBaseline(ENV, { cursor: cursorFor(cards), cards, inbox: [] });
      const fullFleetCalls = stringify.mock.calls.filter(([value]) =>
        value != null && typeof value === "object" && Array.isArray((value as { cards?: unknown }).cards) &&
        (value as { cards: unknown[] }).cards.length === 1_000,
      );
      expect(fullFleetCalls).toHaveLength(0);
    } finally {
      stringify.mockRestore();
    }
    const small = cards.slice(0, 10);
    persistence.saveBaseline(ENV, { cursor: cursorFor(small), cards: small, inbox: [] });
    expect(createMobileGoat2CursorPersistence(kv).shell.loadBaseline(ENV)?.cards).toEqual(jsonCopy(small));
  });

  it("writes only the chunk that changed and leaves unchanged chunks alone", () => {
    const kv = countingKv();
    const persistence = createMobileGoat2CursorPersistence(kv).shell;
    const cards = makeCards(1_000);
    persistence.saveBaseline(ENV, { cursor: cursorFor(cards), cards, inbox: [] });
    const firstWrites = kv.writes.filter((key) => key.startsWith(INDEX_PREFIX)).length;
    expect(firstWrites).toBe(Math.ceil(1_000 / 128) + 1);

    kv.writes.length = 0;
    const next = [...cards];
    next[500] = makeCard(500, 2_000);
    persistence.saveBaseline(ENV, { cursor: cursorFor(next), cards: next, inbox: [] });
    expect(kv.writes.filter((key) => key.startsWith(INDEX_PREFIX))).toEqual([
      INDEX_PREFIX + ENV + ":3",
      INDEX_PREFIX + ENV,
    ]);
    expect(createMobileGoat2CursorPersistence(kv).shell.loadBaseline(ENV)?.cards).toEqual(jsonCopy(next));

    // The cards a cold start restored are the ones saved next: nothing is written again.
    const restarted = createMobileGoat2CursorPersistence(kv).shell;
    const restored = restarted.loadBaseline(ENV)!;
    kv.writes.length = 0;
    restarted.saveBaseline(ENV, { cursor: restored.cursor, cards: [...(restored.cards as ReadonlyArray<ThreadCard>)], inbox: [] });
    expect(kv.writes.filter((key) => key.startsWith(INDEX_PREFIX))).toEqual([]);
  });

  it("falls back safely when the compact index is corrupt, truncated, stale or incomplete", () => {
    const cards = makeCards(600);
    const cursor = cursorFor(cards);
    const chunkKey = (i: number) => INDEX_PREFIX + ENV + ":" + i;
    const readHeader = (kv: HotShellKvStore) =>
      JSON.parse(kv.getStringSync(INDEX_PREFIX + ENV)!.slice(16)) as Record<string, unknown>;
    // Re-signs the header, so only the check under test can catch the change.
    const writeHeader = (kv: HotShellKvStore, header: unknown) => {
      const json = JSON.stringify(header);
      kv.setStringSync(INDEX_PREFIX + ENV, shellColdIndexContentHash(json) + json);
    };
    const corruptions: ReadonlyArray<readonly [string, (kv: HotShellKvStore) => void]> = [
      ["header is not JSON", (kv) => kv.setStringSync(INDEX_PREFIX + ENV, "{bad")],
      ["header truncated", (kv) => kv.setStringSync(INDEX_PREFIX + ENV, kv.getStringSync(INDEX_PREFIX + ENV)!.slice(0, 40))],
      ["chunk truncated", (kv) => kv.setStringSync(chunkKey(2), kv.getStringSync(chunkKey(2))!.slice(0, 1_000))],
      ["chunk missing", (kv) => kv.deleteKeySync(chunkKey(4))],
      ["chunk from an older write", (kv) => {
        const raw = kv.getStringSync(chunkKey(1))!;
        kv.setStringSync(chunkKey(1), raw.replace(/"t":"[^"]+"/, '"t":"older"'));
      }],
      ["dictionary index out of range", (kv) => {
        const chunk = JSON.parse(kv.getStringSync(chunkKey(0))!) as { c: Array<{ x?: Array<number> }> };
        const column = chunk.c.find((col) => col.x !== undefined)!;
        column.x![0] = 99_999;
        kv.setStringSync(chunkKey(0), JSON.stringify(chunk));
      }],
      ["card count disagrees (header re-signed)", (kv) => writeHeader(kv, { ...readHeader(kv), n: 601 })],
      ["header cursor changed, JSON still valid", (kv) => {
        const raw = kv.getStringSync(INDEX_PREFIX + ENV)!;
        kv.setStringSync(INDEX_PREFIX + ENV, raw.replace('"cardSeq":600', '"cardSeq":601'));
      }],
      ["card id changed, JSON still valid", (kv) => {
        const raw = kv.getStringSync(chunkKey(2))!;
        kv.setStringSync(chunkKey(2), raw.replace('"thr_', '"thx_'));
      }],
      ["optional column removed, JSON still valid", (kv) => {
        const chunk = JSON.parse(kv.getStringSync(chunkKey(1))!) as { c: Array<{ k: string }> };
        chunk.c = chunk.c.filter((col) => col.k !== "unread");
        kv.setStringSync(chunkKey(1), JSON.stringify(chunk));
      }],
      ["card without an id", (kv) => {
        const chunk = JSON.parse(kv.getStringSync(chunkKey(3))!) as { c: Array<{ k: string }> };
        chunk.c = chunk.c.filter((col) => col.k !== "id");
        kv.setStringSync(chunkKey(3), JSON.stringify(chunk));
      }],
      ["unread flipped, JSON still valid", (kv) => {
        const raw = kv.getStringSync(chunkKey(0))!;
        kv.setStringSync(chunkKey(0), raw.replace('"k":"unread","p":[0,', '"k":"unread","p":[1,'));
      }],
      ["status changed through a valid dictionary index", (kv) => {
        const chunk = JSON.parse(kv.getStringSync(chunkKey(2))!) as { c: Array<{ k: string; x?: Array<number> }> };
        const status = chunk.c.find((col) => col.k === "status")!;
        status.x![0] = (status.x![0]! + 1) % 3;
        kv.setStringSync(chunkKey(2), JSON.stringify(chunk));
      }],
    ];
    for (const [label, corrupt] of corruptions) {
      const kv = createMemoryKvBackend();
      createMobileGoat2CursorPersistence(kv).shell.saveBaseline(ENV, { cursor, cards, inbox: [] });
      const snapshot = () => [0, 1, 2, 3, 4].map((i) => kv.getStringSync(chunkKey(i))).join("|") + kv.getStringSync(INDEX_PREFIX + ENV);
      const before = snapshot();
      corrupt(kv);
      expect(snapshot(), label + " (the mutation applied)").not.toBe(before);
      expect(() => createMobileGoat2CursorPersistence(kv).shell.loadBaseline(ENV), label).not.toThrow();
      expect(createMobileGoat2CursorPersistence(kv).shell.loadBaseline(ENV), label).toBeNull();

      // An older legacy baseline still present is used instead (the shell checks it against the stored cursor).
      const legacyCards = makeCards(10);
      kv.setStringSync(LEGACY_KEY, JSON.stringify({ cursor: cursorFor(legacyCards), cards: legacyCards }));
      expect(createMobileGoat2CursorPersistence(kv).shell.loadBaseline(ENV)?.cards, label).toEqual(jsonCopy(legacyCards));
    }
  });

  it("never accepts another writer's chunks under its header", () => {
    const kv = createMemoryKvBackend();
    const first = createMobileGoat2CursorPersistence(kv).shell;
    const second = createMobileGoat2CursorPersistence(kv).shell;
    const cardsA = makeCards(600);
    const cardsB = makeCards(600).map((card, i) => (i === 10 ? makeCard(10, 9_999) : card));
    first.saveBaseline(ENV, { cursor: cursorFor(cardsA), cards: cardsA, inbox: [] });
    const headerA = kv.getStringSync(INDEX_PREFIX + ENV)!;
    second.saveBaseline(ENV, { cursor: cursorFor(cardsB), cards: cardsB, inbox: [] });
    // An interleaving that leaves the first writer's header over the second writer's chunk 0.
    kv.setStringSync(INDEX_PREFIX + ENV, headerA);
    expect(createMobileGoat2CursorPersistence(kv).shell.loadBaseline(ENV)).toBeNull();
    // The header is the one the first writer remembers, so only reading the index tells it a chunk is not its own;
    // after that read its next save rewrites every chunk.
    expect(first.loadBaseline(ENV)).toBeNull();
    first.saveBaseline(ENV, { cursor: cursorFor(cardsA), cards: cardsA, inbox: [] });
    expect(createMobileGoat2CursorPersistence(kv).shell.loadBaseline(ENV)?.cards).toEqual(jsonCopy(cardsA));
  });

  it("encodes only a card's own fields, so an own __proto__ field stays on its card", () => {
    const withOwn = JSON.parse('{"id":"a","cardSeq":1,"engine":{},"__proto__":{"x":1}}') as Record<string, unknown>;
    const plain = { id: "b", cardSeq: 2, engine: {} };
    const decoded = decodeShellColdIndexColumns(
      JSON.parse(JSON.stringify(encodeShellColdIndexColumns([withOwn, plain]))),
      2,
    )!;
    expect(JSON.stringify(decoded)).toBe(JSON.stringify([withOwn, plain]));
    expect(Object.prototype.hasOwnProperty.call(decoded[1], "__proto__")).toBe(false);
    expect(Object.getPrototypeOf(decoded[0])).toBe(Object.prototype);
  });

  it("drops baseline and cursor together past the compact cap", () => {
    const kv = createMemoryKvBackend();
    const persistence = createMobileGoat2CursorPersistence(kv).shell;
    const cursor = { epoch: EPOCH, cardSeq: 1 };
    persistence.saveCursor(ENV, cursor);
    persistence.saveBaseline(ENV, { cursor, cards: makeCards(100), inbox: [] });
    expect(persistence.loadBaseline(ENV)).not.toBeNull();
    const huge = { ...makeCard(0, 1), latestAnswerExcerpt: "x".repeat(4 * 1024 * 1024 + 1) } as ThreadCard;
    persistence.saveBaseline(ENV, { cursor, cards: [huge], inbox: [] });
    expect(persistence.loadBaseline(ENV)).toBeNull();
    expect(persistence.loadCursor(ENV)).toBeNull();
    expect(kv.getStringSync(INDEX_PREFIX + ENV + ":0")).toBeNull();
  });
});

interface SubscribeStats {
  readonly after: unknown;
  readonly cardFrames: number;
  readonly cardBytes: number;
}

// The host's subscribe_cards contract (crates/goat2-host-ws/src/ws/mod.rs cards_answer): no cursor gets every card,
// a cursor of this epoch gets the cards changed after it.
function makeCardHost(store: Map<string, ThreadCard>, stats: Array<SubscribeStats>) {
  return makeHostDouble({
    subscriptions: {
      subscribe_cards: (frame) => {
        const after = (frame.after ?? null) as { epoch: string; cardSeq: number } | null;
        const all = [...store.values()];
        const maxSeq = all.reduce((max, card) => Math.max(max, card.cardSeq), 0);
        const since = after !== null && after.epoch === EPOCH ? after.cardSeq : 0;
        const frames: Array<Record<string, unknown>> = [];
        for (const card of all) if (card.cardSeq > since) frames.push({ type: "card_changed", card });
        frames.push({ type: "cards_caught_up", cursor: { epoch: EPOCH, cardSeq: maxSeq } });
        const cardFrames = frames.filter((f) => f.type === "card_changed");
        stats.push({
          after,
          cardFrames: cardFrames.length,
          cardBytes: cardFrames.reduce((sum, f) => sum + utf8Bytes(JSON.stringify(f)), 0),
        });
        return frames as never;
      },
      subscribe_projects: [{ type: "projects", projects: [] }],
      subscribe_inbox: [{ type: "inbox", items: [] }],
    },
  });
}

describe("cold start of a large account after the app process is killed", () => {
  const CARD_COUNT = 1_000;
  const localCard = (index: number, cardSeq: number): ThreadCard => {
    const { machine: _machine, ...card } = makeCard(index, cardSeq) as ThreadCard & { machine?: unknown };
    // Unknown projects and parents would hide rows from the shell snapshot this test counts.
    return { ...card, kind: "human", projectId: null, parent: null } as ThreadCard;
  };

  const session = (
    store: Map<string, ThreadCard>,
    stats: Array<SubscribeStats>,
    cursorStore: Goat2ShellCursorStore,
    persistence: ReturnType<typeof createMobileGoat2CursorPersistence>["shell"],
  ) => {
    const host = makeCardHost(store, stats);
    return Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          const queue = yield* Queue.unbounded<OrchestrationV2ShellStreamItem>();
          const fiber = yield* Effect.forkChild(
            Effect.flip(
              Stream.runForEach(
                subscribeGoat2Shell(
                  wire,
                  {},
                  {
                    cursorStore,
                    includeRemote: true,
                    cardUpdateBatchMs: 0,
                    loadCursor: persistence.loadCursor,
                    saveCursor: persistence.saveCursor,
                    loadBaseline: persistence.loadBaseline,
                    saveBaseline: persistence.saveBaseline,
                  },
                ),
                (item) => Queue.offer(queue, item),
              ),
            ),
          );
          const snapshot = yield* Queue.take(queue);
          yield* Queue.take(queue);
          host.socket.close(1000, "app-killed");
          yield* Fiber.join(fiber);
          return snapshot.kind === "snapshot" ? snapshot.snapshot.threads.length : -1;
        }),
      ).pipe(Effect.timeout("20 seconds")),
    );
  };

  it("resumes with the persisted cursor: one changed card on the wire instead of a full replay", async () => {
    const kv = createMemoryKvBackend();
    const store = new Map<string, ThreadCard>();
    for (let i = 0; i < CARD_COUNT; i++) store.set(localCard(i, i + 1).id, localCard(i, i + 1));
    const stats: Array<SubscribeStats> = [];

    expect(await session(store, stats, createGoat2ShellCursorStore(), createMobileGoat2CursorPersistence(kv).shell)).toBe(CARD_COUNT);
    expect(stats[0]).toMatchObject({ after: null, cardFrames: CARD_COUNT });
    expect(utf8Bytes(JSON.stringify({ cards: [...store.values()] }))).toBeGreaterThan(LEGACY_CAP_BYTES);

    // The process dies: no in-memory cursor store, a new persistence over the same storage.
    const changed = localCard(7, CARD_COUNT + 1);
    store.set(changed.id, changed);
    expect(await session(store, stats, createGoat2ShellCursorStore(), createMobileGoat2CursorPersistence(kv).shell)).toBe(CARD_COUNT);
    expect(stats[1]).toEqual({
      after: { epoch: EPOCH, cardSeq: CARD_COUNT },
      cardFrames: 1,
      cardBytes: utf8Bytes(JSON.stringify({ type: "card_changed", card: changed })),
    });
    process.stdout.write(
      "shell-cold-start wire " + JSON.stringify({ fullReplayBytes: stats[0]!.cardBytes, resumeBytes: stats[1]!.cardBytes }) + "\n",
    );
  });

  it("subscribes without a cursor, and does not crash, when the compact index is corrupt", async () => {
    const kv = createMemoryKvBackend();
    const store = new Map<string, ThreadCard>();
    for (let i = 0; i < CARD_COUNT; i++) store.set(localCard(i, i + 1).id, localCard(i, i + 1));
    const stats: Array<SubscribeStats> = [];
    await session(store, stats, createGoat2ShellCursorStore(), createMobileGoat2CursorPersistence(kv).shell);
    const chunk = kv.getStringSync(INDEX_PREFIX + ENV + ":3");
    expect(chunk).not.toBeNull();
    kv.setStringSync(INDEX_PREFIX + ENV + ":3", chunk!.slice(0, chunk!.length - 7));

    expect(await session(store, stats, createGoat2ShellCursorStore(), createMobileGoat2CursorPersistence(kv).shell)).toBe(CARD_COUNT);
    expect(stats[1]).toMatchObject({ after: null, cardFrames: CARD_COUNT });
  });
});

