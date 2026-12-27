// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { foldSearchQuery } from "@goat2/client/runtime/shared/paletteSearch";
import { scoreThreadSearch } from "@goat2/client/runtime/shared/paletteRanking";
import { threadSearchSubject } from "~/threads/threadSearch.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { cardShell, type Goat2SidebarCard } from "../sidebar/cardShell.ts";
import {
  clearThreadOpensForTests,
  MAX_THREAD_OPENS_ENTRIES,
  readLocalThreadOpens,
  recordLocalThreadOpen,
  resetThreadOpensMemoryForTests,
  THREAD_OPENS_STORAGE_KEY,
} from "./threadOpens.ts";
import { threadEnvironment } from "./threads.ts";

describe("threadOpens localStorage frecency persistence & cardShell hydration", () => {
  beforeEach(() => {
    clearThreadOpensForTests();
  });

  afterEach(() => {
    clearThreadOpensForTests();
  });

  it("persists visit opens and query picks to localStorage and hydrates cardShell across simulated reloads", async () => {
    const cards = Object.fromEntries(
      Object.values(demoWorld().threads).map((t) => [t.card.id, t.card as unknown as Goat2SidebarCard]),
    );
    const base = Object.values(cards)[0]!;
    const alpha: Goat2SidebarCard = {
      ...base,
      id: "t-frecency-alpha",
      title: "Billing webhook handler",
      updatedAt: "2026-11-30T12:00:00.000Z",
    };
    const beta: Goat2SidebarCard = {
      ...base,
      id: "t-frecency-beta",
      title: "Billing invoice retries",
      updatedAt: "2026-11-30T12:00:00.000Z",
    };
    const map = { [alpha.id]: alpha, [beta.id]: beta };

    // Before visit, opens is null/absent.
    expect(cardShell(beta, map)?.opens ?? null).toBeNull();

    // Record palette pick via threadEnvironment.visit.
    const result = await threadEnvironment.visit.run(null as never, {
      environmentId: GOAT2_ENVIRONMENT_ID,
      input: {
        threadId: beta.id,
        visitedAt: beta.updatedAt,
        opened: true,
        searchQuery: "billing",
      },
    });
    expect(result._tag).toBe("Success");

    // Immediately hydrated on cardShell even with the exact same card object reference.
    const hydratedImmediate = cardShell(beta, map);
    expect(hydratedImmediate?.opens?.score).toBe(1);
    expect(hydratedImmediate?.opens?.picks).toHaveLength(1);
    expect(hydratedImmediate?.opens?.picks[0]?.query).toBe("billing");

    // Simulate a full page reload (drop in-memory map, keep localStorage intact).
    resetThreadOpensMemoryForTests();
    const persistedRaw = window.localStorage.getItem(THREAD_OPENS_STORAGE_KEY);
    expect(persistedRaw).toContain("t-frecency-beta");

    const freshAlpha = { ...alpha };
    const freshBeta = { ...beta };
    const freshMap = { [freshAlpha.id]: freshAlpha, [freshBeta.id]: freshBeta };
    const hydratedAfterReload = cardShell(freshBeta, freshMap);
    expect(hydratedAfterReload?.opens?.score).toBe(1);
    expect(hydratedAfterReload?.opens?.picks[0]?.query).toBe("billing");

    // Verify paletteSearch picks up the persisted query pick after reload.
    const now = Date.now();
    const query = foldSearchQuery("billing");
    const alphaScore = scoreThreadSearch(query, threadSearchSubject(cardShell(freshAlpha, freshMap)!, null), now);
    const betaScore = scoreThreadSearch(query, threadSearchSubject(hydratedAfterReload!, null), now);
    expect(alphaScore?.pickedExactly).toBeUndefined();
    expect(betaScore?.pickedExactly).toBe(true);
    expect(betaScore!.score).toBeGreaterThan(alphaScore!.score);
  });

  it("enforces bounded LRU eviction and tolerates corrupt localStorage payloads", () => {
    window.localStorage.setItem(THREAD_OPENS_STORAGE_KEY, "{not valid json");
    resetThreadOpensMemoryForTests();
    expect(readLocalThreadOpens("anything")).toBeNull();

    const baseTime = Date.parse("2026-11-30T12:00:00.000Z");
    for (let i = 0; i < MAX_THREAD_OPENS_ENTRIES + 5; i += 1) {
      recordLocalThreadOpen(`t-lru-${i}`, baseTime + i * 1000, "query");
    }

    // Oldest 5 entries evicted; newest entries retained.
    expect(readLocalThreadOpens("t-lru-0")).toBeNull();
    expect(readLocalThreadOpens("t-lru-4")).toBeNull();
    expect(readLocalThreadOpens("t-lru-5")).not.toBeNull();
    expect(readLocalThreadOpens(`t-lru-${MAX_THREAD_OPENS_ENTRIES + 4}`)).not.toBeNull();
  });
});
