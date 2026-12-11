// push/1 on the phone: set_push once per connection to a host that advertises it, cards_changed as one batch shown
// when its cards_caught_up arrives, and delta cursors merged by nodeId.
import { describe, expect, it } from "@effect/vitest";
import type { CardCursor, ThreadCard } from "@goat2/contracts-rs";
import type { OrchestrationV2ShellStreamItem } from "@goat2/contracts";
import { Duration, Effect, Stream } from "effect";
import { mergeCardCursor, PHONE_PUSH_COALESCE_MS } from "./push.ts";
import { createGoat2ShellCursorStore, subscribeGoat2Shell } from "./shellMethod.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

const machine = (nodeId: string) => ({ nodeId, name: nodeId.toUpperCase() });
const card = (id: string, cardSeq: number, nodeId?: string, title = id): ThreadCard =>
  ({
    ...(nodeId === undefined ? {} : { machine: machine(nodeId) }),
    id, kind: "human", title, projectId: null, botId: null, parent: null,
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "model" }, runtimeMode: "full-access", cwd: "/repo" },
    engineRef: null, status: "running", needsYou: null, latestAnswerExcerpt: "", children: { total: 0, running: 0, needsYou: 0 },
    followUpMode: "steer", archivedAt: null, updatedAt: "2026-11-01T00:00:00Z", epoch: "ep", appliedSeq: cardSeq, cardSeq,
  }) as ThreadCard;
const remote = (nodeId: string, cardSeq: number) => ({ nodeId, epoch: "ep-" + nodeId, cardSeq });
const host = (capabilities: Array<string>, environmentId: string) =>
  makeHostDouble({
    hello: {
      type: "phone_hello",
      hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities, hostVersion: "test" },
      environmentId, label: "Machine", phoneId: "abcdefghijklmnopqrstuvwxyz",
    },
    subscriptions: {
      subscribe_cards: [
        { type: "card_changed", card: card("a", 1) },
        { type: "card_changed", card: card("r", 1, "m1") },
        { type: "cards_caught_up", cursor: { epoch: "ep", cardSeq: 1, remotes: [remote("m1", 1), remote("m2", 4)] } },
      ] as never,
      subscribe_projects: [{ type: "projects", projects: [] }],
      subscribe_inbox: [{ type: "inbox", items: [] }],
    },
  });

describe("mergeCardCursor", () => {
  it("replaces moved machines by nodeId, adds a joining one in nodeId order and keeps the rest", () => {
    const held: CardCursor = { epoch: "ep", cardSeq: 3, remotes: [remote("a", 1), remote("c", 7)] };
    expect(mergeCardCursor(held, { epoch: "ep", cardSeq: 5, remotes: [remote("c", 9), remote("b", 2)] })).toEqual({
      epoch: "ep",
      cardSeq: 5,
      remotes: [remote("a", 1), remote("b", 2), remote("c", 9)],
    });
    expect(mergeCardCursor({ epoch: "ep", cardSeq: 3 }, { epoch: "ep", cardSeq: 4 })).toEqual({ epoch: "ep", cardSeq: 4 });
  });
});

describe("subscribeGoat2Shell over push/1", () => {
  const run = (capabilities: Array<string>, environmentId: string) => {
    const h = host(capabilities, environmentId);
    const cursorStore = createGoat2ShellCursorStore();
    return Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(h.socket);
          const items: Array<OrchestrationV2ShellStreamItem> = [];
          yield* subscribeGoat2Shell(wire, {}, { cursorStore, includeRemote: true }).pipe(
            Stream.runForEach((item) => Effect.sync(() => void items.push(item))),
            Effect.forkScoped,
          );
          // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
          while (!items.some((item) => item.kind === "synchronized")) yield* Effect.sleep(Duration.millis(5));
          const before = items.length;
          const sub = h.sent.find((frame) => frame.type === "subscribe_cards");
          if (sub?.type !== "subscribe_cards") throw new Error("no cards subscription");
          h.push({ type: "cards_changed", subId: sub.subId, cards: [card("a", 2, undefined, "a2"), card("r", 2, "m1", "r2")] });
          h.push({ type: "cards_caught_up", subId: sub.subId, delta: true, cursor: { epoch: "ep", cardSeq: 2, remotes: [remote("m1", 2)] } });
          // Well inside the phone's own 250 ms batch: under push/1 the host already batched.
          // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
          yield* Effect.sleep(Duration.millis(60));
          const shown = items.slice(before).filter((item) => item.kind === "thread.updated");
          return { sent: h.sent, shown, saved: cursorStore.get(environmentId)?.cursor };
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
  };

  it("asks once for 300 ms coalescing, shows each cards_changed when its caught_up arrives, and holds the merged cursor", async () => {
    const result = await run(["push/1"], "env-push");
    expect(result.sent.filter((frame) => frame.type === "set_push")).toEqual([{ type: "set_push", coalesceMs: PHONE_PUSH_COALESCE_MS }]);
    expect(result.shown.map((item) => (item.kind === "thread.updated" ? item.thread.title : "")).sort()).toEqual(["a2", "r2"]);
    expect(result.saved).toEqual({ epoch: "ep", cardSeq: 2, remotes: [remote("m1", 2), remote("m2", 4)] });
  });

  it("sends no set_push to a host without push/1", async () => {
    const result = await run([], "env-no-push");
    expect(result.sent.some((frame) => frame.type === "set_push")).toBe(false);
  });
});
