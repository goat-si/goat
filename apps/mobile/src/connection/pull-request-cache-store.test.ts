import { EnvironmentQueryStore } from "@goat2/client-runtime/state/query-persistence";
import { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { expect, it, vi } from "vite-plus/test";
import { createMemoryKvBackend } from "../persistence/hot-shell-store";
import {
  clearDisplayData,
  DISPLAY_TTL,
  installDisplayStore,
} from "../persistence/pairedDisplayCache";
import { MobileDatabase } from "../persistence/mobile-database";
import { layer } from "./pull-request-cache-store";

vi.mock("../persistence/mobile-database", async () => {
  const Context = await import("effect/Context");
  class MobileDatabase extends Context.Service<MobileDatabase, unknown>()("test/db") {}
  return { MobileDatabase };
});

it("reads a PR head offline only inside its pairing and TTL and purges on revocation", async () => {
  const id = EnvironmentId.make("env");
  const disk = new Map<string, string>();
  let scope = "a";
  let now = 10;
  const stop = installDisplayStore({
    kv: createMemoryKvBackend(),
    scopes: async () => [scope],
    now: () => now,
    seal: async (text) => [...text].reverse().join(""),
    open: async (text) => [...text].reverse().join(""),
  });
  const db = {
    loadCache: (_id: string, _type: string, key: string) =>
      Effect.succeed(Option.fromNullishOr(disk.get(key))),
    saveCache: (_id: string, _type: string, key: string, _version: number, text: string) =>
      Effect.sync(() => {
        disk.set(key, text);
      }),
  };
  try {
    await Effect.runPromise(
      Effect.gen(function* () {
        const store = yield* EnvironmentQueryStore;
        yield* store!.save(id, "list", "private title");
        expect(Option.getOrNull(yield* store!.load(id, "list"))).toBe("private title");
        expect([...disk.values()].join("")).not.toContain("private title");
        scope = "b";
        expect(Option.getOrNull(yield* store!.load(id, "list"))).toBeNull();
        scope = "a";
        now += DISPLAY_TTL;
        expect(Option.getOrNull(yield* store!.load(id, "list"))).toBeNull();
        yield* store!.save(id, "list", "new");
        const { refuseCachedQueries } = yield* Effect.promise(
          () => import("../persistence/pairedDisplayCache"),
        );
        refuseCachedQueries(id, { cause: { code: "permission_denied" } }, "list");
        expect(Option.getOrNull(yield* store!.load(id, "list"))).toBeNull();
        yield* store!.save(id, "list", "fresh");
        const { queryGeneration } = yield* Effect.promise(() => import("../persistence/pairedDisplayCache"));
        const restored = queryGeneration(id);
        refuseCachedQueries(id, { code: "permission_denied" }, "list");
        expect(queryGeneration(id)).not.toBe(restored);
        yield* store!.save(id, "list", "another");
        clearDisplayData(id);
        expect(Option.getOrNull(yield* store!.load(id, "list"))).toBeNull();
      }).pipe(Effect.provide(layer), Effect.provideService(MobileDatabase, db as never)),
    );
  } finally {
    stop();
  }
});
