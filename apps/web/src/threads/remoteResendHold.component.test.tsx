// @vitest-environment jsdom
// Owner report 2026-12-05 (P1, stranded a landing desk): a thread on another machine waits on a resend hold ("The
// engine could not start. Retry or drop?"). What a person sees in this Mac's view of it: the hold in the composer's
// dock with Resend and Drop, and the answer goes to the thread's machine.
import { act, forwardRef } from "react";
import type { V1ComposerEditorHandle } from "../surfaces.ts";
import { resetNewThreadWorkspace, setRemoteNewThreadOptions, targetNewThreadMachine } from "../surfaces.ts";

vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: { data: readonly unknown[]; renderItem: (info: { item: unknown; index: number }) => React.ReactNode }) => (
    <div>{props.data.map((item, index) => <div key={index}>{props.renderItem({ item, index })}</div>)}</div>
  ),
}));
let editor: V1ComposerEditorHandle | null = null;
vi.mock("../surfaces.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../surfaces.ts")>();
  return { ...actual, V1ComposerEditor: forwardRef<V1ComposerEditorHandle, React.ComponentProps<typeof actual.V1ComposerEditor>>((props, ref) => <actual.V1ComposerEditor {...props} ref={(value) => { editor = value; if (typeof ref === "function") ref(value); else if (ref) ref.current = value; }} />) };
});
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi, beforeAll } from "vitest";
import { DOCK_PANELS } from "../dock/deferredDockPanels.tsx";
import { ThreadColumn } from "./ThreadMode.tsx";
import { V1StartedThreadCanvas, V1StartedThreadDetailsProvider, V1ThreadDetailsPopover } from "../details/V1ThreadDetailsPopover.tsx";
import { useWorktreeHandoffFeedback } from "./WorktreeHandoff.tsx";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";
import { ProvidersProvider } from "../providers/context.tsx";
import { hostProviderPort } from "../providers/hostProviderPort.ts";
import type { ServerProviderEntry } from "../providers/wire.ts";
import { item as makeItem } from "../host/fakeHost.ts";
import { threadKey } from "../host/threadIdentity.ts";

// Loaded ahead, as the idle page does (markdownPrewarm.ts).
beforeAll(async () => { await Promise.all(DOCK_PANELS.map((part) => part.preload())); });

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const origMatchMedia = window.matchMedia;
const origRAF = globalThis.requestAnimationFrame;
const origCAF = globalThis.cancelAnimationFrame;
const origRO = globalThis.ResizeObserver;
const origScrollIntoView = HTMLElement.prototype.scrollIntoView;
const origFonts = Object.getOwnPropertyDescriptor(document, "fonts");

beforeEach(() => {
  Object.defineProperty(document, "fonts", { configurable: true, value: { addEventListener: vi.fn(), removeEventListener: vi.fn(), ready: Promise.resolve() } });
  window.localStorage.clear();
  resetNewThreadWorkspace();
  window.matchMedia = vi.fn((query: string) => ({
    matches: false,
    media: query,
    onchange: null,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    addListener: vi.fn(),
    removeListener: vi.fn(),
    dispatchEvent: vi.fn(() => false),
  })) as unknown as typeof window.matchMedia;
  globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
    cb(0);
    return 1;
  }) as typeof requestAnimationFrame;
  globalThis.cancelAnimationFrame = vi.fn() as unknown as typeof cancelAnimationFrame;
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    } as unknown as typeof ResizeObserver;
  }
  HTMLElement.prototype.scrollIntoView = vi.fn();
});

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  useWorktreeHandoffFeedback.getState().dismiss();
  resetNewThreadWorkspace();
  editor = null;
  cleanup = null;
  document.body.innerHTML = "";
  window.matchMedia = origMatchMedia;
  globalThis.requestAnimationFrame = origRAF;
  globalThis.cancelAnimationFrame = origCAF;
  globalThis.ResizeObserver = origRO;
  HTMLElement.prototype.scrollIntoView = origScrollIntoView;
  if (origFonts) Object.defineProperty(document, "fonts", origFonts);
  else Reflect.deleteProperty(document, "fonts");
});

class ScriptedTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  private stateCbs = new Set<(s: ConnectionState) => void>();
  send(frame: ClientFrame) {
    this.sent.push(frame);
  }
  onFrame(cb: (f: HostFrame) => void) {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }
  onState(cb: (s: ConnectionState) => void) {
    this.stateCbs.add(cb);
    return () => {
      this.stateCbs.delete(cb);
    };
  }
  emit(frame: HostFrame) {
    for (const cb of this.frameCbs) cb(frame);
  }
  close() {}
}

function handoffEntries(): ServerProviderEntry[] {
  return demoProviderEntries("2026-12-01T00:00:00Z").map((entry) => {
    const { message: _drop, ...probeRest } = entry.probe;
    return {
      ...entry,
      capabilities: {
        ...entry.capabilities,
        sessions: {
          ...entry.capabilities.sessions,
          supportsProviderSwitchingViaHandoff: true,
        },
      },
      ...(entry.instanceId === "claudeAgent"
        ? {
            probe: {
              ...probeRest,
              status: "ready" as const,
              auth: { status: "authenticated" as const },
            },
          }
        : {}),
    };
  });
}

function startedCard(patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id: "t-started",
    kind: "user",
    title: "Started thread",
    projectId: null,
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
      runtimeMode: "full-access",
      cwd: "/tmp/demo",
    },
    engineRef: { driver: "codex", id: "sess-1" },
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "Finished initial step.",
    latestRunCompletedAt: "2026-12-01T00:00:00Z",
    children: { running: 0, total: 0 },
    followUpMode: "steer",
    archivedAt: null,
    updatedAt: "2026-12-01T00:00:01Z",
    epoch: "e1",
    appliedSeq: 2,
    cardSeq: 2,
    ...patch,
  } as ThreadCard;
}

function mountThreadColumn(opts: { providerHandoff?: true; card?: ThreadCard | null; supported?: boolean; details?: true }) {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const port = hostProviderPort(client);
  let currentCard: ThreadCard | null = opts.card === undefined ? startedCard() : opts.card;

  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);

  const renderCard = (nextCard: ThreadCard | null) => {
    currentCard = nextCard;
    const column = <ThreadColumn key={currentCard?.id ?? "new"} card={currentCard} onStarted={vi.fn()} />;
    // With details: the started thread's canvas and its details card around the column, as ThreadMode draws them.
    const key = currentCard ? threadKey(currentCard.id, currentCard.machine) : null;
    const body = opts.details && currentCard && key ? (
      <V1StartedThreadDetailsProvider>
        <V1ThreadDetailsPopover threadId={key} card={currentCard} cards={{ [key]: currentCard }} />
        <V1StartedThreadCanvas threadId={key} card={currentCard} cards={{ [key]: currentCard }}>{column}</V1StartedThreadCanvas>
      </V1StartedThreadDetailsProvider>
    ) : column;
    act(() => {
      root.render(
        <HostProvider
          value={{
            client,
            desktop: false,
            build: null,
            now: () => new Date("2026-12-01T00:01:00Z"),
          }}
        >
          <ProvidersProvider port={port}>
            {body}
          </ProvidersProvider>
        </HostProvider>,
      );
    });
  };

  renderCard(currentCard);

  const cardsSub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards");
  if (!cardsSub) throw new Error("Expected subscribe_cards frame");
  act(() => transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 0 } }));

  const providersSub = transport.sent.find(
    (f): f is Extract<ClientFrame, { type: "subscribe_providers" }> => f.type === "subscribe_providers",
  );
  if (!providersSub) throw new Error("Expected subscribe_providers frame");

  act(() => {
    transport.emit({
      type: "providers",
      subId: providersSub.subId,
      providers: handoffEntries().map((p) => p.instanceId === "codex" ? { ...p, showInteractionModeToggle: opts.supported ?? true, planMode: { supported: opts.supported ?? true } } : p),
      ...(opts.providerHandoff ? { providerHandoff: true } : {}),
    });
  });

  cleanup = () => {
    act(() => {
      port.dispose();
      root.unmount();
    });
    host.remove();
    client.close();
  };

  const changeCommands = () =>
    transport.sent.filter(
      (f): f is Extract<ClientFrame, { type: "change_thread" }> => f.type === "change_thread",
    );

  return { transport, client, renderCard, changeCommands, host };
}

