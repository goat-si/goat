// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  EnvironmentId,
  MessageId,
  ProviderInstanceId,
  RunId,
  ThreadId,
  TurnItemId,
  type Handoff,
  type OrchestrationV2ProjectedTurnItem,
} from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import type { HostClient } from "../../host/client.ts";
import type { HostSnapshot } from "@goat2/client";
import { extractComputerUseHistory } from "./ComputerUseHistorySection.tsx";
import { item as fakeItem, line as fakeLine } from "../../host/fakeHost.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import type { CommandBody, CommandResult, LogLine } from "../../host/wire.ts";
import type { TimelineRow } from "./timelineRowContext";
import { TimelineThreadContext } from "../../timeline/threadContext.ts";
import { ComputerUseHistorySection } from "./ComputerUseHistorySection.tsx";
import { ComputerUseRunCard } from "./ComputerUseRunCard.tsx";
import { HandoffCard } from "./HandoffCard.tsx";
import { SecretRequestCard, type SecretRequestTurnItem } from "./SecretRequestCard.tsx";
import { createTurnMemoryViewScheduler, TurnMemoryViewContext, UserMessageTurnMemory } from "./TurnMemoryDetails.tsx";
import { recallActivity } from "./recallActivity.ts";
import { setWebLocaleForTest, type WebLocale } from "../../i18n/index.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ENV_ID = EnvironmentId.make("env-local");
const THREAD_ID = ThreadId.make("t-mcp5");

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function mount(node: React.ReactElement, client: HostClient | null = null): { container: HTMLDivElement; root: Root; unmount: () => void } {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const wrapped = client
    ? createElement(HostProvider, {
        value: { client, now: () => new Date(), desktop: false, build: null },
        children: node,
      })
    : node;
  act(() => {
    root.render(wrapped);
  });
  let unmounted = false;
  const unmount = () => {
    if (unmounted) return;
    unmounted = true;
    act(() => root.unmount());
    container.remove();
  };
  cleanups.push(unmount);
  return { container, root, unmount };
}

function makeMockClient(opts: {
  capability?: boolean | null;
  threadLines?: Record<string, ReadonlyArray<LogLine>>;
  connection?: "open" | "closed";
} = {}) {
  const command = vi.fn<(body: CommandBody, clientRequestId?: string) => Promise<CommandResult>>();
  const mcpAppRequest = vi.fn<
    (input: Omit<Extract<CommandBody, { type: "mcp_app_request" }>, "type">) => Promise<CommandResult>
  >();
  const capability = opts.capability ?? null;
  const threads: Record<string, { lines: ReadonlyArray<LogLine> }> = {};
  for (const [id, lines] of Object.entries(opts.threadLines ?? {})) {
    threads[id] = { lines };
  }
  const snapshot = {
    connection: opts.connection ?? "open",
    fromCache: false,
    outbox: [],
    demo: null,
    state: { threads, cards: {}, bots: {} },
  } as unknown as HostSnapshot;

  const client = {
    command,
    mcpAppRequest,
    subscribe: () => () => {},
    getSnapshot: () => snapshot,
    watchComputerUseAppsCapability: (cb: (enabled: boolean | null) => void) => {
      cb(capability);
      return () => {};
    },
    setDocumentHidden: () => {},
  } as unknown as HostClient;

  return { client, command, mcpAppRequest };
}

function setNativeInputValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  if (setter) setter.call(input, value);
  else input.value = value;
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function makeHandoff(overrides: Partial<Handoff> = {}): Handoff {
  return {
    handoffId: TurnItemId.make("ho-1"),
    kind: "approval",
    title: "Approve production deploy",
    reason: "Confirm the release notes before continuing.",
    requestedBy: {
      threadId: THREAD_ID,
      providerInstanceId: ProviderInstanceId.make("codex"),
      path: "deploy.confirm",
    },
    target: {
      environmentId: ENV_ID,
      path: "deploy.confirm",
    },
    dedupeKey: "deploy:1",
    state: "pending",
    expiresAt: null,
    createdAt: DateTime.makeUnsafe("2026-12-01T10:00:00.000Z"),
    actor: { type: "server" },
    ...overrides,
  };
}

function makeSecretItem(overrides: Partial<SecretRequestTurnItem> = {}): SecretRequestTurnItem {
  return {
    id: TurnItemId.make("sec-1"),
    threadId: THREAD_ID,
    runId: RunId.make("run-1"),
    status: "pending",
    createdAt: DateTime.makeUnsafe("2026-12-01T10:00:00.000Z"),
    updatedAt: DateTime.makeUnsafe("2026-12-01T10:00:00.000Z"),
    type: "secret_request",
    label: "API key",
    reason: "Needed to authenticate with the staging service.",
    secretStatus: "pending",
    ...overrides,
  } as unknown as SecretRequestTurnItem;
}

