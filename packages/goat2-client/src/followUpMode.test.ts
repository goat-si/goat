// followUpMode.ts: composer follow-up rule resolution (card collect preservation, followUpBehavior setting and the
// one-shot opposite-mode modifier while running).
import { describe, expect, it } from "vitest";
import { followUpModeOf } from "./followUpMode.ts";

describe("followUpModeOf", () => {
  it("sends with the thread's follow-up rule when idle or called without options", () => {
    expect(followUpModeOf({ followUpMode: "steer" })).toBe("steer");
    expect(followUpModeOf({ followUpMode: "collect" })).toBe("collect");
    expect(followUpModeOf({ followUpMode: "followup" })).toBe("followup");
    expect(followUpModeOf({ followUpMode: "later" })).toBe("followup");
    expect(followUpModeOf(null)).toBe("followup");
  });

  it("respects followUpBehavior ('queue' -> 'followup', 'steer' -> 'steer') while a turn is running", () => {
    expect(followUpModeOf({ followUpMode: "steer" }, { running: true, followUpBehavior: "queue" })).toBe("followup");
    expect(followUpModeOf({ followUpMode: "followup" }, { running: true, followUpBehavior: "steer" })).toBe("steer");
    expect(followUpModeOf({ followUpMode: "followup" }, { running: true, followUpBehavior: "queue" })).toBe("followup");
    expect(followUpModeOf({ followUpMode: "steer" }, { running: true, followUpBehavior: "steer" })).toBe("steer");
  });

  it("flips queue <-> steer for one message when alternateModifier is held while running", () => {
    expect(
      followUpModeOf({ followUpMode: "followup" }, { running: true, followUpBehavior: "queue", alternateModifier: true }),
    ).toBe("steer");
    expect(
      followUpModeOf({ followUpMode: "steer" }, { running: true, followUpBehavior: "steer", alternateModifier: true }),
    ).toBe("followup");
    // When idle (running: false), alternateModifier does not override card mode.
    expect(
      followUpModeOf({ followUpMode: "followup" }, { running: false, followUpBehavior: "steer", alternateModifier: true }),
    ).toBe("followup");
  });

  it("always preserves card-level 'collect' mode even while running or with alternateModifier", () => {
    expect(
      followUpModeOf({ followUpMode: "collect" }, { running: true, followUpBehavior: "steer", alternateModifier: false }),
    ).toBe("collect");
    expect(
      followUpModeOf({ followUpMode: "collect" }, { running: true, followUpBehavior: "queue", alternateModifier: true }),
    ).toBe("collect");
    expect(
      followUpModeOf({ followUpMode: "collect" }, { running: false, followUpBehavior: "steer" }),
    ).toBe("collect");
  });

  it("honors card.canPromoteToSteer over static option fallback while running", () => {
    expect(
      followUpModeOf(
        { followUpMode: "steer", canPromoteToSteer: false },
        { running: true, followUpBehavior: "steer", canPromoteToSteer: true },
      ),
    ).toBe("followup");
    expect(
      followUpModeOf(
        { followUpMode: "followup", canPromoteToSteer: false },
        { running: true, followUpBehavior: "queue", alternateModifier: true },
      ),
    ).toBe("followup");
    // When host omits canPromoteToSteer, fall back to static provider capability option.
    expect(
      followUpModeOf(
        { followUpMode: "followup" },
        { running: true, followUpBehavior: "steer", canPromoteToSteer: false },
      ),
    ).toBe("followup");
    // Host's live canPromoteToSteer: true (e.g. Antigravity 1.5+) wins over static fallback false.
    expect(
      followUpModeOf(
        { followUpMode: "followup", canPromoteToSteer: true },
        { running: true, followUpBehavior: "steer", canPromoteToSteer: false },
      ),
    ).toBe("steer");
    // Collect mode is always preserved even when steering is unavailable.
    expect(
      followUpModeOf(
        { followUpMode: "collect", canPromoteToSteer: false },
        { running: true, followUpBehavior: "steer" },
      ),
    ).toBe("collect");
    // Idle threads keep their durable followUpMode rule.
    expect(
      followUpModeOf(
        { followUpMode: "steer", canPromoteToSteer: false },
        { running: false, followUpBehavior: "steer" },
      ),
    ).toBe("steer");
  });
});
