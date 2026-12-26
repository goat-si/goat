// @vitest-environment jsdom
// goat_ask without questions: the request has no item at all (itemId null), and its summary is the question. The person
// answers it in their own words, in the dock and in the Inbox. A question whose item is only not loaded stays closed.
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, expect, it } from "vitest";
import { HostClient } from "../host/client.ts";
import { blankCard } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport } from "../host/transport.ts";
import { InboxScreen } from "../inbox/InboxScreen.tsx";
import { installGoat2InboxPort, setGoat2InboxSource, type Goat2InboxResolve } from "../inbox/source.ts";
import { loadDeferredSurfaces } from "../surfaces.ts";
import { DOCK_PANELS } from "./deferredDockPanels.tsx";
import { resetKeptRequestDocksForTests } from "./keptDocks.ts";
import { dockRequests, resolveBody, type Goat2OpenRequest } from "./requests.ts";
import { useV1RequestDock, type Goat2ResolveRequest, type V1RequestDock } from "./useRequestDock.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
beforeAll(async () => { await Promise.all([loadDeferredSurfaces(), ...DOCK_PANELS.map((panel) => panel.preload())]); });

const AT = "2026-12-06T01:00:00Z";
const ASK: Goat2OpenRequest = { requestId: "ask_1", runId: null, itemId: null, kind: "question", summary: "What should it be called?", origin: "agent", at: AT };
const answered = { outcome: "answered", text: "Canary", answers: { ask_1: "Canary" } };

let root: Root | null = null;
let end = () => {};
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  end();
  end = () => {};
  setGoat2InboxSource(null);
  resetKeptRequestDocksForTests();
  document.body.innerHTML = "";
});
function mount() {
  const container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  return container;
}

it("asks the summary with what the person needs to know, when there never was an item", () => {
  const { itemId: _none, ...withoutItemId } = ASK;
  for (const request of [ASK, withoutItemId as Goat2OpenRequest]) {
    const dock = dockRequests([{ ...request, context: "It goes on the download page." }], {});
    expect(dock.unloaded.size).toBe(0);
    expect(dock.userInputs).toMatchObject([{
      requestId: "ask_1", responseCapability: "live", dismissible: true,
      questions: [{ id: "ask_1", question: "What should it be called?\n\nIt goes on the download page.", options: [], allowCustomAnswer: true }],
    }]);
    expect(resolveBody("ask_1", { ask_1: "Canary" }, dock)).toEqual(answered);
    expect(resolveBody("ask_1", { ask_1: "  " }, dock)).toBeNull();
    expect(resolveBody("ask_1", {}, dock)).toBeNull();
  }
});

it("stays closed when the question has an item that is not loaded, or questions of its own", () => {
  const closed: ReadonlyArray<Partial<Goat2OpenRequest>> = [
    { itemId: "it-1", runId: "r1" },
    { itemId: "it-1" },
    { responseMode: "message", resumedAfterRestart: true },
    { restartQuestions: [{ id: "q", header: "Name", question: "Which name?", options: [] }] },
    { kind: "future_kind" },
  ];
  for (const change of closed) {
    const dock = dockRequests([{ ...ASK, ...change }], {});
    expect([...dock.unloaded], JSON.stringify(change)).toEqual(["ask_1"]);
    expect(dock.userInputs[0]).toMatchObject({ responseCapability: "not_resumable", questions: [{ allowCustomAnswer: false }] });
    expect(resolveBody("ask_1", { ask_1: "Canary" }, dock)).toBeNull();
  }
});

it("never asks the summary when the request carries an item of another type", () => {
  const item = {
    id: "cmd-1", threadId: "t-1", runId: null, parentItemId: null, ordinal: 1, status: "completed", title: null,
    startedAt: AT, completedAt: AT, updatedAt: AT, type: "command_execution", input: "ls", output: "", exitCode: 0,
  } as unknown as NonNullable<Goat2OpenRequest["item"]>;
  const dock = dockRequests([{ ...ASK, item }], {});
  expect([...dock.unloaded]).toEqual(["ask_1"]);
  expect(dock.userInputs).toMatchObject([{ responseCapability: "not_resumable", questions: [{ allowCustomAnswer: false }] }]);
  expect(resolveBody("ask_1", { ask_1: "Canary" }, dock)).toBeNull();
});

