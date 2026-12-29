import { describe, expect, it } from "vitest";
import { followUpSendButtonLabels } from "./followUpMode.ts";

describe("followUpSendButtonLabels", () => {
  const running = {
    editing: false,
    running: true,
    card: { followUpMode: "followup" },
    followUpBehavior: "steer",
    macPlatform: true,
    locale: "en",
  } as const;
  const queueOnly = { ariaLabel: "Send (queues behind the running turn)" };

  it("omits the modifier hint when editing or collecting", () => {
    expect(followUpSendButtonLabels({ ...running, editing: true, card: { followUpMode: "steer" } }))
      .toEqual({ ariaLabel: "Save queued message" });
    expect(followUpSendButtonLabels({ ...running, card: { followUpMode: "collect" } }))
      .toEqual({ ariaLabel: "Send" });
  });

  it("names the default action and its platform-specific alternative", () => {
    expect(followUpSendButtonLabels({ ...running, followUpBehavior: "queue" })).toEqual({
      ...queueOnly,
      title: "Click to queue, ⌘-click to steer",
    });
    expect(followUpSendButtonLabels({ ...running, macPlatform: false })).toEqual({
      ariaLabel: "Send (steers the running turn)",
      title: "Click to steer, Ctrl-click to queue",
    });
  });

  it("prefers the live steering verdict over the provider default in either direction", () => {
    expect(followUpSendButtonLabels({
      ...running,
      card: { followUpMode: "steer", canPromoteToSteer: false },
      canPromoteToSteer: true,
    })).toEqual(queueOnly);
    expect(followUpSendButtonLabels({ ...running, canPromoteToSteer: false })).toEqual(queueOnly);
    expect(followUpSendButtonLabels({
      ...running,
      card: { ...running.card, canPromoteToSteer: true },
      canPromoteToSteer: false,
    })).toEqual({
      ariaLabel: "Send (steers the running turn)",
      title: "Click to steer, ⌘-click to queue",
    });
  });
});
