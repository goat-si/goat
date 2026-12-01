// followUpMode.ts: composer follow-up rule resolution (card collect preservation, followUpBehavior setting,
// one-shot opposite-mode modifier while running, and send button labels).
import { describe, expect, it } from "vitest";
import { followUpModeOf, followUpSendButtonLabels } from "./followUpMode.ts";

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

  it("formats Send button aria-label and Mod-click hint accurately", () => {
    expect(
      followUpSendButtonLabels({
        editing: true,
        running: true,
        card: { followUpMode: "steer" },
        followUpBehavior: "steer",
        macPlatform: true,
      }),
    ).toEqual({ ariaLabel: "Save queued message" });

    expect(
      followUpSendButtonLabels({
        editing: false,
        running: true,
        card: { followUpMode: "collect" },
        followUpBehavior: "steer",
        macPlatform: true,
      }),
    ).toEqual({ ariaLabel: "Send" });

    expect(
      followUpSendButtonLabels({
        editing: false,
        running: true,
        card: { followUpMode: "followup" },
        followUpBehavior: "queue",
        macPlatform: true,
      }),
    ).toEqual({
      ariaLabel: "Send (queues behind the running turn)",
      title: "Click to queue, ⌘-click to steer",
    });

    expect(
      followUpSendButtonLabels({
        editing: false,
        running: true,
        card: { followUpMode: "followup" },
        followUpBehavior: "steer",
        macPlatform: false,
      }),
    ).toEqual({
      ariaLabel: "Send (steers the running turn)",
      title: "Click to steer, Ctrl-click to queue",
    });
  });
});
