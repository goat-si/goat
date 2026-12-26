// @vitest-environment jsdom
// #7221: a "Needs you" task opened from the bot's Activity is answered in the panel itself, through the same request dock
// the thread uses, on this machine or on the worker's own; without an answerable request the panel says where to answer.
import { act } from "react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { DOCK_PANELS } from "../dock/deferredDockPanels.tsx";
import type { MachineRef } from "@goat2/contracts-rs";
import { keptDocks, resetKeptRequestDocksForTests } from "../dock/keptDocks.ts";
import { item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import type { HostClient } from "../host/client.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { useThread } from "../host/HostProvider.tsx";
import type { ClientFrame, ThreadCard } from "../host/wire.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { useComposerDock } from "../requests/useDock.tsx";
import { type BotChatTestTransport, connectedClient, installTimelineDomShims, makeBotCard, mountWithHost } from "./botChatTestHarness.tsx";
import { WorkerPanel } from "./WorkerPanel.tsx";
import { SecretRequestCard } from "../secrets/deferredSecretRequestCard.tsx";

// Loaded ahead, as the idle page does (markdownPrewarm.ts).
beforeAll(async () => { await Promise.all(DOCK_PANELS.map((part) => part.preload())); });

// Its chunk loads after the first frame in the app.
beforeAll(() => SecretRequestCard.preload());

const navigate = vi.hoisted(() => vi.fn());
vi.mock("../npm-shims/tanstack-react-router", async (importOriginal) => ({ ...(await importOriginal<object>()), useNavigate: () => navigate }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
vi.setConfig({ testTimeout: 20_000 });

const AT = "2026-11-30T00:00:10Z";
const STUDIO: MachineRef = { nodeId: "peer-1", name: "Mac Studio" };
const asking = (id: string, kind: string, summary: string, patch: Partial<ThreadCard> = {}) =>
  makeBotCard(id, { kind: "worker", title: "Ship the release", status: "needs_you", needsYou: { kind, summary }, parent: { threadId: "t-main", byItemId: "i" }, ...patch } as Partial<ThreadCard>);

let restore: () => void;
let cleanup: (() => void) | null = null;
beforeEach(() => {
  vi.useFakeTimers();
  restore = installTimelineDomShims();
  resetKeptRequestDocksForTests();
  setWebLocaleForTest("en");
});
afterEach(() => {
  cleanup?.();
  cleanup = null;
  restore();
  setWebLocaleForTest(null);
  vi.useRealTimers();
  document.body.innerHTML = "";
});

/** The client wakes its listeners on a timer (CARD_PUBLISH_MS = 150ms). */
const settle = (ms = 200) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });

function open(client: HostClient, key: string, onOpen = vi.fn()) {
  const mounted = mountWithHost(client, <WorkerPanel threadId={key} onBack={vi.fn()} onOpen={onOpen} />);
  cleanup = () => { mounted.unmount(); client.close(); };
  return mounted.host;
}

/** The panel's own thread subscription, as the host would address it (a remote one names its machine). */
function feed(transport: BotChatTestTransport, threadId: string, machine?: MachineRef) {
  const sub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_thread" }> => f.type === "subscribe_thread" && f.threadId === threadId && f.machine?.nodeId === machine?.nodeId);
  if (!sub) throw new Error("the panel did not subscribe to " + threadId);
  const at = { subId: sub.subId, threadId, ...(machine ? { machine } : {}) };
  return {
    event: (seq: number, ev: Parameters<typeof makeLine>[2]) => transport.emit({ type: "thread_event", ...at, line: makeLine(seq, AT, ev) }),
    caughtUp: (seq: number) => transport.emit({ type: "thread_caught_up", ...at, cursor: { epoch: "e1", seq } }),
  };
}

const QUESTION = [{ id: "env", header: "Environment", question: "Where should it go?", options: [{ label: "Staging", description: "Safe" }, { label: "Production", description: "Live" }] }];

function askQuestion(f: ReturnType<typeof feed>, threadId: string, questions: unknown = QUESTION) {
  f.event(1, { type: "run.started", runId: "r1", inputIds: [], generation: 1, engineRef: null });
  f.event(2, { type: "item.completed", runId: "r1", engineLocator: null, item: { ...makeItem(threadId, "r1", "ask", AT, { type: "user_input_request", requestId: "req-1", questions }), status: "waiting" } } as never);
  f.event(3, { type: "request.opened", requestId: "req-1", runId: "r1", itemId: "ask", kind: "question", summary: "Where should it go?" } as never);
  f.caughtUp(3);
}

function askApproval(f: ReturnType<typeof feed>, threadId: string) {
  f.event(1, { type: "run.started", runId: "r1", inputIds: [], generation: 1, engineRef: null });
  f.event(2, { type: "item.completed", runId: "r1", engineLocator: null, item: { ...makeItem(threadId, "r1", "ask", AT, { type: "approval_request", requestId: "req-1", requestKind: "command", prompt: "pnpm release", options: [{ decision: "decline", label: "Decline" }, { decision: "accept", label: "Approve" }] }), status: "waiting" } } as never);
  f.event(3, { type: "request.opened", requestId: "req-1", runId: "r1", itemId: "ask", kind: "approval", summary: "Run the release script?" } as never);
  f.caughtUp(3);
}

const button = (root: ParentNode, text: string) => [...root.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes(text)) ?? null;
const answerArea = (host: ParentNode) => host.querySelector<HTMLElement>("[data-worker-answer]");
const drawer = (host: ParentNode) => answerArea(host)?.querySelector<HTMLElement>('[data-chat-composer-top-drawer="true"]') ?? null;
/** jsdom cannot type into the composer's editor, so its text is set in the editor itself. */
async function typeAnswer(host: ParentNode, words: string) {
  const { editor } = host.querySelector('[data-goat2-composer-editor="true"]') as unknown as { editor: { commands: { insertContent(text: string): boolean } } };
  await act(async () => { editor.commands.insertContent(words); });
  await settle();
}
const accepted = { type: "command_result", reqId: "q", ok: true } as never;

describe("WorkerPanel answers a task that needs the person (#7221)", () => {
  it("answers a question in place and clears it when the host resolves it", async () => {
    const card = asking("t-q", "question", "Where should it go?");
    const { client, transport } = connectedClient(card);
    const host = open(client, "t-q");
    const f = feed(transport, "t-q");
    act(() => askQuestion(f, "t-q"));
    await settle();
    expect(drawer(host)?.textContent).toContain("Where should it go?");
    expect(answerArea(host)?.querySelector("[data-worker-answer-open]")).toBeNull();
    const command = vi.spyOn(client, "command").mockResolvedValue(accepted);
    act(() => button(drawer(host)!, "Staging")!.click());
    await settle(1_000);
    expect(command, "a choice alone sends nothing").not.toHaveBeenCalled();
    act(() => button(answerArea(host)!, "Submit answer")!.click());
    await settle();
    expect(command.mock.calls.map(([body]) => body)).toEqual([expect.objectContaining({ type: "resolve_request", threadId: "t-q", requestId: "req-1", outcome: "answered", answers: { env: "Staging" } })]);

    // The host's own state ends it: no close and reopen. The log line can come before the card: the old question must not
    // flash back with "Answer in thread" in between.
    act(() => f.event(4, { type: "request.resolved", requestId: "req-1", outcome: "answered" } as never));
    await settle();
    expect(answerArea(host)).toBeNull();
    expect(host.textContent).not.toContain("Where should it go?");
    act(() => {
      const cards = transport.sent.find((s) => s.type === "subscribe_cards")!;
      transport.emit({ type: "card_changed", subId: (cards as { subId: string }).subId, card: { ...card, status: "running", needsYou: null, activeRunId: "r1", cardSeq: 2, appliedSeq: 4 } as ThreadCard });
    });
    await settle();
    expect(answerArea(host)).toBeNull();
    expect(host.querySelector("[data-worker-step]")).not.toBeNull();
  });

  it("allows an approval with its own buttons and offers no text box that would decline it", async () => {
    const { client, transport } = connectedClient(asking("t-a", "approval", "Run the release script?"));
    const host = open(client, "t-a");
    act(() => askApproval(feed(transport, "t-a"), "t-a"));
    await settle();
    expect(drawer(host)?.textContent).toContain("pnpm release");
    expect(answerArea(host)!.querySelector('[data-testid="composer-editor"]')).toBeNull();
    const command = vi.spyOn(client, "command").mockResolvedValue(accepted);
    await act(async () => { button(drawer(host)!, "Approve")!.click(); });
    expect(command.mock.calls.map(([body]) => body)).toEqual([expect.objectContaining({ type: "resolve_request", threadId: "t-a", requestId: "req-1", outcome: "accept" })]);
  });

  it("answers a decision with the option the person picked", async () => {
    const { client, transport } = connectedClient(asking("t-d", "decision", "Which plan?"));
    const host = open(client, "t-d");
    const f = feed(transport, "t-d");
    act(() => {
      f.event(1, { type: "request.opened", requestId: "req-d", runId: null, itemId: null, kind: "decision", summary: "Which plan?", options: [{ id: "a", label: "Plan A", consequence: "Fast" }, { id: "b", label: "Plan B", consequence: "Safe" }] } as never);
      f.caughtUp(1);
    });
    await settle();
    const command = vi.spyOn(client, "command").mockResolvedValue(accepted);
    act(() => button(drawer(host)!, "Plan B")!.click());
    act(() => button(answerArea(host)!, "Submit answer")!.click());
    await settle();
    expect(command.mock.calls.map(([body]) => body)).toEqual([expect.objectContaining({ type: "resolve_request", threadId: "t-d", requestId: "req-d", outcome: "decided", optionId: "b" })]);
  });

  it("answers a worker on another machine there, never the local task with the same id", async () => {
    const { client, transport } = connectedClient(asking("t-same", "approval", "Local ask"));
    const cards = transport.sent.find((s) => s.type === "subscribe_cards") as { subId: string };
    transport.emit({ type: "card_changed", subId: cards.subId, card: asking("t-same", "approval", "Remote ask", { title: "Remote twin", machine: STUDIO }) });
    await settle();
    const host = open(client, threadKey("t-same", STUDIO));
    act(() => askApproval(feed(transport, "t-same", STUDIO), "t-same"));
    await settle();
    const command = vi.spyOn(client, "command").mockResolvedValue(accepted);
    await act(async () => { button(drawer(host)!, "Approve")!.click(); });
    expect(command.mock.calls.map(([body]) => body)).toEqual([expect.objectContaining({ type: "resolve_request", threadId: "t-same", machine: STUDIO, requestId: "req-1", outcome: "accept" })]);
  });

  it("answers a question that is only a summary in the person's words, also on another machine", async () => {
    const { client, transport } = connectedClient(asking("t-same", "approval", "Local ask"));
    const cards = transport.sent.find((s) => s.type === "subscribe_cards") as { subId: string };
    transport.emit({ type: "card_changed", subId: cards.subId, card: asking("t-same", "question", "What should it be called?", { title: "Remote twin", machine: STUDIO }) });
    await settle();
    const key = threadKey("t-same", STUDIO);
    const host = open(client, key);
    const f = feed(transport, "t-same", STUDIO);
    act(() => {
      f.event(1, { type: "request.opened", requestId: "ask_1", runId: null, itemId: null, kind: "question", summary: "What should it be called?", origin: "agent" } as never);
      f.caughtUp(1);
    });
    await settle();
    expect(drawer(host)?.textContent).toContain("What should it be called?");
    expect(answerArea(host)?.querySelector("[data-worker-answer-open]")).toBeNull();
    const command = vi.spyOn(client, "command").mockResolvedValue(accepted);
    expect(button(answerArea(host)!, "Submit answer")!.disabled).toBe(true);
    await typeAnswer(host, "Canary");
    act(() => button(answerArea(host)!, "Submit answer")!.click());
    await settle();
    expect(command.mock.calls.map(([body]) => body)).toEqual([expect.objectContaining({ type: "resolve_request", threadId: "t-same", machine: STUDIO, requestId: "ask_1", outcome: "answered", text: "Canary", answers: { ask_1: "Canary" } })]);
  });

  it("shows the host's refusal and keeps the controls", async () => {
    const { client, transport } = connectedClient(asking("t-r", "approval", "Run the release script?"));
    const host = open(client, "t-r");
    act(() => askApproval(feed(transport, "t-r"), "t-r"));
    await settle();
    vi.spyOn(client, "command").mockResolvedValue({ type: "command_result", reqId: "q", ok: false, error: { code: "invalid_request", message: "That choice was not offered.", retryable: false } } as never);
    await act(async () => { button(drawer(host)!, "Approve")!.click(); });
    expect(answerArea(host)!.querySelector('[role="alert"]')?.textContent).toContain("That choice was not offered.");
    expect(button(drawer(host)!, "Approve")!.disabled).toBe(false);
  });

  it("leaves the number keys to the chat in front", async () => {
    const { client, transport } = connectedClient(asking("t-k", "question", "Where should it go?"));
    const host = open(client, "t-k");
    act(() => askQuestion(feed(transport, "t-k"), "t-k"));
    await settle();
    expect(drawer(host)).not.toBeNull();
    const command = vi.spyOn(client, "command").mockResolvedValue(accepted);
    act(() => { document.dispatchEvent(new KeyboardEvent("keydown", { key: "1", bubbles: true, cancelable: true })); });
    await settle(280);
    expect(command).not.toHaveBeenCalled();
  });

  it("keeps its typed answer apart from the thread's own composer", async () => {
    const { client, transport } = connectedClient(asking("t-s", "question", "Where should it go?"));
    const host = open(client, "t-s");
    act(() => askQuestion(feed(transport, "t-s"), "t-s"));
    await settle();
    expect(drawer(host)).not.toBeNull();
    // ThreadColumn keeps its dock under [session, node, threadId]; the panel must never write there.
    expect(keptDocks.has(JSON.stringify([client.rendererSession, undefined, "t-s"]))).toBe(false);
    expect(keptDocks.size).toBe(1);
  });

  it("never lets a number pressed in the panel answer the bot chat's question behind it", async () => {
    const { client, transport } = connectedClient(asking("t-k2", "question", "Where should it go?"));
    const cards = transport.sent.find((s) => s.type === "subscribe_cards") as { subId: string };
    transport.emit({ type: "card_changed", subId: cards.subId, card: makeBotCard("t-main", { status: "needs_you" }) });
    await settle();
    function Chat() {
      const thread = useThread("t-main");
      return <div data-chat="">{useComposerDock({ threadId: "t-main", openRequests: thread.openRequests, requestItems: thread.requestItems, hasOlder: false, draft: "", setDraft: () => {} }).drawer}</div>;
    }
    const mounted = mountWithHost(client, <><Chat /><WorkerPanel threadId="t-k2" onBack={vi.fn()} onOpen={vi.fn()} /></>);
    cleanup = () => { mounted.unmount(); client.close(); };
    act(() => { askQuestion(feed(transport, "t-main"), "t-main"); askQuestion(feed(transport, "t-k2"), "t-k2"); });
    await settle();
    const command = vi.spyOn(client, "command").mockResolvedValue(accepted);
    const press = (el: Element, key = "1") => act(() => { el.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })); });
    press(button(drawer(mounted.host)!, "Staging")!);
    await settle(280);
    expect(command).not.toHaveBeenCalled();
    // The chat's own keys still answer the chat.
    press(document.body);
    await settle(280);
    expect(command).not.toHaveBeenCalled();
    press(document.body, "Enter");
    await settle();
    expect(command.mock.calls.map(([body]) => (body as { threadId: string }).threadId)).toEqual(["t-main"]);
    // Both show a request with the same id. Enter on the option chosen in the panel answers the panel's task alone.
    command.mockClear();
    const own = button(answerArea(mounted.host)!, "Production")!;
    act(() => own.click());
    press(document.body, "Enter");
    await settle();
    expect(command.mock.calls.filter(([body]) => (body as { threadId: string }).threadId === "t-k2")).toEqual([]);
    command.mockClear();
    press(own, "Enter");
    await settle();
    expect(command.mock.calls.map(([body]) => body)).toEqual([expect.objectContaining({ threadId: "t-k2", answers: { env: "Production" } })]);
  });

  it("offers Resend and Drop for a run that could not start", async () => {
    const { client, transport } = connectedClient(asking("t-f", "resend", "The engine could not start. Retry or drop?"));
    const host = open(client, "t-f");
    const f = feed(transport, "t-f");
    act(() => { f.event(1, { type: "request.opened", requestId: "req-f", runId: null, itemId: null, kind: "resend", summary: "The engine could not start. Retry or drop?" } as never); f.caughtUp(1); });
    await settle();
    const command = vi.spyOn(client, "command").mockResolvedValue(accepted);
    act(() => button(drawer(host)!, "Resend")!.click());
    act(() => button(answerArea(host)!, "Submit answer")!.click());
    await settle();
    expect(command.mock.calls.map(([body]) => body)).toEqual([expect.objectContaining({ type: "resolve_request", requestId: "req-f", outcome: "resend" })]);
  });

  it("steps through two waiting requests, and a put-off one can be taken up again", async () => {
    const { client, transport } = connectedClient(asking("t-2", "approval", "Run the release script?"));
    const host = open(client, "t-2");
    const f = feed(transport, "t-2");
    act(() => {
      askApproval(f, "t-2");
      f.event(4, { type: "request.opened", requestId: "req-d", runId: null, itemId: null, kind: "decision", summary: "Which plan?", options: [{ id: "a", label: "Plan A", consequence: "Fast" }] } as never);
    });
    await settle();
    expect(drawer(host)?.textContent).toContain("pnpm release");
    act(() => f.event(5, { type: "request.resolved", requestId: "req-1", outcome: "accept" } as never));
    await settle();
    expect(drawer(host)?.textContent).toContain("Which plan?");
    act(() => button(drawer(host)!, "Not now")!.click());
    expect(drawer(host)?.textContent).not.toContain("Plan A");
    act(() => button(drawer(host)!, "Review")!.click());
    expect(button(drawer(host)!, "Plan A")).not.toBeNull();
  });

  it("shows the controls of an ask the card does not show yet", async () => {
    const { client, transport } = connectedClient(asking("t-late", "question", "", { status: "running", needsYou: null, activeRunId: "r1" }));
    const host = open(client, "t-late");
    act(() => askQuestion(feed(transport, "t-late"), "t-late"));
    await settle();
    expect(drawer(host)?.textContent).toContain("Where should it go?");
  });
});

