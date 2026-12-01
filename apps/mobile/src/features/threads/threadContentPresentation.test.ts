import { describe, expect, it } from "@effect/vitest";

import {
  projectThreadContentPresentation,
  resolveThreadSyncNotice,
} from "./threadContentPresentation";

describe("thread content presentation", () => {
  it("renders cached detail while its environment reconnects", () => {
    expect(
      projectThreadContentPresentation({
        hasDetail: true,
        detailError: null,
        detailDeleted: false,
        connectionState: "reconnecting",
      }),
    ).toEqual({ kind: "ready" });
  });

  it("explains uncached detail while disconnected instead of loading forever", () => {
    expect(
      projectThreadContentPresentation({
        hasDetail: false,
        detailError: null,
        detailDeleted: false,
        connectionState: "error",
      }),
    ).toEqual({
      kind: "unavailable",
      title: "Messages not cached",
      detail: "Reconnect this environment to load the conversation.",
    });
  });

  it("shows Loading messages immediately without delay while thread detail has not arrived", () => {
    expect(
      resolveThreadSyncNotice({
        status: "synchronizing",
        presentation: "loading",
        retryLabel: null,
        delayedSyncLabel: null,
      }),
    ).toBe("Loading messages…");
  });

  it("uses delayed sync label when cached detail is catching up and clears once live", () => {
    expect(
      resolveThreadSyncNotice({
        status: "synchronizing",
        presentation: "ready",
        retryLabel: null,
        delayedSyncLabel: null,
      }),
    ).toBeNull();
    expect(
      resolveThreadSyncNotice({
        status: "synchronizing",
        presentation: "ready",
        retryLabel: null,
        delayedSyncLabel: "Syncing messages…",
      }),
    ).toBe("Syncing messages…");
    expect(
      resolveThreadSyncNotice({
        status: "live",
        presentation: "ready",
        retryLabel: null,
        delayedSyncLabel: "Syncing messages…",
      }),
    ).toBeNull();
  });
});
