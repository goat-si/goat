// @vitest-environment jsdom
// The Inbox lists an approval by its title, which the host cuts at 200 characters without a mark. Approve is offered only
// beside the whole command.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { demoWorld } from "../host/demoWorld.ts";
import { blankCard, FakeHost, item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { ASK_DETAIL, cutWithEllipsis, LONG_ASKS, newHostAsk, oldHostAsk } from "../test/hostAskShapes.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { loadDeferredSurfaces } from "../surfaces.ts";
import { InboxScreen } from "./InboxScreen.tsx";
import { dockRequests } from "../dock/requests.ts";
import { inboxPendingRequestsForThread, withWholeHostApproval } from "./feed.ts";
import { installGoat2InboxPort, setGoat2InboxSource, type Goat2InboxResolve, type Goat2InboxSource } from "./source.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const AT = "2026-12-06T01:00:00Z";
const COMMAND = "cd /srv/app && " + Array.from({ length: 12 }, (_, i) => `cp build/part-${i}.tar dist/part-${i}.tar`).join(" && ") + " && rm -rf /tmp/release";
const SUMMARY = COMMAND.slice(0, 200);
const INCOMPLETE = "This text may be incomplete. You can approve it once the whole request is shown.";

let answers: Goat2InboxResolve[] = [];
let cleanup: Array<() => void> = [];
beforeAll(loadDeferredSurfaces);
beforeEach(() => {
  vi.useFakeTimers();
  answers = [];
  setWebLocaleForTest("en");
  cleanup = [installGoat2InboxPort({ resolve: async (body) => { answers.push(body); return { ok: true }; } })];
});
afterEach(() => {
  for (const end of cleanup.reverse()) end();
  setGoat2InboxSource(null);
  setWebLocaleForTest(null);
  vi.useRealTimers();
  document.body.innerHTML = "";
});

const listed = (patch: object = {}, pending: object | null = {}) => ({
  id: "pending:t-app:req-app", source: "pending_request", kind: "approval", counted: true, dock: { threadId: "t-app", requestId: "req-app" },
  from: { threadId: "t-app", threadTitle: "Release" }, title: SUMMARY, context: COMMAND, options: [], recommended: null, expiresAt: null, status: "open",
  answer: null, answeredBy: null, createdAt: AT, updatedAt: AT, humanRequired: true, routedTo: "person",
  ...(pending === null ? {} : { pending: { threadId: "t-app", requestId: "req-app", questions: [], approval: { kind: "command", prompt: COMMAND }, ...pending } }),
  ...patch,
});

/** The Inbox with one listed approval; `thread` is what the thread itself holds, once it is read. */
async function open(item: object, thread?: { readonly withItem: boolean }) {
  const world = demoWorld();
  if (thread) {
    const card = { ...blankCard("t-app", "thread", "Release", AT, { botId: null, parent: null, model: "m", cwd: "/srv/app" }), status: "needs_you", openAsks: 1, needsYou: { kind: "approval", summary: SUMMARY } };
    const waiting = { ...makeItem("t-app", "r1", "it-1", AT, { type: "approval_request", requestId: "codex:3:1", requestKind: "command", prompt: COMMAND, options: [{ decision: "decline", label: "No" }, { decision: "accept", label: "Yes, run it" }] } as never), status: "waiting" };
    world.threads["t-app"] = {
      card, lines: [
        makeLine(1, AT, { type: "run.started", runId: "r1", inputIds: [], generation: 1, engineRef: null }),
        ...(thread.withItem ? [makeLine(2, AT, { type: "item.completed", runId: "r1", engineLocator: null, item: waiting } as never)] : []),
        makeLine(3, AT, { type: "request.opened", requestId: "req-app", runId: "r1", itemId: "it-1", kind: "approval", summary: SUMMARY } as never),
      ],
    } as never;
  }
  setGoat2InboxSource({ connected: true, waiting: [], cards: {}, threads: {}, inbox: { loaded: true, items: [item], unavailable: null } } as unknown as Parameters<typeof setGoat2InboxSource>[0]);
  const client = new HostClient(new FakeHost(world), { outbox: memoryStorage(), cache: null, demo: null });
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(createElement(HostProvider, { value: { client, desktop: false, build: null, now: () => new Date("2026-12-06T01:15:00Z") }, children: createElement(InboxScreen, { onOpenThread: () => {} }) })));
  cleanup.push(() => { act(() => root.unmount()); client.close(); });
  if (thread) await act(async () => { await vi.advanceTimersByTimeAsync(400); });
  return host;
}

const detail = (host: ParentNode) => host.querySelector("[data-inbox-approval-detail]")?.textContent;
const action = (host: ParentNode, decision: string) => host.querySelector<HTMLButtonElement>(`[data-inbox-approval-action="${decision}"]`);