function makeProjectedToolItem(overrides: Record<string, unknown> = {}): OrchestrationV2ProjectedTurnItem {
  return {
    sourceThreadId: THREAD_ID,
    sourceItemId: TurnItemId.make("tool-1"),
    visibility: "local",
    item: {
      id: TurnItemId.make("tool-1"),
      threadId: THREAD_ID,
      runId: RunId.make("run-1"),
      status: "completed",
      createdAt: DateTime.makeUnsafe("2026-12-01T10:00:00.000Z"),
      updatedAt: DateTime.makeUnsafe("2026-12-01T10:00:02.500Z"),
      startedAt: DateTime.makeUnsafe("2026-12-01T10:00:00.000Z"),
      completedAt: DateTime.makeUnsafe("2026-12-01T10:00:02.500Z"),
      type: "dynamic_tool",
      toolName: "cua-driver.run_steps",
      title: "Run steps",
      input: {
        steps: [
          { id: "s1", summary: "Focus Safari window", status: "done" },
          { id: "s2", summary: "Click Sign in button", status: "done" },
        ],
      },
      output: { app_name: "Safari", window_title: "Dashboard" },
      ...overrides,
    },
  } as unknown as OrchestrationV2ProjectedTurnItem;
}

function makeUserRow(extra: Record<string, unknown> = {}): Extract<TimelineRow, { kind: "message" }> {
  return {
    kind: "message",
    id: "row-u1",
    createdAt: "2026-12-01T10:00:00.000Z",
    durationStart: "2026-12-01T10:00:00.000Z",
    showAssistantMeta: false,
    showAssistantCopyButton: false,
    assistantCopyStreaming: false,
    message: {
      id: MessageId.make("msg-1"),
      role: "user",
      text: "Summarize our release plan",
      createdAt: "2026-12-01T10:00:00.000Z",
      streaming: false,
      runId: RunId.make("run-mem-1"),
    },
    ...extra,
  } as unknown as Extract<TimelineRow, { kind: "message" }>;
}

function mountVisibleMemory(client: HostClient, row: Extract<TimelineRow, { kind: "message" }>) {
  const scheduler = createTurnMemoryViewScheduler(client);
  act(() => scheduler.beginView(THREAD_ID));
  const mounted = mount(
    <TimelineThreadContext.Provider value={THREAD_ID}>
      <TurnMemoryViewContext.Provider value={scheduler}>
        <UserMessageTurnMemory row={row} />
      </TurnMemoryViewContext.Provider>
    </TimelineThreadContext.Provider>, client,
  );
  act(() => scheduler.updateVisible([{ threadId: THREAD_ID, turnId: "run-mem-1" }]));
  cleanups.push(() => act(() => scheduler.endView()));
  return mounted;
}

