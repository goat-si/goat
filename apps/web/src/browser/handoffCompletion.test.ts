import { describe, expect, it, vi } from "vitest";
import { line } from "../host/fakeHost.ts";
import { emptyThread, type ThreadView } from "../host/store.ts";
import { createHandoffCompletionWatch, handBackRequest } from "./handoffCompletion.ts";

const at = "2026-12-23T00:00:00.000Z";
const opened = line(1, at, { type: "request.opened", requestId: "h1", runId: "r", itemId: null, kind: "handoff", summary: "Sign in", options: null, recommended: null, context: null } as never);
const resolved = line(2, at, { type: "request.resolved", requestId: "h1", runId: "r", answer: null } as never);
const view = (id: string, patch: Partial<ThreadView> = {}): ThreadView => ({ ...emptyThread(id, null), ...patch });

describe("handoff completion", () => {
  it("reads a thread again only when its log changed, never for streamed text", () => {
    const hasOpenHandoff = vi.fn(() => false);
    const sync = createHandoffCompletionWatch(vi.fn(), hasOpenHandoff);
    let threads: Record<string, ThreadView> = Object.fromEntries(Array.from({ length: 20 }, (_, i) => ["t" + i, view("t" + i)]));
    sync(threads);
    expect(hasOpenHandoff).toHaveBeenCalledTimes(20);
    for (let n = 0; n < 60; n++) {
      threads = { ...threads, t4: { ...threads.t4!, streaming: { m: "x".repeat(n + 1) } } };
      sync(threads);
    }
    expect(hasOpenHandoff).toHaveBeenCalledTimes(20);
    threads = { ...threads, t4: { ...threads.t4!, lines: [opened] } };
    sync(threads);
    expect(hasOpenHandoff).toHaveBeenCalledTimes(21);
  });

  it("lets a hand back answer an ordinary handoff, never a CAPTCHA", () => {
    const captcha = { ...opened, seq: 1, requestId: "captcha_1", handoff: { target: { kind: "browser", tabId: "t" }, title: "", location: "", need: "captcha" } } as never;
    expect(handBackRequest(view("t", { lines: [captcha] }))).toBeUndefined();
    expect(handBackRequest(view("t", { lines: [captcha, { ...opened, seq: 2 } as never] }))?.requestId).toBe("h1");
  });

  it("reports a handoff that was answered, and one whose thread left the page", () => {
    const ended = vi.fn();
    const sync = createHandoffCompletionWatch(ended);
    sync({ a: view("a", { lines: [opened] }), b: view("b", { lines: [opened] }), c: view("c") });
    expect(ended).not.toHaveBeenCalled();
    sync({ a: view("a", { lines: [opened, resolved] }), b: view("b", { lines: [opened] }), c: view("c") });
    expect(ended.mock.calls).toEqual([["a"]]);
    sync({ a: view("a", { lines: [opened, resolved] }) });
    expect(ended.mock.calls).toEqual([["a"], ["b"], ["c"]]);
  });
});
