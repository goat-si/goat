import { assert, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import {
  listCodexBackgroundTerminalProcessIds,
  makeCodexStopTerminalLookup,
} from "./CodexExitedCommandItems.ts";

it.effect(
  "resolves only the interrupted items across pages and keeps those IDs after native completion",
  () =>
    Effect.gen(function* () {
      const seen: Array<unknown> = [];
      const lookup = makeCodexStopTerminalLookup((method, params) => {
        assert.equal(method, "thread/backgroundTerminals/list");
        assert.equal(params.threadId, "member-thread");
        seen.push(params.cursor);
        return Effect.succeed(
          params.cursor
            ? { data: [{ itemId: "requested", processId: "102" }], nextCursor: null }
            : {
                data: [{ itemId: "another-run", processId: "100" }, { processId: "101" }],
                nextCursor: "two",
              },
        );
      });
      assert.deepEqual([...(yield* lookup("member-thread", [{ id: "requested" }]))], ["102"]);
      assert.deepEqual([...(yield* lookup("member-thread", []))], ["102"]);
      assert.deepEqual([...(yield* lookup("different-thread", []))], []);
      assert.deepEqual(seen, [undefined, "two"]);
    }),
);

it.effect("keeps known process IDs if optional discovery fails on an older server", () =>
  Effect.gen(function* () {
    const lookup = makeCodexStopTerminalLookup(() => Effect.fail("unsupported method"));
    assert.deepEqual(
      [...(yield* lookup("thread", [{ id: "a", processId: "123" }, { id: "b" }]))],
      ["123"],
    );
  }),
);

it.effect("rejects repeated terminal cursors", () =>
  Effect.gen(function* () {
    const ids = listCodexBackgroundTerminalProcessIds(
      () => Effect.succeed({ data: [], nextCursor: "same" }),
      "thread",
    );
    assert.isTrue(yield* Effect.isFailure(ids));
  }),
);
