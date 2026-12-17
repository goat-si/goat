// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import type { HostStatus } from "@goat2/client";
import { BotProfile, EnvironmentId, type ChannelListBotsResult } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import * as Schema from "effect/Schema";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

import { environmentCatalog } from "../../connection/catalog";
import { channelEnvironment } from "../../state/channels";
import { environmentPresentations } from "../../state/presentation";
import { installKeptSummaryPersistence, purgeKeptSummaries } from "./keptPerComputerStore";
import { createKeptSummaryStore } from "./keptSummaryStore";
import { mobilePoolObserver } from "./mobilePoolOwner";
import { followKeptPerComputerCatalog, resetKeptPerComputerForTests } from "./useKeptPerComputer";
import { useMobileBotRoster } from "./useMobileBotRoster";

// Bot Home in Pool mode: the last verified roster stays on screen as display data through drops,
// waiting routes and resumed sessions in this process. It never authorizes an action, is never
// written to disk, and leaves with the pairing, the fleet, a purge or the account.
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
    mobilePreferencesAtom: Atom.make(AsyncResult.success({ homeMode: "bot" })),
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

const hub = EnvironmentId.make("hub");
const now = Date.parse("2026-12-17T09:00:00Z");
const at = new Date(now).toISOString();
const catalogAtom = environmentCatalog.catalogValueAtom as unknown as Atom.Writable<unknown>;
const presentationsAtom = environmentPresentations.presentationsAtom as unknown as Atom.Writable<unknown>;

function bot(id: string, name: string, role: "main" | "member" = "member", extra: object = {}) {
  return Schema.decodeUnknownSync(BotProfile)({
    botId: id, role, state: "active", name, avatar: null, purpose: "Private purpose",
    defaultProjectId: null, defaultModelSelection: null, environmentId: hub,
    sessionThreadId: "thread-" + id, createdAt: at, updatedAt: at, ...extra,
  });
}
const full: ChannelListBotsResult = { bots: [bot("main", "GOAT", "main"), bot("scout", "Scout"), bot("echo", "Echo")] };
const echoDeleted: ChannelListBotsResult = {
  bots: [bot("main", "GOAT", "main"), bot("scout", "Scout"), bot("echo", "Echo", "member", { state: "deleted" })],
};
const owner = {
  v: 1 as const, phase: "ready" as const, clusterId: "fleet", nodeId: hub, generation: "1", rosterRevision: "1",
  roster: { "a/main": "main", "a/scout": "scout", "a/echo": "echo" },
};
const status: HostStatus = {
  type: "host_status", subId: "status",
  pressure: { level: "ok", since: at, reasons: [], loadPerCore: null, eventLoopDelayMs: null },
  disk: { level: "ok", since: at, availableBytes: 100, totalBytes: 200 },
  admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
  poolOwner: owner,
} as HostStatus;
// The Hub deletes Echo: its next roster revision no longer maps it.
const revised: HostStatus = {
  ...status,
  poolOwner: { ...owner, rosterRevision: "2", roster: { "a/main": "main", "a/scout": "scout" } },
} as HostStatus;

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
  for (let index = 0; index < 30; index += 1) await Promise.resolve();
});
type Roster = ReturnType<typeof useMobileBotRoster>;
const names = (roster: Roster) => roster.bots.map((row) => row.profile?.name);