const MACHINE = { nodeId: "macmini-node", name: "macmini" };

it("a remote thread's empty composer offers its machine's next prompt until Tab, or until the machine withdraws it (#7088)", async () => {
  const card = startedCard({ id: "suggest-r", title: "On macmini", machine: MACHINE } as Partial<ThreadCard>);
  const { host, transport, client } = mountThreadColumn({ card });
  const cards = transport.sent.find((frame) => frame.type === "subscribe_cards");
  if (!cards || cards.type !== "subscribe_cards") throw new Error("missing card subscription");
  const statusSub = transport.sent.find((f) => f.type === "subscribe_host_status") as (ClientFrame & { subId: string }) | undefined;
  await act(async () => {
    transport.emit({ type: "card_changed", subId: cards.subId, card });
    transport.emit({ type: "cards_caught_up", subId: cards.subId, cursor: { epoch: "e1", cardSeq: card.cardSeq } });
    if (statusSub) transport.emit({ type: "host_status", subId: statusSub.subId, remoteThreadCommands: true } as unknown as HostFrame);
    client.retryThreadView(threadKey(card.id, MACHINE));
    await Promise.resolve();
  });
  const sub = transport.sent.findLast((frame) => frame.type === "subscribe_thread" && frame.machine?.nodeId === MACHINE.nodeId);
  if (!sub || sub.type !== "subscribe_thread") throw new Error("missing remote subscription");
  const emit = (frame: Record<string, unknown>) => act(async () => {
    transport.emit({ subId: sub.subId, threadId: card.id, machine: MACHINE, ...frame } as unknown as HostFrame);
    await Promise.resolve();
  });
  const offer = (text: string | null, sourceRunId = "run-1") =>
    emit({ type: "prompt_suggestion", suggestion: text === null ? null : { text, sourceRunId, generatedAt: "2026-12-28T00:00:00Z" } });
  const ghost = () => host.querySelector('[data-composer-suggestion="true"]');
  const box = () => host.querySelector<HTMLElement>('[data-composer-editor-container] [role="textbox"]')!;
  await emit({ type: "thread_caught_up", cursor: { epoch: "e1", seq: 1 } });
  await offer("Open a pull request");
  expect(ghost()?.textContent).toBe("Open a pull requestTab");
  await offer(null);
  expect(ghost()).toBeNull();
  await offer("Run the full test suite", "run-2");
  const sent = transport.sent.length;
  await act(async () => {
    box().dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true }));
    await Promise.resolve();
  });
  expect(box().textContent).toContain("Run the full test suite");
  expect(ghost()).toBeNull();
  expect(transport.sent.slice(sent).some((f) => f.type === "send_input")).toBe(false);
});