describe("HandoffCard", () => {
  it("renders title, reason, pending badge, inherited note, apps, and resolves via callback", async () => {
    const onResolve = vi.fn().mockResolvedValue(undefined);
    const { container } = mount(
      <HandoffCard
        environmentId={ENV_ID}
        handoff={makeHandoff({ apps: ["Safari", "Terminal"] })}
        inherited={true}
        onResolve={onResolve}
      />,
    );

    expect(container.textContent).toContain("Approve production deploy");
    expect(container.textContent).toContain("Confirm the release notes before continuing.");
    expect(container.textContent).toContain("Pending");
    expect(container.textContent).toContain("Inherited from parent thread");
    expect(container.textContent).toContain("Safari");

    const buttons = [...container.querySelectorAll("button")];
    expect(buttons.map((b) => b.textContent?.trim())).toEqual([
      "Mark complete",
      "Dismiss",
    ]);
    for (const btn of buttons) {
      expect(btn.type).toBe("button");
    }

    await act(async () => {
      buttons[0]?.click();
    });

    expect(onResolve).toHaveBeenCalledWith("accept");
    expect(container.textContent).toContain("Completed");
    expect(container.textContent).toContain("Handoff marked complete.");
    expect(container.querySelectorAll("button")).toHaveLength(0);
  });

  it("dispatches resolve_request through HostClient with cancel outcome and surfaces errors for retry", async () => {
    const { client, command } = makeMockClient();
    command
      .mockResolvedValueOnce({
        type: "command_result",
        reqId: "r-err",
        ok: false,
        error: { code: "failed" as unknown as import("@goat2/contracts-rs").AgentSurfaceErrorCode, reason: "busy", message: "Host busy, try again.", retryable: true },
      })
      .mockResolvedValueOnce({
        type: "command_result",
        reqId: "r-ok",
        ok: true,
      });

    const { container } = mount(
      <HandoffCard environmentId={ENV_ID} handoff={makeHandoff()} inherited={false} />,
      client,
    );

    const dismissBtn = [...container.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Dismiss",
    );
    await act(async () => {
      dismissBtn?.click();
    });

    expect(command).toHaveBeenCalledWith({
      type: "resolve_request",
      threadId: THREAD_ID,
      requestId: "ho-1",
      outcome: "cancel",
    });
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("Host busy, try again.");

    await act(async () => {
      dismissBtn?.click();
    });
    expect(container.textContent).toContain("Dismissed");
    expect(container.textContent).toContain("Handoff dismissed.");
  });

  it("shows offline banner with disabled controls and renders expired state without actions", () => {
    const { container } = mount(
      <HandoffCard
        environmentId={ENV_ID}
        handoff={makeHandoff()}
        inherited={false}
        offline={true}
        onResolve={vi.fn()}
      />,
    );

    expect(container.querySelector("[data-handoff-offline]")?.textContent).toContain("Host is offline");
    const buttons = [...container.querySelectorAll("button")];
    expect(buttons.length).toBeGreaterThan(0);
    for (const btn of buttons) {
      expect(btn.disabled).toBe(true);
    }

    const expiredView = mount(
      <HandoffCard
        environmentId={ENV_ID}
        handoff={makeHandoff({ state: "expired" })}
        inherited={false}
        onResolve={vi.fn()}
      />,
    );
    expect(expiredView.container.textContent).toContain("Expired");
    expect(expiredView.container.querySelectorAll("button")).toHaveLength(0);
  });
});

describe("SecretRequestCard", () => {
  it("masks secret input, toggles visibility, submits securely, and transitions to saved summary", async () => {
    vi.useFakeTimers();
    const onSubmit = vi.fn().mockResolvedValue(undefined);
    const { container } = mount(
      <SecretRequestCard
        environmentId={ENV_ID}
        item={makeSecretItem()}
        visibility="local"
        onSubmit={onSubmit}
      />,
    );

    expect(container.textContent).toContain("API key");
    expect(container.textContent).toContain("Needed to authenticate with the staging service.");

    const input = container.querySelector("input") as HTMLInputElement;
    expect(input.type).toBe("password");

    const toggleBtn = container.querySelector('button[aria-label="Show secret"]') as HTMLButtonElement;
    expect(toggleBtn.type).toBe("button");
    expect(toggleBtn.disabled).toBe(true);

    act(() => {
      vi.advanceTimersByTime(500);
    });
    expect(toggleBtn.disabled).toBe(false);

    act(() => {
      toggleBtn.click();
    });
    expect(input.type).toBe("text");

    act(() => {
      container.querySelector<HTMLButtonElement>('button[aria-label="Hide secret"]')?.click();
    });
    expect(input.type).toBe("password");
    vi.useRealTimers();

    const submitBtn = container.querySelector('button[type="submit"]') as HTMLButtonElement;
    expect(submitBtn.disabled).toBe(true);

    act(() => {
      setNativeInputValue(input, "  sk-test-token-123  ");
    });
    expect(submitBtn.disabled).toBe(false);

    await act(async () => {
      container.querySelector("form")?.dispatchEvent(
        new Event("submit", { bubbles: true, cancelable: true }),
      );
    });

    // Preserves exact typed secret bytes without trimming (matching GOAT 1 secretRequest.ts:116).
    expect(onSubmit).toHaveBeenCalledWith({ type: "save", secret: "  sk-test-token-123  " });
    expect(container.textContent).toContain("Delivered to this device for this request.");
    expect(container.querySelector("input")).toBeNull();
  });

  it("supports decline, clears sensitive DOM value on unmount, and renders already-resolved summary", async () => {
    const { client, command } = makeMockClient();
    command.mockResolvedValueOnce({ type: "command_result", reqId: "r-dec", ok: true });

    const { container, unmount } = mount(
      <SecretRequestCard environmentId={ENV_ID} item={makeSecretItem()} visibility="local" />,
      client,
    );

    const input = container.querySelector("input") as HTMLInputElement;
    act(() => {
      setNativeInputValue(input, "ephemeral-secret");
    });
    unmount();
    expect(input.value).toBe("");

    const declineView = mount(
      <SecretRequestCard environmentId={ENV_ID} item={makeSecretItem()} visibility="local" />,
      client,
    );
    const declineBtn = [...declineView.container.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Decline",
    );
    await act(async () => {
      declineBtn?.click();
    });
    expect(command).toHaveBeenCalledWith({
      type: "answer_secret_request",
      threadId: THREAD_ID,
      requestId: "sec-1",
      answer: { type: "decline" },
    });
    expect(declineView.container.textContent).toContain("Skipped");
    expect(declineView.container.querySelector("input")).toBeNull();

    const resolvedView = mount(
      <SecretRequestCard
        environmentId={ENV_ID}
        item={makeSecretItem({ secretStatus: "saved" })}
        visibility="local"
      />,
    );
    expect(resolvedView.container.textContent).toContain("Delivered to this device for this request.");
    expect(resolvedView.container.querySelector("input")).toBeNull();
  });
});