/** One app process. Disk outlives it; the registry, pool readings and React tree do not. */
async function phone(
  disk: Map<string, string>,
  options: { readonly management?: boolean; readonly spare?: boolean } = {},
) {
  const registry = AtomRegistry.make();
  const accountAtom = Atom.make<string | null>("account");
  const pairing = Atom.make<string | null>(null);
  // The pairing proofs secure storage holds for the hub; a re-pair replaces them.
  const proof: { scopes: readonly string[] | "unreadable" } = { scopes: ["a"] };
  const store = createKeptSummaryStore({
    read: async (_id, kind, scope) => disk.get(kind + ":" + scope) ?? null,
    write: async (_id, kind, value, scope) => { disk.set(kind + ":" + scope, value); },
    remove: async (_id, kind, scope) => { disk.delete(kind + ":" + scope); },
    markPurge: async () => disk.clear(),
    deleteSummaries: async () => disk.clear(),
    sweep: async () => {},
  });
  const uninstall = installKeptSummaryPersistence(registry, {
    store, accountAtom, pairingAtom: () => pairing,
    scopes: async () => {
      if (proof.scopes === "unreadable") throw new Error("Secure storage is unavailable");
      return registry.get(accountAtom) === "account" ? proof.scopes : [];
    },
  });
  const stopCatalog = followKeptPerComputerCatalog(registry);
  // A second paired computer that stays offline, as on a phone paired to several machines.
  const spare = EnvironmentId.make("spare");
  registry.set(catalogAtom, {
    isReady: true,
    entries: new Map([[hub, { enabled: true }], ...(options.spare ? [[spare, { enabled: true }] as const] : [])]),
  });
  const link = (phase: string) => {
    if (phase === "connected" && registry.get(pairing) === null) registry.set(pairing, "a");
    const previous = (registry.get(presentationsAtom) as Map<EnvironmentId, { serverConfig: unknown }>).get(hub);
    registry.set(presentationsAtom, new Map([[hub, {
      connection: { phase },
      serverConfig: phase === "connected"
        ? { environment: { capabilities: { channelLedger: true, goatBotProfiles: true, goatBotMembers: true } } }
        : previous?.serverConfig ?? null,
    }], ...(options.spare ? [[spare, { connection: { phase: "offline" }, serverConfig: null }] as const] : [])]));
  };
  link("connecting");
  const seen = { grid: null as unknown as Roster, management: null as unknown as Roster };
  function Home() {
    seen.grid = useMobileBotRoster({ includeSlack: false, retainForDisplay: true });
    seen.management = options.management === false ? seen.management : useMobileBotRoster({ includeSlack: false });
    return null;
  }
  let root = createRoot(document.createElement("div"));
  await act(async () => root.render(<RegistryContext value={registry}><Home /></RegistryContext>));
  await flush();
  // Another screen reading the same roster, such as bot management.
  const reader = async () => {
    function Management() {
      useMobileBotRoster({ includeSlack: false });
      return null;
    }
    const other = createRoot(document.createElement("div"));
    await act(async () => other.render(<RegistryContext value={registry}><Management /></RegistryContext>));
    return () => act(async () => other.unmount());
  };
  const mount = async () => {
    root = createRoot(document.createElement("div"));
    await act(async () => root.render(<RegistryContext value={registry}><Home /></RegistryContext>));
    await flush();
    mounted = true;
  };
  const connect = async (frame: HostStatus = status) => {
    await act(async () => {
      link("connected");
      const probe = mobilePoolObserver(hub);
      observers.push(probe);
      probe.hello(hub);
      probe.status(frame);
      probe.apply();
    });
    await flush();
  };
  const drop = async (phase = "reconnecting") => {
    await act(async () => {
      for (const probe of observers) probe.close();
      link(phase);
    });
    await flush();
  };
  const ownerQuery = (revision = "1") => {
    const entry = [...fixture.listBotAtoms].find(([key]) =>
      key.includes("expectedPoolOwner") && key.includes('"rosterRevision":"' + revision + '"'));
    if (!entry) throw new Error("No owner-qualified roster read");
    return entry[1];
  };
  const answer = async (value: ChannelListBotsResult, revision = "1") => {
    await act(async () => registry.set(ownerQuery(revision), AsyncResult.success(value)));
    await flush();
  };
  const fail = async () => {
    await act(async () => registry.set(ownerQuery(), AsyncResult.failure(Cause.fail({ code: "unavailable" }))));
    await flush();
  };
  const revise = async () => {
    await act(async () => {
      for (const probe of observers) probe.status(revised);
    });
    await flush();
  };
  let mounted = true;
  const unmount = async () => {
    if (mounted) await act(async () => root.unmount());
    mounted = false;
  };
  const close = async () => {
    await unmount();
    stopCatalog();
    uninstall();
    registry.dispose();
  };
  // The spare computer comes on line as a standalone Home (no Pool), or drops again.
  const spareOnline = (on: boolean) => act(async () => {
    const current = registry.get(presentationsAtom) as Map<EnvironmentId, unknown>;
    registry.set(presentationsAtom, new Map(current).set(spare, on
      ? { connection: { phase: "connected" }, serverConfig: { environment: { capabilities: { channelLedger: true, goatBotProfiles: true, goatBotMembers: true } } } }
      : { connection: { phase: "offline" }, serverConfig: null }));
  });
  return Object.assign(seen, { registry, accountAtom, pairing, proof, connect, drop, answer, fail, revise, mount, unmount, close, link, ownerQuery, reader, spareOnline });
}

