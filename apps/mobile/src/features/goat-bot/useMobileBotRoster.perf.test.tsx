// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import {
  BotProfile,
  ChannelListOpenAsksResult,
  EnvironmentId,
  type ChannelListBotsResult,
} from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import * as Schema from "effect/Schema";
import { act, useLayoutEffect } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import { environmentCatalog } from "../../connection/catalog";
import { environmentPresentations } from "../../state/presentation";
import {
  installKeptSummaryPersistence,
  refuseConnection,
} from "./keptPerComputerStore";
import { createKeptSummaryStore } from "./keptSummaryStore";
import { followKeptPerComputerCatalog, resetKeptPerComputerForTests } from "./useKeptPerComputer";
import { useMobileBotRoster } from "./useMobileBotRoster";
import { useMobileGoatBotModeWithOfflineSummary } from "./useMobileGoatBotHomeMode";
import { useMobileOpenAsks } from "./useMobileOpenAsks";

const fixture = vi.hoisted(() => ({
  foreground: null as unknown as Atom.Writable<boolean>,
  listBotAtoms: new Map<string, Atom.Writable<AsyncResult.AsyncResult<ChannelListBotsResult, unknown>>>(),
  listBotInputs: [] as Array<Record<string, unknown>>,
  slackCalls: 0,
  poolRoute: undefined as unknown,
  homeBotRef: null as { readonly environmentId: EnvironmentId; readonly threadId: string } | null,
}));

vi.mock("../../lib/appState", async () => {
  const { Atom } = await import("effect/reactivity");
  const { useAtomValue } = await import("@effect/atom-react");
  fixture.foreground = Atom.make(true);
  return { useAppActive: () => useAtomValue(fixture.foreground) };
});
vi.mock("../../connection/catalog", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    environmentCatalog: { catalogValueAtom: Atom.make({ entries: new Map(), isReady: true }) },
  };
});
vi.mock("../../state/presentation", async () => {
  const { Atom } = await import("effect/reactivity");
  return { environmentPresentations: { presentationsAtom: Atom.make(new Map()) } };
});
vi.mock("../../state/environments", async () => {
  const { useAtomValue } = await import("@effect/atom-react");
  return {
    useEnvironments: () => ({
      presentationById: useAtomValue(environmentPresentations.presentationsAtom),
    }),
  };
});
vi.mock("../../state/preferences", async () => {
  const { Atom, AsyncResult } = await import("effect/reactivity");
  return {
    mobilePreferencesAtom: Atom.make(
      AsyncResult.success<{
        readonly homeMode?: "bot" | "thread";
        readonly goatBotRef?: { readonly environmentId: EnvironmentId; readonly threadId: string };
      }>({ homeMode: "bot" }),
    ),
    updateMobilePreferencesAtom: Atom.make(() => {}),
  };
});
vi.mock("../../state/channels", async () => {
  const { Atom, AsyncResult } = await import("effect/reactivity");
  const slackAtom = Atom.make(AsyncResult.success([{ enabled: true }]));
  return {
    channelEnvironment: {
      listBots: ({
        environmentId,
        input,
      }: {
        environmentId: string;
        input: Record<string, unknown>;
      }) => {
        const key = `${environmentId}:${JSON.stringify(input)}`;
        fixture.listBotInputs.push({ environmentId, ...input });
        let atom = fixture.listBotAtoms.get(key);
        if (!atom) {
          atom = Atom.writable(
            (): AsyncResult.AsyncResult<ChannelListBotsResult, unknown> => AsyncResult.initial(true),
            (ctx, value: AsyncResult.AsyncResult<ChannelListBotsResult, unknown>) => ctx.setSelf(value),
          ).pipe(Atom.keepAlive);
          fixture.listBotAtoms.set(key, atom);
        }
        return atom;
      },
      slackSettings: () => {
        fixture.slackCalls += 1;
        return slackAtom;
      },
    },
  };
});
vi.mock("./openAsksRead", async () => {
  const { Atom, AsyncResult } = await import("effect/reactivity");
  const idle = Atom.make(AsyncResult.initial(true));
  return { openAsks: () => idle };
});
vi.mock("@react-navigation/native", () => ({
  StackActions: { popTo: vi.fn(), replace: vi.fn() },
  useNavigation: () => ({ getState: () => ({ index: 0, routes: [{ name: "Home" }] }), dispatch: vi.fn() }),
  useNavigationState: () => false,
}));
vi.mock("@goat2/client-runtime/relay", async () => {
  const { Atom } = await import("effect/reactivity");
  return { managedRelaySessionAtom: Atom.make({ accountId: "account" }) };
});
vi.mock("./useMobileGoatBotEnvironments", async () => {
  const { useAtomValue } = await import("@effect/atom-react");
  const { environmentPresentations } = await import("../../state/presentation");
  return {
    useMobileGoatBotEnvironments: () => {
      const machines = useAtomValue(environmentPresentations.presentationsAtom);
      return [...machines].map(([environmentId, presentation]) => ({
        environmentId,
        connected: presentation.connection.phase === "connected",
        supportsChannelLedger: presentation.serverConfig !== null,
        homeTarget: { settingsLoaded: presentation.serverConfig !== null, supportsHome: false },
      }));
    },
  };
});
vi.mock("./mobilePoolOwner", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./mobilePoolOwner")>();
  return {
    ...actual,
    mobilePoolRoute: (...args: Parameters<typeof actual.mobilePoolRoute>) =>
      fixture.poolRoute !== undefined ? (fixture.poolRoute as never) : actual.mobilePoolRoute(...args),
  };
});

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const env = EnvironmentId.make("home");
const peer = EnvironmentId.make("peer-1");
const now = Date.parse("2026-12-15T10:00:00Z");
const at = new Date(now).toISOString();

