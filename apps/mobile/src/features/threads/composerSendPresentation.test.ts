import { describe, expect, it } from "vite-plus/test";

import {
  isComposerDeliveryDeferred,
  resolveComposerSendPresentation,
} from "./composerSendPresentation";

const idle = {
  editingQueuedMessage: false,
  running: false,
  canSteer: false,
  followUpBehavior: "queue",
  deliveryDeferred: false,
} as const;

describe("isComposerDeliveryDeferred", () => {
  it("never defers a fleet machine New Task draft that starts immediately on that machine (#6591)", () => {
    expect(
      isComposerDeliveryDeferred({
        isDraft: true,
        isRemoteMachineTarget: true,
        connectionState: "connected",
        queueCount: 0,
        attachmentsUploading: true,
      }),
    ).toBe(false);
    expect(
      isComposerDeliveryDeferred({
        isDraft: true,
        isRemoteMachineTarget: true,
        connectionState: "offline",
        queueCount: 0,
        attachmentsUploading: false,
      }),
    ).toBe(false);
  });

  it("defers a local New Task draft when offline or while attachments are still uploading", () => {
    expect(
      isComposerDeliveryDeferred({
        isDraft: true,
        isRemoteMachineTarget: false,
        connectionState: "connected",
        queueCount: 0,
        attachmentsUploading: true,
      }),
    ).toBe(true);
    expect(
      isComposerDeliveryDeferred({
        isDraft: true,
        isRemoteMachineTarget: false,
        connectionState: "offline",
        queueCount: 0,
        attachmentsUploading: false,
      }),
    ).toBe(true);
    expect(
      isComposerDeliveryDeferred({
        isDraft: true,
        isRemoteMachineTarget: false,
        connectionState: "connected",
        queueCount: 0,
        attachmentsUploading: false,
      }),
    ).toBe(false);
  });
});

describe("resolveComposerSendPresentation", () => {
  it("shows the outbox action when delivery is deferred", () => {
    const presentation = resolveComposerSendPresentation({ ...idle, deliveryDeferred: true });
    expect(presentation.label).toBe("Queue");
    expect(presentation.icon).toBe("tray.and.arrow.up");
    expect(resolveComposerSendPresentation(idle).icon).toBe("arrow.up");
  });

  it("never promises steering the provider cannot do", () => {
    const presentation = resolveComposerSendPresentation({
      ...idle,
      running: true,
      canSteer: false,
      followUpBehavior: "steer",
    });

    expect(presentation.label).toBe("Queue");
    expect(presentation.action).toBe("queue");
    expect(presentation.alternate).toBeNull();
    expect(presentation.offersFollowUpChoice).toBe(false);
  });
});

it("shows Send for a local side chat while a turn is running", () => {
  expect(
    resolveComposerSendPresentation({ ...idle, running: true, localCommand: true }).label,
  ).toBe("Send");
  expect(
    resolveComposerSendPresentation({
      ...idle,
      running: true,
      canSteer: true,
      followUpBehavior: "steer",
      localCommand: false,
    }).label,
  ).toBe("Steer");
});
