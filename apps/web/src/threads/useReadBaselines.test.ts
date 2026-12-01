// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  clearThreadManualUnread,
  getManualUnreadThreadIds,
  isThreadManuallyUnread,
  markThreadUnread,
  pruneManualUnreadThreads,
  resetManualUnreadForTests,
} from "./useReadBaselines.ts";

describe("manual unread state (useReadBaselines)", () => {
  beforeEach(() => {
    localStorage.clear();
    resetManualUnreadForTests();
  });

  afterEach(() => {
    localStorage.clear();
    resetManualUnreadForTests();
  });

  it("marks a thread unread, persists it in localStorage, and clears it when read", () => {
    expect(isThreadManuallyUnread("thr-1")).toBe(false);
    markThreadUnread("thr-1");
    expect(isThreadManuallyUnread("thr-1")).toBe(true);
    expect([...getManualUnreadThreadIds()]).toEqual(["thr-1"]);
    expect(JSON.parse(localStorage.getItem("goat2:manual-unread-threads") ?? "[]")).toEqual(["thr-1"]);

    clearThreadManualUnread("thr-1");
    expect(isThreadManuallyUnread("thr-1")).toBe(false);
    expect(localStorage.getItem("goat2:manual-unread-threads")).toBeNull();
  });

  it("prunes unknown thread IDs after a full card sync while keeping known manual unread threads", () => {
    markThreadUnread("thr-keep");
    markThreadUnread("thr-gone");
    pruneManualUnreadThreads((id) => id === "thr-keep");
    expect(isThreadManuallyUnread("thr-keep")).toBe(true);
    expect(isThreadManuallyUnread("thr-gone")).toBe(false);
    expect(JSON.parse(localStorage.getItem("goat2:manual-unread-threads") ?? "[]")).toEqual(["thr-keep"]);
  });
});
