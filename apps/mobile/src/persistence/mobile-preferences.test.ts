import { describe, expect, it } from "@effect/vitest";
import { REMOVED_STORAGE_VALUE } from "@goat2/client-runtime/storage-migration";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import { beforeEach, vi } from "vite-plus/test";

const { values, reads, beforeSecureRead } = vi.hoisted(() => ({
  values: new Map<string, string>(),
  reads: [] as string[],
  beforeSecureRead: vi.fn<() => void>(),
}));

// No SQLite in tests: the store runs on its secure-storage fallback, which sanitizes the same way.
vi.mock("./mobile-database-migration", () => ({
  openMigratedMobileDatabase: () => Promise.reject(new Error("no sqlite in tests")),
}));
vi.mock("expo-secure-store", () => ({
  getItemAsync: async (key: string) => {
    reads.push(key);
    beforeSecureRead();
    return values.get(key) ?? null;
  },
  setItemAsync: async (key: string, value: string) => {
    values.set(key, value);
  },
  deleteItemAsync: async (key: string) => {
    values.delete(key);
  },
}));

import * as MobileDatabase from "./mobile-database";
import * as MobilePreferences from "./mobile-preferences";
import * as MobileSecureStorage from "./mobile-secure-storage";

const storeLayer = Layer.mergeAll(MobileDatabase.layer, MobileSecureStorage.layer);
const loadFresh = MobilePreferences.make().pipe(
  Effect.flatMap((store) => store.load),
  Effect.provide(storeLayer),
);

const seedStoredPreferences = (preferences: Record<string, unknown>) =>
  Effect.gen(function* () {
    const storage = yield* MobileSecureStorage.MobileSecureStorage;
    yield* storage.setItem(
      "goat.preferences.fallback",
      JSON.stringify({ payload: JSON.stringify(preferences), updatedAt: 1 }),
    );
  }).pipe(Effect.provide(MobileSecureStorage.layer));

beforeEach(() => {
  values.clear();
  reads.length = 0;
  beforeSecureRead.mockReset();
});

it.effect("ignores the old enabled Plan preference without losing other preferences", () =>
  Effect.gen(function* () {
    yield* seedStoredPreferences({ planModeEnabled: true, followUpBehavior: "queue" });
    const loaded = yield* loadFresh;
    expect(loaded.followUpBehavior).toBe("queue");
    expect(loaded).not.toHaveProperty("planModeEnabled");
  }),
);