function bot(id: string, name: string, role: "main" | "member" = "member") {
  return Schema.decodeUnknownSync(BotProfile)({
    botId: id,
    role,
    state: "active",
    name,
    avatar: null,
    purpose: "Helper",
    defaultProjectId: null,
    defaultModelSelection: null,
    environmentId: env,
    sessionThreadId: `thread-${id}`,
    createdAt: at,
    updatedAt: at,
  });
}

const seededBots: ChannelListBotsResult = {
  bots: [bot("main", "GOAT", "main"), bot("scout", "Scout"), bot("echo", "Echo")],
};
const seededAsks = Schema.decodeUnknownSync(ChannelListOpenAsksResult)({
  asks: [{ botId: "scout", taskId: "task-1", text: "Need approval", askedAt: at, kind: "question" }],
  total: 1,
  truncated: false,
});

const catalogAtom = environmentCatalog.catalogValueAtom as unknown as Atom.Writable<unknown>;
const presentationsAtom =
  environmentPresentations.presentationsAtom as unknown as Atom.Writable<unknown>;

afterEach(() => {
  vi.useRealTimers();
  fixture.listBotAtoms.clear();
  fixture.listBotInputs = [];
  fixture.slackCalls = 0;
  fixture.poolRoute = undefined;
  fixture.homeBotRef = null;
  resetKeptPerComputerForTests();
});

