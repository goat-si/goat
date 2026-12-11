import { Effect, Fiber, Stream } from "effect";
import { describe, expect, it } from "vite-plus/test";
import {
  GOAT2_APPEARANCE_METHODS,
  goat2AppearanceFeed,
  goat2AppearanceUpdates,
  readGoat2Appearance,
  sendGoat2AppearanceAction,
} from "./appearanceMethods.ts";
import { goat2Methods } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

const APPEARANCE = {
  themeMode: "dark",
  themeId: "warm-paper",
  customThemes: [],
  layout: { composerStyle: "docked" },
  themeReview: { generation: 2, snapshotId: "s1", expiresAt: "2026-12-11T00:00:15.000Z", applied: {} },
};

describe("phone appearance wire", () => {
  it("reads, answers a review with only themeAction, follows pushes and reads host_status.appearanceReview", async () => {
    const host = makeHostDouble({
      command: () => ({ type: "command_result", ok: true, value: { appearance: APPEARANCE } as never }),
    });
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      const read = yield* readGoat2Appearance(wire);
      const before = wire.appearanceReview();
      host.push({ type: "host_status", appearanceReview: true });
      const after = wire.appearanceReview();
      const answered = yield* sendGoat2AppearanceAction(wire, { kind: "keep", generation: 2 });
      const fiber = yield* Effect.forkChild(Stream.runCollect(Stream.take(goat2AppearanceUpdates(wire), 1)));
      yield* Effect.yieldNow;
      host.push({ type: "appearance_updated", appearance: { ...APPEARANCE, themeReview: undefined } });
      const pushed = yield* Fiber.join(fiber);
      return { before, after, read, answered, pushed: [...pushed] };
    })));
    expect(result.before).toBe(false);
    expect(result.after).toBe(true);
    expect(result.read.layout).toEqual({ composerStyle: "docked" });
    expect(result.answered.themeId).toBe("warm-paper");
    expect(result.pushed[0]?.themeId).toBe("warm-paper");
    expect(host.sent.map((frame) => {
      if (!("clientRequestId" in frame)) throw new Error("expected command");
      const { reqId: _reqId, clientRequestId: _clientRequestId, ...rest } = frame;
      return rest;
    })).toEqual([
      { type: "read_appearance" },
      { type: "update_appearance", themeAction: { kind: "keep", generation: 2 } },
    ]);
  });

  it("feed waits for host_status.appearanceReview, subscribes before reading and re-reads when a push raced the read", async () => {
    const OLD = { ...APPEARANCE, themeId: "warm-paper" };
    const NEW = { themeMode: "dark", customThemes: [], themeId: "grove" };
    let reads = 0;
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type !== "read_appearance") return { type: "command_result", ok: true, value: {} as never };
        reads += 1;
        return { type: "command_result", ok: true, value: { appearance: reads === 1 ? OLD : NEW } as never };
      },
      onSend: (frame, { push }) => {
        // The host reverts the agent theme while the first read is in flight: its push lands before the answer.
        if (frame.type === "read_appearance" && reads === 0) push({ type: "appearance_updated", appearance: NEW });
      },
    });
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      yield* readGoat2Appearance(wire).pipe(Effect.ignore); // completes the handshake; counts as read 1
      reads = 0;
      const fiber = yield* Effect.forkChild(Stream.runCollect(Stream.take(goat2AppearanceFeed(wire), 1)));
      yield* Effect.yieldNow;
      // No status yet: the feed has not read anything.
      const readsBeforeStatus = host.sent.filter((frame) => frame.type === "read_appearance").length;
      host.push({ type: "host_status", appearanceReview: true });
      const values = yield* Fiber.join(fiber);
      return { readsBeforeStatus, values: [...values] };
    })));
    expect(result.readsBeforeStatus).toBe(1);
    expect(reads).toBe(2);
    expect(result.values).toEqual([NEW]);
  });

  it("is registered as session methods", () => {
    const names = Object.keys(goat2Methods);
    for (const method of Object.values(GOAT2_APPEARANCE_METHODS)) expect(names).toContain(method);
  });
});