const homeRecords = (disk: Map<string, string>) => [...disk.keys()].filter((name) => name.startsWith("home"));
const standalone = (() => {
  const { poolOwner: _pool, ...frame } = status;
  return frame as HostStatus;
})();

it("keeps the roster through a transient drop, then says so after the quiet window", async () => {
  const disk = new Map<string, string>();
  const app = await phone(disk);
  try {
    await app.connect();
    await app.answer(full);
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    expect(app.grid.displayOnlyRefresh).toBe(false);

    await app.drop("reconnecting");
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    expect(app.grid.displayOnlyRefresh).toBe(true);
    expect(app.grid.rosterPending).toBe(false);
    expect(app.grid.isRosterCurrent()).toBe(false);
    expect(app.grid.listedBots).toBeNull();
    expect(app.grid.groups.main).toBeNull();
    expect(app.grid.error).toBeNull();
    // Management and chat readers never see display-only rows.
    expect(app.management.bots).toEqual([]);

    // A drop the supervisor is not retrying stays quiet for the grace window, then says so.
    await act(async () => app.link("offline"));
    expect(app.grid.error).toBeNull();
    await act(async () => { vi.advanceTimersByTime(4_000); });
    expect(app.grid.error).toBeNull();
    await act(async () => { vi.advanceTimersByTime(1_500); });
    expect(app.grid.error).toBe("Could not reach the computer.");
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);

    // A tab switch remounts Bot Home with the rows in the same frame.
    await app.unmount();
    await app.mount();
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    expect(homeRecords(disk)).toEqual([]);
  } finally {
    await app.close();
  }
  // Nothing outlives the process.
  const next = await phone(disk);
  try {
    expect(next.grid.bots).toEqual([]);
  } finally {
    await next.close();
  }
});

it("reconciles on foreground resume and drops a deleted bot only after the live answer", async () => {
  const app = await phone(new Map());
  try {
    await app.connect();
    await app.answer(full);
    const settled = app.grid.rosterSession;
    await act(async () => app.registry.set(fixture.foreground, false));
    await app.drop("offline");
    await app.connect();
    await act(async () => app.registry.set(fixture.foreground, true));
    await flush();
    expect(app.grid.rosterSession).not.toBe(settled);
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    expect(app.grid.displayOnlyRefresh).toBe(true);
    expect(app.grid.isRosterCurrent()).toBe(false);
    expect(app.management.bots).toEqual([]);
    // A live answer that still maps Echo but leaves it out is incomplete: Echo stays.
    await app.answer(echoDeleted);
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    // Only the verified snapshot of the revised roster removes it.
    await app.revise();
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    await app.answer(echoDeleted, "2");
    expect(names(app.grid)).toEqual(["GOAT", "Scout"]);
    expect(app.grid.displayOnlyRefresh).toBe(false);
    expect(app.grid.isRosterCurrent()).toBe(true);
    await app.drop();
    expect(names(app.grid)).toEqual(["GOAT", "Scout"]);
  } finally {
    await app.close();
  }
});

