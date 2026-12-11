import { Effect, Fiber, Stream } from "effect";
import { describe, expect, it } from "vite-plus/test";
import {
  GOAT2_APPEARANCE_METHODS,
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

  it("is registered as session methods", () => {
    const names = Object.keys(goat2Methods);
    for (const method of Object.values(GOAT2_APPEARANCE_METHODS)) expect(names).toContain(method);
  });
});
