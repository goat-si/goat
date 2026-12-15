import { BotId, EnvironmentId, ThreadId, type BotProfile } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import * as Option from "effect/Option";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => {
  (globalThis as { __DEV__?: boolean }).__DEV__ = false;
  return {
  presentations: new Map<string, unknown>(),
  catalogEntries: new Map<string, unknown>(),
  catalogStateByEnv: new Map<string, Atom.Atom<AsyncResult.AsyncResult<unknown, unknown>>>(),
  sessionStateByEnv: new Map<string, Atom.Atom<AsyncResult.AsyncResult<unknown, unknown>>>(),
  ensurePermByEnv: new Map<string, Atom.Atom<boolean>>(),
  ingestPermByEnv: new Map<string, Atom.Atom<boolean>>(),
  listBotsAtoms: new Map<string, Atom.Atom<AsyncResult.AsyncResult<{ readonly bots: ReadonlyArray<BotProfile> }, unknown>>>(),
  listBotsMountedCalls: [] as string[],
  poolRoute: undefined as unknown,
  homeEnvId: null as EnvironmentId | null,
  mainBotRef: null as { environmentId: EnvironmentId; threadId: ThreadId } | null,
  routeLive: true,
};
});

function getOrCreateAtom<A>(
  map: Map<string, Atom.Atom<A>>,
  key: string,
  create: () => Atom.Atom<A>,
): Atom.Atom<A> {
  let atom = map.get(key);
  if (!atom) {
    atom = create();
    map.set(key, atom);
  }
  return atom;
}

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  AppState: { currentState: "active", addEventListener: () => ({ remove: () => {} }) },
}));
vi.mock("expo", () => ({ requireNativeModule: () => ({}), requireOptionalNativeModule: () => null }));
vi.mock("expo-crypto", () => ({}));
vi.mock("expo-sqlite", () => ({}));
vi.mock("../connection/runtime", async () => {
  const { Atom: EffAtom } = await import("effect/reactivity");
  const Layer = await import("effect/Layer");
  return { connectionAtomRuntime: EffAtom.runtime(Layer.empty) };
});
vi.mock("../connection/cursor-persistence", () => ({ defaultCoalescedCursorKvStore: {} }));
vi.mock("../connection/environment-cache-store", () => ({ hydrateCachedThreadTailPage: async () => null }));
vi.mock("./shell", () => ({ environmentShell: { stateValueAtom: () => ({}) } }));
vi.mock("./server", () => ({ serverEnvironment: { decisionFeedPending: () => ({}), decisionFeed: () => ({}) } }));
vi.mock("./thread-outbox", () => ({ threadOutboxManager: { queuedMessagesByThreadKeyAtom: {} } }));
vi.mock("./pending-thread-creation", () => ({
  pendingThreadCreationOutcomesAtom: {},
  selectThreadCreationDetail: () => ({ detailRef: null }),
}));
vi.mock("../connection/catalog", async () => {
  const { Atom: EffAtom, AsyncResult: EffAsync } = await import("effect/reactivity");
  return {
    environmentCatalog: {
      catalogValueAtom: EffAtom.make(() => ({ isReady: true, entries: mocks.catalogEntries })),
      stateAtom: (envId: EnvironmentId) =>
        getOrCreateAtom(mocks.catalogStateByEnv, envId, () =>
          EffAtom.make(EffAsync.initial<unknown, unknown>(false)),
        ),
    },
  };
});
vi.mock("./presentation", async () => {
  const { Atom: EffAtom } = await import("effect/reactivity");
  return {
    environmentPresentations: {
      presentationsAtom: EffAtom.make(() => mocks.presentations),
    },
  };
});
vi.mock("./session", async () => {
  const { Atom: EffAtom, AsyncResult: EffAsync } = await import("effect/reactivity");
  return {
    environmentSession: {
      sessionStateAtom: (envId: EnvironmentId) =>
        getOrCreateAtom(mocks.sessionStateByEnv, envId, () =>
          EffAtom.make(EffAsync.initial<unknown, unknown>(false)),
        ),
    },
  };
});
vi.mock("./channels", async () => {
  const { Atom: EffAtom, AsyncResult: EffAsync } = await import("effect/reactivity");
  return {
    channelEnvironment: {
      ensureBot: {
        permissionAtom: (envId: EnvironmentId) =>
          getOrCreateAtom(mocks.ensurePermByEnv, envId, () => EffAtom.make(false)),
      },
      ingest: {
        permissionAtom: (envId: EnvironmentId) =>
          getOrCreateAtom(mocks.ingestPermByEnv, envId, () => EffAtom.make(false)),
      },
      listBots: (target: { environmentId: EnvironmentId; input: Record<string, unknown> }) => {
        const key = JSON.stringify([target.environmentId, target.input]);
        return getOrCreateAtom(mocks.listBotsAtoms, key, () =>
          EffAtom.make(() => {
            mocks.listBotsMountedCalls.push(key);
            return EffAsync.initial<{ readonly bots: ReadonlyArray<BotProfile> }, unknown>(true);
          }),
        );
      },
    },
  };
});
vi.mock("./goatBotHomeEnvironment", async () => {
  const { Atom: EffAtom } = await import("effect/reactivity");
  return {
    mobileGoatBotSelectionAtom: EffAtom.make(() => ({ botRef: mocks.mainBotRef, pickedEnvironmentId: null })),
    mobileGoatBotHomeEnvironmentIdAtom: EffAtom.make(() => mocks.homeEnvId),
    mobileGoatBotPoolRouteAtom: EffAtom.make(() => mocks.poolRoute),
    expectedPoolOwner: (owner: { clusterId: string; generation: number; rosterRevision: number; nodeId: string }) => ({
      clusterId: owner.clusterId,
      generation: owner.generation,
      rosterRevision: owner.rosterRevision,
      nodeId: owner.nodeId,
    }),
    poolProfiles: (_route: unknown, bots: ReadonlyArray<BotProfile>) => bots,
    routeStillLive: () => mocks.routeLive,
  };
});

