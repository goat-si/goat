// PERF-P0-08: a phone whose shell baseline is over MAX_SHELL_BASELINE_BYTES must still resume its card
// subscription on every reconnect: the governor closes sockets with code 1000 (penSocket.ts "governor-evicted"),
// and the phone's shell state subscribes again without afterSequence (no shell identity on GOAT 2).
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

import type { ThreadCard } from "../../../../packages/contracts-rs/src/index.ts";
import type { OrchestrationV2ShellStreamItem } from "@goat/contracts";
import {
  createGoat2ShellCursorStore,
  subscribeGoat2Shell,
} from "../../../../packages/v1/client-runtime/src/goat2/shellMethod.ts";
import { makeHostDouble } from "../../../../packages/v1/client-runtime/src/goat2/testing/hostDouble.ts";
import { makeGoat2Wire } from "../../../../packages/v1/client-runtime/src/goat2/wire.ts";
import { createMemoryKvBackend } from "../persistence/hot-shell-store";
import { MAX_SHELL_BASELINE_BYTES, createMobileGoat2CursorPersistence } from "./runtime";

const CARD_COUNT = 900;
const EPOCH = "ep-host";

const makeCard = (index: number, cardSeq: number): ThreadCard =>
  ({
    id: `thr-${index}`,
    kind: "human",
    title: `Thread ${index}`,
    projectId: null,
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-5" },
      runtimeMode: "full-access",
      cwd: `/repo/${index % 12}`,
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: `answer ${index} `.padEnd(600, "x"),
    children: { total: 0, running: 0, needsYou: 0 },
    followUpMode: "steer",
    archivedAt: null,
    updatedAt: "2026-12-01T00:00:00.000Z",
    epoch: EPOCH,
    appliedSeq: cardSeq,
    cardSeq,
  }) as ThreadCard;

const utf8Bytes = (value: string) => new TextEncoder().encode(value).length;

interface ReconnectStats {
  readonly after: unknown;
  readonly cardsReset: number;
  readonly cardFrames: number;
  readonly cardBytes: number;
}

/**
 * The host's card store as seen through subscribe_cards (crates/goat2-host-ws/src/ws/mod.rs
 * cards_answer): a cursorless subscription gets every card; a cursor of this epoch gets the cards
 * changed after it; a cursor of another epoch gets cards_reset and every card.
 */
function makeCardHost(store: Map<string, ThreadCard>, stats: Array<ReconnectStats>) {
  return makeHostDouble({
    subscriptions: {
      subscribe_cards: (frame) => {
        const after = frame.after ?? null;
        const all = [...store.values()];
        const maxSeq = all.reduce((max, card) => Math.max(max, card.cardSeq), 0);
        const frames: Array<Record<string, unknown>> = [];
        if (after !== null && after.epoch !== EPOCH) {
          frames.push({ type: "cards_reset", machine: null, reason: "epoch_changed", epoch: EPOCH });
        }
        const since = after !== null && after.epoch === EPOCH ? after.cardSeq : 0;
        for (const card of all) {
          if (card.cardSeq > since) frames.push({ type: "card_changed", card });
        }
        frames.push({ type: "cards_caught_up", cursor: { epoch: EPOCH, cardSeq: maxSeq } });
        const cardFrames = frames.filter((f) => f.type === "card_changed");
        stats.push({
          after,
          cardsReset: frames.filter((f) => f.type === "cards_reset").length,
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

describe("PERF-P0-08 phone shell reconnect over the 512 KiB baseline", () => {
  it("resumes with its cursor on every governor reconnect: no full replay, no cards_reset, bounded payload", async () => {
    const kv = createMemoryKvBackend();
    const persistence = createMobileGoat2CursorPersistence(kv).shell;
    const cursorStore = createGoat2ShellCursorStore();
    const store = new Map<string, ThreadCard>();
    for (let i = 0; i < CARD_COUNT; i++) store.set(`thr-${i}`, makeCard(i, i + 1));
    let nextSeq = CARD_COUNT + 1;
    const stats: Array<ReconnectStats> = [];

    // One phone session: subscribe as registerGoat2Methods does (includeRemote) with the phone's persistence,
    // wait for the snapshot, then the governor closes the socket with code 1000.
    const session = () => {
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
            const synchronized = yield* Queue.take(queue);
            host.socket.close(1000, "governor-evicted");
            yield* Fiber.join(fiber);
            return { snapshot, synchronized };
          }),
        ).pipe(Effect.timeout("20 seconds")),
      );
    };

    const first = await session();
    expect(first.synchronized.kind).toBe("synchronized");
    expect(first.snapshot.kind === "snapshot" ? first.snapshot.snapshot.threads.length : -1).toBe(CARD_COUNT);
    expect(stats[0]).toMatchObject({ after: null, cardsReset: 0, cardFrames: CARD_COUNT });
    // The defect's precondition: the encoded baseline is over the phone's persistence cap.
    const encodedBaseline = JSON.stringify({
      cursor: { epoch: EPOCH, cardSeq: CARD_COUNT },
      cards: [...store.values()],
      inbox: [],
    });
    expect(utf8Bytes(encodedBaseline)).toBeGreaterThan(MAX_SHELL_BASELINE_BYTES);
    // ...and the phone's persistence dropped it, so only the in-memory cards can make the next subscribe resume.
    expect(persistence.loadBaseline("machine")).toBeNull();
    expect(persistence.loadCursor("machine")).toBeNull();

    for (let round = 1; round <= 3; round++) {
      // One thread changes while the phone is away.
      const changed = makeCard(round, nextSeq++);
      store.set(changed.id, changed);
      const resumed = await session();
      expect(
        resumed.snapshot.kind === "snapshot" ? resumed.snapshot.snapshot.threads.length : -1,
      ).toBe(CARD_COUNT);
      expect({ round, ...stats[round] }).toEqual({
        round,
        after: { epoch: EPOCH, cardSeq: nextSeq - 2 },
        cardsReset: 0,
        cardFrames: 1,
        cardBytes: utf8Bytes(JSON.stringify({ type: "card_changed", card: changed })),
      });
    }
  });
});
