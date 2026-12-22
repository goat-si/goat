import { describe, expect, it } from "@effect/vitest";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import { AtomRegistry } from "effect/reactivity";

import { reviewTurnDiffsBySectionId } from "../features/review/reviewModel";
import { lastReviewTurnDiffsAtom, recordReviewTurnDiffAnswer } from "./reviewTurnDiffs";

const environmentId = EnvironmentId.make("env-1");
const threadId = ThreadId.make("thread-1");

const answer = (
  registry: AtomRegistry.AtomRegistry,
  range: { fromTurnCount: number; toTurnCount: number; diff: string },
  ignoreWhitespace = false,
) =>
  recordReviewTurnDiffAnswer(
    { environmentId, input: { ignoreWhitespace } },
    { threadId, ...range },
    registry,
  );

describe("recordReviewTurnDiffAnswer", () => {
  it.effect("keeps loaded turn diffs for review after their queries are gone", () =>
    Effect.gen(function* () {
      const registry = AtomRegistry.make();
      yield* answer(registry, { fromTurnCount: 0, toTurnCount: 1, diff: "turn one" });
      yield* answer(registry, { fromTurnCount: 1, toTurnCount: 2, diff: "turn two" });

      // A disconnected sheet mounts no turn query; every loaded turn still has its diff.
      const cached = registry.get(lastReviewTurnDiffsAtom(environmentId, threadId));
      expect(
        reviewTurnDiffsBySectionId(
          [{ checkpointTurnCount: 1 }, { checkpointTurnCount: 2 }, { checkpointTurnCount: 3 }],
          cached,
        ),
      ).toEqual({ "turn:1": "turn one", "turn:2": "turn two", "turn:3": undefined });
      registry.dispose();
    }),
  );

  it.effect("ignores ranges and whitespace-ignoring reads, which no review section shows", () =>
    Effect.gen(function* () {
      const registry = AtomRegistry.make();
      yield* answer(registry, { fromTurnCount: 0, toTurnCount: 3, diff: "whole thread" });
      yield* answer(registry, { fromTurnCount: 1, toTurnCount: 2, diff: "no whitespace" }, true);

      expect(registry.get(lastReviewTurnDiffsAtom(environmentId, threadId))).toEqual({});
      registry.dispose();
    }),
  );

  it.effect("holds a bounded amount of diff text however many threads were reviewed", () =>
    Effect.gen(function* () {
      const registry = AtomRegistry.make();
      const million = "x".repeat(1_000_000);
      const threads = Array.from({ length: 24 }, (_, index) => ThreadId.make(`thread-${index}`));
      for (const id of threads) {
        yield* recordReviewTurnDiffAnswer(
          { environmentId, input: {} },
          { threadId: id, fromTurnCount: 0, toTurnCount: 1, diff: `${id}${million}` },
          registry,
        );
      }

      const held = threads.map((id) => registry.get(lastReviewTurnDiffsAtom(environmentId, id))[1] ?? "");
      const characters = held.reduce((total, diff) => total + diff.length, 0);
      expect(characters).toBeLessThanOrEqual(5_000_000);
      expect(held.at(-1)).toBe(`thread-23${million}`);
      registry.dispose();
    }),
  );

  it.effect("drops the least recently answered turns of one long thread first", () =>
    Effect.gen(function* () {
      const registry = AtomRegistry.make();
      for (let turn = 1; turn <= 200; turn += 1) {
        yield* answer(registry, { fromTurnCount: turn - 1, toTurnCount: turn, diff: `turn ${turn}` });
        // The server answers turn 1 again all along, so it stays.
        yield* answer(registry, { fromTurnCount: 0, toTurnCount: 1, diff: "turn 1" });
      }

      const held = registry.get(lastReviewTurnDiffsAtom(environmentId, threadId));
      expect(Object.keys(held).length).toBeLessThanOrEqual(64);
      expect(held[1]).toBe("turn 1");
      expect(held[200]).toBe("turn 200");
      expect(held[2]).toBeUndefined();
      registry.dispose();
    }),
  );

  it.effect("tells only the reviewed thread's readers about its new diff", () =>
    Effect.gen(function* () {
      const registry = AtomRegistry.make();
      yield* answer(registry, { fromTurnCount: 0, toTurnCount: 1, diff: "turn one" });
      let changes = 0;
      const stop = registry.subscribe(lastReviewTurnDiffsAtom(environmentId, threadId), () => {
        changes += 1;
      });
      yield* recordReviewTurnDiffAnswer(
        { environmentId, input: {} },
        { threadId: ThreadId.make("thread-2"), fromTurnCount: 0, toTurnCount: 1, diff: "other" },
        registry,
      );
      yield* answer(registry, { fromTurnCount: 0, toTurnCount: 1, diff: "turn one" });
      expect(changes).toBe(0);
      yield* answer(registry, { fromTurnCount: 1, toTurnCount: 2, diff: "turn two" });
      expect(changes).toBe(1);
      stop();
      registry.dispose();
    }),
  );
});
