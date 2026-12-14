// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import {
  BotProfile,
  ChannelListOpenAsksResult,
  EnvironmentId,
  type ChannelListBotsResult,
} from "@goat2/contracts";
import * as Cause from "effect/Cause";
import * as Option from "effect/Option";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import * as Schema from "effect/Schema";
import { act, useLayoutEffect } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

import { environmentCatalog } from "../../connection/catalog";
import { environmentPresentations } from "../../state/presentation";
import {
  installKeptSummaryPersistence,
  refuseConnection,
  startOver,
  rememberKeptAnswer,
  observeKeptSummaryAccount,
} from "./keptPerComputerStore";
import { createKeptSummaryStore, KEPT_SUMMARY_TTL } from "./keptSummaryStore";
import { followKeptPerComputerCatalog } from "./useKeptPerComputer";
import { useMobileBotRoster, useMobileGoatBotMember } from "./useMobileBotRoster";

const foreground = Atom.make(true);
vi.mock("../../lib/appState", async () => {
  const { useAtomValue } = await import("@effect/atom-react");
  return { useAppActive: () => useAtomValue(foreground) };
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
vi.mock("../../state/channels", () => ({
  channelEnvironment: {
    listBots: ({ input }: { input: { includeDeleted?: boolean } }) =>
      input.includeDeleted ? query : basic,
  },
}));
vi.mock("./openAsksRead", () => ({ openAsks: () => idle }));
vi.mock("../../state/environments", async () => {
  const { useAtomValue } = await import("@effect/atom-react");
  return {
    useEnvironments: () => ({
      presentationById: useAtomValue(environmentPresentations.presentationsAtom),
    }),
  };
});
vi.mock("./useMobileGoatBotHomeMode", async () => {
  const { useAtomValue } = await import("@effect/atom-react");
  return {
    useMobileGoatBotHomeMode: () => {
      const machines = useAtomValue(environmentPresentations.presentationsAtom);
      return {
        botRef: machines.size === 10 ? { environmentId: env, threadId: "saved" } : null,
        loaded: true,
        environments: [...machines].map(([environmentId, presentation]) => ({
          environmentId,
          connected: presentation.connection.phase === "connected",
          supportsChannelLedger: presentation.serverConfig !== null,
          homeTarget: { settingsLoaded: presentation.serverConfig !== null, supportsHome: false },
        })),
      };
    },
  };
});

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
type Listing = AsyncResult.AsyncResult<ChannelListBotsResult, unknown>;
const query = Atom.writable(
  (): Listing => AsyncResult.initial(true),
  (ctx, value: Listing) => ctx.setSelf(value),
).pipe(Atom.keepAlive);
const basic = Atom.make<Listing>(AsyncResult.initial(true));
const idle = Atom.make(AsyncResult.initial());
const env = EnvironmentId.make("home");
const now = Date.parse("2026-12-13T10:00:00Z");
const at = new Date(now).toISOString();
function bot(id: string, name: string, extra: object = {}) {
  return Schema.decodeUnknownSync(BotProfile)({
    botId: id,
    role: "member",
    name,
    avatar: null,
    purpose: "Private instructions",
    defaultProjectId: null,
    defaultModelSelection: null,
    environmentId: env,
    sessionThreadId: "private-thread",
    createdAt: at,
    updatedAt: at,
    ...extra,
  });
}
const prior = { bots: [bot("one", "One"), bot("two", "Two")] };
const next = {
  bots: [
    bot("one", "Renamed"),
    bot("three", "New"),
    bot("four", "Hidden", { hidden: true }),
    bot("five", "Deleted", { state: "deleted" }),
  ],
};
const catalog = environmentCatalog.catalogValueAtom as unknown as Atom.Writable<unknown>;
const presentations =
  environmentPresentations.presentationsAtom as unknown as Atom.Writable<unknown>;
afterEach(() => vi.useRealTimers());

async function phone(seed = true) {
  vi.useFakeTimers({ now, toFake: ["Date", "setTimeout", "clearTimeout"] });
  const registry = AtomRegistry.make();
  const accountAtom = Atom.make<string | null>("account");
  const pairing = Atom.make<string | null>(null);
  const disk = new Map<string, string>();
  const open = () =>
    createKeptSummaryStore({
      read: async (_id, kind, scope) => disk.get(kind + scope) ?? null,
      write: async (_id, kind, value, scope) => {
        disk.set(kind + scope, value);
      },
      remove: async (_id, kind, scope) => {
        disk.delete(kind + scope);
      },
      markPurge: async () => disk.clear(),
      deleteSummaries: async () => disk.clear(),
      sweep: async () => {},
    });
  const before = open();
  if (seed) await before.keep(before.lease(env), "bots", "a", now - 1, prior);
  if (seed)
    await before.keep(
      before.lease(env),
      "asks",
      "a",
      now - 1,
      Schema.decodeUnknownSync(ChannelListOpenAsksResult)({
        asks: [
          { botId: "one", taskId: "task", text: "Private question", askedAt: at, kind: "question" },
        ],
        total: 1,
        truncated: false,
      }),
    );
  const store = open();
  const persistence = {
    observeAccount: async (_id: string | null) => {},
    store,
    accountAtom,
    pairingAtom: () => pairing,
    scopes: async (_registry: AtomRegistry.AtomRegistry, _id: EnvironmentId, live: boolean) =>
      registry.get(accountAtom) === "account" ? [live ? (registry.get(pairing) ?? "a") : "a"] : [],
  };
  const uninstall = installKeptSummaryPersistence(registry, persistence);
  const stop = followKeptPerComputerCatalog(registry);
  registry.set(catalog, { isReady: true, entries: new Map([[env, { enabled: true }]]) });
  const link = (phase: string, profiles?: boolean, id = env, members = profiles) => {
    if (phase === "connected" && registry.get(pairing) === null) registry.set(pairing, "a");
    registry.set(
      presentations,
      new Map([
        [
          id,
          {
            connection: { phase },
            serverConfig:
              profiles === undefined
                ? null
                : {
                    environment: {
                      capabilities: { goatBotProfiles: profiles, goatBotMembers: members },
                    },
                  },
          },
        ],
      ]),
    );
  };
  link("disconnected");
  const commits: string[][] = [];
  const counts: number[] = [];
  const sizes: number[] = [];
  let current: ReturnType<typeof useMobileBotRoster>;
  let member: ReturnType<typeof useMobileGoatBotMember>;
  function Probe() {
    const roster = useMobileBotRoster();
    current = roster;
    member = useMobileGoatBotMember("one", env);
    useLayoutEffect(() => {
      sizes.push(roster.bots.length);
      counts.push(roster.summary?.asks?.data.total ?? 0);
      commits.push(roster.bots.flatMap((row) => (row.kind === "member" ? [row.profile.name] : [])));
    });
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () =>
    root.render(
      <RegistryContext value={registry}>
        <Probe />
      </RegistryContext>,
    ),
  );
  return {
    persistence,
    current: () => current,
    leave: () => act(async () => root.render(null)),
    async remount() {
      await act(async () => root.render(null));
      await act(async () =>
        root.render(
          <RegistryContext value={registry}>
            <Probe />
          </RegistryContext>,
        ),
      );
    },
    commits,
    counts,
    sizes,
    link,
    registry,
    accountAtom,
    pairing,
    disk,
    names: () => commits.at(-1),
    member: () => member,
    async [Symbol.asyncDispose]() {
      await act(async () => root.unmount());
      stop();
      uninstall();
      registry.dispose();
    },
  };
}

it("restores before config, keeps every reconnect commit and replaces the summary on settlement", async () => {
  await using app = await phone();
  expect(app.names()).toEqual(["One", "Two"]);
  expect(app.member().missing).toBe(false);
  expect(app.member().member).toBeNull();
  expect(app.sizes).not.toContain(1);
  expect(app.disk.get("asksa")).not.toContain("Private question");
  const first = app.commits.length;
  await act(async () => app.link("connecting"));
  await act(async () => {
    app.registry.set(app.pairing, "a");
    app.link("connected");
  });
  await act(async () => app.link("connected", true));
  expect(app.commits.slice(first)).toEqual(expect.arrayContaining([["One", "Two"]]));
  for (const count of app.counts.slice(first)) expect(count).toBe(1);
  for (const names of app.commits.slice(first)) expect(names).toEqual(["One", "Two"]);
  await act(async () => app.registry.set(query, AsyncResult.success(next)));
  expect(app.names()).toEqual(["Renamed", "New"]);
  expect(app.member().member?.name).toBe("Renamed");
  expect(app.disk.get("botsa")).toContain("Renamed");
  expect(app.disk.get("botsa")).not.toMatch(/Private|private-thread|Hidden|Deleted|Two/);
});

it("keeps full profiles across a disabled read and a pending read, then honors explicit false", async () => {
  await using app = await phone(false);
  await act(async () => {
    app.link("connected", true);
    app.registry.set(query, AsyncResult.success(prior));
  });
  expect(app.names()).toEqual(["One", "Two"]);
  await act(async () => app.link("connected"));
  expect(app.names()).toEqual(["One", "Two"]);
  expect(app.member().member?.name).toBe("One");
  await act(async () => {
    app.registry.set(query, AsyncResult.initial(true));
    app.link("connected", true);
  });
  expect(app.names()).toEqual(["One", "Two"]);
  await act(async () => app.link("connected", false));
  expect(app.names()).toEqual([]);
  await act(async () => app.link("connected"));
  expect(app.names()).toEqual([]);
});

it.each(["refusal", "denial", "restart", "removal", "account", "pairing", "expiry", "unsupported"])(
  "drops restored names immediately on %s",
  async (reason) => {
    await using app = await phone();
    await act(async () => app.link("connected", true));
    expect(app.names()).toEqual(["One", "Two"]);
    const before = app.commits.length;
    await act(async () => {
      switch (reason) {
        case "refusal":
          refuseConnection(app.registry, env);
          break;
        case "denial":
          app.registry.set(
            query,
            AsyncResult.failure(
              Cause.fail({
                _tag: "EnvironmentAuthorizationError",
                message: "Not allowed.",
              }),
            ),
          );
          break;
        case "restart":
          startOver(app.registry, env, "bots");
          break;
        case "removal":
          app.registry.set(catalog, { isReady: true, entries: new Map() });
          break;
        case "account":
          app.registry.set(app.accountAtom, "different");
          break;
        case "pairing":
          app.registry.set(app.pairing, "b");
          break;
        case "expiry":
          await vi.advanceTimersByTimeAsync(KEPT_SUMMARY_TTL);
          break;
        case "unsupported":
          app.link("connected", false);
          break;
      }
    });
    expect(app.names()).toEqual([]);
    expect(app.counts.at(-1)).toBe(0);
    if (reason === "denial" || reason === "refusal") {
      expect(app.member().member).toBeNull();
      expect(app.member().refusedBy).toBeTruthy();
    }
    if (["denial", "removal", "refusal", "expiry", "account"].includes(reason))
      expect(app.disk.size).toBe(0);
    for (const names of app.commits.slice(before)) expect(names).toEqual([]);
  },
);

it("never resolves a restored member against another Home with the same bot id", async () => {
  await using app = await phone();
  const other = EnvironmentId.make("other");
  await act(async () => {
    app.registry.set(catalog, { isReady: true, entries: new Map([[other, { enabled: true }]]) });
    app.link("connected", true, other);
    app.registry.set(
      query,
      AsyncResult.success({ bots: [bot("one", "Different", { environmentId: other })] }),
    );
  });
  expect(app.member().member).toBeNull();
});

it.each(["account", "pairing", "expiry"])(
  "fences an already settled full answer on %s",
  async (reason) => {
    await using app = await phone(false);
    await act(async () => {
      app.link("connected", true);
      app.registry.set(query, AsyncResult.success(prior));
    });
    expect(app.names()).toEqual(["One", "Two"]);
    const before = app.commits.length;
    await act(async () => {
      if (reason === "account") app.registry.set(app.accountAtom, "different");
      if (reason === "pairing") app.registry.set(app.pairing, "b");
      if (reason === "expiry") await vi.advanceTimersByTimeAsync(KEPT_SUMMARY_TTL);
    });
    expect(app.names()).toEqual([]);
    for (const names of app.commits.slice(before)) expect(names).toEqual([]);
    expect(app.member().member).toBeNull();
    await act(async () => app.registry.set(query, AsyncResult.success(next)));
    expect(app.names()).toEqual(["Renamed", "New"]);
  },
);

it("retains the original pairing of a settled answer across a transient missing route", async () => {
  await using app = await phone(false);
  await act(async () => {
    app.link("connected", true);
    app.registry.set(query, AsyncResult.success(prior));
  });
  expect(app.names()).toEqual(["One", "Two"]);
  await act(async () => app.registry.set(app.pairing, null));
  const before = app.commits.length;
  await act(async () => app.registry.set(app.pairing, "b"));
  expect(app.names()).toEqual([]);
  for (const names of app.commits.slice(before)) expect(names).toEqual([]);
});

it.each([true, false])(
  "restores the same account after transient detach (disk seed %s)",
  async (seed) => {
    await using app = await phone(seed);
    if (!seed) {
      await act(async () => {
        app.link("connected", true);
        app.registry.set(query, AsyncResult.success(prior));
      });
      await act(async () => app.link("disconnected"));
    }
    expect(app.names()).toEqual(["One", "Two"]);
    await act(async () => app.registry.set(app.accountAtom, null));
    await act(async () => app.registry.set(app.accountAtom, "account"));
    expect(app.names()).toEqual(["One", "Two"]);
    await act(async () => app.registry.set(app.accountAtom, null));
    await act(async () => app.registry.set(app.accountAtom, "different"));
    expect(app.names()).toEqual([]);
    expect(app.disk.size).toBe(0);
  },
);

const timeout = (): Listing => AsyncResult.failure(Cause.fail(new Error("Connection reset")));

it.each([true, false])(
  "retains only display rows on a failed new list key (disk %s)",
  async (disk) => {
    await using app = await phone(disk);
    if (!disk) {
      await act(async () => {
        app.link("connected", true, env, false);
        app.registry.set(basic, AsyncResult.success(prior));
      });
      app.disk.clear();
    }
    const first = app.commits.length;
    await act(async () => {
      app.link("connected", true);
      app.registry.set(query, timeout());
    });
    expect(app.names()).toEqual(["One", "Two"]);
    for (const names of app.commits.slice(first)) expect(names).toEqual(["One", "Two"]);
    expect(app.current().listedBots).toBeNull();
    expect(app.member().member).toBeNull();
    await act(async () => app.registry.set(query, AsyncResult.success({ bots: [] })));
    expect(app.names()).toEqual([]);
  },
);

it("retries a mounted transport failure, stops on success and never retries denial", async () => {
  await using app = await phone();
  await act(async () => {
    app.link("connected", true);
    app.registry.set(query, timeout());
  });
  await act(async () => vi.advanceTimersByTimeAsync(3000));
  expect(app.registry.get(query).waiting).toBe(true);
  await act(async () => app.registry.set(query, AsyncResult.success(next)));
  await act(async () => vi.advanceTimersByTimeAsync(30000));
  expect(app.names()).toEqual(["Renamed", "New"]);
  expect(app.registry.get(query).waiting).toBe(false);
  await act(async () =>
    app.registry.set(query, AsyncResult.failure(Cause.fail({ cause: { code: "forbidden" } }))),
  );
  await act(async () => vi.advanceTimersByTimeAsync(30000));
  expect(app.registry.get(query).waiting).toBe(false);
  expect(app.disk.size).toBe(0);
  expect(app.names()).toEqual([]);
});

it("keeps verified rows on every commit as a route settles and the catalog refreshes", async () => {
  await using app = await phone();
  const first = app.commits.length;
  await act(async () => {
    app.link("connected");
    app.registry.set(app.pairing, null);
  });
  await act(async () => app.registry.set(app.pairing, "a"));
  await act(async () =>
    app.registry.set(catalog, {
      isReady: true,
      entries: new Map([[env, { enabled: true, label: "Office" }]]),
    }),
  );
  for (const names of app.commits.slice(first)) expect(names).toEqual(["One", "Two"]);
  await act(async () => app.registry.set(app.pairing, "b"));
  expect(app.names()).toEqual([]);
});

it("shows only the new pairing's own disk rows during a switch and purges on denial", async () => {
  await using app = await phone(false);
  const { store } = app.persistence;
  await store.keep(store.lease(env), "bots", "b", now, next);
  await act(async () => {
    app.link("connected", true);
    app.registry.set(query, AsyncResult.success(prior));
  });
  const first = app.commits.length;
  await act(async () => app.registry.set(app.pairing, "b"));
  expect(app.names()).toEqual(["Renamed", "New"]);
  expect(app.commits.slice(first).flat()).not.toContain("One");
  expect(app.member().member).toBeNull();
  await act(async () =>
    app.registry.set(query, AsyncResult.failure(Cause.fail({ code: "permission_denied" }))),
  );
  expect(app.disk.size).toBe(0);
  await act(async () => app.link("disconnected"));
  await app.remount();
  expect(app.names()).toEqual([]);
});

it.each(["account", "observation"])(
  "saves the same answer after late %s even after tab unmount",
  async (late) => {
    await using app = await phone(false);
    let observed = false;
    const scopes = app.persistence.scopes;
    app.persistence.scopes = async (registry, id, live) =>
      (late === "observation" && !observed) || registry.get(app.pairing) === null
        ? []
        : scopes(registry, id, live);
    await act(async () => {
      app.link("connected", true);
      if (late === "account") app.registry.set(app.accountAtom, null);
      app.registry.set(query, AsyncResult.success(prior));
    });
    expect(app.disk.size).toBe(0);
    await act(async () => app.link("disconnected"));
    await app.remount();
    await act(async () => {
      observed = true;
      if (late === "account") app.registry.set(app.accountAtom, "account");
      if (late === "observation") await observeKeptSummaryAccount(app.registry, "account");
    });
    expect(app.disk.get("botsa")).toContain("One");
  },
);

it("does not let an older scope lookup replace an equal-time empty directory", async () => {
  await using app = await phone(false);
  await act(async () => app.registry.set(app.pairing, "a"));
  const blocked = Promise.withResolvers<string[]>();
  app.persistence.scopes = async () => blocked.promise;
  rememberKeptAnswer(app.registry, env, "bots", { timestamp: now, value: prior });
  app.persistence.scopes = async () => ["a"];
  await act(async () =>
    rememberKeptAnswer(app.registry, env, "bots", { timestamp: now, value: { bots: [] } }),
  );
  expect(app.disk.get("botsa")).toContain('"data":[]');
  await act(async () => blocked.resolve(["a"]));
  expect(app.disk.get("botsa")).toContain('"data":[]');
});

it("keeps the saved Home through tab return and reconnect before config among eight online peers", async () => {
  await using app = await phone();
  const fleet = (phase: string) => {
    const peers = Array.from(
      { length: 9 },
      (_, index) =>
        [
          "peer-" + index,
          {
            connection: { phase: index < 8 ? "connected" : "disconnected" },
            serverConfig: { environment: { capabilities: {} } },
          },
        ] as const,
    );
    app.registry.set(
      presentations,
      new Map<string, unknown>([...peers, [env, { connection: { phase }, serverConfig: null }]]),
    );
  };
  await act(async () => fleet("disconnected"));
  await app.remount();
  expect(app.current().environmentId).toBe(env);
  expect(app.names()).toEqual(["One", "Two"]);
  const first = app.commits.length;
  await act(async () => fleet("connecting"));
  await act(async () => fleet("connected"));
  for (const names of app.commits.slice(first)) expect(names).toEqual(["One", "Two"]);
  expect(app.sizes).not.toContain(1);
});

it("cancels background recovery, tries once on foreground and rearms on tab return", async () => {
  await using app = await phone();
  await act(async () => {
    app.link("connected", true);
    app.registry.set(query, timeout());
    app.registry.set(foreground, false);
  });
  const advance = () => act(async () => vi.advanceTimersByTimeAsync(3000));
  await advance();
  expect(app.registry.get(query).waiting).toBe(false);
  await act(async () => app.registry.set(foreground, true));
  await advance();
  expect(app.registry.get(query).waiting).toBe(true);
  await act(async () => app.registry.set(query, timeout()));
  await advance();
  expect(app.registry.get(query).waiting).toBe(false);
  await app.remount();
  await advance();
  expect(app.registry.get(query).waiting).toBe(true);
});

it.each(["route", "account", "refusal"])(
  "discards deferred writes on %s replacement",
  async (change) => {
    await using app = await phone(false);
    await act(async () => app.registry.set(app.pairing, "a"));
    const gate = Promise.withResolvers<string[]>();
    app.persistence.scopes = async () => gate.promise;
    rememberKeptAnswer(app.registry, env, "bots", { timestamp: now, value: next });
    await act(async () => {
      if (change === "route") app.registry.set(app.pairing, "b");
      if (change === "account") app.registry.set(app.accountAtom, "other");
      if (change === "refusal") refuseConnection(app.registry, env);
      gate.resolve(["a"]);
    });
    expect(app.disk.get("botsa") ?? "").not.toContain("Renamed");
    expect(app.disk.has("botsb")).toBe(false);
  },
);

it("does not revive the previous pairing when its replacement is still being verified", async () => {
  await using app = await phone();
  await act(async () => app.link("connected", true));
  const gate = Promise.withResolvers<string[]>();
  app.persistence.scopes = async () => gate.promise;
  await act(async () => app.registry.set(app.pairing, "b"));
  expect(app.names()).toEqual([]);
  await act(async () => app.registry.set(app.pairing, null));
  expect(app.names()).toEqual([]);
  gate.resolve([]);
});

it("does not rebind an unprepared answer to a replacement catalog route", async () => {
  await using app = await phone(false);
  rememberKeptAnswer(app.registry, env, "bots", { timestamp: now, value: prior });
  await act(async () => {
    app.registry.set(catalog, {
      isReady: true,
      entries: new Map([
        [env, { enabled: true, target: { _tag: "BearerConnectionTarget", connectionId: "other" } }],
      ]),
    });
    app.registry.set(app.pairing, "b");
  });
  expect(app.disk.has("botsb")).toBe(false);
});

it("recovers a transient failure during a verified route switch without authorizing its snapshot", async () => {
  await using app = await phone(false);
  const { store } = app.persistence;
  await store.keep(store.lease(env), "bots", "b", now, next);
  await act(async () => {
    app.link("connected", true);
    app.registry.set(query, AsyncResult.success(prior));
  });
  await act(async () => app.registry.set(app.pairing, "b"));
  await act(async () => app.registry.set(query, timeout()));
  expect(app.names()).toEqual(["Renamed", "New"]);
  expect(app.current().readable).toBe(false);
  expect(app.current().listedBots).toBeNull();
  await act(async () => vi.advanceTimersByTimeAsync(3000));
  expect(app.registry.get(query).waiting).toBe(true);
});

it("never assigns an unprepared answer to one of several catalog routes by guess", async () => {
  await using app = await phone(false);
  await act(async () =>
    app.registry.set(catalog, {
      isReady: true,
      entries: new Map([[env, { enabled: true, alternateRoutes: [{}] }]]),
    }),
  );
  rememberKeptAnswer(app.registry, env, "bots", { timestamp: now, value: prior });
  await act(async () => app.registry.set(app.pairing, "b"));
  expect(app.disk.size).toBe(0);
});

it.each(["a", "b"])(
  "requires a fresh listing after late preparation at the same URL (credential %s)",
  async (credential) => {
    await using app = await phone(false);
    const entry = {
      enabled: true,
      target: {
        _tag: "BearerConnectionTarget",
        environmentId: env,
        connectionId: "bearer:home:https://studio.test",
      },
      profile: Option.none(),
    };
    await act(async () => {
      app.registry.set(catalog, { isReady: true, entries: new Map([[env, entry]]) });
      app.link("connected", true);
      app.registry.set(app.pairing, null);
      app.registry.set(query, AsyncResult.success(prior));
    });
    expect(app.disk.size).toBe(0);
    await act(async () => app.link("disconnected"));
    await app.remount();
    expect(app.member().member).toBeNull();
    expect(app.names()).toEqual([]);
    const first = app.commits.length;
    await act(async () => {
      app.registry.set(catalog, { isReady: true, entries: new Map([[env, { ...entry }]]) });
      app.registry.set(app.pairing, credential);
    });
    expect(app.disk.size).toBe(0);
    expect(app.commits.slice(first).flat()).not.toContain("One");
    expect(app.member().member).toBeNull();
    await act(async () => app.link("connected", true));
    expect(app.registry.get(query).waiting).toBe(true);
    await act(async () => app.registry.set(query, AsyncResult.success(next)));
    expect(app.names()).toEqual(["Renamed", "New"]);
    expect(app.disk.get("bots" + credential)).toContain("Renamed");
  },
);

it("treats a transport failure's previousSuccess as display-only", async () => {
  await using app = await phone(false);
  const success = AsyncResult.success(prior);
  await act(async () => {
    app.link("connected", true);
    app.registry.set(query, success);
  });
  await act(async () =>
    app.registry.set(
      query,
      AsyncResult.failure(Cause.fail(new Error("reset")), {
        previousSuccess: Option.some(success),
      }),
    ),
  );
  expect(app.names()).toEqual(["One", "Two"]);
  expect(app.current().listedBots).toBeNull();
  expect(app.member().member).toBeNull();
});

it("retries a new transport failure while a restart still fences all old profiles", async () => {
  await using app = await phone();
  await act(async () => app.link("connected", true));
  await act(async () => startOver(app.registry, env, "bots"));
  await act(async () => app.registry.set(query, timeout()));
  expect(app.names()).toEqual([]);
  expect(app.current().canRetryBots).toBe(true);
  await act(async () => vi.advanceTimersByTimeAsync(3000));
  expect(app.registry.get(query).waiting).toBe(true);
  expect(app.names()).toEqual([]);
});

it("fences a held projection during same-URL bearer re-registration before preparation", async () => {
  await using app = await phone();
  const entry = () => ({
    enabled: true,
    target: {
      _tag: "BearerConnectionTarget",
      environmentId: env,
      connectionId: "bearer:home:https://studio.test",
    },
    profile: Option.none(),
  });
  const register = () =>
    app.registry.set(catalog, { isReady: true, entries: new Map([[env, entry()]]) });
  await act(async () => register());
  expect(app.names()).toEqual(["One", "Two"]);
  await act(async () => {
    app.link("connected");
    app.registry.set(app.pairing, null);
  });
  expect(app.names()).toEqual(["One", "Two"]);
  await act(async () => register());
  expect(app.names()).toEqual([]);
});

it.each([[true, true], [false, true], [true, false]] as const)(
  "invalidates a previously bound warm profile on bearer replacement (mounted %s, preparation gap %s)",
  async (mounted, gap) => {
    await using app = await phone(false);
    const register = () =>
      app.registry.set(catalog, {
        isReady: true,
        entries: new Map([
          [
            env,
            {
              enabled: true,
              target: {
                _tag: "BearerConnectionTarget",
                environmentId: env,
                connectionId: "bearer:home:https://studio.test",
              },
              profile: Option.none(),
            },
          ],
        ]),
      });
    await act(async () => {
      register();
      app.link("connected", true);
      app.registry.set(query, AsyncResult.success(prior));
    });
    expect(app.member().member?.name).toBe("One");
    await act(async () => {
      app.link("connected");
      if (gap) app.registry.set(app.pairing, null);
    });
    expect(app.names()).toEqual(["One", "Two"]);
    if (!mounted) await app.leave();
    const first = app.commits.length;
    await act(async () => register());
    if (!mounted) await app.remount();
    expect(app.member().member).toBeNull();
    expect(app.names()).toEqual([]);
    expect(app.commits.slice(first).flat()).not.toContain("One");
    await act(async () => {
      app.registry.set(app.pairing, "b");
      app.link("connected", true);
    });
    expect(app.member().member).toBeNull();
    await act(async () => app.registry.set(query, AsyncResult.success(next)));
    expect(app.names()).toEqual(["Renamed", "New"]);
    expect(app.disk.get("botsb")).toContain("Renamed");
  },
);
