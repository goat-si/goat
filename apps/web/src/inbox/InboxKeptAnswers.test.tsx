// @vitest-environment jsdom
// An answer being written in the Inbox waits for its own request: another row, another page and a lost connection take
// its card away, never its text.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { blankCard } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport } from "../host/transport.ts";
import type { ThreadCard } from "../host/wire.ts";
import { loadDeferredSurfaces } from "../surfaces.ts";
import { inboxAnswerPlace } from "./answerPlace.ts";
import { InboxScreen } from "./InboxScreen.tsx";
import { installGoat2InboxPort, setGoat2InboxSource, type Goat2InboxResolve } from "./source.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
beforeAll(loadDeferredSurfaces);

const AT = "2026-12-06T01:00:00Z";
let sent: Goat2InboxResolve[] = [];
let accept = true;
let end = () => {};
beforeEach(() => {
  sent = [];
  accept = true;
  const uninstall = installGoat2InboxPort({ resolve: async (body) => { sent.push(body); return accept ? { ok: true } : { ok: false, message: "Not taken" }; } });
  end = uninstall;
});
afterEach(() => { end(); setGoat2InboxSource(null); document.body.innerHTML = ""; });

const question = (threadId: string, text: string) => ({
  id: "pending:" + threadId + ":req", source: "pending_request", kind: "question", counted: true,
  dock: { threadId, requestId: "req" }, from: { threadId, threadTitle: "Thread " + threadId }, title: text, context: "",
  options: [], recommended: null, expiresAt: null, status: "open", answer: null, answeredBy: null, createdAt: AT, updatedAt: AT,
  humanRequired: true, routedTo: "person",
  pending: { threadId, requestId: "req", questions: [{ id: "q", header: "Theme", question: text, options: [{ label: "First", description: "" }, { label: "Second", description: "" }], allowCustomAnswer: true }] },
});
const decisionCard: ThreadCard = {
  ...blankCard("t-dec", "thread", "Archive policy", AT, { botId: null, parent: null, model: "m", cwd: "/tmp/repo" }),
  status: "needs_you", openAsks: 1, needsYou: { kind: "decision", summary: "How long?" } as ThreadCard["needsYou"],
};
const decision = { type: "request.opened", requestId: "req", runId: "r", itemId: null, kind: "decision", summary: "How long?", context: "", options: [{ id: "a", label: "A month", consequence: "" }], at: AT };

const decisionItem = {
  id: "decision:t-dec:req", source: "decision", kind: "decision", counted: true, dock: { threadId: "t-dec", requestId: "req" },
  from: { threadId: "t-dec", threadTitle: "Archive policy" }, title: "How long?", context: "", options: decision.options, recommended: null,
  expiresAt: null, status: "open", answer: null, answeredBy: null, createdAt: AT, updatedAt: AT, humanRequired: true, routedTo: "person",
};

const source = (connected: boolean, items: ReadonlyArray<unknown> = [decisionItem, question("t-one", "Which theme?"), question("t-two", "Which font?")]) => act(() => setGoat2InboxSource({
  connected, waiting: ["t-dec"], cards: { "t-dec": decisionCard },
  threads: { "t-dec": { open: [decision as never], items: {}, caughtUp: true } },
  inbox: { loaded: true, items, unavailable: null },
} as unknown as NonNullable<Parameters<typeof setGoat2InboxSource>[0]>));

function mount() {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  const uninstall = end;
  end = () => { act(() => root.unmount()); client.close(); uninstall(); };
  const show = (open: boolean) => act(() => root.render(
    <HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-06T01:15:00Z") }}>{open ? <InboxScreen onOpenThread={() => {}} /> : null}</HostProvider>,
  ));
  const field = () => container.querySelector<HTMLTextAreaElement>("[data-inbox-free-text]");
  const option = () => container.querySelector<HTMLElement>("[data-inbox-option]");
  return {
    show, field, option,
    chosen: () => option()?.getAttribute("aria-checked") === "true" || option()?.getAttribute("aria-pressed") === "true",
    press: (key: string) => act(async () => { document.body.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })); }),
    open: (title: string) => act(() => [...container.querySelectorAll<HTMLButtonElement>("[data-inbox-item]")].find((row) => row.textContent?.includes(title))!.click()),
    type: (text: string) => act(() => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(field()!, text);
      field()!.dispatchEvent(new Event("input", { bubbles: true }));
    }),
    submit: () => act(async () => container.querySelector<HTMLButtonElement>("[data-inbox-submit]")!.click()),
  };
}

