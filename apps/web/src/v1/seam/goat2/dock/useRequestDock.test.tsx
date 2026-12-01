// @vitest-environment jsdom
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { item } from "../../../../host/fakeHost.ts";
import type { TurnItem } from "../../../../host/wire.ts";
import {
  useV1RequestDock,
  type Goat2ResolveRequest,
  type V1RequestDock,
} from "./useRequestDock.tsx";
import type { Goat2OpenRequest } from "./requests.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const T = "2026-12-01T12:00:00.000Z";

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  if (root) {
    act(() => root?.unmount());
    root = null;
  }
  container?.remove();
  container = null;
});

interface HarnessState {
  dock: V1RequestDock | null;
  draft: string;
}

function mountDock(props: {
  openRequests: ReadonlyArray<Goat2OpenRequest>;
  requestItems?: Readonly<Record<string, TurnItem>>;
  initialDraft?: string;
  resolve?: (body: Goat2ResolveRequest) => Promise<string | null>;
  isRunning?: boolean;
  onInterrupt?: () => void;
}) {
  const resolved: Goat2ResolveRequest[] = [];
  const state: HarnessState = { dock: null, draft: props.initialDraft ?? "" };
  const resolveFn =
    props.resolve ??
    (async (body: Goat2ResolveRequest) => {
      resolved.push(body);
      return null;
    });

  function Harness() {
    const [draft, setDraft] = useState(props.initialDraft ?? "");
    state.draft = draft;
    const dock = useV1RequestDock({
      threadId: "t-1",
      openRequests: props.openRequests,
      requestItems: props.requestItems ?? {},
      draft,
      setDraft,
      resolve: resolveFn,
      ...(props.isRunning !== undefined ? { isRunning: props.isRunning } : {}),
      ...(props.onInterrupt ? { onInterrupt: props.onInterrupt } : {}),
    });
    state.dock = dock;
    return (
      <div>
        <div data-testid="drawer">{dock.drawer}</div>
        <div data-testid="primary">{dock.primary}</div>
        <textarea
          data-testid="composer"
          disabled={dock.inputDisabled}
          value={draft}
          onChange={(e) => dock.onInput(e.target.value)}
        />
      </div>
    );
  }

  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => {
    root?.render(<Harness />);
  });
  return { state, resolved, container };
}