describe("WorkerPanel answers a worker on another machine with the special cards (#7221)", () => {
  const openRemote = async (id: string, kind: string, summary: string, request: Record<string, unknown>) => {
    const { client, transport } = connectedClient(asking(id, kind, summary, { machine: STUDIO }));
    // The remote bot's own thread names the bot; this machine's roster must not.
    const cards = transport.sent.find((s) => s.type === "subscribe_cards") as { subId: string };
    transport.emit({ type: "card_changed", subId: cards.subId, card: makeBotCard("t-main", { title: "Studio Bot", machine: STUDIO }) });
    await settle();
    const host = open(client, threadKey(id, STUDIO));
    const f = feed(transport, id, STUDIO);
    act(() => { f.event(1, { type: "request.opened", requestId: "req-1", runId: null, itemId: null, kind, summary, ...request } as never); f.caughtUp(1); });
    await settle();
    return { client, host };
  };

  it("declines a secret there, without a text box that could log it", async () => {
    const { client, host } = await openRemote("t-sec", "secret", "Deploy key", { secret: { kind: "api_key", label: "Deploy key", reason: "To release" } });
    expect(drawer(host)?.textContent).toContain("Deploy key");
    expect(answerArea(host)!.querySelector('[data-testid="composer-editor"]')).toBeNull();
    const command = vi.spyOn(client, "command").mockResolvedValue(accepted);
    const answerSecret = vi.spyOn(client, "answerSecretRequest").mockResolvedValue(accepted);
    await act(async () => { button(drawer(host)!, "Decline")!.click(); });
    const sent = [...answerSecret.mock.calls, ...command.mock.calls].map(([body]) => body);
    expect(sent).toEqual([expect.objectContaining({ threadId: "t-sec", machine: STUDIO, requestId: "req-1", answer: { type: "decline" } })]);
  });

  it("finishes a handoff there", async () => {
    const { client, host } = await openRemote("t-hand", "handoff", "Sign in to the store", { handoff: { target: { kind: "desktop" }, title: "Sign in to the store", location: "Desktop" } });
    expect(drawer(host)?.textContent).toContain("Sign in to the store");
    const command = vi.spyOn(client, "command").mockResolvedValue(accepted);
    await act(async () => { button(drawer(host)!, "Dismiss")!.click(); });
    expect(command.mock.calls.map(([body]) => body)).toEqual([expect.objectContaining({ type: "resolve_request", threadId: "t-hand", machine: STUDIO, requestId: "req-1", outcome: "cancel" })]);
  });

  it("names the remote bot on a Computer Use approval", async () => {
    const { host } = await openRemote("t-cua", "approval", "Allow computer use for Safari", { computerUseApp: { app: "Safari" } });
    expect(drawer(host)?.querySelector('[data-goat2-cua-dock="approval"]') ?? answerArea(host)!.querySelector('[data-goat2-cua-dock="approval"]')).not.toBeNull();
    expect(answerArea(host)!.textContent).toContain("Studio Bot");
  });

  it("opens the worker's own machine for a missing Computer Use permission", async () => {
    const { host } = await openRemote("t-perm", "approval", "Accessibility permission needed", { item: { ...makeItem("t-perm", "r1", "ask", AT, { type: "approval_request", requestId: "req-1", requestKind: "permission", prompt: "Accessibility permission needed" }), status: "waiting" } });
    navigate.mockClear();
    await act(async () => { button(answerArea(host)!, "Open settings")!.click(); });
    expect(navigate).toHaveBeenCalledWith({ to: "/settings/computer-use", search: { scopeMachine: "peer-1" } });
  });
});

