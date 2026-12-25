// @vitest-environment jsdom
// P1-04.1 (GOAT 1 #3474): opening a task from the bot chat unmounts the chat (App.tsx mainArea leaves "bots" mode) and
// coming back mounts it again. The words typed into an open question and the message set aside for it must still be
// there. GOAT 1 keeps both in one draft scope that outlives the route remount (v1 GoatBotRouteDrafts.tsx:46-110,
// GoatBotChatView.answer.browser.test.tsx:139-160), never across bots or computers (same file :162-187).
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { item } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { emptyState } from "../host/store.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { HostClient } from "../host/client.ts";
import type { TurnItem } from "../host/wire.ts";
import { useV1RequestDock, type Goat2ResolveRequest } from "./useRequestDock.tsx";
import { resetKeptRequestDocksForTests } from "./keptDocks.ts";
import type { Goat2OpenRequest } from "./requests.ts";
import { DOCK_PANELS } from "./deferredDockPanels.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const T = "2026-12-05T09:00:00.000Z";
const MESSAGE = "Write the release notes";
const TYPED = "Use the staging cache";

const question = (threadId: string): TurnItem =>
  item(threadId, "r1", "it-q", T, {
    type: "user_input_request",
    requestId: "req-q",
    questions: [{ id: "notes", header: "Notes", question: "Which cache should the build use?", options: [], allowCustomAnswer: true }],
  });
const OPEN: ReadonlyArray<Goat2OpenRequest> = [
  { requestId: "req-q", runId: "r1", itemId: "it-q", kind: "question", summary: "Which cache should the build use?", at: T },
];

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  if (root) act(() => root?.unmount());
  root = null;
  container?.remove();
  container = null;
  resetKeptRequestDocksForTests();
});

/** The composer's text lives in the composer draft store (draft key bot:<id>), which outlives the chat. */
function composerStore(initial: string) {
  return { text: initial };
}

/** Mounts one bot chat's composer with its needs-you dock; unmount = opening a task, mount again = coming back. */
function mountChat(threadId: string, store: { text: string }, openRequests: ReadonlyArray<Goat2OpenRequest>) {
  const resolved: Goat2ResolveRequest[] = [];
  function Chat({ open, thread }: { readonly open: ReadonlyArray<Goat2OpenRequest>; readonly thread: string }) {
    const [draft, setDraftState] = useState(store.text);
    const setDraft = (text: string) => { store.text = text; setDraftState(text); };
    const dock = useV1RequestDock({
      threadId: thread,
      openRequests: open,
      requestItems: { "req-q": question(thread) },
      draft,
      setDraft,
      resolve: async (body) => { resolved.push(body); return null; },
    });
    return (
      <div>
        <div data-testid="drawer">{dock.drawer}</div>
        <textarea aria-label="Message" value={draft} onChange={(e) => dock.onInput(e.target.value)} />
        <button type="button" onClick={() => void dock.submit()}>Send</button>
      </div>
    );
  }
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  const render = (open: ReadonlyArray<Goat2OpenRequest>, thread = threadId) => act(() => root?.render(<Chat open={open} thread={thread} />));
  render(openRequests);
  return { resolved, render };
}

function unmountChat() {
  act(() => root?.unmount());
  root = null;
  container?.remove();
  container = null;
}

const composer = () => document.querySelector<HTMLTextAreaElement>('textarea[aria-label="Message"]')!;

function type(text: string) {
  const el = composer();
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set?.call(el, text);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

beforeAll(async () => { await Promise.all(DOCK_PANELS.map((panel) => panel.preload())); });

describe("an open question across a task switch", () => {
  it("keeps the typed answer and the message set aside when the chat comes back from a task (#3474)", async () => {
    const store = composerStore(MESSAGE);
    mountChat("t-bot", store, OPEN);
    // The question owns the message box; the message waits aside.
    expect(composer().value).toBe("");
    type(TYPED);
    unmountChat();

    const back = mountChat("t-bot", store, OPEN);
    expect(document.querySelector('[data-testid="drawer"]')?.textContent).toContain("Which cache should the build use?");
    expect(composer().value).toBe(TYPED);
    const send = [...document.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === "Send");
    await act(async () => { send?.click(); });
    expect(back.resolved).toEqual([{ requestId: "req-q", outcome: "answered", answers: { notes: TYPED } }]);
    // The host closes the question: the message comes back, never the answer.
    back.render([]);
    expect(composer().value).toBe(MESSAGE);
  });

  it("brings no typed answer to another bot whose question reuses the request id (guard)", () => {
    const store = composerStore("");
    mountChat("t-bot", store, OPEN);
    type(TYPED);
    unmountChat();
    mountChat("t-other-bot", composerStore(""), OPEN);
    expect(composer().value).toBe("");
  });

  it("a chat that switches to another thread in place keeps each thread's answers to itself (review P2)", async () => {
    const store = composerStore("");
    const chat = mountChat("t-bot", store, OPEN);
    type(TYPED);
    // Same mounted chat, another thread whose question reuses the request id.
    chat.render(OPEN, "t-bot-2");
    expect(composer().value).toBe("");
    const send = [...document.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === "Send");
    await act(async () => { send?.click(); });
    expect(chat.resolved.some((body) => JSON.stringify(body).includes(TYPED))).toBe(false);
  });

  it("resolves hostRunning from threadKey(threadId, machine) for remote threads when input.isRunning is omitted (R3B-P2-2)", async () => {
    const machine = { nodeId: "n-studio", label: "Studio" } as unknown as NonNullable<Parameters<typeof useV1RequestDock>[0]["machine"]>;
    const remoteCardKey = threadKey("t-remote", machine);
    const command = vi.fn().mockResolvedValue({ type: "command_result", reqId: "r-stop", ok: true, value: {} });
    const fakeClient = {
      setDocumentHidden: () => undefined,
      subscribe: () => () => undefined,
      getSnapshot: () => ({
        state: {
          ...emptyState(),
          cards: {
            [remoteCardKey]: {
              id: "t-remote",
              machine,
              activeRunId: "run-remote-1",
              status: "running",
            },
          },
        },
      }),
      command,
    } as unknown as HostClient;

    function RemoteChat() {
      const [draft, setDraft] = useState("");
      const dock = useV1RequestDock({
        threadId: "t-remote",
        machine,
        openRequests: OPEN,
        requestItems: { "req-q": question("t-remote") },
        draft,
        setDraft,
        resolve: async () => null,
      });
      return <div data-testid="primary">{dock.primary}</div>;
    }

    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => {
      root?.render(
        <HostProvider value={{ client: fakeClient, now: () => new Date(), desktop: false, build: null }}>
          <RemoteChat />
        </HostProvider>,
      );
    });

    const stopBtn = container.querySelector<HTMLButtonElement>('button[aria-label*="Stop"], button[aria-label*="Interrupt"]');
    expect(stopBtn).not.toBeNull();
    await act(async () => {
      stopBtn?.click();
    });
    expect(command).toHaveBeenCalledWith({
      type: "stop_thread",
      threadId: "t-remote",
      machine,
    });
  });
});