describe("mobile language preference", () => {
  it.effect("keeps the chosen language across an app restart", () =>
    Effect.gen(function* () {
      yield* MobilePreferences.make().pipe(
        Effect.flatMap((store) => store.savePatch({ language: "ko" })),
        Effect.provide(storeLayer),
      );

      expect((yield* loadFresh).language).toBe("ko");
    }),
  );

  it.effect("drops a stored language that is not a string", () =>
    Effect.gen(function* () {
      yield* seedStoredPreferences({ language: 42, followUpBehavior: "queue" });

      const loaded = yield* loadFresh;
      expect(loaded.followUpBehavior).toBe("queue");
      expect("language" in loaded).toBe(false);
    }),
  );

  it.effect("loads preferences saved by a build without the setting as unset", () =>
    Effect.gen(function* () {
      yield* seedStoredPreferences({ followUpBehavior: "steer" });

      const loaded = yield* loadFresh;
      expect(loaded.followUpBehavior).toBe("steer");
      expect(loaded.language).toBeUndefined();
    }),
  );
});
// A database that opens; preferences use only its preferences row.
const openedDatabase = (
  row: { current: MobileDatabase.StoredPreferencesJson | null },
  gate?: Promise<void>,
  beforeRead: Effect.Effect<void, MobileDatabase.MobileDatabaseError> = Effect.void,
) => {
  const unused = Effect.die(new Error("not used by preferences"));
  return Layer.mergeAll(
    Layer.succeed(
      MobileDatabase.MobileDatabase,
      MobileDatabase.MobileDatabase.of({
        loadNoteOutbox: unused,
        saveNoteOutbox: () => unused,
        removeNoteOutbox: () => unused,
        loadCache: () => unused,
        listCache: () => unused,
        saveCache: () => unused,
        removeCache: () => unused,
        sweepBotSummaryCache: () => unused,
        deleteBotSummaryCache: () => unused,
        clearCacheKind: () => unused,
        clearEnvironmentCache: () => unused,
        clearAllCaches: unused,
        inspectCaches: unused,
        loadPreferencesJson: beforeRead.pipe(
          Effect.andThen(gate ? Effect.promise(() => gate) : Effect.void),
          Effect.map(() => (row.current === null ? Option.none() : Option.some(row.current))),
        ),
        savePreferencesJson: (payload, updatedAt) =>
          Effect.sync(() => {
            row.current = { payload, updatedAt };
          }),
      }),
    ),
    MobileSecureStorage.layer,
  );
};
it("starts the secure fallback read while the database read is pending", async () => {
  let release = () => {};
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  const loading = Effect.runPromise(
    MobilePreferences.make().pipe(
      Effect.flatMap((store) => store.load),
      Effect.provide(openedDatabase({ current: null }, gate)),
    ),
  );
  // A microtask checkpoint is sufficient for both immediate storage effects to start.
  for (let i = 0; i < 30 && reads.length === 0; i++) await Promise.resolve();
  try {
    expect(reads).toContain("goat.preferences.fallback");
  } finally {
    release();
  }
  await loading;
});
const fallbackItem = MobileSecureStorage.MobileSecureStorage.pipe(
  Effect.flatMap((storage) => storage.getItem("goat.preferences.fallback")),
  Effect.provide(MobileSecureStorage.layer),
);

describe("preferences when the database opens on Android (#3549)", () => {
  it.effect(
    "guard: preferences kept in the fallback load unchanged and move into the database (#3549)",
    () =>
      Effect.gen(function* () {
        yield* seedStoredPreferences({ language: "ko", followUpBehavior: "steer" });
        const withoutDatabase = yield* loadFresh;
        const row = { current: null as MobileDatabase.StoredPreferencesJson | null };

        const withDatabase = yield* MobilePreferences.make().pipe(
          Effect.flatMap((store) => store.load),
          Effect.provide(openedDatabase(row)),
        );

        expect(withDatabase).toEqual(withoutDatabase);
        expect(row.current?.updatedAt).toBe(1);
        expect(JSON.parse(row.current?.payload ?? "null")).toEqual({
          language: "ko",
          followUpBehavior: "steer",
        });
        expect(yield* fallbackItem).toBeNull();
      }),
  );
});

describe("mobile tool-call visibility preference", () => {
  it.effect("keeps the choice across an app restart and drops a value it does not know", () =>
    Effect.gen(function* () {
      yield* MobilePreferences.make().pipe(
        Effect.flatMap((store) => store.savePatch({ toolCallVisibility: "zen" })),
        Effect.provide(storeLayer),
      );
      expect((yield* loadFresh).toolCallVisibility).toBe("zen");

      yield* seedStoredPreferences({ toolCallVisibility: "summaries", followUpBehavior: "queue" });
      const loaded = yield* loadFresh;
      expect(loaded.followUpBehavior).toBe("queue");
      expect("toolCallVisibility" in loaded).toBe(false);
    }),
  );
});

it.effect("keeps PR activity visibility across a restart and rejects malformed stored values", () =>
  Effect.gen(function* () {
    const selection = { bots: true, resolved: false };
    yield* seedStoredPreferences({ pullRequestActivityVisibility: selection });
    expect(Reflect.get(yield* loadFresh, "pullRequestActivityVisibility")).toEqual(selection);
    yield* seedStoredPreferences({
      pullRequestActivityVisibility: { bots: "yes", resolved: false },
    });
    expect(Reflect.get(yield* loadFresh, "pullRequestActivityVisibility")).toBeUndefined();
  }),
);