it.each([["question", "Thread t-one"], ["decision", "Archive policy"]])("keeps the own answer to a %s until it is sent", async (_kind, title) => {
  source(true);
  const inbox = mount();
  inbox.show(true);
  inbox.open(title);
  inbox.type("Half an answer");
  // Another row has its own, empty answer.
  inbox.open("Thread t-two");
  expect(inbox.field()!.value).toBe("");
  inbox.open(title);
  expect(inbox.field()!.value).toBe("Half an answer");
  // Another page and back.
  inbox.show(false);
  inbox.show(true);
  inbox.open(title);
  expect(inbox.field()!.value).toBe("Half an answer");
  // A lost connection hides the request, and its answer is there again with it.
  source(false);
  expect(inbox.field()).toBeNull();
  source(true);
  expect(inbox.field()!.value).toBe("Half an answer");
  // A refused answer stays, a taken one is gone.
  accept = false;
  await inbox.submit();
  expect(inbox.field()!.value).toBe("Half an answer");
  accept = true;
  await inbox.submit();
  expect(sent).toHaveLength(2);
  inbox.open(title);
  expect(inbox.field()!.value).toBe("");
});

it.each([["question", "Thread t-one"], ["decision", "Archive policy"]])("shows a waiting choice of a %s again, and sends it only after it is chosen anew", async (_kind, title) => {
  source(true);
  const inbox = mount();
  inbox.show(true);
  inbox.open(title);
  await inbox.press("1");
  expect(inbox.chosen()).toBe(true);
  for (const away of [() => inbox.open("Thread t-two"), () => { inbox.show(false); inbox.show(true); }, () => { source(false); source(true); }]) {
    away();
    inbox.open(title);
    expect(inbox.chosen()).toBe(true);
    await inbox.press("Enter");
    expect(sent).toEqual([]);
  }
  act(() => inbox.option()!.click());
  if (!inbox.chosen()) act(() => inbox.option()!.click());
  await inbox.press("Enter");
  expect(sent).toHaveLength(1);
});

it("keeps the answers of two machines apart that ask in the same thread under the same request", async () => {
  const on = (nodeId: string) => {
    const item = question("t-one", "Which theme on " + nodeId + "?");
    return { ...item, id: "pending:" + nodeId + ":t-one:req", machine: { nodeId, name: nodeId }, from: { ...item.from, threadTitle: "Asked on " + nodeId } };
  };
  source(true, [on("studio"), on("laptop")]);
  const inbox = mount();
  inbox.show(true);
  inbox.open("Asked on studio");
  inbox.type("For the studio");
  inbox.open("Asked on laptop");
  expect(inbox.field()!.value).toBe("");
  inbox.open("Asked on studio");
  expect(inbox.field()!.value).toBe("For the studio");
  // The thread id of the list names the machine already. The place does so by itself for a card that has the plain id.
  expect(inboxAnswerPlace("t-one", { nodeId: "studio", name: "studio" }, "req")).not.toBe(inboxAnswerPlace("t-one", { nodeId: "laptop", name: "laptop" }, "req"));
});

it.each([["question", "Thread t-one"], ["decision", "Archive policy"]])("asks about a key in the own answer to a %s before it is sent", async (_kind, title) => {
  source(true);
  const inbox = mount();
  inbox.show(true);
  inbox.open(title);
  const ask = async () => {
    inbox.type("use ghp_abcdefghij1234567890klmnop");
    await inbox.submit();
    await act(() => vi.dynamicImportSettled());
  };
  const bar = () => document.querySelector("[data-composer-secret-shield]");
  await ask();
  expect([sent, bar() === null]).toEqual([[], false]);
  // An option replaces the text, so nothing is left to ask about.
  await inbox.press("1");
  expect(bar()).toBeNull();
  await ask();
  await act(async () => document.querySelector<HTMLButtonElement>('[data-shield-action="redact"]')!.click());
  expect(sent.map((answer) => JSON.stringify(answer))).toEqual([expect.stringContaining('"use [REDACTED:github-token]"')]);
});