describe("mobile bot roster first-open performance and #6039 live path", () => {
  it("renders real main+member names immediately without waiting for slow asks restore", async () => {
    vi.useFakeTimers({ now, toFake: ["Date", "setTimeout", "clearTimeout"] });
    const registry = AtomRegistry.make();
    const accountAtom = Atom.make<string | null>("account");
    const pairing = Atom.make<string | null>(null);
    const disk = new Map<string, string>();
    const asksGate = Promise.withResolvers<void>();
    const readOrder: string[] = [];

    const seedStore = createKeptSummaryStore({
      read: async (_id, kind, scope) => disk.get(`${kind}:${scope}`) ?? null,
      write: async (_id, kind, value, scope) => {
        disk.set(`${kind}:${scope}`, value);
      },
      remove: async (_id, kind, scope) => {
        disk.delete(`${kind}:${scope}`);
      },
      markPurge: async () => disk.clear(),
      deleteSummaries: async () => disk.clear(),
      sweep: async () => {},
    });
    await seedStore.keep(seedStore.lease(env), "bots", "a", now - 10, seededBots);
    await seedStore.keep(seedStore.lease(env), "asks", "a", now - 10, seededAsks);

    const store = createKeptSummaryStore({
      read: async (_id, kind, scope) => {
        readOrder.push(kind);
        if (kind === "asks") await asksGate.promise;
        return disk.get(`${kind}:${scope}`) ?? null;
      },
      write: async (_id, kind, value, scope) => {
        disk.set(`${kind}:${scope}`, value);
      },
      remove: async (_id, kind, scope) => {
        disk.delete(`${kind}:${scope}`);
      },
      markPurge: async () => disk.clear(),
      deleteSummaries: async () => disk.clear(),
      sweep: async () => {},
    });

    const uninstall = installKeptSummaryPersistence(registry, {
      store,
      accountAtom,
      pairingAtom: () => pairing,
      scopes: async () => ["a"],
    });
    const stop = followKeptPerComputerCatalog(registry);
    registry.set(catalogAtom, { isReady: true, entries: new Map([[env, { enabled: true }]]) });
    registry.set(
      presentationsAtom,
      new Map([
        [
          env,
          {
            connection: { phase: "disconnected" },
            serverConfig: null,
            entry: { target: { label: "Studio" } },
          },
        ],
      ]),
    );

    let current!: ReturnType<typeof useMobileBotRoster>;
    function Probe() {
      current = useMobileBotRoster();
      return null;
    }

    const root = createRoot(document.createElement("div"));
    try {
      await act(async () =>
        root.render(
          <RegistryContext value={registry}>
            <Probe />
          </RegistryContext>,
        ),
      );
      // While asks SQLite read is still blocked, bots must already be populated (main + real members).
      expect(current.bots.map((row) => row.profile?.name)).toEqual(["GOAT", "Scout", "Echo"]);
      expect(current.restoring).toBe(false);
      // Now unblock asks: ask summary merges in cleanly.
      await act(async () => {
        asksGate.resolve();
        await Promise.resolve();
      });
      expect(current.bots.map((row) => row.profile?.name)).toEqual(["GOAT", "Scout", "Echo"]);
      expect(current.summary?.asks?.data.total).toBe(1);
    } finally {
      await act(async () => root.unmount());
      stop();
      uninstall();
      registry.dispose();
    }
  });

  it("deduplicates concurrent scopes and batches invalidation checks across simultaneous cold-launch readers, while still re-checking on remount", async () => {
    vi.useFakeTimers({ now, toFake: ["Date", "setTimeout", "clearTimeout"] });
    const registry = AtomRegistry.make();
    const accountAtom = Atom.make<string | null>("account");
    const pairing = Atom.make<string | null>(null);
    const disk = new Map<string, string>();
    const scopesGate = Promise.withResolvers<string[]>();
    let scopeCalls = 0;
    let invalidationHasCalls = 0;
    let maxConcurrentInvalidations = 0;
    let inFlightInvalidations = 0;

    const seedStore = createKeptSummaryStore({
      read: async (_id, kind, scope) => disk.get(`${kind}:${scope}`) ?? null,
      write: async (_id, kind, value, scope) => {
        disk.set(`${kind}:${scope}`, value);
      },
      remove: async (_id, kind, scope) => {
        disk.delete(`${kind}:${scope}`);
      },
      markPurge: async () => disk.clear(),
      deleteSummaries: async () => disk.clear(),
      sweep: async () => {},
    });
    await seedStore.keep(seedStore.lease(env), "bots", "a", now - 10, seededBots);
    await seedStore.keep(seedStore.lease(env), "asks", "a", now - 10, seededAsks);

    const store = createKeptSummaryStore(
      {
        read: async (_id, kind, scope) => disk.get(`${kind}:${scope}`) ?? null,
        write: async (_id, kind, value, scope) => {
          disk.set(`${kind}:${scope}`, value);
        },
        remove: async (_id, kind, scope) => {
          disk.delete(`${kind}:${scope}`);
        },
        markPurge: async () => disk.clear(),
        deleteSummaries: async () => disk.clear(),
        sweep: async () => {},
      },
      {
        mark: async () => {},
        has: async () => {
          invalidationHasCalls += 1;
          inFlightInvalidations += 1;
          maxConcurrentInvalidations = Math.max(maxConcurrentInvalidations, inFlightInvalidations);
          await Promise.resolve();
          inFlightInvalidations -= 1;
          return false;
        },
        clear: async () => {},
      },
    );

    const uninstall = installKeptSummaryPersistence(registry, {
      store,
      accountAtom,
      pairingAtom: () => pairing,
      scopes: async () => {
        scopeCalls += 1;
        return scopesGate.promise;
      },
    });
    const stop = followKeptPerComputerCatalog(registry);
    registry.set(catalogAtom, { isReady: true, entries: new Map([[env, { enabled: true }]]) });
    registry.set(
      presentationsAtom,
      new Map([
        [
          env,
          {
            connection: { phase: "disconnected" },
            serverConfig: null,
            entry: { target: { label: "Studio" } },
          },
        ],
      ]),
    );

    let roster!: ReturnType<typeof useMobileBotRoster>;
    function ColdLaunchConsumers() {
      roster = useMobileBotRoster();
      useMobileGoatBotModeWithOfflineSummary(true);
      useMobileOpenAsks(env, true);
      return null;
    }

    const root = createRoot(document.createElement("div"));
    try {
      await act(async () =>
        root.render(
          <RegistryContext value={registry}>
            <ColdLaunchConsumers />
          </RegistryContext>,
        ),
      );
      await act(async () => {
        scopesGate.resolve(["a"]);
        await Promise.resolve();
      });

      expect(roster.bots.map((row) => row.profile?.name)).toEqual(["GOAT", "Scout", "Echo"]);
      // Concurrent cold-launch callers share ONE scopes() verification and ONE batched restore turn.
      expect(scopeCalls).toBe(1);
      // 2 parallel invalidation checks (global + env), never 4+ serial checks.
      expect(invalidationHasCalls).toBe(2);
      expect(maxConcurrentInvalidations).toBe(2);

      // Remount MUST still run fresh keychain/account/grant verification (no cross-mount reuse cache).
      await act(async () => root.render(null));
      await act(async () =>
        root.render(
          <RegistryContext value={registry}>
            <ColdLaunchConsumers />
          </RegistryContext>,
        ),
      );
      expect(scopeCalls).toBe(2);
      expect(roster.bots.map((row) => row.profile?.name)).toEqual(["GOAT", "Scout", "Echo"]);

      // Refusal drops restored names immediately.
      await act(async () => refuseConnection(registry, env));
      expect(roster.bots.filter((row) => row.kind === "member")).toEqual([]);
    } finally {
      await act(async () => root.unmount());
      stop();
      uninstall();
      registry.dispose();
    }
  });

  it("does not discard an in-flight restore when an unrelated peer updates the catalog", async () => {
    vi.useFakeTimers({ now, toFake: ["Date", "setTimeout", "clearTimeout"] });
    const registry = AtomRegistry.make();
    const accountAtom = Atom.make<string | null>("account");
    const pairing = Atom.make<string | null>(null);
    const disk = new Map<string, string>();
    const scopesGate = Promise.withResolvers<string[]>();
    let scopeCalls = 0;

    const seedStore = createKeptSummaryStore({
      read: async (_id, kind, scope) => disk.get(`${kind}:${scope}`) ?? null,
      write: async (_id, kind, value, scope) => {
        disk.set(`${kind}:${scope}`, value);
      },
      remove: async (_id, kind, scope) => {
        disk.delete(`${kind}:${scope}`);
      },
      markPurge: async () => disk.clear(),
      deleteSummaries: async () => disk.clear(),
      sweep: async () => {},
    });
    await seedStore.keep(seedStore.lease(env), "bots", "a", now - 10, seededBots);

    const store = createKeptSummaryStore({
      read: async (_id, kind, scope) => disk.get(`${kind}:${scope}`) ?? null,
      write: async (_id, kind, value, scope) => {
        disk.set(`${kind}:${scope}`, value);
      },
      remove: async (_id, kind, scope) => {
        disk.delete(`${kind}:${scope}`);
      },
      markPurge: async () => disk.clear(),
      deleteSummaries: async () => disk.clear(),
      sweep: async () => {},
    });

    const envEntry = { enabled: true };
    const uninstall = installKeptSummaryPersistence(registry, {
      store,
      accountAtom,
      pairingAtom: () => pairing,
      scopes: async () => {
        scopeCalls += 1;
        return scopesGate.promise;
      },
    });
    const stop = followKeptPerComputerCatalog(registry);
    registry.set(catalogAtom, { isReady: true, entries: new Map([[env, envEntry]]) });
    registry.set(
      presentationsAtom,
      new Map([
        [
          env,
          {
            connection: { phase: "disconnected" },
            serverConfig: null,
            entry: { target: { label: "Studio" } },
          },
        ],
      ]),
    );

    let roster!: ReturnType<typeof useMobileBotRoster>;
    function Probe() {
      roster = useMobileBotRoster();
      return null;
    }

    const root = createRoot(document.createElement("div"));
    try {
      await act(async () =>
        root.render(
          <RegistryContext value={registry}>
            <Probe />
          </RegistryContext>,
        ),
      );
      expect(scopeCalls).toBe(1);
      // Another peer arrives in the catalog while env's Keychain verification is in flight.
      await act(async () => {
        registry.set(catalogAtom, {
          isReady: true,
          entries: new Map([
            [env, envEntry],
            [peer, { enabled: true }],
          ]),
        });
      });
      await act(async () => {
        scopesGate.resolve(["a"]);
        await Promise.resolve();
      });
      expect(scopeCalls).toBe(1);
      expect(roster.bots.map((row) => row.profile?.name)).toEqual(["GOAT", "Scout", "Echo"]);
      // Post-restore unrelated peer connection churn must NOT trigger extra restores either.
      const { mobilePreferencesAtom } = await import("../../state/preferences");
      await act(async () => {
        registry.set(
          mobilePreferencesAtom as unknown as Atom.Writable<unknown>,
          AsyncResult.success({
            homeMode: "bot",
            goatBotRef: { environmentId: env, threadId: "bot" },
          }),
        );
        registry.set(
          presentationsAtom,
          new Map([
            [
              env,
              {
                connection: { phase: "disconnected" },
                serverConfig: null,
                entry: { target: { label: "Studio" } },
              },
            ],
            [
              peer,
              {
                connection: { phase: "connected" },
                serverConfig: null,
                entry: { target: { label: "Peer" } },
              },
            ],
          ]),
        );
      });
      expect(scopeCalls).toBe(1);
      expect(roster.bots.map((row) => row.profile?.name)).toEqual(["GOAT", "Scout", "Echo"]);
      expect(roster.homeBotRef).toEqual({ environmentId: env, threadId: "bot" });
    } finally {
      await act(async () => root.unmount());
      stop();
      uninstall();
      registry.dispose();
    }
  });

  it("on #6039 pooled live path: avoids duplicate unfenced listBots RPC, skips slack when includeSlack is false, exposes homeBotRef and poolRoute, and enforces fenced refusal", async () => {
    const registry = AtomRegistry.make();
    const stop = followKeptPerComputerCatalog(registry);
    const owner = {
      clusterId: "cluster-1",
      nodeId: String(env),
      generation: "1",
      rosterRevision: "4",
      roster: { "origin/main": "main", "origin/scout": "scout", "origin/echo": "echo" },
    };
    fixture.poolRoute = { environmentId: env, sourceId: env, owner };
    registry.set(catalogAtom, { isReady: true, entries: new Map([[env, { enabled: true }]]) });
    registry.set(
      presentationsAtom,
      new Map([
        [
          env,
          {
            connection: { phase: "connected" },
            serverConfig: {
              environment: {
                capabilities: {
                  goatBotProfiles: true,
                  goatBotMembers: true,
                  slackChannel: true,
                },
              },
            },
          },
        ],
      ]),
    );

    const fencedKey = `${env}:${JSON.stringify({
      includeDeleted: true,
      expectedPoolOwner: {
        clusterId: owner.clusterId,
        generation: owner.generation,
        rosterRevision: owner.rosterRevision,
        nodeId: owner.nodeId,
      },
    })}`;

    let roster!: ReturnType<typeof useMobileBotRoster>;
    const memberCommits: string[][] = [];
    function Probe() {
      roster = useMobileBotRoster({ includeSlack: false });
      useLayoutEffect(() => {
        memberCommits.push(
          roster.bots.flatMap((row) => (row.kind === "member" ? [row.profile.name] : [])),
        );
      });
      return null;
    }

    const root = createRoot(document.createElement("div"));
    try {
      await act(async () =>
        root.render(
          <RegistryContext value={registry}>
            <Probe />
          </RegistryContext>,
        ),
      );
      // Only the fenced listBots query must be touched; NO duplicate unfenced listBots RPC!
      expect([...fixture.listBotAtoms.keys()]).toEqual([fencedKey]);
      // Slack settings RPC is skipped when includeSlack is false.
      expect(fixture.slackCalls).toBe(0);
      expect(roster.slackEnabled).toBe(false);
      // homeBotRef and poolRoute are exposed for BotsTabScreen.
      expect(roster.poolRoute).toBe(fixture.poolRoute);
      expect(roster.homeBotRef).toBeNull();

      // Deliver fenced live bots.
      await act(async () => {
        registry.set(fixture.listBotAtoms.get(fencedKey)!, AsyncResult.success(seededBots));
      });
      expect(roster.bots.map((row) => row.profile?.name)).toEqual(["GOAT", "Scout", "Echo"]);
      expect(roster.readable).toBe(true);

      // Fenced refusal drops roster and marks readable=false in the same render.
      const before = memberCommits.length;
      await act(async () => {
        registry.set(
          fixture.listBotAtoms.get(fencedKey)!,
          AsyncResult.failure(
            Cause.fail({ _tag: "EnvironmentAuthorizationError", message: "Not allowed." }),
          ),
        );
      });
      expect(roster.readable).toBe(false);
      expect(memberCommits[before]).toEqual([]);
    } finally {
      await act(async () => root.unmount());
      stop();
      registry.dispose();
    }
  });

  it("clears held summary when invisible (blocking A -> B -> unprepared resurrection), re-verifies on foreground, and evicts orphaned in-flight restores on unmount", async () => {
    const { useKeptBotSummary } = await import("./useOfflineBotSummary");
    vi.useFakeTimers({ now, toFake: ["Date", "setTimeout", "clearTimeout"] });
    const registry = AtomRegistry.make();
    const accountAtom = Atom.make<string | null>("account").pipe(Atom.keepAlive);
    const pairing = Atom.make<string | null>("a").pipe(Atom.keepAlive);
    const disk = new Map<string, string>();
    let asksGate: ReturnType<typeof Promise.withResolvers<void>> | null = null;
    let scopeCalls = 0;
    let currentScopes: string[] = ["a"];

    const seedStore = createKeptSummaryStore({
      read: async (_id, kind, scope) => disk.get(`${kind}:${scope}`) ?? null,
      write: async (_id, kind, value, scope) => {
        disk.set(`${kind}:${scope}`, value);
      },
      remove: async (_id, kind, scope) => {
        disk.delete(`${kind}:${scope}`);
      },
      markPurge: async () => disk.clear(),
      deleteSummaries: async () => disk.clear(),
      sweep: async () => {},
    });
    await seedStore.keep(seedStore.lease(env), "bots", "a", now - 10, seededBots);
    await seedStore.keep(seedStore.lease(env), "asks", "a", now - 10, seededAsks);

    const store = createKeptSummaryStore({
      read: async (_id, kind, scope) => {
        if (kind === "asks" && asksGate !== null) await asksGate.promise;
        return disk.get(`${kind}:${scope}`) ?? null;
      },
      write: async (_id, kind, value, scope) => {
        disk.set(`${kind}:${scope}`, value);
      },
      remove: async (_id, kind, scope) => {
        disk.delete(`${kind}:${scope}`);
      },
      markPurge: async () => disk.clear(),
      deleteSummaries: async () => disk.clear(),
      sweep: async () => {},
    });

    const uninstall = installKeptSummaryPersistence(registry, {
      store,
      accountAtom,
      pairingAtom: () => pairing,
      scopes: async () => {
        scopeCalls += 1;
        return currentScopes;
      },
    });
    const stop = followKeptPerComputerCatalog(registry);
    registry.set(catalogAtom, { isReady: true, entries: new Map([[env, { enabled: true }]]) });
    registry.set(
      presentationsAtom,
      new Map([
        [
          env,
          {
            connection: { phase: "connected" },
            serverConfig: null,
            entry: { target: { label: "Studio" } },
          },
        ],
      ]),
    );

    let summary: ReturnType<typeof useKeptBotSummary>;
    function Probe(props: { readonly visible: boolean }) {
      summary = useKeptBotSummary(env, props.visible, true);
      return null;
    }

    const root = createRoot(document.createElement("div"));
    try {
      await act(async () =>
        root.render(
          <RegistryContext value={registry}>
            <Probe visible />
          </RegistryContext>,
        ),
      );
      expect(summary?.bots?.data.map((row) => row.name)).toEqual(["GOAT", "Scout", "Echo"]);
      expect(scopeCalls).toBe(1);

      // Foreground return must re-verify credentials via scopes().
      await act(async () => registry.set(fixture.foreground, false));
      await act(async () => registry.set(fixture.foreground, true));
      expect(scopeCalls).toBe(2);

      // A -> hidden -> B -> unprepared -> visible must NOT resurrect pairing A.
      await act(async () =>
        root.render(
          <RegistryContext value={registry}>
            <Probe visible={false} />
          </RegistryContext>,
        ),
      );
      await act(async () => registry.set(pairing, "b"));
      await act(async () => registry.set(pairing, null));
      await act(async () =>
        root.render(
          <RegistryContext value={registry}>
            <Probe visible />
          </RegistryContext>,
        ),
      );
      expect(summary).toBeUndefined();

      // Unmount mid-flight (after earlyBots, while asks is blocked) evicts orphaned flight so
      // remount runs a fresh scopes() check and does not reuse revoked earlyBots.
      asksGate = Promise.withResolvers<void>();
      await act(async () => registry.set(pairing, "a"));
      expect(summary?.bots?.data.map((row) => row.name)).toEqual(["GOAT", "Scout", "Echo"]);
      const callsBeforeUnmount = scopeCalls;
      await act(async () => root.render(null));
      currentScopes = [];
      await act(async () =>
        root.render(
          <RegistryContext value={registry}>
            <Probe visible />
          </RegistryContext>,
        ),
      );
      expect(scopeCalls).toBe(callsBeforeUnmount + 1);
      asksGate.resolve();
      await act(async () => {
        await Promise.resolve();
      });
      expect(summary).toBeNull();
    } finally {
      asksGate?.resolve();
      await act(async () => root.unmount());
      stop();
      uninstall();
      registry.dispose();
    }
  });

  it("keeps restorePair serialized on rejection and supports pipe characters in EnvironmentId", async () => {
    const asksGate = Promise.withResolvers<void>();
    const readsStarted = Promise.withResolvers<void>();
    let asksDone = false;
    let purgeQueued = false;
    let purgeStartedWhileAsksRunning = false;

    const store = createKeptSummaryStore({
      read: async (_id, kind) => {
        if (kind === "bots") {
          readsStarted.resolve();
          throw new Error("bots-read-failed");
        }
        await asksGate.promise;
        asksDone = true;
        return null;
      },
      write: async () => {},
      remove: async () => {},
      markPurge: async () => {},
      deleteSummaries: async () => {},
      sweep: async () => {
        if (purgeQueued && !asksDone) purgeStartedWhileAsksRunning = true;
      },
    });
    const pipeEnv = EnvironmentId.make("env|with|pipes");
    const restoring = store.restorePair(store.lease(pipeEnv), ["a"], now).catch(() => "failed");
    await readsStarted.promise;
    purgeQueued = true;
    const purging = store.purge(pipeEnv);
    await Promise.resolve();
    await Promise.resolve();
    expect(purgeStartedWhileAsksRunning).toBe(false);
    asksGate.resolve();
    expect(await restoring).toBe("failed");
    await purging;
    expect(asksDone).toBe(true);
    expect(purgeStartedWhileAsksRunning).toBe(false);

    // Pipe characters in EnvironmentId must not break scoped readableAtom parsing.
    const { isComputerReadable } = await import("./useKeptPerComputer");
    const registry = AtomRegistry.make();
    const stop = followKeptPerComputerCatalog(registry);
    try {
      registry.set(catalogAtom, { isReady: true, entries: new Map([[pipeEnv, { enabled: true }]]) });
      expect(
        isComputerReadable(registry, pipeEnv, false, {
          clusterId: "cluster",
          generation: "1",
          rosterRevision: "1",
          nodeId: String(pipeEnv),
        }),
      ).toBe(true);
    } finally {
      stop();
      registry.dispose();
    }
  });
});
