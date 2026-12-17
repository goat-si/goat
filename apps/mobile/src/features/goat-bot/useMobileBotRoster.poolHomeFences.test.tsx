// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import type { HostStatus } from "@goat2/client";
import { BotProfile, EnvironmentId, type ChannelListBotsResult } from "@goat2/contracts";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import * as Schema from "effect/Schema";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

import { environmentCatalog } from "../../connection/catalog";
import { environmentPresentations } from "../../state/presentation";
import { installKeptSummaryPersistence, refuseKeptRead } from "./keptPerComputerStore";
import { createKeptSummaryStore } from "./keptSummaryStore";
import { mobilePoolObserver } from "./mobilePoolOwner";
import { followKeptPerComputerCatalog, resetKeptPerComputerForTests } from "./useKeptPerComputer";
import { useMobileBotRoster } from "./useMobileBotRoster";

// A Home on a secondary computer whose Hub is paired directly: the kept roster is bound to both
// computers, both pairings and the fleet, and leaves when any of them changes.
const fixture = vi.hoisted(() => ({
  foreground: null as unknown as Atom.Writable<boolean>,
  listBotAtoms: new Map<string, Atom.Writable<AsyncResult.AsyncResult<ChannelListBotsResult, unknown>>>(),
}));

vi.mock("../../lib/appState", async () => {
  const { Atom } = await import("effect/reactivity");
  const { useAtomValue } = await import("@effect/atom-react");
  fixture.foreground = Atom.make(true);
  return { useAppActive: () => useAtomValue(fixture.foreground) };
});
vi.mock("../../connection/catalog", async () => {
  const { Atom } = await import("effect/reactivity");
  return { environmentCatalog: { catalogValueAtom: Atom.make({ entries: new Map(), isReady: true }) } };
});
vi.mock("../../state/presentation", async () => {
  const { Atom } = await import("effect/reactivity");
  return { environmentPresentations: { presentationsAtom: Atom.make(new Map()) } };
});
vi.mock("../../state/environments", async () => {
  const { useAtomValue } = await import("@effect/atom-react");
  return {
    useEnvironments: () => ({ presentationById: useAtomValue(environmentPresentations.presentationsAtom) }),
  };
});
vi.mock("../../state/preferences", async () => {
  const { Atom, AsyncResult } = await import("effect/reactivity");
  return {
    mobilePreferencesAtom: Atom.make(AsyncResult.success({ homeMode: "bot", goatBotEnvironmentId: "home-a" })),
    updateMobilePreferencesAtom: Atom.make(() => {}),
  };
});
vi.mock("../../state/channels", async () => {
  const { Atom, AsyncResult } = await import("effect/reactivity");
  return {
    channelEnvironment: {
      listBots: ({ environmentId, input }: { environmentId: string; input: Record<string, unknown> }) => {
        const key = environmentId + ":" + JSON.stringify(input);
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
      slackSettings: () => Atom.make(AsyncResult.initial(true)),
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
    useMobileGoatBotEnvironments: () =>
      [...useAtomValue(environmentPresentations.presentationsAtom)].map(([environmentId, presentation]) => ({
        environmentId,
        label: "Studio",
        connected: presentation.connection.phase === "connected",
        ...(presentation.connection.phase === "connecting" || presentation.connection.phase === "reconnecting"
          ? { connecting: true } : {}),
        supportsChannelLedger: presentation.serverConfig !== null,
        homeTarget: { settingsLoaded: presentation.serverConfig !== null, supportsHome: false },
      })),
  };
});

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const home = EnvironmentId.make("home-a");
const hub = EnvironmentId.make("hub");
const now = Date.parse("2026-12-17T09:00:00Z");
const at = new Date(now).toISOString();
const catalogAtom = environmentCatalog.catalogValueAtom as unknown as Atom.Writable<unknown>;
const presentationsAtom = environmentPresentations.presentationsAtom as unknown as Atom.Writable<unknown>;

function bot(id: string, name: string, role: "main" | "member" = "member") {
  return Schema.decodeUnknownSync(BotProfile)({
    botId: id, role, state: "active", name, avatar: null, purpose: "Private purpose",
    defaultProjectId: null, defaultModelSelection: null, environmentId: hub,
    sessionThreadId: "thread-" + id, createdAt: at, updatedAt: at,
  });
}
const full: ChannelListBotsResult = { bots: [bot("main", "GOAT", "main"), bot("scout", "Scout"), bot("echo", "Echo")] };
const roster = { "a/main": "main", "a/scout": "scout", "a/echo": "echo" };
function frame(id: EnvironmentId, pool: "fleet" | "other" | "none"): HostStatus {
  return {
    type: "host_status", subId: "status",
    pressure: { level: "ok", since: at, reasons: [], loadPerCore: null, eventLoopDelayMs: null },
    disk: { level: "ok", since: at, availableBytes: 100, totalBytes: 200 },
    admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
    ...(pool === "none" ? {} : {
      ...(id === hub ? {} : { poolMain: { nodeId: hub, botId: "main" } }),
      poolOwner: { v: 1, phase: "ready", clusterId: pool, nodeId: hub, generation: "1", rosterRevision: "1", roster },
    }),
  } as HostStatus;
}

type Observer = ReturnType<typeof mobilePoolObserver>;
let observers: Observer[] = [];
beforeEach(() => {
  vi.useFakeTimers({ now, toFake: ["Date", "setTimeout", "clearTimeout"] });
});
afterEach(() => {
  for (const probe of observers) probe.close();
  observers = [];
  vi.useRealTimers();
  fixture.listBotAtoms.clear();
  resetKeptPerComputerForTests();
});

const flush = () => act(async () => {
  for (let index = 0; index < 40; index += 1) await Promise.resolve();
});
type Roster = ReturnType<typeof useMobileBotRoster>;
const names = (value: Roster) => value.bots.map((row) => row.profile?.name);

/** One app process. Disk (per computer) and keychain proofs outlive it. */
async function phone(disk: Map<string, string>, proofs: Map<EnvironmentId, string>) {
  const registry = AtomRegistry.make();
  const accountAtom = Atom.make<string | null>("account");
  const pairings = new Map([home, hub].map((id) => [id, Atom.make<string | null>(null)] as const));
  const key = (id: EnvironmentId | null, kind: string, scope: string) => id + "|" + kind + ":" + scope;
  const drop = (id: EnvironmentId | null) => {
    for (const name of [...disk.keys()]) if (id === null || name.startsWith(id + "|")) disk.delete(name);
  };
  const store = createKeptSummaryStore({
    read: async (id, kind, scope) => disk.get(key(id, kind, scope)) ?? null,
    write: async (id, kind, value, scope) => { disk.set(key(id, kind, scope), value); },
    remove: async (id, kind, scope) => { disk.delete(key(id, kind, scope)); },
    markPurge: async (id) => drop(id),
    deleteSummaries: async (id) => drop(id),
    sweep: async () => {},
  });
  const uninstall = installKeptSummaryPersistence(registry, {
    store, accountAtom, pairingAtom: (id) => pairings.get(id)!,
    scopes: async (_registry, id) => (registry.get(accountAtom) === "account" && proofs.has(id) ? [proofs.get(id)!] : []),
  });
  const stopCatalog = followKeptPerComputerCatalog(registry);
  registry.set(catalogAtom, { isReady: true, entries: new Map([[home, { enabled: true }], [hub, { enabled: true }]]) });
  const link = (phase: string) => {
    if (phase === "connected") for (const id of [home, hub]) registry.set(pairings.get(id)!, proofs.get(id) ?? null);
    registry.set(presentationsAtom, new Map([home, hub].map((id) => [id, {
      connection: { phase },
      serverConfig: phase === "connected"
        ? { environment: { capabilities: { channelLedger: true, goatBotProfiles: true, goatBotMembers: true } } }
        : null,
    }])));
  };
  link("connecting");
  const seen = { grid: null as unknown as Roster };
  function Home() {
    seen.grid = useMobileBotRoster({ includeSlack: false, retainForDisplay: true });
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<RegistryContext value={registry}><Home /></RegistryContext>));
  await flush();
  const connect = async (pool: "fleet" | "other" | "none" = "fleet") => {
    await act(async () => {
      link("connected");
      for (const id of [hub, home]) {
        const probe = mobilePoolObserver(id);
        observers.push(probe);
        probe.hello(id);
        probe.status(frame(id, pool));
        probe.apply();
      }
    });
    await flush();
  };
  const disconnect = async () => {
    await act(async () => {
      for (const probe of observers) probe.close();
      link("reconnecting");
    });
    await flush();
  };
  const answer = async (value: ChannelListBotsResult) => {
    const entry = [...fixture.listBotAtoms].find(([name]) => name.startsWith(hub + ":") && name.includes("expectedPoolOwner"));
    if (!entry) throw new Error("No owner-qualified roster read");
    await act(async () => registry.set(entry[1], AsyncResult.success(value)));
    await flush();
  };
  const close = async () => {
    await act(async () => root.unmount());
    stopCatalog();
    uninstall();
    registry.dispose();
  };
  return Object.assign(seen, { registry, pairings, connect, disconnect, answer, close });
}

const proofsOf = () => new Map<EnvironmentId, string>([[home, "pa"], [hub, "pb"]]);
// Kept rosters on disk; tombstones are not.
const kept = (disk: Map<string, string>) =>
  [...disk].filter(([name, value]) => name.includes("|home:") && "scope" in JSON.parse(value)).map(([name]) => name);
async function settledThenDropped(disk: Map<string, string>, proofs = proofsOf()) {
  const app = await phone(disk, proofs);
  await app.connect();
  await app.answer(full);
  expect(app.grid.poolRoute?.sourceId).toBe(home);
  expect(app.grid.poolRoute?.environmentId).toBe(hub);
  expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
  // Two computers' pairings cannot be retired together on disk: this Home lives for the process.
  expect(kept(disk)).toEqual([]);
  await app.disconnect();
  expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
  expect(app.grid.displayOnlyRefresh).toBe(true);
  return app;
}

// Runs first: Pool readings are process state, and later tests confirm other fleets.
it("retires the secondary's older roster when the Hub answers through its own pairing", async () => {
  const disk = new Map<string, string>();
  disk.set("home-a|home:current", JSON.stringify({
    kind: "home", scope: "pa", readAt: now - 60_000,
    data: { clusterId: "fleet", bots: [{ botId: "main", role: "main", name: "Old", avatar: null }] },
  }));
  const app = await phone(disk, proofsOf());
  try {
    // The secondary once answered for itself; that roster paints before the socket connects.
    expect(names(app.grid)).toEqual(["Old"]);
    await app.connect();
    await app.answer(full);
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    expect(kept(disk)).toEqual([]);
    await app.disconnect();
    await act(async () => refuseKeptRead(app.registry, hub, "bots"));
    await flush();
    expect(app.grid.bots).toEqual([]);
  } finally {
    await app.close();
  }
});

it("keeps a secondary Home's roster through a drop but never writes it to disk", async () => {
  const disk = new Map<string, string>();
  const app = await settledThenDropped(disk);
  await app.close();
  const next = await phone(disk, proofsOf());
  try {
    expect(next.grid.bots).toEqual([]);
  } finally {
    await next.close();
  }
});

it("drops the roster when the Hub refuses the read", async () => {
  const app = await settledThenDropped(new Map());
  try {
    await act(async () => refuseKeptRead(app.registry, hub, "bots"));
    await flush();
    expect(app.grid.bots).toEqual([]);
  } finally {
    await app.close();
  }
});

it("drops the roster for good when the Hub is paired again with a different key", async () => {
  const app = await settledThenDropped(new Map());
  try {
    await act(async () => app.registry.set(app.pairings.get(hub)!, "pz"));
    await flush();
    expect(app.grid.bots).toEqual([]);
    await act(async () => app.registry.set(app.pairings.get(hub)!, null));
    await flush();
    expect(app.grid.bots).toEqual([]);
  } finally {
    await app.close();
  }
});

it("does not bring back the previous fleet after the Home joins another one and drops", async () => {
  const app = await settledThenDropped(new Map());
  try {
    await app.connect("other");
    expect(names(app.grid)).not.toContain("Echo");
    await app.disconnect();
    expect(app.grid.bots).toEqual([]);
  } finally {
    await app.close();
  }
});

it("does not bring back the Pool roster after the Home leaves the Pool and drops", async () => {
  const app = await settledThenDropped(new Map());
  try {
    await app.connect("none");
    await app.disconnect();
    expect(names(app.grid)).not.toContain("Echo");
  } finally {
    await app.close();
  }
});
