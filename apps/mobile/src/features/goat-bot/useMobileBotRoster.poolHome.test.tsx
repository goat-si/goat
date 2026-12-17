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
import { installKeptSummaryPersistence, purgeKeptSummaries } from "./keptPerComputerStore";
import { createKeptSummaryStore, KEPT_SUMMARY_TTL } from "./keptSummaryStore";
import { mobilePoolObserver } from "./mobilePoolOwner";
import { followKeptPerComputerCatalog, resetKeptPerComputerForTests } from "./useKeptPerComputer";
import { useMobileBotRoster } from "./useMobileBotRoster";

// Bot Home in Pool mode: the last verified roster is phone-local display data. It paints before
// the socket connects and through drops, never authorizes an action, and leaves with the pairing.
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
async function phone(disk: Map<string, string>) {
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
  registry.set(catalogAtom, { isReady: true, entries: new Map([[hub, { enabled: true }]]) });
  const link = (phase: string) => {
    if (phase === "connected" && registry.get(pairing) === null) registry.set(pairing, "a");
    const previous = (registry.get(presentationsAtom) as Map<EnvironmentId, { serverConfig: unknown }>).get(hub);
    registry.set(presentationsAtom, new Map([[hub, {
      connection: { phase },
      serverConfig: phase === "connected"
        ? { environment: { capabilities: { channelLedger: true, goatBotProfiles: true, goatBotMembers: true } } }
        : previous?.serverConfig ?? null,
    }]]));
  };
  link("connecting");
  const seen = { grid: null as unknown as Roster, management: null as unknown as Roster };
  function Home() {
    seen.grid = useMobileBotRoster({ includeSlack: false, retainForDisplay: true });
    seen.management = useMobileBotRoster({ includeSlack: false });
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<RegistryContext value={registry}><Home /></RegistryContext>));
  await flush();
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
  return Object.assign(seen, { registry, accountAtom, pairing, proof, connect, drop, answer, revise, unmount, close, link });
}

const state = (disk: Map<string, string>) => JSON.parse(disk.get("home:current") ?? "null");
function seededHome(disk: Map<string, string>, readAt = now - 60_000, scope = "a") {
  disk.set("home:current", JSON.stringify({
    kind: "home", scope, readAt,
    data: {
      clusterId: "fleet",
      bots: [
        { botId: "main", role: "main", name: "GOAT", avatar: null },
        { botId: "scout", role: "member", name: "Scout", avatar: null },
        { botId: "echo", role: "member", name: "Echo", avatar: null },
      ],
    },
  }));
}

it("paints the last verified Pool roster on cold start before the socket connects", async () => {
  const disk = new Map<string, string>();
  seededHome(disk);
  const app = await phone(disk);
  try {
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    expect(app.grid.displayOnlyRefresh).toBe(true);
    expect(app.grid.rosterPending).toBe(false);
    expect(app.grid.isRosterCurrent()).toBe(false);
    expect(app.grid.listedBots).toBeNull();
    expect(app.grid.groups.main).toBeNull();
    expect(app.grid.error).toBeNull();
    // Management and chat readers never see display-only rows.
    expect(app.management.bots).toEqual([]);

    await app.connect();
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    expect(app.grid.displayOnlyRefresh).toBe(true);
    expect(app.grid.isRosterCurrent()).toBe(false);

    // A live answer that still maps Echo but leaves it out is incomplete: Echo stays.
    await app.answer(echoDeleted);
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    expect(app.grid.displayOnlyRefresh).toBe(true);
    // Only the verified snapshot of the revised roster removes it.
    await app.revise();
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    await app.answer(echoDeleted, "2");
    expect(names(app.grid)).toEqual(["GOAT", "Scout"]);
    expect(app.grid.displayOnlyRefresh).toBe(false);
    expect(app.grid.isRosterCurrent()).toBe(true);
  } finally {
    await app.close();
  }
});

it.each([["expired", now - KEPT_SUMMARY_TTL - 1, "a"], ["another pairing's", now - 60_000, "b"]])(
  "ignores an %s cache",
  async (_name, readAt, scope) => {
    const disk = new Map<string, string>();
    seededHome(disk, readAt, scope);
    const app = await phone(disk);
    try {
      expect(app.grid.bots).toEqual([]);
      expect(app.grid.displayOnlyRefresh).toBe(false);
    } finally {
      await app.close();
    }
  },
);