it.effect("limits saved view count and field length on write", () =>
  Effect.gen(function* () {
    const view = {
      id: "id",
      name: "view",
      environmentId: null,
      query: "x".repeat(201),
      controls: {
        state: "open" as const,
        involvement: "all" as const,
        filters: {},
        sort: "updated" as const,
      },
    };
    const store = yield* MobilePreferences.make();
    expect((yield* Effect.result(store.savePatch({ pullRequestSavedViews: [view] })))._tag).toBe(
      "Failure",
    );
    expect(
      (yield* Effect.result(
        store.savePatch({
          pullRequestSavedViews: Array.from({ length: 51 }, () => ({ ...view, query: "" })),
        }),
      ))._tag,
    ).toBe("Failure");
  }).pipe(Effect.provide(storeLayer)),
);

it.effect("keeps valid saved views across a read and a later save when another is malformed", () =>
  Effect.gen(function* () {
    const view = {
      id: "valid",
      name: "Kept",
      environmentId: null,
      query: "",
      controls: {
        state: "open" as const,
        involvement: "all" as const,
        filters: {},
        sort: "updated" as const,
      },
    };
    yield* seedStoredPreferences({
      pullRequestSavedViews: [view, { ...view, query: "x".repeat(201) }],
    });
    const store = yield* MobilePreferences.make();
    expect((yield* store.load).pullRequestSavedViews).toEqual([view]);
    yield* store.savePatch({ followUpBehavior: "queue" });
    expect((yield* store.load).pullRequestSavedViews).toEqual([view]);
  }).pipe(Effect.provide(storeLayer)),
);

it.effect("does not overwrite unreadable saved-view data when another setting changes", () =>
  Effect.gen(function* () {
    yield* seedStoredPreferences({ pullRequestSavedViews: "unreadable", language: "en" });
    const store = yield* MobilePreferences.make();
    expect((yield* Effect.result(store.savePatch({ language: "ko" })))._tag).toBe("Success");
    const payload = JSON.parse(values.get("goat.preferences.fallback") ?? "{}").payload as string;
    expect(JSON.parse(payload).language).toBe("ko");
    expect(payload).toContain('"pullRequestSavedViews":"unreadable"');
  }).pipe(Effect.provide(storeLayer)),
);

it.effect(
  "keeps a hand-picked GOAT Bot computer across a restart and drops an unreadable one",
  () =>
    Effect.gen(function* () {
      yield* seedStoredPreferences({ goatBotEnvironmentId: "mac-studio" });
      expect((yield* loadFresh).goatBotEnvironmentId).toBe("mac-studio");
      for (const unreadable of ["", 7, null]) {
        yield* seedStoredPreferences({ goatBotEnvironmentId: unreadable });
        expect(yield* loadFresh).not.toHaveProperty("goatBotEnvironmentId");
      }
    }),
);

