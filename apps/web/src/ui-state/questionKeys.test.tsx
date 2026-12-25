// @vitest-environment jsdom
// Choosing an option never sends the answer. The same rules in the chat's question panel and in both Inbox cards.
import { act, createElement, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { ScopedThreadRef } from "@goat2/contracts";
import { ComposerPendingUserInputPanel } from "../components/chat/ComposerPendingUserInputPanel.tsx";
import { DOCK_PANELS } from "../dock/deferredDockPanels.tsx";
import { resetKeptRequestDocksForTests } from "../dock/keptDocks.ts";
import type { Goat2OpenRequest } from "../dock/requests.ts";
import { useV1RequestDock, type Goat2ResolveRequest, type V1RequestDock } from "../dock/useRequestDock.tsx";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost, item } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { TurnItem } from "../host/wire.ts";
import type { PendingUserInput } from "../session-logic.ts";
import { installGoat2InboxPort, setGoat2InboxSource } from "../inbox/source.ts";
import { InboxScreen } from "../inbox/InboxScreen.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const T = "2026-12-06T01:00:00Z";
let root: Root;
let container: HTMLElement;
let sent: Array<Record<string, unknown>>;
let undo: Array<() => void>;

beforeAll(async () => { await Promise.all(DOCK_PANELS.map((panel) => panel.preload())); });
beforeEach(() => {
  vi.useFakeTimers({ now: new Date("2026-12-06T01:15:00Z") });
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
  sent = [];
  undo = [];
});
afterEach(() => {
  act(() => root.unmount());
  for (const step of undo) step();
  resetKeptRequestDocksForTests();
  document.body.innerHTML = "";
  vi.useRealTimers();
});

interface Question { readonly id: string; readonly options: ReadonlyArray<string>; readonly multi?: boolean }
const ONE: ReadonlyArray<Question> = [{ id: "theme", options: ["Carbon", "Legacy"] }];
const wire = (questions: ReadonlyArray<Question>) => questions.map((q) => ({
  id: q.id, header: q.id, question: "Which " + q.id + "?", options: q.options.map((label) => ({ label, description: "" })),
  multiSelect: q.multi === true, allowCustomAnswer: true,
}));

let dock: V1RequestDock;
function mountDock(openRequests: ReadonlyArray<Goat2OpenRequest>, requestItems: Readonly<Record<string, TurnItem>>) {
  function Chat() {
    const [draft, setDraft] = useState("");
    dock = useV1RequestDock({ threadId: "t-1", openRequests, requestItems, draft, setDraft, decisionFreeText: true, resolve: async (body: Goat2ResolveRequest) => { sent.push(body); return null; } });
    // As the chat's composer: Enter in the message field calls submit, whatever it holds.
    return <div>{dock.drawer}<textarea data-field="" value={draft} disabled={dock.inputDisabled} onChange={(e) => dock.onInput(e.target.value)} onKeyDown={(e) => { if (e.key === "Enter") { e.preventDefault(); void dock.submit(); } }} />{dock.primary}</div>;
  }
  act(() => root.render(<Chat />));
}

function mountInbox(items: ReadonlyArray<object>, threads: object = {}, cards: object = {}) {
  undo.push(installGoat2InboxPort({ resolve: async (body) => { sent.push(body as unknown as Record<string, unknown>); return { ok: true }; } }));
  setGoat2InboxSource({ connected: true, waiting: [], cards, threads, inbox: { loaded: true, unavailable: null, items } } as unknown as NonNullable<Parameters<typeof setGoat2InboxSource>[0]>);
  const client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: null });
  undo.push(() => client.close(), () => setGoat2InboxSource(null));
  act(() => root.render(createElement(HostProvider, { value: { client, desktop: false, build: null, now: () => new Date("2026-12-06T01:15:00Z") }, children: createElement(InboxScreen, { onOpenThread: () => {} }) })));
}
const inboxItem = (kind: string, requestId: string, more: object) => ({
  id: "pending:t-1:" + requestId, source: "pending_request", kind, counted: true, dock: { threadId: "t-1", requestId }, from: { threadId: "t-1", threadTitle: "Polish" },
  title: "Title", context: "", options: [], recommended: null, expiresAt: null, status: "open", answer: null, answeredBy: null, createdAt: T, updatedAt: T, humanRequired: true, routedTo: "person", ...more,
});