describe("ComputerUseRunCard", () => {
  it("renders status, summary, target app, duration, and expandable action steps", () => {
    const { container } = mount(
      <ComputerUseRunCard
        environmentId={ENV_ID}
        run={{
          tool: "run_steps",
          summary: "Run steps",
          target: "Safari",
          app: { name: "Safari" },
        }}
        status="succeeded"
        projectedItem={makeProjectedToolItem()}
      />,
    );

    expect(container.textContent).toContain("Done");
    expect(container.textContent).toContain("Run steps");
    expect(container.textContent).toContain("Dashboard in Safari");
    expect(container.querySelector("[data-computer-use-duration]")?.textContent).toContain("2.5s");
    expect(container.querySelector("[data-computer-use-steps]")).toBeNull();

    const toggle = container.querySelector<HTMLButtonElement>("[data-computer-use-steps-toggle]");
    expect(toggle?.getAttribute("aria-expanded")).toBe("false");

    act(() => {
      toggle?.click();
    });

    expect(toggle?.getAttribute("aria-expanded")).toBe("true");
    const stepsText = container.querySelector("[data-computer-use-steps]")?.textContent ?? "";
    expect(stepsText).toContain("Focus Safari window");
    expect(stepsText).toContain("Click Sign in button");
  });

  it("produces distinct heading IDs when multiple ComputerUseRunCard instances render with history", () => {
    const { client } = makeMockClient({ capability: true });
    const { container } = mount(
      <div>
        <ComputerUseRunCard
          environmentId={ENV_ID}
          run={{ tool: "run_steps", summary: "First action", target: "Safari" } as unknown as React.ComponentProps<typeof ComputerUseRunCard>["run"]}
          status="succeeded"
          projectedItem={makeProjectedToolItem({ id: TurnItemId.make("tool-a") })}
        />
        <ComputerUseRunCard
          environmentId={ENV_ID}
          run={{ tool: "run_steps", summary: "Second action", target: "Terminal" } as unknown as React.ComponentProps<typeof ComputerUseRunCard>["run"]}
          status="succeeded"
          projectedItem={makeProjectedToolItem({ id: TurnItemId.make("tool-b") })}
        />
      </div>,
      client,
    );

    const headings = [...container.querySelectorAll("[data-computer-use-history-section] [id]")];
    expect(headings.length).toBe(2);
    const ids = headings.map((el) => el.id);
    expect(ids[0]).toBeTruthy();
    expect(ids[1]).toBeTruthy();
    expect(new Set(ids).size).toBe(2);
  });

  it("extracts title, targets, steps, and durationMs from output.screenRun metadata", () => {
    const { container } = mount(
      <ComputerUseRunCard
        environmentId={ENV_ID}
        run={{
          tool: "goat_screen_run",
          summary: "Screen tool",
          target: null,
          app: null,
        }}
        status="succeeded"
        projectedItem={makeProjectedToolItem({
          toolName: "mcp__goat__goat_screen_run",
          startedAt: null,
          completedAt: null,
          input: {},
          output: {
            screenRun: {
              title: "Inspect billing dashboard",
              durationMs: 850,
              steps: ["bindApp", "observe", "click"],
              targets: [
                { kind: "app", label: "Safari", bundleId: "com.apple.Safari" },
                { kind: "tab", label: "billing.example.com" },
              ],
            },
          },
        })}
      />,
    );

    expect(container.textContent).toContain("Inspect billing dashboard");
    expect(container.querySelector("[data-computer-use-target]")?.textContent).toBe(
      "Safari, billing.example.com",
    );
    expect(container.querySelector("[data-computer-use-duration]")?.textContent).toContain("850ms");

    const toggle = container.querySelector<HTMLButtonElement>("[data-computer-use-steps-toggle]");
    expect(toggle).not.toBeNull();
    act(() => {
      toggle?.click();
    });
    const stepsText = container.querySelector("[data-computer-use-steps]")?.textContent ?? "";
    expect(stepsText).toContain("bindApp");
    expect(stepsText).toContain("observe");
    expect(stepsText).toContain("click");
  });
});