describe("WorkerPanel without a loaded request (#7221)", () => {
  it.each([["this machine", undefined], ["another machine", STUDIO]])("points to the thread when the request's item is on an older page (%s)", async (_where, machine) => {
    const { client, transport } = connectedClient(asking("t-old", "question", "Which region?", machine ? { machine } : {}));
    const key = threadKey("t-old", machine);
    const readOlder = vi.spyOn(client, "readOlder").mockImplementation(() => {});
    const host = open(client, key);
    const f = feed(transport, "t-old", machine);
    act(() => { f.event(80, { type: "request.opened", requestId: "req-o", runId: "r1", itemId: "ask", kind: "question", summary: "Which region?" } as never); f.caughtUp(80); });
    await settle();
    expect(answerArea(host)!.textContent).toContain("Which region?");
    expect(button(answerArea(host)!, "Answer in thread")).not.toBeNull();
    expect(readOlder).toHaveBeenCalled();
    for (const [id] of readOlder.mock.calls) expect(id).toBe(key);
  });

  it("does not claim to be loading when the thread could not be read", async () => {
    const { client, transport } = connectedClient(asking("t-e", "question", "Which region?"));
    const host = open(client, "t-e");
    const sub = transport.sent.find((s) => s.type === "subscribe_thread") as { subId: string };
    act(() => transport.emit({ type: "error", subId: sub.subId, code: "thread_not_found", message: "No such thread." } as never));
    await settle();
    expect(host.querySelector('[data-worker-state="error"]')).not.toBeNull();
    expect(answerArea(host)!.querySelector('[role="status"]')).toBeNull();
    expect(button(answerArea(host)!, "Answer in thread")).not.toBeNull();
  });

  it("says it is loading and already offers Answer in thread", () => {
    const { client } = connectedClient(asking("t-l", "question", "Which region?"));
    const onOpen = vi.fn();
    const host = open(client, "t-l", onOpen);
    const area = answerArea(host)!;
    expect(area.textContent).toContain("Which region?");
    expect(area.querySelector('[role="status"]')?.textContent).toBe("Loading the request…");
    act(() => button(area, "Answer in thread")!.click());
    expect(onOpen).toHaveBeenCalledTimes(1);
  });

  it("offers Answer in thread when the loaded thread holds no open request", async () => {
    const { client, transport } = connectedClient(asking("t-n", "question", "Which region?"));
    const host = open(client, "t-n");
    act(() => feed(transport, "t-n").caughtUp(0));
    await settle();
    expect(answerArea(host)!.querySelector('[role="status"]')).toBeNull();
    expect(button(answerArea(host)!, "Answer in thread")).not.toBeNull();
  });

  it("sends a usage limit to the thread, where its recovery is", async () => {
    const { client, transport } = connectedClient(asking("t-u", "usage_limit", "Usage limit reached"));
    const host = open(client, "t-u");
    const f = feed(transport, "t-u");
    act(() => { f.event(1, { type: "request.opened", requestId: "usage_limit:1:r1", runId: null, itemId: null, kind: "usage_limit", summary: "Usage limit reached" } as never); f.caughtUp(1); });
    await settle();
    expect(drawer(host)).toBeNull();
    expect(answerArea(host)!.querySelector("[data-worker-answer-open]")?.textContent).toBe("Open in Threads");
  });

  it("answers general bot work in its timeline too", async () => {
    const { client, transport } = connectedClient(asking("t-g", "approval", "Run the release script?", { botWorkKind: "general" } as Partial<ThreadCard>));
    const host = open(client, "t-g");
    act(() => askApproval(feed(transport, "t-g"), "t-g"));
    await settle();
    expect(host.querySelector(".gw-track [data-worker-answer]")).not.toBeNull();
    expect(button(drawer(host)!, "Approve")).not.toBeNull();
  });
});
