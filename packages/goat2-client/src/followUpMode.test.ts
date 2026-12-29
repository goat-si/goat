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

  it("applies the running preference and one-shot modifier without overriding collect or idle rules", () => {
    const queue = { running: true, followUpBehavior: "queue" } as const;
    const steer = { running: true, followUpBehavior: "steer" } as const;
    const alternate = { ...queue, alternateModifier: true };
    expect(followUpModeOf({ followUpMode: "steer" }, queue)).toBe("followup");
    expect(followUpModeOf({ followUpMode: "followup" }, steer)).toBe("steer");
    expect(followUpModeOf({ followUpMode: "followup" }, alternate)).toBe("steer");
    expect(followUpModeOf({ followUpMode: "steer" }, { ...steer, alternateModifier: true })).toBe("followup");
    expect(followUpModeOf({ followUpMode: "followup" }, { ...steer, running: false, alternateModifier: true })).toBe("followup");
    expect(followUpModeOf({ followUpMode: "collect" }, alternate)).toBe("collect");
    expect(followUpModeOf({ followUpMode: "collect" }, { ...steer, alternateModifier: false })).toBe("collect");
    expect(followUpModeOf({ followUpMode: "collect" }, { ...steer, running: false })).toBe("collect");
  });

  it("honors card.canPromoteToSteer over static option fallback while running", () => {
    const steer = { running: true, followUpBehavior: "steer" } as const;
    const disabled = { ...steer, canPromoteToSteer: false };
    const blocked = { followUpMode: "steer", canPromoteToSteer: false } as const;
    expect(followUpModeOf(blocked, { ...steer, canPromoteToSteer: true })).toBe("followup");
    expect(followUpModeOf({ ...blocked, followUpMode: "followup" }, {
      running: true, followUpBehavior: "queue", alternateModifier: true,
    })).toBe("followup");
    expect(followUpModeOf({ followUpMode: "followup" }, disabled)).toBe("followup");
    expect(followUpModeOf({ followUpMode: "followup", canPromoteToSteer: true }, disabled)).toBe("steer");
    expect(followUpModeOf({ ...blocked, followUpMode: "collect" }, steer)).toBe("collect");
    expect(followUpModeOf(blocked, { ...steer, running: false })).toBe("steer");
  });
});