describe("computer use history deduplication", () => {
  it("keeps the latest cell, suppresses only its matching screen call, and retains other tools", () => {
    const at = "2026-12-01T10:15:30.000Z";
    const make = (seq: number, id: string, body: Record<string, unknown>) => fakeLine(seq, at, { type: "item.completed", runId: "r", engineLocator: null, item: { ...fakeItem(THREAD_ID, "r", id, at, body as never), startedAt: at, completedAt: at } as never });
    const cell = (status: string) => make(1, "cell", { type: "screen_cell", cellStatus: status, action: "observe", durationMs: 1, images: [] });
    const lines = [cell("completed"), make(2, "tool", { type: "dynamic_tool", toolName: "goat_screen_run", input: null, outputOmitted: true }), make(3, "preview", { type: "dynamic_tool", toolName: "goat_preview_read", input: null }), cell("deadline")];
    const rows = extractComputerUseHistory(lines);
    expect(rows.map((row) => row.id)).toEqual(["preview", "cell"]);
    expect(rows[1]?.status).toBe("failed");
  });
});

describe("ComputerUseHistorySection", () => {
  it("hides cleanly when hideWithoutPermission is true and no permission or history exists", () => {
    const noClient = mount(
      <ComputerUseHistorySection
        environmentId={ENV_ID}
        threadId={THREAD_ID}
        hideWithoutPermission
      />,
    );
    expect(noClient.container.innerHTML).toBe("");

    const { client } = makeMockClient({ capability: false });
    const denied = mount(
      <ComputerUseHistorySection
        environmentId={ENV_ID}
        threadId={THREAD_ID}
        hideWithoutPermission
      />,
      client,
    );
    expect(denied.container.innerHTML).toBe("");
  });

  it("extracts screen_cell history from HostClient and expands to show timestamps and actions", () => {
    const screenCellLine = fakeLine(1, "2026-12-01T10:15:30.000Z", {
      type: "item.completed",
      runId: "r-cua",
      engineLocator: null,
      item: fakeItem(THREAD_ID, "r-cua", "cell-1", "2026-12-01T10:15:30.000Z", {
        type: "screen_cell",
        cellStatus: "completed",
        action: "observe",
        engine: "chromium",
        durationMs: 420,
        images: [],
      } as never),
    });

    const { client } = makeMockClient({
      capability: true,
      threadLines: { [THREAD_ID]: [screenCellLine] },
    });

    const { container } = mount(
      <ComputerUseHistorySection
        environmentId={ENV_ID}
        threadId={THREAD_ID}
        hideWithoutPermission
      />,
      client,
    );

    expect(container.textContent).toContain("Computer use history");
    expect(container.textContent).toContain("1 action");
    expect(container.querySelector("[data-computer-use-history-list]")).toBeNull();

    const toggle = container.querySelector<HTMLButtonElement>("[data-computer-use-history-toggle]");
    act(() => {
      toggle?.click();
    });

    const listText = container.querySelector("[data-computer-use-history-list]")?.textContent ?? "";
    expect(listText).toContain("Observe");
    expect(listText).toContain("Done");
    expect(listText).toContain("420ms");
    expect(listText).toContain("chromium");
  });
});