describe("useV1RequestDock", () => {
  it("renders a sign-in confirmation drawer, opens safe https links, sends accept with no answers, and preserves composer draft", async () => {
    const { state, resolved, container: host } = mountDock({
      initialDraft: "unsent user message",
      openRequests: [
        {
          requestId: "signin:1",
          runId: null,
          itemId: null,
          kind: "signin",
          summary: "Sign in to Codex",
          context: "Complete sign-in at https://auth.example.com/device and then continue.",
          at: T,
        },
      ],
    });

    expect(state.dock?.active).toBe("question");
    expect(state.dock?.inputDisabled).toBe(true);
    expect(state.draft).toBe("unsent user message");

    // Sign-in drawer never collects raw secrets into resolve_request.
    expect(host.querySelector("[data-signin-secret-input]")).toBeNull();
    const link = host.querySelector<HTMLAnchorElement>("[data-signin-open-url]");
    expect(link?.getAttribute("href")).toBe("https://auth.example.com/device");

    const acceptBtn = host.querySelector<HTMLButtonElement>("[data-signin-accept]");
    expect(acceptBtn).not.toBeNull();
    expect(acceptBtn?.disabled).toBe(false);

    await act(async () => {
      acceptBtn?.click();
    });
    expect(resolved).toEqual([{ requestId: "signin:1", outcome: "accept" }]);
    expect("answers" in (resolved[0] ?? {})).toBe(false);
    expect(state.draft).toBe("unsent user message");
  });

  it("cancels a sign-in request cleanly with outcome cancel", async () => {
    const { resolved, container: host } = mountDock({
      openRequests: [
        {
          requestId: "signin:cancel",
          runId: null,
          itemId: null,
          kind: "signin",
          summary: "Sign in to Codex",
          at: T,
        },
      ],
    });
    const cancelBtn = host.querySelector<HTMLButtonElement>("[data-signin-cancel]");
    expect(cancelBtn).not.toBeNull();

    await act(async () => {
      cancelBtn?.click();
    });
    expect(resolved).toEqual([{ requestId: "signin:cancel", outcome: "cancel" }]);
  });

  it("handles approval actions and decline-on-send redirect", async () => {
    const approvalItem = item("t-1", "r1", "it-a", T, {
      type: "approval_request",
      requestId: "req-a",
      requestKind: "command",
      prompt: "rm -rf build",
      options: [
        { decision: "accept", label: "Approve" },
        { decision: "decline", label: "Decline" },
      ],
    });
    const { state, resolved } = mountDock({
      initialDraft: "Use clean instead",
      openRequests: [
        { requestId: "req-a", runId: "r1", itemId: "it-a", kind: "approval", summary: "Run command?", at: T },
      ],
      requestItems: { "req-a": approvalItem },
    });

    expect(state.dock?.active).toBe("approval");
    let shouldSendMessage = false;
    await act(async () => {
      shouldSendMessage = (await state.dock?.submit("Use clean instead")) ?? false;
    });
    expect(shouldSendMessage).toBe(true);
    expect(resolved).toEqual([{ requestId: "req-a", outcome: "decline" }]);
  });

  it("handles free-text question, choice-only decision, and resend flows", async () => {
    const questionItem = item("t-1", "r1", "it-q", T, {
      type: "user_input_request",
      requestId: "req-q",
      questions: [
        { id: "notes", header: "Notes", question: "Any extra context?", options: [], allowCustomAnswer: true },
      ],
    });
    const qMount = mountDock({
      openRequests: [
        { requestId: "req-q", runId: "r1", itemId: "it-q", kind: "question", summary: "Any extra context?", at: T },
      ],
      requestItems: { "req-q": questionItem },
    });
    act(() => {
      qMount.state.dock?.onInput("Ship after QA");
    });
    await act(async () => {
      await qMount.state.dock?.submit();
    });
    expect(qMount.resolved).toEqual([
      { requestId: "req-q", outcome: "answered", answers: { notes: "Ship after QA" } },
    ]);

    act(() => root?.unmount());
    root = null;
    container?.remove();
    container = null;

    const dMount = mountDock({
      openRequests: [
        {
          requestId: "dec-1",
          runId: null,
          itemId: null,
          kind: "decision",
          summary: "Merge now?",
          requiredProfile: "owner",
          options: [
            { id: "merge", label: "Merge", consequence: "Lands immediately" },
            { id: "hold", label: "Hold", consequence: "Waits" },
          ],
        },
      ],
    });
    expect(dMount.state.dock?.inputDisabled).toBe(true);
    const mergeBtn = Array.from(dMount.container.querySelectorAll("button")).find((btn) =>
      btn.textContent?.includes("Merge"),
    );
    expect(mergeBtn).toBeDefined();
    act(() => {
      mergeBtn?.click();
    });
    await act(async () => {
      await dMount.state.dock?.submit();
    });
    expect(dMount.resolved).toEqual([{ requestId: "dec-1", outcome: "decided", optionId: "merge" }]);

    act(() => root?.unmount());
    root = null;
    container?.remove();
    container = null;

    const rMount = mountDock({
      openRequests: [
        {
          requestId: "resend:1",
          runId: "r1",
          itemId: null,
          kind: "resend",
          summary: "Message not confirmed",
          at: T,
        },
      ],
    });
    const dropBtn = Array.from(rMount.container.querySelectorAll("button")).find((btn) =>
      btn.textContent?.includes("Drop"),
    );
    act(() => {
      dropBtn?.click();
    });
    await act(async () => {
      await rMount.state.dock?.submit();
    });
    expect(rMount.resolved).toEqual([{ requestId: "resend:1", outcome: "dropped" }]);
  });

  it("accepts optional onInterrupt and isRunning props without error", () => {
    const onInterrupt = vi.fn();
    const questionItem = item("t-1", "r1", "it-q", T, {
      type: "user_input_request",
      requestId: "req-q",
      questions: [
        { id: "notes", header: "Notes", question: "Any extra context?", options: [], allowCustomAnswer: true },
      ],
    });
    const { state } = mountDock({
      openRequests: [
        { requestId: "req-q", runId: "r1", itemId: "it-q", kind: "question", summary: "Any extra context?", at: T },
      ],
      requestItems: { "req-q": questionItem },
      isRunning: true,
      onInterrupt,
    });
    expect(state.dock?.primary).not.toBeNull();
  });
});