describe("initial preference read overlap", () => {
  const fallback = "goat.preferences.fallback";
  const stored = (language: string) => JSON.stringify({ language });
  async function fixture(payload: string | null = stored("en"), failFirst = false) {
    const row = { current: payload === null ? null : { payload, updatedAt: 2 } };
    const release = Promise.withResolvers<void>();
    const entered = Promise.withResolvers<void>();
    const select = vi.fn(() => {
      entered.resolve();
      return failFirst && select.mock.calls.length === 1;
    });
    const store = await Effect.runPromise(MobilePreferences.make().pipe(
      Effect.provide(openedDatabase(row, release.promise, Effect.suspend(() =>
        select()
          ? Effect.fail(new MobileDatabase.MobileDatabaseError({ operation: "load-preferences", cause: "offline" }))
          : Effect.void,
      ))),
    ));
    return { row, store, select, entered: entered.promise, release: release.resolve };
  }

  it("shares only the first overlapping reads, never a later load or another store", async () => {
    const a = await fixture();
    const b = await fixture(stored("ko"));
    const delayedWrite = a.store.savePatch({ language: "fr" });
    const pair = (store: typeof a.store) =>
      Promise.all([Effect.runPromise(store.load), Effect.runPromise(store.load)]);
    const first = pair(a.store);
    const second = pair(b.store);
    await Promise.all([a.entered, b.entered]);
    a.release();
    b.release();
    expect((await first).map((p) => p.language)).toEqual(["en", "en"]);
    expect((await second).map((p) => p.language)).toEqual(["ko", "ko"]);
    expect(a.select).toHaveBeenCalledOnce();
    expect(b.select).toHaveBeenCalledOnce();
    expect(reads.filter((key) => key === fallback)).toHaveLength(2);
    a.row.current = { payload: stored("ja"), updatedAt: 3 };
    expect((await pair(a.store)).map((p) => p.language)).toEqual(["ja", "ja"]);
    expect(a.select).toHaveBeenCalledTimes(3);
    expect((await Effect.runPromise(delayedWrite)).language).toBe("fr");
  });

  it("shares a confirmed empty store without extra legacy or fallback lookups", async () => {
    const f = await fixture(null);
    const first = Effect.runPromise(f.store.load);
    await f.entered;
    const next = Effect.runPromise(f.store.load);
    f.release();
    expect(await Promise.all([first, next])).toEqual([{}, {}]);
    expect(f.select).toHaveBeenCalledOnce();
    expect(reads).toEqual([fallback, "t3code.preferences.fallback", "goat.preferences", "t3code.preferences"]);
  });

  for (const status of ["overflow", "unreadable", undefined] as const) {
    it(`reparses independent nested values and preserves saved view status ${status}`, async () => {
      const f = await fixture(JSON.stringify({
        workspaceSelections: { threads: { threadId: "th", environmentId: "e" } },
        pullRequestSavedViews: status === "overflow" ? Array(51).fill({}) : status,
      }));
      const one = Effect.runPromise(f.store.load);
      await f.entered;
      const two = Effect.runPromise(f.store.load);
      f.release();
      const [left, right] = await Promise.all([one, two]);
      expect(f.select).toHaveBeenCalledOnce();
      expect(right).toEqual(left);
      expect(right.workspaceSelections?.threads?.threadId).toBe("th");
      expect(right.workspaceSelections?.threads).not.toBe(left.workspaceSelections?.threads);
      expect(right.pullRequestSavedViewsStatus).toBe(status);
      expect(Object.hasOwn(right, "pullRequestSavedViewsStatus")).toBe(status !== undefined);
    });
  }

  for (const operation of ["update", "savePatch"] as const) {
    it(`does not let a queued ${operation} or a later reader use the old row`, async () => {
      const f = await fixture();
      const one = Effect.runPromise(f.store.load);
      await f.entered;
      const write = Effect.runPromise(operation === "update"
        ? f.store.update((p) => ({ language: p.language + "-changed" }))
        : f.store.savePatch({ language: "en-changed" }));
      const next = Effect.runPromise(f.store.load);
      f.release();
      expect((await one).language).toBe("en");
      expect((await write).language).toBe("en-changed");
      expect((await next).language).toBe("en-changed");
      expect(f.select).toHaveBeenCalledTimes(3);
    });
  }

  it("a writer starting after publication invalidates a follower still waiting for its permit", async () => {
    const f = await fixture();
    const first = Effect.runPromise(f.store.load.pipe(
      Effect.flatMap(() => f.store.savePatch({ language: "ko" })),
    ));
    await f.entered;
    const waiting = Effect.runPromise(f.store.load);
    f.release();
    expect((await waiting).language).toBe("en");
    expect((await first).language).toBe("ko");
    expect(f.select).toHaveBeenCalledTimes(3);
  });

  it("interrupting the first reader lets queued readers retry independently", async () => {
    const f = await fixture();
    const leader = Effect.runFork(f.store.load);
    await f.entered;
    const next = Effect.runPromise(f.store.load);
    const last = Effect.runPromise(f.store.load);
    await Effect.runPromise(Fiber.interrupt(leader));
    f.release();
    expect((await next).language).toBe("en");
    expect((await last).language).toBe("en");
    expect(f.select).toHaveBeenCalledTimes(3);
  });

  it("interrupting one waiter leaves the leader and other waiter intact", async () => {
    const f = await fixture();
    const first = Effect.runPromise(f.store.load);
    await f.entered;
    const cancelled = Effect.runFork(f.store.load);
    const waiting = Effect.runPromise(f.store.load);
    await Effect.runPromise(Fiber.interrupt(cancelled));
    f.release();
    expect((await first).language).toBe("en");
    expect((await waiting).language).toBe("en");
    expect(f.select).toHaveBeenCalledOnce();
  });

  it("retries after a missing Keychain answer even when the database alone was usable", async () => {
    const f = await fixture();
    values.set(fallback, JSON.stringify({ payload: stored("ko"), updatedAt: 3 }));
    beforeSecureRead.mockImplementationOnce(() => { throw new Error("locked"); });
    const first = Effect.runPromise(f.store.load);
    await f.entered;
    const second = Effect.runPromise(f.store.load);
    f.release();
    expect((await first).language).toBe("en");
    expect((await second).language).toBe("ko");
    expect(f.row.current?.payload).toBe(stored("ko"));
    expect(f.select).toHaveBeenCalledTimes(2);
  });

  it("never shares a Keychain error or reopens the batch on the first retry", async () => {
    const f = await fixture(null);
    beforeSecureRead.mockImplementationOnce(() => { throw new Error("locked"); });
    const first = Effect.runPromise(Effect.result(f.store.load));
    await f.entered;
    const second = Effect.runPromise(f.store.load);
    const third = Effect.runPromise(f.store.load);
    f.release();
    expect(await first).toMatchObject({ _tag: "Failure", failure: { _tag: "MobilePreferencesLoadError" } });
    expect(await second).toEqual({});
    expect(await third).toEqual({});
    expect(f.select).toHaveBeenCalledTimes(3);
  });

  it("retries after a database error even when the fallback read succeeds", async () => {
    const f = await fixture(stored("en"), true);
    const first = Effect.runPromise(f.store.load);
    const second = Effect.runPromise(f.store.load);
    f.release();
    expect(await first).toEqual({});
    expect((await second).language).toBe("en");
    expect(f.select).toHaveBeenCalledTimes(2);
  });

  for (const scenario of ["stale", "invalid fallback", "migration", "blank row", "invalid row", "blank legacy", "invalid legacy"] as const) {
    it(`reads storage again after ${scenario}`, async () => {
      const legacy = scenario.includes("legacy") || scenario === "migration";
      const invalid = scenario.startsWith("blank") ? " " : "[]";
      const f = await fixture(legacy ? null : scenario.endsWith("row") ? invalid : stored("en"));
      if (scenario === "stale") values.set(fallback, JSON.stringify({ payload: stored("fr"), updatedAt: 1 }));
      if (scenario === "invalid fallback") values.set(fallback, "[]");
      if (legacy) values.set("goat.preferences", scenario === "migration" ? stored("ko") : invalid);
      const first = Effect.runPromise(f.store.load);
      await f.entered;
      const second = Effect.runPromise(f.store.load);
      f.release();
      expect(await second).toEqual(await first);
      expect(f.select).toHaveBeenCalledTimes(2);
      if (scenario === "migration") {
        expect(f.row.current?.payload).toBe(stored("ko"));
        expect(values.get("goat.preferences")).toBe(REMOVED_STORAGE_VALUE);
      }
      // A retained legacy key must not be resurrected by the next read.
      if (scenario === "stale" || scenario === "invalid fallback" || scenario === "migration") {
        expect(values.get(fallback)).toBe(REMOVED_STORAGE_VALUE);
      }
      expect(await Effect.runPromise(fallbackItem)).toBeNull();
    });
  }
});
