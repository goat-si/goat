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
  presentationsEvaluations: 0,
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
  const catalogValueAtom = EffAtom.make(() => ({ isReady: true, entries: mocks.catalogEntries }));
  return {
    environmentCatalog: {
      catalogValueAtom,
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
      presentationsAtom: EffAtom.make(() => {
        mocks.presentationsEvaluations += 1;
        return mocks.presentations;
      }),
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
  const { AsyncResult: EffAsync, Atom: EffAtom } = await import("effect/reactivity");
  return {
    mobilePreferencesAtom: EffAtom.make(EffAsync.initial()),
    mobileGoatBotSelectionAtom: EffAtom.make(() => ({ botRef: mocks.mainBotRef, pickedEnvironmentId: null })),
    mobileGoatBotHomeEnvironmentIdAtom: EffAtom.make(() => mocks.homeEnvId),
    mobileGoatBotPoolRouteAtom: EffAtom.make(() => mocks.poolRoute),
    loadedMobileGoatBotSelection: () => undefined,
    expectedPoolOwner: (owner: { clusterId: string; generation: number; rosterRevision: number; nodeId: string }) => ({
      clusterId: owner.clusterId,
      generation: owner.generation,
      rosterRevision: owner.rosterRevision,
      nodeId: owner.nodeId,
    }),
    pickMobileGoatBotHomeEnvironment: () => null,
    poolOwnerSnapshot: () => ({}),
    poolProfiles: (_route: unknown, bots: ReadonlyArray<BotProfile>) => bots,
    resolveMobileGoatBotPoolRoute: () => undefined,
    routeStillLive: () => mocks.routeLive,
    toMobileGoatBotEnvironmentInputs: () => [],
  };
});

import { environmentCatalog } from "../connection/catalog";
import { connectionRefusedAtom, keptAtom } from "../features/goat-bot/keptPerComputerStore";
import {
  mobileGoatBotHomeEnvironmentIdAtom,
  mobileGoatBotPoolRouteAtom,
  mobileGoatBotSelectionAtom,
} from "./goatBotHomeEnvironment";
import { environmentPresentations } from "./presentation";
import { goatBotConversation } from "./prepare-conversation";
import {
  createAppGoatBotReads,
  readPassiveGoatBotTargetContext,
  readValidObservedAtom,
  resolvePassiveBotTarget,
} from "./threads";