describe("a long command in the Inbox", () => {
  it("is shown whole before its thread is read", async () => {
    const host = await open(listed());
    expect(detail(host)).toBe(COMMAND);
    await act(async () => { action(host, "accept")!.click(); });
    expect(answers).toEqual([expect.objectContaining({ requestId: "req-app", outcome: "accept" })]);
  });

  it("is shown whole when the request brings a note of its own", async () => {
    const host = await open(listed({ context: "Clears the old release" }));
    expect(detail(host)).toBe(COMMAND);
    expect(host.querySelector("[data-inbox-approval-card]")?.textContent).toContain("Clears the old release");
  });

  it("offers only the answers the engine takes", async () => {
    const host = await open(listed({}, { approval: { kind: "command", prompt: COMMAND, options: [{ decision: "decline", label: "No" }, { decision: "accept", label: "Yes, run it" }] } }));
    expect([...host.querySelectorAll("[data-inbox-approval-action]")].map((b) => b.textContent)).toEqual(["No", "Yes, run it"]);
  });

  it("cannot be approved when the list has only the cut title", async () => {
    const host = await open(listed({ context: "" }, { approval: undefined }));
    expect(detail(host)).toBe(SUMMARY);
    expect(host.querySelector("[data-inbox-approval-card]")?.textContent).toContain(INCOMPLETE);
    expect(action(host, "accept")).toBeNull();
    expect(action(host, "acceptForSession")).toBeNull();
    expect(host.querySelector("[data-inbox-open-thread]")).not.toBeNull();
    await act(async () => { action(host, "decline")!.click(); });
    expect(answers).toEqual([expect.objectContaining({ requestId: "req-app", outcome: "decline" })]);
  });

  it.each([
    ["the log left out the middle", "echo start\n… [70000 bytes left out] …\necho end"],
    ["the log left out the end", "echo start\n… [70000 bytes left out] …"],
    ["Pi left out the end", "echo start\n... 812 more characters not shown (sha256 " + "0a".repeat(32) + ")"],
  ])("cannot be approved when %s of the command", async (_name, prompt) => {
    const host = await open(listed({}, { approval: { kind: "command", prompt, options: [{ decision: "decline", label: "No" }, { decision: "accept", label: "Yes, run it" }] } }));
    expect(detail(host)).toBe(prompt);
    expect(host.querySelector("[data-inbox-approval-card]")?.textContent).toContain(INCOMPLETE);
    expect([...host.querySelectorAll("[data-inbox-approval-action]")].map((b) => b.getAttribute("data-inbox-approval-action"))).toEqual(["decline"]);
  });

  // An engine's approval whose item could not be read, from a host that marks its cuts.
  it("cannot be approved when the cut title is shorter than the limit", async () => {
    const title = cutWithEllipsis(COMMAND, 200);
    expect(title.length).toBeLessThan(200);
    const host = await open(listed({ title, context: "" }, { approval: undefined }));
    expect(detail(host)).toBe(title);
    expect(host.querySelector("[data-inbox-approval-card]")?.textContent).toContain(INCOMPLETE);
    expect(action(host, "accept")).toBeNull();
  });

  it("cannot be approved when an older host cut the title right after a space", async () => {
    const title = "x".repeat(199) + " ";
    const host = await open(listed({ title, context: "" }, { approval: undefined }));
    expect(host.querySelector("[data-inbox-approval-card]")?.textContent).toContain(INCOMPLETE);
    expect(action(host, "accept")).toBeNull();
  });

  it.each(Object.entries(LONG_ASKS))("of an agent follows the host that cut it: %s", async (_name, long) => {
    for (const more of [undefined, ASK_DETAIL]) {
      const made = newHostAsk(long, more);
      const whole = await open(listed({ title: made.summary, context: made.context }, { approval: undefined }));
      expect(detail(whole)).toBe(made.context);
      expect(whole.querySelector("[data-inbox-approval-card]")?.textContent).not.toContain("…");
      expect(action(whole, "accept")?.disabled).toBe(false);
      const old = oldHostAsk(long, more);
      const cut = await open(listed({ title: old.summary, context: old.context ?? "" }, { approval: undefined }));
      expect(detail(cut)).toBe(old.summary.trim());
      expect(action(cut, "accept")).toBeNull();
      expect(action(cut, "decline")?.disabled).toBe(false);
    }
  });

  it.each([["with a short title", "Run this script?"], ["without a title", ""], ["with the general title", "Request"]])("of an agent cannot be approved when its detail is cut: %s", async (_name, title) => {
    const long = "First the build. ".repeat(260) + "Then rm -rf /tmp/release";
    for (const made of [oldHostAsk(title, long), newHostAsk(title, long)]) {
      const host = await open(listed({ title, context: made.context }, { approval: undefined }));
      expect(host.querySelector("[data-inbox-approval-card]")?.textContent).toContain(INCOMPLETE);
      expect(action(host, "accept")).toBeNull();
      expect(action(host, "decline")?.disabled).toBe(false);
    }
  });

  it("of an agent keeps a short text with its own ellipsis approvable", async () => {
    const host = await open(listed({ title: "Continue…", context: "" }, { approval: undefined }));
    expect(action(host, "accept")?.disabled).toBe(false);
  });

  it("stays whole when its thread is read without the request's item", async () => {
    const host = await open(listed(), { withItem: false });
    expect(detail(host)).toBe(COMMAND);
    expect(action(host, "accept")?.disabled).toBe(false);
  });

  it("is listed whole while its thread is read without the request's item", () => {
    const request = { requestId: "req-app", runId: "r1", itemId: "it-1", kind: "approval", summary: SUMMARY, at: AT };
    const source = { connected: true, waiting: [], cards: {}, threads: { "t-app": { open: [request], items: {}, caughtUp: true } }, inbox: { loaded: true, items: [listed()], unavailable: null } };
    const [approval] = inboxPendingRequestsForThread(source as unknown as Goat2InboxSource, "t-app")?.approvals ?? [];
    expect([approval?.detail, approval?.incomplete]).toEqual([COMMAND, undefined]);
  });

  it("cannot be approved when a part of its reason was left out, also before its thread is read", async () => {
    const context = "It is needed\n… [70000 bytes left out] …\nand more";
    const host = await open(listed({ title: "ls", context }, { approval: { kind: "command", prompt: "ls" } }));
    expect(host.querySelector("[data-inbox-approval-card]")?.textContent).toContain(INCOMPLETE);
    expect(action(host, "accept")).toBeNull();
  });

  // The list has no reason of its own. The thread knows more, so what it holds is not replaced by the list's.
  it("follows the item of its thread when that has a cut reason", () => {
    const reason = "{\n... 812 more characters not shown (sha256 " + "0a".repeat(32) + ")";
    const waiting = makeItem("t-app", "r1", "it-1", AT, { type: "approval_request", requestId: "req-app", requestKind: "command", prompt: "Screen tool", reason } as never);
    const request = { requestId: "req-app", runId: "r1", itemId: "it-1", kind: "approval", summary: "Screen tool", at: AT };
    const list = listed({ title: "Screen tool", context: "Screen tool" }, { approval: { kind: "command", prompt: "Screen tool" } });
    const source = { connected: true, waiting: [], cards: {}, threads: { "t-app": { open: [request], items: { "req-app": waiting }, caughtUp: true } }, inbox: { loaded: true, items: [list], unavailable: null } };
    const [approval] = inboxPendingRequestsForThread(source as unknown as Goat2InboxSource, "t-app")?.approvals ?? [];
    expect([approval?.reason, approval?.incomplete]).toEqual([reason, "cut"]);
  });

  it("follows the item of its thread in the detail too, and the list only while that item is missing", () => {
    const reason = "{\n... 812 more characters not shown (sha256 " + "0a".repeat(32) + ")";
    const waiting = makeItem("t-app", "r1", "it-1", AT, { type: "approval_request", requestId: "req-app", requestKind: "command", prompt: "Screen tool", reason } as never);
    const request = { requestId: "req-app", runId: "r1", itemId: "it-1", kind: "approval", summary: "Screen tool", at: AT };
    const list = listed({ title: "Screen tool", context: "Screen tool" }, { approval: { kind: "command", prompt: "Screen tool" } });
    const shown = (items: object) => withWholeHostApproval(dockRequests([request as never], items as never), list as never)?.approvals.map((approval) => [approval.reason, approval.incomplete]);
    expect(shown({ "req-app": waiting })).toEqual([[reason, "cut"]]);
    expect(shown({})).toEqual([[undefined, undefined]]);
  });

  it("keeps the panel of a hook notice while its item is not loaded", async () => {
    const host = await open(listed({ context: "" }, { approval: { kind: "codex-hooks" } }), { withItem: false });
    expect(host.querySelector("[data-codex-hooks-inbox]")).not.toBeNull();
    expect(action(host, "decline")).toBeNull();
  });

  it("cannot be approved when neither the list nor its thread has the item", async () => {
    const host = await open(listed({ title: "short", context: "" }, { approval: undefined }), { withItem: false });
    expect(host.querySelector("[data-inbox-approval-card]")?.textContent).toContain(INCOMPLETE);
    expect(action(host, "accept")).toBeNull();
  });

  it("waits for the thread of another machine, then shows the whole command", async () => {
    const remote = { machine: undefined, truncated: true, context: "" };
    const before = await open(listed(remote, null));
    expect(action(before, "accept")?.disabled).toBe(true);
    expect(before.querySelector("[data-inbox-details-pending]")).not.toBeNull();
    const after = await open(listed(remote, null), { withItem: true });
    expect(detail(after)).toBe(COMMAND);
    expect(action(after, "accept")?.disabled).toBe(false);
  });
});
