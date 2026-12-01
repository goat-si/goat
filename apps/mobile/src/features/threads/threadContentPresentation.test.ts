import { describe, expect, it } from "@effect/vitest";

import {
  canRetryThreadContentPresentation,
  projectThreadContentPresentation,
  threadSyncStatusLabel,
} from "./threadContentPresentation";

describe("thread content presentation", () => {
  it("renders cached detail while its environment reconnects and shows syncing status", () => {
    const presentation = projectThreadContentPresentation({
      hasDetail: true,
      detailError: null,
      detailDeleted: false,
      connectionState: "reconnecting",
    });
    expect(presentation).toEqual({ kind: "ready" });
    expect(canRetryThreadContentPresentation(presentation)).toBe(false);
    expect(threadSyncStatusLabel("cached", presentation.kind)).toBe("Syncing messages…");
    expect(threadSyncStatusLabel("synchronizing", presentation.kind)).toBe("Syncing messages…");
  });

  it("shows loading state on cold uncached thread while connected or connecting", () => {
    const presentation = projectThreadContentPresentation({
      hasDetail: false,
      detailError: null,
      detailDeleted: false,
      connectionState: "connected",
    });
    expect(presentation).toEqual({ kind: "loading" });
    expect(canRetryThreadContentPresentation(presentation)).toBe(false);
    expect(threadSyncStatusLabel("synchronizing", presentation.kind)).toBe("Loading messages…");
  });

  it("shows retryable unavailable state when thread detail load fails", () => {
    const presentation = projectThreadContentPresentation({
      hasDetail: false,
      detailError: "Request timed out",
      detailDeleted: false,
      connectionState: "connected",
    });
    expect(presentation).toEqual({
      kind: "unavailable",
      title: "Could not load conversation",
      detail: "Request timed out",
    });
    expect(canRetryThreadContentPresentation(presentation)).toBe(true);
  });

  it("shows non-retryable unavailable state when thread is deleted", () => {
    const presentation = projectThreadContentPresentation({
      hasDetail: false,
      detailError: null,
      detailDeleted: true,
      connectionState: "connected",
    });
    expect(presentation).toEqual({
      kind: "unavailable",
      title: "Thread unavailable",
      detail: "This thread was deleted or is no longer available.",
    });
    expect(canRetryThreadContentPresentation(presentation)).toBe(false);
  });

  it("explains uncached detail while disconnected instead of loading forever", () => {
    const presentation = projectThreadContentPresentation({
      hasDetail: false,
      detailError: null,
      detailDeleted: false,
      connectionState: "error",
    });
    expect(presentation).toEqual({
      kind: "unavailable",
      title: "Messages not cached",
      detail: "Reconnect this environment to load the conversation.",
    });
    expect(canRetryThreadContentPresentation(presentation)).toBe(true);
  });
});
