// followUpMode.ts: the composer send button labels (the follow-up rule itself is tested in @goat2/client).
import { describe, expect, it } from "vitest";
import { followUpSendButtonLabels } from "./followUpMode.ts";

describe("followUpSendButtonLabels", () => {
  it("formats Send button aria-label and Mod-click hint accurately", () => {
    expect(
      followUpSendButtonLabels({
        editing: true,
        running: true,
        card: { followUpMode: "steer" },
        followUpBehavior: "steer",
        macPlatform: true,
        locale: "en",
      }),
    ).toEqual({ ariaLabel: "Save queued message" });

    expect(
      followUpSendButtonLabels({
        editing: false,
        running: true,
        card: { followUpMode: "collect" },
        followUpBehavior: "steer",
        macPlatform: true,
        locale: "en",
      }),
    ).toEqual({ ariaLabel: "Send" });

    expect(
      followUpSendButtonLabels({
        editing: false,
        running: true,
        card: { followUpMode: "followup" },
        followUpBehavior: "queue",
        macPlatform: true,
        locale: "en",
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
        locale: "en",
      }),
    ).toEqual({
      ariaLabel: "Send (steers the running turn)",
      title: "Click to steer, Ctrl-click to queue",
    });

    // When canPromoteToSteer is false, show queue-only label with no misleading steer hint.
    expect(
      followUpSendButtonLabels({
        editing: false,
        running: true,
        card: { followUpMode: "steer", canPromoteToSteer: false },
        followUpBehavior: "steer",
        canPromoteToSteer: true,
        macPlatform: true,
        locale: "en",
      }),
    ).toEqual({
      ariaLabel: "Send (queues behind the running turn)",
    });

    // When host omits canPromoteToSteer, static provider capability false queues without steer hint.
    expect(
      followUpSendButtonLabels({
        editing: false,
        running: true,
        card: { followUpMode: "followup" },
        followUpBehavior: "steer",
        canPromoteToSteer: false,
        macPlatform: true,
        locale: "en",
      }),
    ).toEqual({
      ariaLabel: "Send (queues behind the running turn)",
    });

    // Host live canPromoteToSteer: true overrides static provider fallback false.
    expect(
      followUpSendButtonLabels({
        editing: false,
        running: true,
        card: { followUpMode: "followup", canPromoteToSteer: true },
        followUpBehavior: "steer",
        canPromoteToSteer: false,
        macPlatform: true,
        locale: "en",
      }),
    ).toEqual({
      ariaLabel: "Send (steers the running turn)",
      title: "Click to steer, ⌘-click to queue",
    });
  });
});