it("clears the roster on unpair", async () => {
  const app = await phone(new Map());
  try {
    await app.connect();
    await app.answer(full);
    await app.drop();
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    await act(async () => app.registry.set(catalogAtom, { isReady: true, entries: new Map() }));
    await flush();
    expect(app.grid.bots).toEqual([]);
  } finally {
    await app.close();
  }
});

it("clears the roster on sign-out or account switch", async () => {
  const app = await phone(new Map());
  try {
    await app.connect();
    await app.answer(full);
    await app.drop();
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    await act(async () => app.registry.set(app.accountAtom, "other"));
    await flush();
    expect(app.grid.bots).toEqual([]);
  } finally {
    await app.close();
  }
});

it("does not accept the same answer again after a purge, even through a failed refresh", async () => {
  const app = await phone(new Map());
  try {
    await app.connect();
    await app.answer(full);
    await act(async () => purgeKeptSummaries(app.registry));
    await flush();
    await app.fail();
    expect(app.grid.bots).toEqual([]);
    await app.drop();
    expect(app.grid.bots).toEqual([]);
  } finally {
    await app.close();
  }
});

it("drops rows proven through a replaced pairing for good", async () => {
  const app = await phone(new Map());
  try {
    await app.connect();
    await app.answer(full);
    await app.drop();
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    await act(async () => app.registry.set(app.pairing, "z"));
    await flush();
    expect(app.grid.bots).toEqual([]);
    // Clearing the preparation, as a drop does, cannot show them again.
    await act(async () => app.registry.set(app.pairing, null));
    await flush();
    expect(app.grid.bots).toEqual([]);
  } finally {
    await app.close();
  }
});

it("drops rows for good when the pairing is replaced while the live roster is on screen", async () => {
  const app = await phone(new Map());
  try {
    await app.connect();
    await app.answer(full);
    expect(app.grid.displayOnlyRefresh).toBe(false);
    await act(async () => app.registry.set(app.pairing, "z"));
    await flush();
    await act(async () => app.registry.set(app.pairing, null));
    await app.drop();
    expect(app.grid.bots).toEqual([]);
  } finally {
    await app.close();
  }
});

it("drops the roster when the Home leaves the Pool while Bot Home is not on screen", async () => {
  const app = await phone(new Map());
  try {
    await app.connect();
    await app.answer(full);
    await app.unmount();
    await app.drop();
    await app.connect(standalone);
    await app.drop();
    await app.mount();
    expect(names(app.grid)).not.toContain("Echo");
  } finally {
    await app.close();
  }
});
it("restarts the shared Pool read on an identity change after another reader of it closes", async () => {
  const app = await phone(new Map());
  try {
    await app.connect();
    const closeReader = await app.reader();
    await closeReader();
    const refresh = vi.spyOn(app.registry, "refresh");
    const query = app.ownerQuery();
    await act(async () => app.registry.set(app.accountAtom, "other"));
    await flush();
    expect(refresh.mock.calls.some(([atom]) => atom === query)).toBe(true);
  } finally {
    await app.close();
  }
});