const chatQuestion = (questions: ReadonlyArray<Question>) => mountDock(
  [{ requestId: "req-q", runId: "r1", itemId: "it-q", kind: "question", summary: "Which?", at: T }],
  { "req-q": item("t-1", "r1", "it-q", T, { type: "user_input_request", requestId: "req-q", questions: wire(questions) } as never) },
);
const inboxQuestion = (questions: ReadonlyArray<Question>) => mountInbox([inboxItem("question", "req-q", { pending: { threadId: "t-1", requestId: "req-q", questions: wire(questions) } })]);
const DECISION_OPTIONS = [{ id: "Carbon", label: "Carbon", consequence: "Neutral" }, { id: "Legacy", label: "Legacy", consequence: "Previous" }];
const inboxDecision = () => mountInbox([inboxItem("decision", "req-q", { id: "decision:t-1:req-q", source: "decision", options: DECISION_OPTIONS, recommended: "Carbon" })]);
const chatDecision = () => mountDock([{ requestId: "req-q", runId: null, itemId: null, kind: "decision", summary: "Which?", requiredProfile: "owner", recommended: "Carbon", options: DECISION_OPTIONS } as Goat2OpenRequest], {});

const options = () => [...container.querySelectorAll<HTMLButtonElement>("[data-question-option], [data-inbox-option]")];
const chosenLabels = () => options().filter((o) => (o.getAttribute("aria-pressed") ?? o.getAttribute("aria-checked")) === "true").map((o) => (o.dataset.questionOption ?? o.dataset.inboxOption)!);
const button = () => container.querySelector<HTMLButtonElement>("[data-inbox-submit], button[type=submit]")!;
const settle = () => act(async () => { await vi.advanceTimersByTimeAsync(1_500); });
/** A key as a browser sends it: Enter also clicks a focused button nobody stopped it for, held keys included. */
async function press(key: string, init: KeyboardEventInit = {}) {
  const target = document.activeElement ?? document.body;
  await act(async () => {
    const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init });
    if (target.dispatchEvent(event) && key === "Enter" && target instanceof HTMLButtonElement) target.click();
  });
}
const click = (element: HTMLElement) => act(async () => { element.focus(); element.click(); });
const answer = () => sent.map((body) => body["optionId"] ?? body["answers"] ?? body["text"]);

const SURFACES = [
  ["question in the chat", () => chatQuestion(ONE), { theme: "Legacy" }],
  ["decision in the chat", chatDecision, "Legacy"],
  ["question in the Inbox", () => inboxQuestion(ONE), { theme: "Legacy" }],
  ["decision in the Inbox", inboxDecision, "Legacy"],
] as const;