it.each([
  [{ status: "failed", detail: "Setup could not start" }, "Setup could not start"],
  [{ status: "completed", scriptName: "setup", exitCode: 17, outputTail: "compiler failed" }, "compiler failed"],
])("keeps the handoff setup failure after the workspace card changes", async (setupScript, detail) => {
  const workspace = { mode: "root", root: "/tmp/demo", worktreePath: null, branch: "main", baseRef: null, managed: false, preparation: null } as NonNullable<ThreadCard["workspace"]>;
  const card = startedCard({ workspace });
  const { host, transport, renderCard } = mountThreadColumn({ card, details: true });
  // The handoff is a row in the thread's details (#5447), never a form above the composer.
  expect(host.querySelector("[data-chat-composer-area] [data-worktree-handoff]")).toBeNull();
  await act(async () => document.querySelector<HTMLButtonElement>('[aria-label="Toggle thread details panel"]')!.click());
  const row = document.querySelector<HTMLButtonElement>("[data-worktree-handoff-row]");
  if (!row) throw new Error("missing handoff row in the thread details");
  await act(async () => row.click());
  const input = document.querySelector<HTMLInputElement>("[data-worktree-handoff] input");
  if (!input) throw new Error("missing handoff branch input");
  await act(async () => { Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "topic"); input.dispatchEvent(new Event("input", { bubbles: true })); });
  await act(async () => { input.form!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
  const request = transport.sent.find(frame => frame.type === "handoff_worktree");
  if (!request || request.type !== "handoff_worktree") throw new Error("missing handoff request");
  renderCard({ ...card, workspace: { ...workspace, mode: "worktree", worktreePath: "/tmp/demo/topic", branch: "topic", managed: true } });
  // The thread has its worktree: the row (and the form with it) leaves the details before the answer arrives.
  expect(document.querySelector("[data-worktree-handoff]")).toBeNull();
  expect(host.querySelector("[data-worktree-handoff-result]")).toBeNull();
  await act(async () => { transport.emit({ type: "command_result", reqId: request.reqId, ok: true, value: { worktreeHandoff: { worktreePath: "/tmp/demo/topic", branch: "topic", baseRef: "main", startedFromOrigin: false, setupScript, continuation: { status: "not-requested" }, note: null } } } as unknown as HostFrame); await Promise.resolve(); });
  const result = host.querySelector("[data-chat-composer-area] [data-worktree-handoff-result]");
  expect(result?.textContent).toContain("Worktree created");
  expect(result?.textContent).toContain("setup");
  expect(result?.textContent).toContain(detail);
  if (setupScript.status === "completed") expect(result?.textContent).toContain("17");
});

it("a remote thread's resend hold shows Resend and Drop, and Drop is answered on its machine", async () => {
  const card = startedCard({ id: "desk-b", title: "Desk B", machine: MACHINE, status: "idle",
    needsYou: { kind: "resend", summary: "The engine could not start. Retry or drop?" } } as Partial<ThreadCard>);
  const { host, transport, client } = mountThreadColumn({ card });
  const cards = transport.sent.find((frame) => frame.type === "subscribe_cards");
  if (!cards || cards.type !== "subscribe_cards") throw new Error("missing card subscription");
  const statusSub = transport.sent.find((f) => f.type === "subscribe_host_status") as (ClientFrame & { subId: string }) | undefined;
  await act(async () => {
    transport.emit({ type: "card_changed", subId: cards.subId, card });
    transport.emit({ type: "cards_caught_up", subId: cards.subId, cursor: { epoch: "e1", cardSeq: card.cardSeq } });
    if (statusSub) transport.emit({ type: "host_status", subId: statusSub.subId, remoteThreadCommands: true } as unknown as HostFrame);
    client.retryThreadView(threadKey(card.id, MACHINE));
    await Promise.resolve();
  });
  const sub = transport.sent.findLast((frame) => frame.type === "subscribe_thread" && frame.machine?.nodeId === MACHINE.nodeId);
  if (!sub || sub.type !== "subscribe_thread") throw new Error("missing remote subscription");
  const at = "2026-12-05T06:00:00Z";
  await act(async () => {
    transport.emit({ type: "thread_event", subId: sub.subId, threadId: card.id, machine: MACHINE, line: {
      v: 1, seq: 1, at, type: "input.accepted", inputId: "in1", text: "land the train", from: { kind: "user" }, clientRequestId: "c1", mode: "followup", startsRun: true,
    } } as unknown as HostFrame);
    transport.emit({ type: "thread_event", subId: sub.subId, threadId: card.id, machine: MACHINE, line: {
      v: 1, seq: 2, at, type: "request.opened", requestId: "resend:r1", runId: "r1", kind: "resend", summary: "The engine could not start. Retry or drop?",
    } } as unknown as HostFrame);
    transport.emit({ type: "thread_caught_up", subId: sub.subId, threadId: card.id, machine: MACHINE, cursor: { epoch: "e1", seq: 2 } } as unknown as HostFrame);
    await Promise.resolve();
  });
  // What the person sees: the hold and its two answers.
  expect(host.textContent).toContain("The engine could not start. Retry or drop?");
  const buttons = () => [...host.querySelectorAll<HTMLElement>("button, [role='radio'], [role='option']")];
  const drop = buttons().find((b) => b.textContent?.trim().startsWith("Drop"));
  expect(drop, "Drop is offered").toBeDefined();
  expect(buttons().some((b) => b.textContent?.trim().startsWith("Resend")), "Resend is offered").toBe(true);
  await act(async () => { drop!.click(); await Promise.resolve(); });
  const submit = buttons().find((b) => /^(Submit|Send|Answer|Continue)/.test(b.textContent?.trim() ?? ""));
  if (!transport.sent.some((f) => f.type === "resolve_request") && submit) await act(async () => { submit.click(); await Promise.resolve(); });
  const resolve = transport.sent.find((f) => f.type === "resolve_request") as Record<string, unknown> | undefined;
  expect(resolve).toMatchObject({ threadId: "desk-b", requestId: "resend:r1", outcome: "dropped", machine: { nodeId: "macmini-node" } });
});

it("a remote thread's held Codex turn shows Stop that turn, and Stop runs on its machine (S4)", async () => {
  // jsdom has no layout for Range (the confirmation dialog measures its anchor).
  Range.prototype.getBoundingClientRect ??= () => ({ x: 0, y: 0, width: 0, height: 0, top: 0, left: 0, right: 0, bottom: 0, toJSON: () => ({}) }) as DOMRect;
  Range.prototype.getClientRects ??= () => ({ length: 0, item: () => null, [Symbol.iterator]: [][Symbol.iterator] }) as unknown as DOMRectList;
  const card = startedCard({ id: "held-r", title: "Held on macmini", machine: MACHINE, status: "running", activeRunId: "run-1",
    startHold: { runId: "run-1", reason: "unowned_turn", nativeTurnId: "native-42" } } as Partial<ThreadCard>);
  const { host, transport, client } = mountThreadColumn({ card });
  const cards = transport.sent.find((frame) => frame.type === "subscribe_cards");
  if (!cards || cards.type !== "subscribe_cards") throw new Error("missing card subscription");
  const statusSub = transport.sent.find((f) => f.type === "subscribe_host_status") as (ClientFrame & { subId: string }) | undefined;
  await act(async () => {
    transport.emit({ type: "card_changed", subId: cards.subId, card });
    transport.emit({ type: "cards_caught_up", subId: cards.subId, cursor: { epoch: "e1", cardSeq: card.cardSeq } });
    if (statusSub) transport.emit({ type: "host_status", subId: statusSub.subId, remoteThreadCommands: true, remoteMoreThreadCommands: true } as unknown as HostFrame);
    client.retryThreadView(threadKey(card.id, MACHINE));
    await Promise.resolve();
  });
  const sub = transport.sent.findLast((frame) => frame.type === "subscribe_thread" && frame.machine?.nodeId === MACHINE.nodeId);
  if (!sub || sub.type !== "subscribe_thread") throw new Error("missing remote subscription");
  await act(async () => {
    transport.emit({ type: "thread_event", subId: sub.subId, threadId: card.id, machine: MACHINE, line: {
      v: 1, seq: 1, at: "2026-12-05T06:00:00Z", type: "input.accepted", inputId: "in1", text: "go", from: { kind: "user" }, clientRequestId: "c1", mode: "followup", startsRun: true,
    } } as unknown as HostFrame);
    transport.emit({ type: "thread_caught_up", subId: sub.subId, threadId: card.id, machine: MACHINE, cursor: { epoch: "e1", seq: 1 } } as unknown as HostFrame);
    await Promise.resolve();
  });
  // What the person sees: the hold banner with its Stop (it was hidden for a thread on another machine).
  expect(host.textContent).toContain("Waiting for another Codex turn");
  const stop = [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === "Stop that turn");
  expect(stop, "Stop that turn is offered").toBeDefined();
  await act(async () => { stop!.click(); await Promise.resolve(); });
  const confirm = [...document.body.querySelectorAll("button")].find((b) => b.textContent?.trim() === "Stop turn");
  expect(confirm).toBeDefined();
  await act(async () => { confirm!.click(); await Promise.resolve(); });
  const sent = transport.sent.find((f) => f.type === "stop_held_turn") as Record<string, unknown> | undefined;
  expect(sent).toMatchObject({ threadId: "held-r", nativeTurnId: "native-42", machine: { nodeId: "macmini-node" } });
});

// Owner bug 2026-12-11: a thread on mbp-hub left open went blank (composer at the top, every message gone) under
// "mbp-hub is offline or unreachable" while mbp-hub was online, and the notice's Retry sat under the floating details card.
it("an unreachable machine's notice sits in the chat lane above the lines the view kept, and Retry resumes from its cursor", async () => {
  const card = startedCard({ id: "far-r", title: "On macmini", machine: MACHINE } as Partial<ThreadCard>);
  const { host, transport, client } = mountThreadColumn({ card });
  const cards = transport.sent.find((frame) => frame.type === "subscribe_cards");
  if (!cards || cards.type !== "subscribe_cards") throw new Error("missing card subscription");
  await act(async () => {
    transport.emit({ type: "card_changed", subId: cards.subId, card });
    transport.emit({ type: "cards_caught_up", subId: cards.subId, cursor: { epoch: "e1", cardSeq: card.cardSeq } });
    client.retryThreadView(threadKey(card.id, MACHINE));
    await Promise.resolve();
  });
  const subscribes = () => transport.sent.filter((f): f is Extract<ClientFrame, { type: "subscribe_thread" }> => f.type === "subscribe_thread" && f.machine?.nodeId === MACHINE.nodeId);
  const sub = subscribes().at(-1);
  if (!sub) throw new Error("missing remote subscription");
  await act(async () => {
    transport.emit({ type: "thread_event", subId: sub.subId, threadId: card.id, machine: MACHINE, line: {
      v: 1, seq: 1, at: "2026-12-11T06:00:00Z", type: "input.accepted", inputId: "in1", text: "land the train", from: { kind: "user" }, clientRequestId: "c1", mode: "followup", startsRun: true,
    } } as unknown as HostFrame);
    transport.emit({ type: "thread_caught_up", subId: sub.subId, threadId: card.id, machine: MACHINE, cursor: { epoch: "e1", seq: 1 } } as unknown as HostFrame);
    await Promise.resolve();
  });
  expect(host.textContent).toContain("land the train");

  await act(async () => {
    transport.emit({ type: "error", subId: sub.subId, code: "remote_unreachable", message: "macmini is offline or unreachable" } as unknown as HostFrame);
    await Promise.resolve();
  });
  const alert = host.querySelector<HTMLElement>("[role='alert']");
  expect(alert?.textContent).toContain("macmini is offline or unreachable");
  // The lines stay on screen under the notice.
  expect(host.textContent).toContain("land the train");
  // The notice keeps to the composer's chat lane, which the floating details card's inset moves clear of the card.
  const lane = host.querySelector<HTMLElement>("[data-thread-subscription-error]");
  expect(lane?.getAttribute("style")).toContain("--chat-lane-inset-end");
  expect(lane?.contains(alert)).toBe(true);

  const retry = [...alert!.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === "Retry");
  expect(retry).toBeDefined();
  const before = subscribes().length;
  await act(async () => { retry!.click(); await Promise.resolve(); });
  expect(subscribes().length).toBe(before + 1);
  expect(subscribes().at(-1)).toMatchObject({ threadId: card.id, after: { epoch: "e1", seq: 1 } });
  expect(host.textContent).toContain("land the train");
});