it("keeps the roster through a transient drop and restores it in the next process", async () => {
  const disk = new Map<string, string>();
  const first = await phone(disk);
  try {
    await first.connect();
    await first.answer(full);
    expect(names(first.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    expect(state(disk)).toMatchObject({ kind: "home", scope: "a", readAt: now, data: { clusterId: "fleet" } });
    // The display summary keeps no private profile fields.
    expect(disk.get("home:current")).not.toContain("Private purpose");
    expect(disk.get("home:current")).not.toContain("thread-");

    await first.drop("reconnecting");
    expect(names(first.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    expect(first.grid.displayOnlyRefresh).toBe(true);
    expect(first.grid.rosterPending).toBe(false);
    expect(first.grid.isRosterCurrent()).toBe(false);
    expect(first.grid.error).toBeNull();
    expect(first.management.bots).toEqual([]);

    // A drop the supervisor is not retrying stays quiet for the grace window, then says so.
    await act(async () => first.link("offline"));
    expect(first.grid.error).toBeNull();
    await act(async () => { vi.advanceTimersByTime(4_000); });
    expect(first.grid.error).toBeNull();
    await act(async () => { vi.advanceTimersByTime(1_500); });
    expect(first.grid.error).toBe("Could not reach the computer.");
    expect(names(first.grid)).toEqual(["GOAT", "Scout", "Echo"]);
  } finally {
    await first.close();
  }
  const second = await phone(disk);
  try {
    expect(names(second.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    expect(second.grid.displayOnlyRefresh).toBe(true);
    expect(second.grid.isRosterCurrent()).toBe(false);
  } finally {
    await second.close();
  }
});

it("reconciles on foreground resume and drops a deleted bot only after the live answer", async () => {
  const disk = new Map<string, string>();
  const app = await phone(disk);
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
    await app.revise();
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    await app.answer(echoDeleted, "2");
    expect(names(app.grid)).toEqual(["GOAT", "Scout"]);
    expect(app.grid.displayOnlyRefresh).toBe(false);
    expect(app.grid.isRosterCurrent()).toBe(true);
    expect(state(disk).data.bots.map((row: { name: string }) => row.name)).toEqual(["GOAT", "Scout"]);
  } finally {
    await app.close();
  }
});

it("clears the cached roster on unpair", async () => {
  const disk = new Map<string, string>();
  const app = await phone(disk);
  try {
    await app.connect();
    await app.answer(full);
    await app.drop();
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    await act(async () => app.registry.set(catalogAtom, { isReady: true, entries: new Map() }));
    await flush();
    expect(app.grid.bots).toEqual([]);
    expect(disk.has("home:current")).toBe(false);
  } finally {
    await app.close();
  }
});

it("clears the cached roster on sign-out or account switch", async () => {
  const disk = new Map<string, string>();
  const app = await phone(disk);
  try {
    await app.connect();
    await app.answer(full);
    await app.drop();
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    await act(async () => app.registry.set(app.accountAtom, "other"));
    await flush();
    expect(app.grid.bots).toEqual([]);
    expect(disk.has("home:current")).toBe(false);
  } finally {
    await app.close();
  }
  const next = await phone(disk);
  try {
    expect(next.grid.bots).toEqual([]);
  } finally {
    await next.close();
  }
});

it("paints the Pool roster on cold start even when only asks were kept for the Home", async () => {
  const disk = new Map<string, string>();
  seededHome(disk);
  disk.set("asks:a", JSON.stringify({ kind: "asks", scope: "a", readAt: now - 60_000, data: { asks: [], total: 0, truncated: false } }));
  const app = await phone(disk);
  try {
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    expect(app.grid.displayOnlyRefresh).toBe(true);
  } finally {
    await app.close();
  }
});

it("drops rows proven through a replaced pairing for good", async () => {
  const disk = new Map<string, string>();
  const app = await phone(disk);
  try {
    await app.connect();
    await app.answer(full);
    await app.drop();
    expect(names(app.grid)).toEqual(["GOAT", "Scout", "Echo"]);
    // Secure storage now holds both the old and the new proof; only the prepared one may paint.
    await act(async () => {
      app.proof.scopes = ["a", "z"];
      app.registry.set(app.pairing, "z");
    });
    await flush();
    expect(app.grid.bots).toEqual([]);
    expect(state(disk)).toMatchObject({ retiredAt: now });
    // Clearing the preparation, as a drop does, cannot show them again.
    await act(async () => app.registry.set(app.pairing, null));
    await flush();
    expect(app.grid.bots).toEqual([]);
  } finally {
    await app.close();
  }
});

it("retires the kept roster when the Home leaves the Pool while Bot Home is not on screen", async () => {
  const disk = new Map<string, string>();
  const app = await phone(disk);
  try {
    await app.connect();
    await app.answer(full);
    expect(state(disk)).toMatchObject({ scope: "a" });
    await app.unmount();
    await app.drop();
    const { poolOwner: _pool, ...standalone } = status;
    await app.connect(standalone as HostStatus);
    await app.drop();
    expect(state(disk)).toMatchObject({ retiredAt: now });
  } finally {
    await app.close();
  }
  const next = await phone(disk);
  try {
    expect(next.grid.bots).toEqual([]);
  } finally {
    await next.close();
  }
});
it("drops rows for good when the pairing is replaced while the live roster is on screen", async () => {
  const disk = new Map<string, string>();
  const app = await phone(disk);
  try {
    await app.connect();
    await app.answer(full);
    expect(app.grid.displayOnlyRefresh).toBe(false);
    await act(async () => {
      app.proof.scopes = ["a", "z"];
      app.registry.set(app.pairing, "z");
    });
    await flush();
    await act(async () => app.registry.set(app.pairing, null));
    await app.drop();
    expect(app.grid.bots).toEqual([]);
  } finally {
    await app.close();
  }
});

it("retires another fleet's record durably even while the pairing proof cannot be read", async () => {
  const disk = new Map<string, string>();
  const app = await phone(disk);
  try {
    await app.connect();
    await app.answer(full);
    await app.unmount();
    await app.drop();
    app.proof.scopes = "unreadable";
    const { poolOwner: _pool, ...standalone } = status;
    await app.connect(standalone as HostStatus);
    await app.drop();
    // The tombstone needs no proof, so the next process restores nothing even before any status.
    expect(state(disk)).toMatchObject({ retiredAt: now });
  } finally {
    await app.close();
  }
  const next = await phone(disk);
  try {
    expect(next.grid.bots).toEqual([]);
  } finally {
    await next.close();
  }
});

it("keeps a removal on disk when the proof for writing the new roster cannot be read", async () => {
  const disk = new Map<string, string>();
  const app = await phone(disk);
  try {
    await app.connect();
    await app.answer(full);
    await act(async () => { vi.advanceTimersByTime(1_000); });
    app.proof.scopes = "unreadable";
    await app.revise();
    await app.answer(echoDeleted, "2");
    expect(names(app.grid)).toEqual(["GOAT", "Scout"]);
    expect(state(disk)).toMatchObject({ retiredAt: now + 1_000 });
  } finally {
    await app.close();
  }
  const next = await phone(disk);
  try {
    expect(names(next.grid)).not.toContain("Echo");
  } finally {
    await next.close();
  }
});

it("does not accept the same answer again after a purge", async () => {
  const app = await phone(new Map());
  try {
    await app.connect();
    await app.answer(full);
    await act(async () => purgeKeptSummaries(app.registry));
    await app.drop();
    expect(app.grid.bots).toEqual([]);
  } finally {
    await app.close();
  }
});

it("catches up on a fleet confirmed before the summary persistence was installed", async () => {
  const disk = new Map<string, string>();
  seededHome(disk);
  const probe = mobilePoolObserver(hub);
  observers.push(probe);
  const { poolOwner: _pool, ...standalone } = status;
  probe.hello(hub);
  probe.status(standalone as HostStatus);
  probe.apply();
  const app = await phone(disk);
  try {
    await flush();
    expect(state(disk)).toMatchObject({ retiredAt: now });
    expect(app.grid.bots).toEqual([]);
  } finally {
    await app.close();
  }
});
