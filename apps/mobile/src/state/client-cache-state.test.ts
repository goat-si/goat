import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import { vi } from "vite-plus/test";

const conversationCache = vi.hoisted(() => ({ cleared: [] as Array<unknown> }));

vi.mock("../lib/runtime", () => ({ layer: undefined }));
vi.mock("effect/reactivity", () => {
  const chain = { pipe: () => chain };
  return { Atom: { runtime: () => ({ atom: () => chain, fn: () => chain }), withLabel: () => chain } };
});
vi.mock("../lib/projectFaviconDatabaseCache", () => ({
  projectFaviconDatabaseCache: { clearAll: async () => {}, clearEnvironment: async () => {} },
}));
vi.mock("../connection/penDirectAddrs", () => ({ clearPenDirectAddrs: async () => {} }));
vi.mock("../connection/conversation-cache", () => ({
  clearConversationCache: async (scope: unknown) => {
    conversationCache.cleared.push(scope);
  },
}));
vi.mock("../persistence/mobile-database", async () => {
  const Context = await import("effect/Context");
  class MobileDatabase extends Context.Service<MobileDatabase, Record<string, unknown>>()(
    "test/MobileDatabase",
  ) {}
  return { MobileDatabase };
});

import type { EnvironmentId } from "@goat2/contracts";
import * as MobileDatabase from "../persistence/mobile-database";
import { clearClientCaches } from "./client-cache-state";

function fakeDatabase(reclaim: Effect.Effect<void, unknown>) {
  const calls: string[] = [];
  const database = {
    clearAllCaches: Effect.sync(() => void calls.push("clear-all")),
    clearEnvironmentCache: (environmentId: string) =>
      Effect.sync(() => void calls.push(`clear:${environmentId}`)),
    reclaimSpace: reclaim.pipe(Effect.tap(() => Effect.sync(() => void calls.push("reclaim")))),
  };
  return { calls, database };
}

describe("clearing client caches", () => {
  it.effect("gives the cleared space back after clearing one environment or everything", () =>
    Effect.gen(function* () {
      const { calls, database } = fakeDatabase(Effect.void);
      const provide = Effect.provideService(MobileDatabase.MobileDatabase, database as never);
      yield* clearClientCaches({ type: "environment", environmentId: "env-1" as EnvironmentId }).pipe(
        provide,
      );
      yield* clearClientCaches({ type: "all" }).pipe(provide);
      expect(calls).toEqual(["clear:env-1", "reclaim", "clear-all", "reclaim"]);
    }),
  );

  it.effect("clears the conversation cache with the same scope", () =>
    Effect.gen(function* () {
      conversationCache.cleared.length = 0;
      const { database } = fakeDatabase(Effect.void);
      const provide = Effect.provideService(MobileDatabase.MobileDatabase, database as never);
      yield* clearClientCaches({ type: "environment", environmentId: "env-2" as EnvironmentId }).pipe(
        provide,
      );
      yield* clearClientCaches({ type: "all" }).pipe(provide);
      expect(conversationCache.cleared).toEqual([
        { type: "environment", environmentId: "env-2" },
        { type: "all" },
      ]);
    }),
  );

  it.effect("still reports a clear that succeeded when the space cannot be reclaimed yet", () =>
    Effect.gen(function* () {
      const { calls, database } = fakeDatabase(Effect.fail("database is locked"));
      const result = yield* clearClientCaches({ type: "all" }).pipe(
        Effect.provideService(MobileDatabase.MobileDatabase, database as never),
        Effect.result,
      );
      expect(result._tag).toBe("Success");
      expect(calls).toEqual(["clear-all"]);
    }),
  );
});