describe.each(SURFACES)("%s", (_name, mount, legacy) => {
  it("a click or a double click only chooses; the visible button sends the choice once", async () => {
    mount();
    expect(button().disabled, "nothing chosen yet").toBe(true);
    await click(options()[0]!);
    await settle();
    await click(options()[1]!);
    await click(options()[1]!);
    await settle();
    expect(chosenLabels()).toEqual(["Legacy"]);
    expect(sent).toEqual([]);
    expect(button().disabled).toBe(false);
    expect(button().textContent).toContain("Submit answer");
    await click(button());
    await settle();
    expect(answer()).toEqual([legacy]);
  });

  it("a number only chooses, and Enter after it sends once", async () => {
    mount();
    await press("1");
    await press("2");
    await settle();
    expect(chosenLabels()).toEqual(["Legacy"]);
    expect(sent).toEqual([]);
    await press("Enter");
    await settle();
    expect(answer()).toEqual([legacy]);
  });

  it("Enter on an option not chosen chooses it; only a second, separate press sends", async () => {
    mount();
    await click(options()[0]!);
    options()[1]!.focus();
    await press("Enter");
    await settle();
    expect(chosenLabels()).toEqual(["Legacy"]);
    await press("Enter", { repeat: true });
    await settle();
    expect(sent, "a held key").toEqual([]);
    await press("Enter");
    await settle();
    expect(answer()).toEqual([legacy]);
  });

  it("Enter without a choice sends nothing", async () => {
    mount();
    await press("Enter");
    await settle();
    expect(sent).toEqual([]);
  });

  it("leaves Enter alone while composing, with a modifier, once handled, and where the focus has its own keys", async () => {
    mount();
    await press("2");
    await press("Enter", { isComposing: true });
    await press("Enter", { keyCode: 229 } as KeyboardEventInit);
    for (const modifier of ["metaKey", "ctrlKey", "altKey", "shiftKey"]) await press("Enter", { [modifier]: true });
    const taken = (event: Event) => event.preventDefault();
    container.addEventListener("keydown", taken);
    container.tabIndex = -1;
    container.focus();
    await press("Enter");
    container.removeEventListener("keydown", taken);
    const elsewhere = document.body.appendChild(document.createElement("div"));
    elsewhere.innerHTML = '<input><textarea></textarea><a href="#x">x</a><button type="button">x</button><div role="menu"><div tabindex="-1">x</div></div><div role="dialog"><p tabindex="-1">x</p></div>';
    for (const element of elsewhere.querySelectorAll<HTMLElement>("input, textarea, a, button, [tabindex]")) {
      element.focus();
      expect(document.activeElement).toBe(element);
      await press("Enter");
    }
    await settle();
    expect(sent).toEqual([]);
    elsewhere.remove();
    await press("Enter");
    expect(answer(), "and the same key sends from the page").toEqual([legacy]);
  });
});

describe.each([["chat", chatQuestion], ["Inbox", inboxQuestion]] as const)("questions in the %s", (_name, mount) => {
  it("with several choices Enter toggles the focused option and never sends", async () => {
    mount([{ ...ONE[0]!, multi: true }]);
    options()[0]!.focus();
    await press("Enter");
    expect(chosenLabels()).toEqual(["Carbon"]);
    await press("Enter");
    expect(chosenLabels()).toEqual([]);
    await press("Enter");
    (document.activeElement as HTMLElement).blur();
    await press("Enter");
    await settle();
    expect(chosenLabels()).toEqual(["Carbon"]);
    expect(sent).toEqual([]);
    await click(button());
    expect(answer()).toEqual([{ theme: ["Carbon"] }]);
  });

  it("with several questions Enter goes on as the button does, and sends only at the last", async () => {
    mount([ONE[0]!, { id: "size", options: ["Small", "Large"] }]);
    await press("1");
    await press("Enter");
    expect(container.textContent).toContain("2/2");
    await settle();
    expect(sent).toEqual([]);
    await press("Enter");
    expect(sent, "nothing chosen for the last one").toEqual([]);
    await press("2");
    await settle();
    expect(sent).toEqual([]);
    await press("Enter");
    expect(answer()).toEqual([{ theme: "Carbon", size: "Large" }]);
  });
});

it("a preselected option counts only once the person chose it", async () => {
  // The panel by itself, with an answer it was handed: no screen preselects an option today.
  const prompt = { requestId: "req-q", createdAt: T, responseCapability: "live", dismissible: true, questions: wire(ONE) } as unknown as PendingUserInput;
  function Panel() {
    const [value, setValue] = useState("Legacy");
    return <ComposerPendingUserInputPanel pendingUserInputs={[prompt]} cwd={undefined} threadRef={{ environmentId: "goat2-local", threadId: "t-1" } as ScopedThreadRef} respondingRequestIds={[]}
      answers={{ theme: { selectedOptionValues: [value] } }} questionIndex={0} onToggleOption={(_id, next) => setValue(next)} onAdvance={() => sent.push({ text: value })} onDismiss={() => {}} />;
  }
  act(() => root.render(<Panel />));
  expect(chosenLabels()).toEqual(["Legacy"]);
  await press("Enter");
  options()[1]!.focus();
  await press("Enter");
  await settle();
  expect(sent).toEqual([]);
  await press("Enter");
  expect(answer()).toEqual(["Legacy"]);
});

