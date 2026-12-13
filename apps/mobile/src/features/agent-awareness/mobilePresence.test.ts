import { EnvironmentId } from "@goat2/contracts";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("../../connection/runtime", () => ({
  connectionAtomRuntime: { fn: () => ({}) },
}));

import { buildMobilePresencePayload, parseThreadOnScreen } from "./mobilePresence";

describe("mobilePresence", () => {
  it("parses normalized thread routes and ignores non-thread paths", () => {
    expect(parseThreadOnScreen("/threads/env%201/thr%2F2")).toEqual({
      environmentId: EnvironmentId.make("env 1"),
      threadId: "thr/2",
    });
    expect(parseThreadOnScreen(null)).toBeNull();
    expect(parseThreadOnScreen("/decisions")).toBeNull();
    expect(parseThreadOnScreen("/threads/env-1")).toBeNull();
  });

  it("reports activeThreadIds only for the matching environment while foregrounded", () => {
    const env1 = EnvironmentId.make("env-1");
    const env2 = EnvironmentId.make("env-2");

    expect(
      buildMobilePresencePayload({
        environmentId: env1,
        appActive: true,
        threadOnScreen: "/threads/env-1/thr-9",
        onInboxScreen: false,
      }),
    ).toEqual({
      focused: true,
      visible: true,
      activeThreadIds: ["thr-9"],
      viewingInbox: false,
      voiceActive: false,
      bannersDeliverable: true,
    });

    expect(
      buildMobilePresencePayload({
        environmentId: env2,
        appActive: true,
        threadOnScreen: "/threads/env-1/thr-9",
        onInboxScreen: false,
      }),
    ).toMatchObject({ activeThreadIds: [] });

    expect(
      buildMobilePresencePayload({
        environmentId: env1,
        appActive: false,
        threadOnScreen: "/threads/env-1/thr-9",
        onInboxScreen: true,
      }),
    ).toEqual({
      focused: false,
      visible: false,
      activeThreadIds: [],
      viewingInbox: false,
      voiceActive: false,
      bannersDeliverable: true,
    });
  });
});

it("reports Live only on the paired machine while the app is active", () => {
  const environmentId = EnvironmentId.make("voice-home");
  const input = {
    environmentId,
    liveEnvironmentId: environmentId,
    threadOnScreen: null,
    appActive: true,
    onInboxScreen: false,
  };
  expect(buildMobilePresencePayload(input).voiceActive).toBe(true);
  expect(buildMobilePresencePayload({ ...input, appActive: false }).voiceActive).toBe(false);
  expect(buildMobilePresencePayload({ ...input, environmentId: EnvironmentId.make("other") }).voiceActive).toBe(false);
});