import { connectionRefusedAtom, keptAtom } from "../features/goat-bot/keptPerComputerStore";
import { goatBotConversation } from "./prepare-conversation";
import { createAppGoatBotReads, readValidObservedAtom } from "./threads";

const hub = EnvironmentId.make("hub");
const computerA = EnvironmentId.make("comp-a");
const computerB = EnvironmentId.make("comp-b");

function makeBot(overrides: Partial<BotProfile> & { botId: BotId; role: "main" | "member"; environmentId: EnvironmentId }): BotProfile {
  return {
    name: String(overrides.botId),
    state: "active",
    sessionThreadId: ThreadId.make(`${overrides.botId}-thread`),
    createdAt: "2026-12-01T00:00:00.000Z",
    updatedAt: "2026-12-01T00:00:00.000Z",
    ...overrides,
  } as BotProfile;
}

describe("Effect 4.1.3 readValidObservedAtom and fail-closed createAppGoatBotReads", () => {
  let registry: AtomRegistry.AtomRegistry;

  beforeEach(() => {
    registry = AtomRegistry.make();
    mocks.presentations.clear();
    mocks.catalogEntries.clear();
    mocks.catalogStateByEnv.clear();
    mocks.sessionStateByEnv.clear();
    mocks.ensurePermByEnv.clear();
    mocks.ingestPermByEnv.clear();
    mocks.listBotsAtoms.clear();
    mocks.listBotsMountedCalls.length = 0;
    mocks.poolRoute = undefined;
    mocks.homeEnvId = null;
    mocks.mainBotRef = null;
    mocks.routeLive = true;
  });

  afterEach(() => {
    registry.dispose();
  });

  it("rejects stale Success(waiting=false) after an upstream signal advances while unobserved", () => {
    const signal = Atom.make(1);
    const derived = Atom.make((get) =>
      AsyncResult.success({ gen: get(signal) }, { waiting: false }),
    );
    const unsub = registry.subscribe(derived, () => {});
    const live = readValidObservedAtom(registry, derived);
    expect(Option.isSome(live)).toBe(true);
    expect(Option.getOrNull(live)).toMatchObject({ _tag: "Success", value: { gen: 1 }, waiting: false });

    // Unmount observer and advance upstream signal: node holds stale Success(gen=1) with currentState() === "stale".
    unsub();
    registry.set(signal, 2);
    expect(Option.isNone(readValidObservedAtom(registry, derived))).toBe(true);
  });

  it("fails closed on pooled fleet when listBots is unmounted, waiting, or permissions are missing; succeeds with zero speculative RPCs when valid & settled", () => {
    const owner = {
      clusterId: "cluster-1",
      nodeId: hub,
      generation: 1,
      rosterRevision: 1,
      roster: { main: "hub-main", scout: "scout" },
    };
    mocks.catalogEntries.set(hub, {});
    mocks.presentations.set(hub, {
      serverConfig: { environment: { capabilities: { goatBotProfiles: true, goatBotMembers: true } } },
    });
    mocks.poolRoute = { environmentId: hub, sourceId: hub, owner };

    const reads = createAppGoatBotReads(registry);
    // Nothing mounted yet -> fails closed with ZERO speculative listBots RPCs and ZERO keptAtom writes.
    expect(goatBotConversation({}, reads)).toBeNull();
    expect(mocks.listBotsMountedCalls).toEqual([]);
    expect(registry.get(keptAtom("bots", hub))).toBeNull();

    // Mount catalog state, settled session, positive permissions, and non-waiting Success listBots.
    const catAtom = Atom.make(AsyncResult.success({ generation: 1 }));
    const sessAtom = Atom.make(AsyncResult.success({ scopes: ["all"] }));
    const mainBot = makeBot({ botId: BotId.make("hub-main"), role: "main", environmentId: hub });
    const scoutBot = makeBot({ botId: BotId.make("scout"), role: "member", environmentId: hub });
    const waitingFlag = Atom.make(true);
    const listAtom = Atom.make((get) =>
      AsyncResult.success({ bots: [mainBot, scoutBot] }, { waiting: get(waitingFlag) }),
    );
    mocks.catalogStateByEnv.set(hub, catAtom);
    mocks.sessionStateByEnv.set(hub, sessAtom);
    mocks.ensurePermByEnv.set(hub, Atom.make(true));
    mocks.ingestPermByEnv.set(hub, Atom.make(true));
    const exactKey = JSON.stringify([
      hub,
      { includeDeleted: true, expectedPoolOwner: { clusterId: "cluster-1", generation: 1, rosterRevision: 1, nodeId: hub } },
    ]);
    mocks.listBotsAtoms.set(exactKey, listAtom);

    const unsubCat = registry.subscribe(catAtom, () => {});
    const unsubSess = registry.subscribe(sessAtom, () => {});
    const unsubList = registry.subscribe(listAtom, () => {});
    try {
      // Waiting Success -> still fails closed!
      expect(goatBotConversation({}, reads)).toBeNull();

      // Settled non-waiting Success -> prepares tapped main and member cleanly without touching keptAtom.
      registry.set(waitingFlag, false);
      expect(goatBotConversation({}, reads)).toEqual({
        destination: "bot",
        environmentId: hub,
        chatThreadId: mainBot.sessionThreadId,
      });
      expect(goatBotConversation({ botId: "scout" }, reads)).toEqual({
        destination: "bot",
        environmentId: hub,
        botId: "scout",
        chatThreadId: scoutBot.sessionThreadId,
      });
      expect(registry.get(keptAtom("bots", hub))).toBeNull();

      // Permission denied on ingest -> fails closed!
      mocks.ingestPermByEnv.set(hub, Atom.make(false));
      expect(goatBotConversation({}, reads)).toBeNull();
    } finally {
      unsubCat();
      unsubSess();
      unsubList();
    }
  });

  it("matches capability-shaped listBots key without includeDeleted when goatBotMembers is false", () => {
    const owner = {
      clusterId: "cluster-1",
      nodeId: hub,
      generation: 1,
      rosterRevision: 1,
      roster: { main: "hub-main" },
    };
    mocks.catalogEntries.set(hub, {});
    mocks.presentations.set(hub, {
      serverConfig: { environment: { capabilities: { goatBotProfiles: true, goatBotMembers: false } } },
    });
    mocks.poolRoute = { environmentId: hub, sourceId: hub, owner };
    const mainBot = makeBot({ botId: BotId.make("hub-main"), role: "main", environmentId: hub });
    const catAtom = Atom.make(AsyncResult.success({ generation: 1 }));
    const sessAtom = Atom.make(AsyncResult.success({ scopes: ["all"] }));
    const listAtom = Atom.make(AsyncResult.success({ bots: [mainBot] }, { waiting: false }));
    mocks.catalogStateByEnv.set(hub, catAtom);
    mocks.sessionStateByEnv.set(hub, sessAtom);
    mocks.ensurePermByEnv.set(hub, Atom.make(true));
    mocks.ingestPermByEnv.set(hub, Atom.make(true));
    const keyWithoutIncludeDeleted = JSON.stringify([
      hub,
      { expectedPoolOwner: { clusterId: "cluster-1", generation: 1, rosterRevision: 1, nodeId: hub } },
    ]);
    mocks.listBotsAtoms.set(keyWithoutIncludeDeleted, listAtom);

    const u1 = registry.subscribe(catAtom, () => {});
    const u2 = registry.subscribe(sessAtom, () => {});
    const u3 = registry.subscribe(listAtom, () => {});
    try {
      const reads = createAppGoatBotReads(registry);
      expect(goatBotConversation({}, reads)).toEqual({
        destination: "bot",
        environmentId: hub,
        chatThreadId: mainBot.sessionThreadId,
      });
    } finally {
      u1();
      u2();
      u3();
    }
  });

  it("blocks standalone cross-computer member B when B is refused or has live listBots queryDenied", () => {
    mocks.catalogEntries.set(computerA, {});
    mocks.catalogEntries.set(computerB, {});
    mocks.presentations.set(computerA, {
      serverConfig: { environment: { capabilities: { goatBotProfiles: true, goatBotMembers: true } } },
    });
    mocks.presentations.set(computerB, {
      serverConfig: { environment: { capabilities: { goatBotProfiles: true, goatBotMembers: true } } },
    });
    mocks.homeEnvId = computerA;
    const memberOnB = makeBot({ botId: BotId.make("researcher"), role: "member", environmentId: computerB });
    registry.set(keptAtom("bots", computerA), { bots: [memberOnB] });
    const reads = createAppGoatBotReads(registry);

    // Readable when both A and B are healthy.
    expect(goatBotConversation({ botId: "researcher" }, reads)).toEqual({
      destination: "bot",
      environmentId: computerB,
      botId: "researcher",
      chatThreadId: memberOnB.sessionThreadId,
    });

    // Connection refused on destination B blocks mount of B.
    registry.set(connectionRefusedAtom(computerB), true);
    expect(goatBotConversation({ botId: "researcher" }, reads)).toBeNull();
    registry.set(connectionRefusedAtom(computerB), false);

    // Live listBots permission denial on B blocks mount of B even before effect writes connectionRefusedAtom.
    const deniedAtom = Atom.make(
      AsyncResult.fail({ _tag: "EnvironmentAuthorizationError", message: "forbidden" }),
    );
    mocks.listBotsAtoms.set(JSON.stringify([computerB, { includeDeleted: true }]), deniedAtom);
    const unsub = registry.subscribe(deniedAtom, () => {});
    try {
      expect(goatBotConversation({ botId: "researcher" }, reads)).toBeNull();
    } finally {
      unsub();
    }
  });
});