function mountLiveShellAtoms(registry: AtomRegistry.AtomRegistry): () => void {
  const stops = [
    registry.subscribe(environmentCatalog.catalogValueAtom, () => {}),
    registry.subscribe(environmentPresentations.presentationsAtom, () => {}),
    registry.subscribe(mobileGoatBotSelectionAtom, () => {}),
    registry.subscribe(mobileGoatBotHomeEnvironmentIdAtom, () => {}),
    registry.subscribe(mobileGoatBotPoolRouteAtom, () => {}),
  ];
  return () => {
    for (const stop of stops) stop();
  };
}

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
    mocks.presentationsEvaluations = 0;
    mocks.routeLive = true;
  });

  afterEach(() => {
    registry.dispose();
  });

  it("rejects stale Success(waiting=false) and valid-but-unobserved parent atoms after derived child unsubscribes", () => {
    const signal = Atom.make(1);
    const parent = Atom.make((get) =>
      AsyncResult.success({ gen: get(signal) }, { waiting: false }),
    );
    const derived = Atom.make((get) => get(parent));
    const unsub = registry.subscribe(derived, () => {});
    const live = readValidObservedAtom(registry, parent);
    expect(Option.isSome(live)).toBe(true);
    expect(Option.getOrNull(live)).toMatchObject({ _tag: "Success", value: { gen: 1 }, waiting: false });

    // Unsubscribe derived child: parent STILL has currentState()==="valid" and children.size===1,
    // but zero active listener path -> MUST return None!
    unsub();
    expect(Option.isNone(readValidObservedAtom(registry, parent))).toBe(true);

    // Advancing signal marks stale as well -> None.
    registry.set(signal, 2);
    expect(Option.isNone(readValidObservedAtom(registry, parent))).toBe(true);
  });

  it("fails closed on a cold registry without evaluating presentationsAtom", () => {
    const reads = createAppGoatBotReads(registry);
    expect(goatBotConversation({}, reads)).toBeNull();
    expect(mocks.presentationsEvaluations).toBe(0);
    expect(mocks.listBotsMountedCalls).toEqual([]);
  });

  it("fails closed on pooled fleet when listBots is unmounted, waiting, catalog is waiting, or permissions are missing; succeeds with zero speculative RPCs when valid & settled", () => {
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
    const unsubShell = mountLiveShellAtoms(registry);

    const reads = createAppGoatBotReads(registry);
    // Nothing mounted yet -> fails closed with ZERO speculative listBots RPCs and ZERO keptAtom writes.
    expect(goatBotConversation({}, reads)).toBeNull();
    expect(mocks.listBotsMountedCalls).toEqual([]);
    expect(registry.get(keptAtom("bots", hub))).toBeNull();

    // Mount catalog state (initially waiting), settled session, positive permissions, and non-waiting Success listBots.
    const catWaiting = Atom.make(true);
    const catAtom = Atom.make((get) => AsyncResult.success({ generation: 1 }, { waiting: get(catWaiting) }));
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
      // Waiting listBots -> fails closed!
      expect(goatBotConversation({}, reads)).toBeNull();

      // Settled listBots, but waiting catalog Success -> STILL fails closed!
      registry.set(waitingFlag, false);
      expect(goatBotConversation({}, reads)).toBeNull();

      // Settled non-waiting catalog + listBots -> prepares tapped main and member cleanly without touching keptAtom.
      registry.set(catWaiting, false);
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
      unsubShell();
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

    const u0 = mountLiveShellAtoms(registry);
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
      u0();
    }
  });

  it.each([null, computerA])("lets a sole offline member open without preparing history while Home is %s", (home) => {
    mocks.catalogEntries.set(computerA, {});
    mocks.presentations.set(computerA, { serverConfig: null });
    mocks.homeEnvId = home;
    const stop = mountLiveShellAtoms(registry);
    const tap = { botId: "scout", rosterEnvironmentId: computerA };
    try {
      expect(resolvePassiveBotTarget(tap, registry)).toEqual({ kind: "unresolved" });
      expect(goatBotConversation(tap, createAppGoatBotReads(registry))).toBeNull();
      expect(resolvePassiveBotTarget({ ...tap, rosterEnvironmentId: computerB }, registry))
        .toEqual({ kind: "blocked" });
      mocks.routeLive = false;
      expect(resolvePassiveBotTarget(tap, registry)).toEqual({ kind: "blocked" });
      mocks.routeLive = true;
      registry.set(connectionRefusedAtom(computerA), true);
      expect(resolvePassiveBotTarget(tap, registry)).toEqual({ kind: "blocked" });
      expect(mocks.listBotsMountedCalls).toEqual([]);
    } finally {
      stop();
    }
  });

  it("does not treat a known lack of member support as an offline restore", () => {
    mocks.homeEnvId = computerA;
    mocks.catalogEntries.set(computerA, {});
    mocks.presentations.set(computerA, {
      serverConfig: { environment: { capabilities: { goatBotMembers: false } } },
    });
    const stop = mountLiveShellAtoms(registry);
    try {
      const tap = { botId: "scout", rosterEnvironmentId: computerA };
      expect(resolvePassiveBotTarget(tap, registry)).toEqual({ kind: "blocked" });
      expect(mocks.listBotsMountedCalls).toEqual([]);
    } finally {
      stop();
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
    const u0 = mountLiveShellAtoms(registry);
    const reads = createAppGoatBotReads(registry);

    try {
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
        expect(resolvePassiveBotTarget({ botId: "researcher" }, registry)).toEqual({ kind: "blocked" });
      } finally {
        unsub();
      }
    } finally {
      u0();
    }
  });

  it("prefers live observed listBots over stale keptAtom so B->C remap, thread change, and deletion take effect immediately", () => {
    const computerC = EnvironmentId.make("comp-c");
    mocks.catalogEntries.set(computerA, {});
    mocks.catalogEntries.set(computerB, {});
    mocks.catalogEntries.set(computerC, {});
    mocks.presentations.set(computerA, {
      serverConfig: { environment: { capabilities: { goatBotProfiles: true, goatBotMembers: true } } },
    });
    mocks.presentations.set(computerB, {
      serverConfig: { environment: { capabilities: { goatBotProfiles: true, goatBotMembers: true } } },
    });
    mocks.presentations.set(computerC, {
      serverConfig: { environment: { capabilities: { goatBotProfiles: true, goatBotMembers: true } } },
    });
    mocks.homeEnvId = computerA;
    const oldOnB = makeBot({ botId: BotId.make("scout"), role: "member", environmentId: computerB });
    registry.set(keptAtom("bots", computerA), { bots: [oldOnB] });

    const liveRemappedToC = makeBot({
      botId: BotId.make("scout"),
      role: "member",
      environmentId: computerC,
      sessionThreadId: ThreadId.make("scout-thread-v2"),
    });
    const listAtom = Atom.make(AsyncResult.success({ bots: [liveRemappedToC] }, { waiting: false }));
    mocks.listBotsAtoms.set(JSON.stringify([computerA, { includeDeleted: true }]), listAtom);

    const u0 = mountLiveShellAtoms(registry);
    const u1 = registry.subscribe(listAtom, () => {});
    try {
      // Even though keptAtom still holds oldOnB, live listBots immediately resolves computerC + v2 thread.
      expect(resolvePassiveBotTarget({ botId: "scout" }, registry)).toEqual({
        kind: "resolved",
        environmentId: computerC,
        threadId: ThreadId.make("scout-thread-v2"),
      });
      // Live listBots marking bot deleted immediately blocks before keptAtom updates.
      registry.set(
        listAtom,
        AsyncResult.success({ bots: [{ ...liveRemappedToC, state: "deleted" as const }] }, { waiting: false }),
      );
      expect(resolvePassiveBotTarget({ botId: "scout" }, registry)).toEqual({ kind: "blocked" });
      // Live listBots removing bot immediately blocks before keptAtom updates.
      registry.set(listAtom, AsyncResult.success({ bots: [] }, { waiting: false }));
      expect(resolvePassiveBotTarget({ botId: "scout" }, registry)).toEqual({ kind: "blocked" });
    } finally {
      u1();
      u0();
    }
  });

  it("readPassiveGoatBotTargetContext and resolvePassiveBotTarget never evaluate presentationsAtom on a cold registry", () => {
    const coldRegistry = AtomRegistry.make();
    const before = mocks.presentationsEvaluations;
    try {
      expect(readPassiveGoatBotTargetContext(coldRegistry)).toEqual({
        homeEnvironmentId: null,
        poolRoute: null,
        poolRouteLive: false,
        catalog: null,
      });
      expect(resolvePassiveBotTarget({ botId: "researcher" }, coldRegistry)).toEqual({ kind: "blocked" });
      expect(mocks.presentationsEvaluations).toBe(before);
    } finally {
      coldRegistry.dispose();
    }
  });
});
