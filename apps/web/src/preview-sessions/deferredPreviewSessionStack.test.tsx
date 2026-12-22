// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HostContextValue } from "../host/HostProvider.tsx";
import { emptyState, emptyThread } from "../host/store.ts";
import { item, line } from "../host/fakeHost.ts";
import { thread_card__example } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";

const chunkError = () => new Error("Failed to fetch dynamically imported module: /assets/PreviewSessionStack-x.js");
const flush = () => act(async () => { for (let i = 0; i < 6; i++) await Promise.resolve(); });

function fakeClient(withScreenRun: boolean) {
  const now = new Date().toISOString();
  const card = {
    ...thread_card__example,
    id: "preview-thread",
    title: "Preview test",
    activeRunId: "r",
    status: "running",
    archivedAt: null,
    fenced: null,
    machine: null,
  } as never;
  const state = emptyState();
  state.cards["preview-thread"] = card;
  const lines = withScreenRun
    ? [line(1, now, {
        type: "item.completed",
        runId: "r",
        engineLocator: null,
        item: item("preview-thread", "r", "call", now, {
          type: "dynamic_tool",
          toolName: "goat_screen_run",
          outputMeta: {
            screenRun: {
              targets: [{ kind: "app", label: "Notes" }],
              calls: [{ method: "click", verb: "click", outcome: "confirmed", durationMs: 4 }],
            },
          },
        }),
      })]
    : [];
  state.threads["preview-thread"] = { ...emptyThread("preview-thread", null), lines };
  const snapshot = { state, connection: "open", computerUseState: { emergencyStopped: false } };
  return {
    setDocumentHidden: () => {},
    getSnapshot: () => snapshot,
    subscribe: () => () => {},
    watchThread: () => () => {},
    watchForgeCapability: () => () => {},
    subscribeAgentCursor: () => () => {},
    subscribeAgentCursorReset: () => () => {},
    subscribeLiveViewControl: () => () => {},
    getPreviewDisconnectEpoch: () => 0,
  };
}

let container: HTMLDivElement;

beforeEach(() => {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  container = document.createElement("div");
  document.body.appendChild(container);
  vi.resetModules();
  vi.spyOn(console, "error").mockImplementation(() => {});
});

afterEach(() => {
  vi.doUnmock("./PreviewSessionStack.tsx");
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

describe("DeferredPreviewSessionStack", () => {
  it("hides chunk failure on a thread with no active preview sessions", async () => {
    vi.doMock("./PreviewSessionStack.tsx", () => { throw chunkError(); });
    const [{ HostProvider }, { DeferredPreviewSessionStack }] = await Promise.all([
      import("../host/HostProvider.tsx"),
      import("./deferredPreviewSessionStack.ts"),
    ]);
    const root = createRoot(container);
    act(() => {
      root.render(
        <HostProvider value={{ client: fakeClient(false) as never, now: () => new Date(0), desktop: false, build: null } as HostContextValue}>
          <DeferredPreviewSessionStack threadId="preview-thread" onOpenThread={() => undefined} />
        </HostProvider>,
      );
    });
    await flush();
    expect(container.querySelector("[data-preview-session-stack-load-failed]")).toBeNull();
    act(() => root.unmount());
  });

  it("shows a retry notice on chunk failure while the thread has an active preview session, then renders on retry", async () => {
    let fail = true;
    vi.doMock("./PreviewSessionStack.tsx", () => {
      if (fail) throw chunkError();
      return {
        PreviewSessionStack: ({ threadId }: { readonly threadId?: string }) => (
          <aside data-mock-preview-stack={threadId}>loaded</aside>
        ),
      };
    });
    const [{ HostProvider }, { DeferredPreviewSessionStack }] = await Promise.all([
      import("../host/HostProvider.tsx"),
      import("./deferredPreviewSessionStack.ts"),
    ]);
    const root = createRoot(container);
    act(() => {
      root.render(
        <HostProvider value={{ client: fakeClient(true) as never, now: () => new Date(0), desktop: false, build: null } as HostContextValue}>
          <DeferredPreviewSessionStack threadId="preview-thread" onOpenThread={() => undefined} />
        </HostProvider>,
      );
    });
    await vi.waitFor(() => {
      expect(container.querySelector("[data-preview-session-stack-load-failed]")).not.toBeNull();
    });
    const failed = container.querySelector("[data-preview-session-stack-load-failed]");
    const retryBtn = failed?.querySelector<HTMLButtonElement>("button");
    expect(retryBtn).not.toBeNull();

    fail = false;
    act(() => retryBtn!.click());
    await vi.waitFor(() => {
      expect(container.querySelector('[data-mock-preview-stack="preview-thread"]')?.textContent).toBe("loaded");
    });
    expect(container.querySelector("[data-preview-session-stack-load-failed]")).toBeNull();
    act(() => root.unmount());
  });
});