type Change = (app: Awaited<ReturnType<typeof phone>>) => void;
const switchAccount: Change = (app) => app.registry.set(app.accountAtom, "other");
const replacePairing: Change = (app) => app.registry.set(app.pairing, "z");
it.each([
  ["an account switch", "after", switchAccount],
  ["an account switch", "before", switchAccount],
  ["a replaced pairing", "after", replacePairing],
  ["a replaced pairing", "before", replacePairing],
] as const)("keeps no reply requested before %s while Bot Home was closed, answered %s it returns", async (_name, when, change) => {
  const before = when === "before";
  const app = await phone(new Map());
  try {
    await app.connect();
    const query = app.ownerQuery();
    const first = app.registry.get(query);
    await app.unmount();
    // The read is idle with no reader: the change cannot restart it, and its reply lands later.
    await act(async () => change(app));
    await flush();
    await act(async () => { vi.advanceTimersByTime(1_000); });
    const reply = () => act(async () => {
      // Only the original request can answer: a restarted read has replaced it.
      if (app.registry.get(query) === first) app.registry.set(query, AsyncResult.success(full));
    });
    if (before) await reply();
    await app.mount();
    if (!before) await reply();
    await flush();
    await app.drop();
    expect(app.grid.bots).toEqual([]);
  } finally {
    await app.close();
  }
});

it.each([true, false])("keeps a fresh answer requested right after a pairing change, in the same millisecond (second reader: %s)", async (management) => {
  const app = await phone(new Map(), { management });
  try {
    await app.connect();
    await app.answer(full);
    await act(async () => app.registry.set(app.pairing, "z"));
    await flush();
    await app.answer(full);
    await app.drop();
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
  } finally {
    await app.close();
  }
});

it.each([
  ["an account switch", switchAccount],
  ["a replaced pairing", replacePairing],
] as const)("restarts a read that started unnoted before %s when Bot Home returns", async (_name, change) => {
  const app = await phone(new Map());
  try {
    await app.connect();
    await app.unmount();
    // Readability can start the roster's read without members before any Bot Home reader notes it.
    const read = channelEnvironment.listBots({
      environmentId: hub,
      input: { expectedPoolOwner: { clusterId: "fleet", generation: "1", rosterRevision: "1", nodeId: hub } },
    }) as unknown as Atom.Writable<AsyncResult.AsyncResult<ChannelListBotsResult, unknown>>;
    const first = app.registry.get(read);
    await act(async () => change(app));
    await flush();
    await act(async () => {
      app.registry.set(presentationsAtom, new Map([[hub, {
        connection: { phase: "connected" },
        serverConfig: { environment: { capabilities: { channelLedger: true, goatBotProfiles: true, goatBotMembers: false } } },
      }]]));
    });
    await app.mount();
    await act(async () => { vi.advanceTimersByTime(1_000); });
    // Only the original request can answer: a restarted read has replaced it.
    await act(async () => {
      if (app.registry.get(read) === first) app.registry.set(read, AsyncResult.success(full));
    });
    await flush();
    await app.drop();
    expect(app.grid.bots).toEqual([]);
  } finally {
    await app.close();
  }
});

it("keeps the roster through a drop on a phone paired to several computers with no Home picked", async () => {
  const app = await phone(new Map(), { spare: true });
  try {
    await app.connect();
    await app.answer(full);
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    await app.drop("reconnecting");
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    expect(app.grid.displayOnlyRefresh).toBe(true);
    expect(app.grid.rosterPending).toBe(false);
    expect(app.management.bots).toEqual([]);
    await act(async () => app.link("offline"));
    await act(async () => { vi.advanceTimersByTime(5_500); });
    expect(app.grid.error).toBe("Could not reach the computer.");
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    // Back on line, the Pool route returns before its read answers: the kept rows stay.
    await app.connect();
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
  } finally {
    await app.close();
  }
});

it("forgets the dropped Pool Home once another Home becomes current", async () => {
  const app = await phone(new Map(), { spare: true });
  try {
    await app.connect();
    await app.answer(full);
    await app.drop("offline");
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    // The standalone spare becomes Home, then drops: the Pool Home's rows must not come back.
    await app.spareOnline(true);
    await flush();
    expect(app.grid.environmentId).toBe(EnvironmentId.make("spare"));
    await app.spareOnline(false);
    await flush();
    expect(names(app.grid)).not.toContain("Scout");
  } finally {
    await app.close();
  }
});