describe("UserMessageTurnMemory", () => {
  it.each([
    ["en", 1, "Recalled 1 memory", "Saved 1 memory"],
    ["en", 3, "Recalled 3 memories", "Saved 3 memories"],
    ["ko", 1, "메모리 1개를 불러옴", "메모리 1개를 저장함"],
    ["ko", 3, "메모리 3개를 불러옴", "메모리 3개를 저장함"],
  ] as const)("shows localized receipt and fallback labels for %s count %i", (locale: WebLocale, count, recalled, saved) => {
    setWebLocaleForTest(locale);
    const entries = Array.from({ length: count }, (_, i) => [
      { id: `r-${i}`, kind: "recalled" },
      { id: `w-${i}`, kind: "write" },
    ]).flat();
    const receipt = mount(<UserMessageTurnMemory row={makeUserRow({ turnMemory: { entries } })} />);
    expect(receipt.container.querySelector('[data-turn-memory="recalled"] [role=button]')?.textContent).toBe(recalled);
    expect(receipt.container.querySelector('[data-turn-memory="write"] [role=button]')?.textContent).toBe(saved);

    const run = "run-mem-1";
    act(() => recallActivity.recallStarted(THREAD_ID, run));
    act(() => recallActivity.recallFinished(THREAD_ID, run, count));
    const fallback = mount(<TimelineThreadContext.Provider value={THREAD_ID}><UserMessageTurnMemory row={makeUserRow()} /></TimelineThreadContext.Provider>);
    expect(fallback.container.querySelector('[data-turn-memory="recalled"]')?.textContent).toBe(recalled);
    fallback.unmount();
    act(() => recallActivity.recallCancelled(THREAD_ID, run));
  });

  it("shows delayed recall activity and then the real receipt details", () => {
    vi.useFakeTimers();
    const run = "run-mem-1";
    const row = makeUserRow({ turnMemory: { entries: [{ id: "memory-1", kind: "recalled", excerpt: "Real memory" }] } });
    act(() => recallActivity.recallStarted(THREAD_ID, run));
    const { container, unmount } = mount(<TimelineThreadContext.Provider value={THREAD_ID}><UserMessageTurnMemory row={row} /></TimelineThreadContext.Provider>);
    act(() => vi.advanceTimersByTime(299));
    expect(container.querySelector("[data-recall-running]")).toBeNull();
    act(() => vi.advanceTimersByTime(1));
    expect(container.textContent).toContain("Searching memory");
    act(() => recallActivity.recallFinished(THREAD_ID, run, 1));
    expect(container.textContent).toContain("Recalled 1 memory");
    act(() => container.querySelector<HTMLElement>('[data-turn-memory="recalled"] [role=button]')?.click());
    expect(container.textContent).toContain("Real memory");
    unmount();
    recallActivity.recallCancelled(THREAD_ID, run);
    vi.useRealTimers();
  });
  it("separates recall, save and forget and omits empty receipts", () => {
    const empty = mount(<UserMessageTurnMemory row={makeUserRow({ turnMemory: { events: [{ kind: "recall", query: "none", items: [] }] } })} />);
    expect(empty.container.querySelector("[data-turn-memory]")).toBeNull();
    const row = makeUserRow({ turnMemory: { entries: [
      { id: "r", kind: "recalled", excerpt: "Recall" },
      { id: "w", kind: "write", excerpt: "Saved" },
      { id: "f", kind: "forgotten", source: "USER.md" },
    ] } });
    const { container } = mount(<UserMessageTurnMemory row={row} />);
    const triggers = [...container.querySelectorAll<HTMLElement>('[data-turn-memory] [role=button]')];
    expect(triggers.map((node) => node.textContent)).toEqual(["Recalled 1 memory", "Saved 1 memory", "Forgot 1 memory"]);
    act(() => triggers[2]?.click());
    expect(container.querySelector('[data-turn-memory="forgotten"] [data-turn-memory-source]')?.textContent).toBe("USER.md");
    expect(container.querySelector('[data-turn-memory="recalled"] [data-turn-memory-panel]')).toBeNull();
  });

  it("returns null when no memory provenance exists", () => {
    const { container } = mount(<UserMessageTurnMemory row={makeUserRow()} />);
    expect(container.innerHTML).toBe("");
  });

  it("renders progressive-disclosure trigger and expands memory entries with scope and source", () => {
    const row = makeUserRow({
      turnMemory: {
        events: [
          {
            id: "ev-1",
            kind: "recall",
            query: "release checklist",
            items: [
              {
                memoryId: "mem-101",
                revisionId: "rev-4",
                scope: { kind: "project", projectKey: { kind: "explicit", sharedProjectId: "goat2" } },
                excerpt: "Always run ratchets before merging.",
              },
              {
                memoryId: "mem-102",
                scope: "user",
                excerpt: "Prefer concise status summaries.",
              },
            ],
          },
        ],
      },
    });

    const { container } = mount(<UserMessageTurnMemory row={row} />);
    const trigger = container.querySelector<HTMLButtonElement>('[data-turn-memory] [role=button]');
    expect(trigger).not.toBeNull();
    expect(trigger?.textContent).toContain("Recalled 2 memories");
    expect(trigger?.getAttribute("aria-expanded")).toBe("false");
    expect(container.querySelector("[data-turn-memory-panel]")).toBeNull();

    act(() => {
      trigger?.click();
    });

    expect(trigger?.getAttribute("aria-expanded")).toBe("true");
    const panel = container.querySelector("[data-turn-memory-panel]");
    expect(panel?.textContent).toContain("Query: release checklist");
    expect(panel?.textContent).toContain("Always run ratchets before merging.");
    expect(panel?.textContent).toContain("project: goat2");
    expect(panel?.textContent).toContain("mem-101 · rev rev-4");
    expect(panel?.textContent).toContain("Prefer concise status summaries.");

    act(() => {
      trigger?.click();
    });
    expect(container.querySelector("[data-turn-memory-panel]")).toBeNull();
  });

  it("reads memory dynamic_tool provenance from HostClient thread lines matching runId", () => {
    const memToolLine = fakeLine(1, "2026-12-01T10:00:01.000Z", {
      type: "item.completed",
      runId: "run-mem-1",
      engineLocator: null,
      item: fakeItem(THREAD_ID, "run-mem-1", "mem-call-1", "2026-12-01T10:00:01.000Z", {
        type: "dynamic_tool",
        toolName: "memory_search",
        input: { query: "deploy policy", scope: "project" },
        output: null,
      } as never),
    });

    const { client } = makeMockClient({ threadLines: { [THREAD_ID]: [memToolLine] } });
    const { container } = mount(
      <TimelineThreadContext.Provider value={THREAD_ID}>
        <UserMessageTurnMemory row={makeUserRow()} />
      </TimelineThreadContext.Provider>,
      client,
    );

    const trigger = container.querySelector<HTMLButtonElement>('[data-turn-memory] [role=button]');
    expect(trigger?.textContent).toContain("Recalled 1 memory");
    act(() => {
      trigger?.click();
    });
    expect(container.textContent).toContain("Query: deploy policy");
  });

  it.each(["null", "populated"] as const)("keeps the right memory entries after a %s receipt", async (receiptKind) => {
    const memToolLine = fakeLine(1, "2026-12-01T10:00:01.000Z", {
      type: "item.completed",
      runId: "run-mem-1",
      engineLocator: null,
      item: fakeItem(THREAD_ID, "run-mem-1", "mem-call-1", "2026-12-01T10:00:01.000Z", {
        type: "dynamic_tool",
        toolName: "memory_search",
        input: { query: "deploy policy" },
        output: null,
      } as never),
    });
    const { client, command } = makeMockClient({ threadLines: { [THREAD_ID]: [memToolLine] } });
    command.mockResolvedValue({
      type: "command_result", reqId: "r-receipt", ok: true,
      value: { memoryTurnReceipt: receiptKind === "null" ? null : {
        threadId: THREAD_ID, turnId: "run-mem-1", updatedAt: "2026-12-01T10:00:02.000Z",
        entries: [{ id: "receipt-entry", kind: "recalled", excerpt: "Receipt memory", recordedAt: "2026-12-01T10:00:02.000Z" }],
      } },
    } as unknown as CommandResult);
    const { container } = mountVisibleMemory(client, makeUserRow());

    await act(async () => {});
    expect(command).toHaveBeenCalledWith(expect.objectContaining({ type: "memory_turn_receipt", threadId: THREAD_ID, turnId: "run-mem-1" }));
    const trigger = container.querySelector<HTMLElement>('[data-turn-memory] [role=button]');
    expect(trigger?.textContent).toContain("Recalled 1 memory");
    act(() => trigger?.click());
    expect(container.textContent).toContain(receiptKind === "null" ? "Query: deploy policy" : "Receipt memory");
    if (receiptKind === "populated") expect(container.textContent).not.toContain("deploy policy");
  });

  it("loads a visible host receipt and retains local entries if unavailable", async () => {
    const { client, command } = makeMockClient();
    command.mockImplementation(async (body) => {
      if (body.type !== "memory_turn_receipt") throw new Error("unexpected command");
      return {
        type: "command_result",
        reqId: "r-receipt",
        ok: true,
        value: {
          memoryTurnReceipt: {
            threadId: THREAD_ID,
            turnId: "run-mem-1",
            entries: [{
              id: "mem-live",
              kind: "provided",
              path: "USER.md",
              excerpt: "Likes tea",
              recordedAt: "2026-12-02T00:00:00Z",
            }],
            recalledIds: [],
            writtenIds: [],
            truncated: false,
            incomplete: false,
            updatedAt: "2026-12-02T00:00:00Z",
          },
        },
      };
    });
    const mounted = mountVisibleMemory(client, makeUserRow({ turnMemory: { entries: [{ id: "local", kind: "provided", excerpt: "Local memory" }] } }));
    await act(async () => {});
    act(() => mounted.container.querySelector<HTMLButtonElement>('[data-turn-memory] [role=button]')?.click());
    await act(async () => {});
    expect(mounted.container.querySelector('[data-turn-memory] [role=button]')?.textContent).toContain("Recalled 2 memories");
    expect(mounted.container.textContent).toContain("Likes tea");
    expect(command).toHaveBeenCalledWith(expect.objectContaining({
      type: "memory_turn_receipt",
      threadId: THREAD_ID,
      turnId: "run-mem-1",
    }));

    const failure = makeMockClient();
    failure.command.mockResolvedValue({
      type: "command_result",
      reqId: "r-error",
      ok: false,
      error: { code: "internal", reason: "internal", message: "Offline", retryable: true },
    });
    const failed = mountVisibleMemory(failure.client, makeUserRow({ turnMemory: { entries: [{ id: "local", kind: "provided", excerpt: "Local memory" }] } }));
    await act(async () => {});
    act(() => failed.container.querySelector<HTMLButtonElement>('[data-turn-memory] [role=button]')?.click());
    await act(async () => {});
    expect(failed.container.textContent).toContain("Local memory");
    expect(failure.command).toHaveBeenCalledWith(expect.objectContaining({ type: "memory_turn_receipt", threadId: THREAD_ID, turnId: "run-mem-1" }));
  });

  it("skips steer rows without fetching a receipt", async () => {
    const { client, command } = makeMockClient();
    const row = makeUserRow();
    (row.message as { inputIntent?: string }).inputIntent = "steer";
    const mounted = mount(
      <TimelineThreadContext.Provider value={THREAD_ID}>
        <UserMessageTurnMemory row={row} />
      </TimelineThreadContext.Provider>,
      client,
    );
    await act(async () => {});
    expect(mounted.container.innerHTML).toBe("");
    expect(command).not.toHaveBeenCalled();
  });

  it("recognizes goat_call and memory_recall invocations from HostClient thread lines", () => {
    const lines: LogLine[] = [
      fakeLine(1, "2026-12-01T10:00:01.000Z", {
        type: "item.completed",
        runId: "run-mem-1",
        engineLocator: null,
        item: fakeItem(THREAD_ID, "run-mem-1", "gc-recall", "2026-12-01T10:00:01.000Z", {
          type: "dynamic_tool",
          toolName: "mcp__goat__goat_call",
          input: { path: "memory.recall", args: { query: "ship checklist", scope: "project" } },
          output: null,
        } as never),
      }),
      fakeLine(2, "2026-12-01T10:00:02.000Z", {
        type: "item.completed",
        runId: "run-mem-1",
        engineLocator: null,
        item: fakeItem(THREAD_ID, "run-mem-1", "gc-read", "2026-12-01T10:00:02.000Z", {
          type: "dynamic_tool",
          toolName: "goat_call",
          input: { path: "memory.read", args: { path: "MEMORY.md" } },
          output: null,
        } as never),
      }),
      fakeLine(3, "2026-12-01T10:00:03.000Z", {
        type: "item.completed",
        runId: "run-mem-1",
        engineLocator: null,
        item: fakeItem(THREAD_ID, "run-mem-1", "gc-write", "2026-12-01T10:00:03.000Z", {
          type: "dynamic_tool",
          toolName: "goat.call",
          input: {
            path: "memory.write",
            args: { path: "USER.md", sentence: "Prefers brief replies." },
          },
          output: null,
        } as never),
      }),
      fakeLine(4, "2026-12-01T10:00:04.000Z", {
        type: "item.completed",
        runId: "run-mem-1",
        engineLocator: null,
        item: fakeItem(THREAD_ID, "run-mem-1", "direct-recall", "2026-12-01T10:00:04.000Z", {
          type: "dynamic_tool",
          toolName: "memory_recall",
          input: { query: "lint rules" },
          output: null,
        } as never),
      }),
    ];

    const { client } = makeMockClient({ threadLines: { [THREAD_ID]: lines } });
    const { container } = mount(
      <TimelineThreadContext.Provider value={THREAD_ID}>
        <UserMessageTurnMemory row={makeUserRow()} />
      </TimelineThreadContext.Provider>,
      client,
    );

    const trigger = container.querySelector<HTMLButtonElement>('[data-turn-memory] [role=button]');
    expect(trigger?.textContent).toContain("Recalled 2 memories");
    act(() => {
      trigger?.click();
    });
    const triggers = container.querySelectorAll<HTMLElement>('[data-turn-memory] [role="button"]');
    expect([...triggers].map((node) => node.textContent)).toEqual(["Recalled 2 memories", "Read 1 memory", "Saved 1 memory"]);
    act(() => { triggers[1]?.click(); triggers[2]?.click(); });
    const panelText = [...container.querySelectorAll("[data-turn-memory-panel]")].map((node) => node.textContent).join(" ");
    expect(panelText).toContain("Query: ship checklist");
    expect(panelText).toContain("MEMORY.md");
    expect(panelText).toContain("USER.md");
    expect(panelText).toContain("Prefers brief replies.");
    expect(panelText).toContain("Query: lint rules");
  });
});