it("takes the person's words in the dock and sends them as text and as the answer", async () => {
  const sent: Goat2ResolveRequest[] = [];
  let dock!: V1RequestDock;
  // The composer's text outlives its page.
  let stored = "";
  function Dock({ open }: { open: ReadonlyArray<Goat2OpenRequest> }) {
    const [draft, setDraftState] = useState(stored);
    const setDraft = (text: string) => { stored = text; setDraftState(text); };
    dock = useV1RequestDock({ threadId: "t-1", openRequests: open, requestItems: {}, draft, setDraft, resolve: async (body) => { sent.push(body); return null; } });
    return <>{dock.drawer}<div data-primary="">{dock.primary}</div><output>{draft}</output></>;
  }
  const container = mount();
  const show = (open: ReadonlyArray<Goat2OpenRequest>) => act(() => root!.render(<Dock open={open} />));
  const send = () => container.querySelector<HTMLButtonElement>('[data-primary] button[type="submit"]')!;
  show([ASK]);
  expect(container.textContent).toContain("What should it be called?");
  expect(dock).toMatchObject({ active: "question", inputDisabled: false, missingItems: false, placeholder: "Type your answer" });
  expect(send().disabled).toBe(true);
  act(() => dock.onInput("   "));
  expect(send().disabled).toBe(true);
  await act(async () => { await dock.submit("   "); });
  expect(sent).toEqual([]);
  act(() => dock.onInput("Canary"));
  expect(send().disabled).toBe(false);
  // Another page and back: the words wait like every other answer.
  act(() => root!.render(null));
  show([ASK]);
  expect(container.querySelector("output")!.textContent).toBe("Canary");
  await act(async () => { send().click(); });
  expect(sent).toEqual([{ requestId: "ask_1", ...answered }]);
  // Answered here or elsewhere, or expired: it closes.
  show([]);
  expect(dock.active).toBeNull();
});

it("takes the person's words in the Inbox and sends them as text and as the answer", async () => {
  const sent: Goat2InboxResolve[] = [];
  end = installGoat2InboxPort({ resolve: async (body) => { sent.push(body); return { ok: true }; } });
  const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  const source = (request: Goat2OpenRequest) => act(() => setGoat2InboxSource({
    connected: true, waiting: ["t-1"],
    cards: { "t-1": { ...blankCard("t-1", "thread", "Release", AT, { botId: null, parent: null, model: "m", cwd: "/tmp/repo" }), status: "needs_you", openAsks: 1, needsYou: { kind: "question", summary: request.summary } } },
    threads: { "t-1": { open: [request], items: {}, caughtUp: true } },
    inbox: { loaded: true, unavailable: null, items: [{
      id: "pending:t-1:ask_1", source: "pending_request", kind: "question", counted: true, dock: { threadId: "t-1", requestId: "ask_1" }, from: { threadId: "t-1", threadTitle: "Release" },
      title: request.summary, context: "", options: [], recommended: null, expiresAt: null, status: "open", answer: null, answeredBy: null, createdAt: AT, updatedAt: AT, humanRequired: true, routedTo: "person",
      pending: { threadId: "t-1", requestId: "ask_1", questions: [] },
    }] },
  } as unknown as NonNullable<Parameters<typeof setGoat2InboxSource>[0]>));
  source({ ...ASK, itemId: "it-1" });
  const container = mount();
  act(() => root!.render(<HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-06T01:15:00Z") }}><InboxScreen onOpenThread={() => {}} /></HostProvider>));
  act(() => container.querySelector<HTMLButtonElement>("[data-inbox-item]")!.click());
  const field = () => container.querySelector<HTMLTextAreaElement>("[data-inbox-free-text]");
  const submit = () => container.querySelector<HTMLButtonElement>("[data-inbox-submit]")!;
  const type = (text: string) => act(() => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(field()!, text);
    field()!.dispatchEvent(new Event("input", { bubbles: true }));
  });
  // Its item is only not loaded.
  expect(field()).toBeNull();
  expect(submit().disabled).toBe(true);
  source(ASK);
  expect(container.textContent).toContain("What should it be called?");
  expect(submit().disabled).toBe(true);
  type("  ");
  expect(submit().disabled).toBe(true);
  type("Canary");
  await act(async () => submit().click());
  expect(sent).toEqual([{ threadId: "t-1", requestId: "ask_1", ...answered }]);
  client.close();
});