it("in the chat a choice still leads on to the next question, and the last one waits for the button", async () => {
  chatQuestion([ONE[0]!, { id: "size", options: ["Small", "Large"] }]);
  await click(options()[0]!);
  await settle();
  expect(container.textContent).toContain("2/2");
  await click(options()[1]!);
  await settle();
  expect(sent).toEqual([]);
  await click(button());
  expect(answer()).toEqual([{ theme: "Carbon", size: "Large" }]);
});

describe("Enter does not answer an approval", () => {
  const nothing = async () => {
    expect(container.textContent).toContain("Decline".slice(0, 2));
    for (const key of ["1", "2", "Enter"]) await press(key);
    await settle();
    expect(sent).toEqual([]);
  };
  it("in the chat", async () => {
    mountDock([{ requestId: "req-a", runId: "r1", itemId: "it-a", kind: "approval", summary: "Run?", at: T }], {
      "req-a": item("t-1", "r1", "it-a", T, { type: "approval_request", requestId: "req-a", requestKind: "command", prompt: "rm -rf build", options: [{ decision: "accept", label: "Approve" }, { decision: "decline", label: "Decline" }] } as never),
    });
    await nothing();
  });
  it("in the Inbox", async () => {
    mountInbox([inboxItem("approval", "req-a", { pending: { threadId: "t-1", requestId: "req-a", questions: [], approval: { kind: "command", prompt: "rm -rf build" } } })]);
    expect(container.querySelector("[data-inbox-approval-action='accept']")).not.toBeNull();
    await nothing();
  });
});

describe("Enter in the chat's message field", () => {
  const field = () => container.querySelector<HTMLTextAreaElement>("[data-field]")!;
  const type = (text: string) => act(async () => dock.onInput(text));

  it("sends nothing while it is empty or holds only spaces, for a preselected and for a chosen option; the button sends", async () => {
    chatQuestion(ONE);
    await click(options()[1]!);
    // Left and opened again, the chat comes with the option already selected.
    act(() => root.unmount());
    root = createRoot(container);
    chatQuestion(ONE);
    expect(chosenLabels()).toEqual(["Legacy"]);
    field().focus();
    await press("Enter");
    await settle();
    expect(sent).toEqual([]);
    await click(options()[1]!);
    field().focus();
    expect(field().value).toBe("");
    await press("Enter");
    await settle();
    expect(sent).toEqual([]);
    await click(button());
    expect(answer()).toEqual([{ theme: "Legacy" }]);
  });

  it("only spaces count as empty", async () => {
    chatQuestion(ONE);
    await click(options()[1]!);
    await type("   ");
    field().focus();
    await press("Enter");
    await settle();
    expect(sent).toEqual([]);
  });

  it("sends a typed answer, on its own and at the end of several questions", async () => {
    chatQuestion([ONE[0]!, { id: "size", options: ["Small", "Large"] }]);
    await type("Blue");
    field().focus();
    await press("Enter");
    expect(container.textContent).toContain("2/2");
    expect(sent).toEqual([]);
    await type("Huge");
    await press("Enter");
    expect(answer()).toEqual([{ theme: "Blue", size: "Huge" }]);
  });

  it("sends a typed answer to a single question", async () => {
    chatQuestion(ONE);
    await type("Blue");
    field().focus();
    await press("Enter");
    expect(answer()).toEqual([{ theme: "Blue" }]);
  });
});
