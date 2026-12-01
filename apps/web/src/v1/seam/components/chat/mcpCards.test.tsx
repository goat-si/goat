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
} from "@goat/contracts";
import * as DateTime from "effect/DateTime";
import type { HostClient, HostSnapshot } from "../../../../host/client.ts";
import { item as fakeItem, line as fakeLine } from "../../../../host/fakeHost.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import type { CommandBody, CommandResult, LogLine } from "../../../../host/wire.ts";
import type { TimelineRow } from "../../../components/chat/timelineRowContext";
import { TimelineThreadContext } from "../../goat2/timeline/threadContext.ts";
import { ComputerUseHistorySection } from "./ComputerUseHistorySection.tsx";
import { ComputerUseRunCard } from "./ComputerUseRunCard.tsx";
import { HandoffCard } from "./HandoffCard.tsx";
import { McpAppFrame, isAllowedMcpAppMessageOrigin, sanitizeMcpAppUrl } from "./McpAppFrame.tsx";
import { SecretRequestCard, type SecretRequestTurnItem } from "./SecretRequestCard.tsx";
import { UserMessageTurnMemory } from "./TurnMemoryDetails.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ENV_ID = EnvironmentId.make("env-local");
const THREAD_ID = ThreadId.make("t-mcp5");

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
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
  };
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
        error: { code: "failed", reason: "busy", message: "Host busy, try again.", retryable: true },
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

    act(() => {
      toggleBtn.click();
    });
    expect(input.type).toBe("text");

    act(() => {
      container.querySelector<HTMLButtonElement>('button[aria-label="Hide secret"]')?.click();
    });
    expect(input.type).toBe("password");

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
    expect(container.textContent).toContain("Saved securely");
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
    expect(declineView.container.textContent).toContain("Declined");
    expect(declineView.container.querySelector("input")).toBeNull();

    const resolvedView = mount(
      <SecretRequestCard
        environmentId={ENV_ID}
        item={makeSecretItem({ secretStatus: "saved" })}
        visibility="local"
      />,
    );
    expect(resolvedView.container.textContent).toContain("Saved securely");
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
          run={{ tool: "run_steps", summary: "First action", target: "Safari" }}
          status="succeeded"
          projectedItem={makeProjectedToolItem({ id: TurnItemId.make("tool-a") })}
        />
        <ComputerUseRunCard
          environmentId={ENV_ID}
          run={{ tool: "run_steps", summary: "Second action", target: "Terminal" }}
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
    const trigger = container.querySelector<HTMLButtonElement>("[data-turn-memory-trigger]");
    expect(trigger).not.toBeNull();
    expect(trigger?.textContent).toContain("Memory · 2 recalled");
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

    const trigger = container.querySelector<HTMLButtonElement>("[data-turn-memory-trigger]");
    expect(trigger?.textContent).toContain("Memory · 1 recalled");
    act(() => {
      trigger?.click();
    });
    expect(container.textContent).toContain("Query: deploy policy");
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

    const trigger = container.querySelector<HTMLButtonElement>("[data-turn-memory-trigger]");
    expect(trigger?.textContent).toContain("Memory · 2 recalled · 1 read · 1 saved");
    act(() => {
      trigger?.click();
    });
    const panelText = container.querySelector("[data-turn-memory-panel]")?.textContent ?? "";
    expect(panelText).toContain("Query: ship checklist");
    expect(panelText).toContain("MEMORY.md");
    expect(panelText).toContain("USER.md");
    expect(panelText).toContain("Prefers brief replies.");
    expect(panelText).toContain("Query: lint rules");
  });
});

describe("McpAppFrame", () => {
  it("sanitizes URLs and rejects javascript: and file: schemes", () => {
    expect(sanitizeMcpAppUrl("https://example.com/widget")).toBe("https://example.com/widget");
    expect(sanitizeMcpAppUrl("/api/assets/app.html")).toBe("/api/assets/app.html");
    expect(sanitizeMcpAppUrl("javascript:alert(1)")).toBeNull();
    expect(sanitizeMcpAppUrl("file:///etc/passwd")).toBeNull();
    expect(sanitizeMcpAppUrl("ui://server/view")).toBeNull();

    const { container } = mount(
      <McpAppFrame title="Unsafe Widget" src="javascript:alert(1)" />,
    );
    expect(container.querySelector("iframe")).toBeNull();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("invalid or blocked");
  });

  it("renders sandboxed iframe with loading skeleton, fullscreen toggle, and Escape exit", () => {
    const onFullscreenChange = vi.fn();
    const { container } = mount(
      <McpAppFrame
        title="Release Dashboard"
        src="https://example.com/release-dashboard"
        onFullscreenChange={onFullscreenChange}
      />,
    );

    expect(container.textContent).toContain("Release Dashboard");
    expect(container.querySelector("[data-mcp-app-skeleton]")?.getAttribute("role")).toBe("status");

    const iframe = container.querySelector("iframe") as HTMLIFrameElement;
    expect(iframe).not.toBeNull();
    expect(iframe.getAttribute("sandbox")).toBe("allow-scripts");
    expect(iframe.getAttribute("title")).toBe("Release Dashboard");
    expect(iframe.getAttribute("src")).toBe("https://example.com/release-dashboard");

    act(() => {
      iframe.dispatchEvent(new Event("load"));
    });
    expect(container.querySelector("[data-mcp-app-skeleton]")).toBeNull();

    const fsBtn = container.querySelector<HTMLButtonElement>("[data-mcp-app-fullscreen-toggle]");
    expect(fsBtn?.getAttribute("aria-pressed")).toBe("false");

    act(() => {
      fsBtn?.click();
    });
    expect(onFullscreenChange).toHaveBeenCalledWith(true);
    expect(fsBtn?.getAttribute("aria-pressed")).toBe("true");
    expect(container.querySelector("[data-mcp-app-frame]")?.getAttribute("data-fullscreen")).toBe("true");

    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(onFullscreenChange).toHaveBeenCalledWith(false);
    expect(fsBtn?.getAttribute("aria-pressed")).toBe("false");
  });

  it("renders unavailable state when no URL, HTML, or app is provided", () => {
    const { container } = mount(<McpAppFrame />);
    expect(container.querySelector("iframe")).toBeNull();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("unavailable");
  });

  it("bridges JSON-RPC 2.0 messages to HostClient, clamps size changes, forwards ui/message, and rejects forged origins/sources", async () => {
    expect(
      isAllowedMcpAppMessageOrigin({
        eventOrigin: "null",
        resolvedSrc: null,
        resolvedHtml: "<html></html>",
        sandbox: "allow-scripts",
      }),
    ).toBe(true);
    expect(
      isAllowedMcpAppMessageOrigin({
        eventOrigin: "https://evil.example",
        resolvedSrc: null,
        resolvedHtml: "<html></html>",
        sandbox: "allow-scripts",
      }),
    ).toBe(false);
    expect(
      isAllowedMcpAppMessageOrigin({
        eventOrigin: "null",
        resolvedSrc: "https://app.example.com/view",
        resolvedHtml: null,
        sandbox: "allow-scripts allow-same-origin",
      }),
    ).toBe(false);
    expect(
      isAllowedMcpAppMessageOrigin({
        eventOrigin: "https://app.example.com",
        resolvedSrc: "https://app.example.com/view",
        resolvedHtml: null,
        sandbox: "allow-scripts allow-same-origin",
      }),
    ).toBe(true);

    const { client, mcpAppRequest } = makeMockClient();
    const onSendMessage = vi.fn().mockResolvedValue(undefined);
    mcpAppRequest
      .mockResolvedValueOnce({
        type: "command_result",
        reqId: "r1",
        ok: true,
        value: { mcpCallTool: { content: [{ type: "text", text: "ok-tool" }] } },
      })
      .mockResolvedValueOnce({
        type: "command_result",
        reqId: "r2",
        ok: true,
        value: { mcpToolInfo: { callable: true, readOnly: true, title: "Query" } },
      })
      .mockResolvedValueOnce({
        type: "command_result",
        reqId: "r3",
        ok: true,
        value: { mcpReadResource: { contents: [{ uri: "ui://a", text: "body" }] } },
      })
      .mockResolvedValueOnce({
        type: "command_result",
        reqId: "r4",
        ok: true,
        value: {},
      })
      .mockResolvedValueOnce({
        type: "command_result",
        reqId: "r5",
        ok: false,
        error: { code: "failed", reason: "tool_blocked", message: "Blocked by policy", retryable: false },
      });

    const { container } = mount(
      <McpAppFrame
        threadId={THREAD_ID}
        conversationThreadId={THREAD_ID}
        itemId={TurnItemId.make("item-app-1")}
        title="Metrics App"
        src="https://app.example.com/metrics"
        onSendMessage={onSendMessage}
      />,
      client,
    );

    const iframe = container.querySelector("iframe") as HTMLIFrameElement;
    const replies: Array<{ message: unknown; targetOrigin: string }> = [];
    const fakeContentWindow = {
      postMessage: (message: unknown, targetOrigin: string) => {
        replies.push({ message, targetOrigin });
      },
    } as unknown as Window;
    Object.defineProperty(iframe, "contentWindow", {
      configurable: true,
      value: fakeContentWindow,
    });

    const sendFromFrame = async (data: unknown, origin = "https://app.example.com", source: unknown = fakeContentWindow) => {
      await act(async () => {
        window.dispatchEvent(
          new MessageEvent("message", {
            data,
            origin,
            source: source as MessageEventSource | null,
          }),
        );
        await Promise.resolve();
        await Promise.resolve();
      });
    };

    // Forged source and forged cross-origin messages must be silently ignored.
    await sendFromFrame({ jsonrpc: "2.0", id: "forged-src", method: "ui/initialize" }, "https://app.example.com", window);
    await sendFromFrame({ jsonrpc: "2.0", id: "forged-org", method: "ui/initialize" }, "https://evil.example", fakeContentWindow);
    expect(replies).toHaveLength(0);

    // 1. ui/initialize
    await sendFromFrame({ jsonrpc: "2.0", id: 1, method: "ui/initialize", params: { protocolVersion: "2026-01-26" } });
    expect(replies.at(-1)?.targetOrigin).toBe("https://app.example.com");
    expect(replies.at(-1)?.message).toMatchObject({
      jsonrpc: "2.0",
      id: 1,
      result: { protocolVersion: "2026-01-26", hostCapabilities: { serverTools: {}, serverResources: {} } },
    });

    // 2. tools/call
    await sendFromFrame({ jsonrpc: "2.0", id: 2, method: "tools/call", params: { name: "run_query", arguments: { q: "cpu" } } });
    expect(mcpAppRequest).toHaveBeenNthCalledWith(1, {
      threadId: THREAD_ID,
      itemId: "item-app-1",
      request: { op: "call_tool", name: "run_query", arguments: { q: "cpu" } },
    });
    expect(replies.at(-1)?.message).toEqual({
      jsonrpc: "2.0",
      id: 2,
      result: { content: [{ type: "text", text: "ok-tool" }] },
    });

    // 3. tools/info
    await sendFromFrame({ jsonrpc: "2.0", id: 3, method: "tools/info", params: { name: "run_query" } });
    expect(mcpAppRequest).toHaveBeenNthCalledWith(2, {
      threadId: THREAD_ID,
      itemId: "item-app-1",
      request: { op: "tool_info", name: "run_query" },
    });
    expect(replies.at(-1)?.message).toEqual({
      jsonrpc: "2.0",
      id: 3,
      result: { callable: true, readOnly: true, title: "Query" },
    });

    // 4. resources/read
    await sendFromFrame({ jsonrpc: "2.0", id: 4, method: "resources/read", params: { uri: "ui://a" } });
    expect(mcpAppRequest).toHaveBeenNthCalledWith(3, {
      threadId: THREAD_ID,
      itemId: "item-app-1",
      request: { op: "read_resource", uri: "ui://a" },
    });
    expect(replies.at(-1)?.message).toEqual({
      jsonrpc: "2.0",
      id: 4,
      result: { contents: [{ uri: "ui://a", text: "body" }] },
    });

    // 5. ui/update-model-context
    await sendFromFrame({
      jsonrpc: "2.0",
      id: 5,
      method: "ui/update-model-context",
      params: { structuredContent: { selectedRow: 3 } },
    });
    expect(mcpAppRequest).toHaveBeenNthCalledWith(4, {
      threadId: THREAD_ID,
      itemId: "item-app-1",
      request: {
        op: "update_model_context",
        conversationThreadId: THREAD_ID,
        structuredContent: { selectedRow: 3 },
      },
    });
    expect(replies.at(-1)?.message).toEqual({ jsonrpc: "2.0", id: 5, result: {} });

    // 6. Host error includes error.reason with code -32000
    await sendFromFrame({ jsonrpc: "2.0", id: 6, method: "tools/call", params: { name: "blocked_tool" } });
    expect(replies.at(-1)?.message).toMatchObject({
      jsonrpc: "2.0",
      id: 6,
      error: { code: -32000, message: expect.stringContaining("tool_blocked") },
    });

    // 7. Invalid params (-32602) & unknown method (-32601)
    await sendFromFrame({ jsonrpc: "2.0", id: 7, method: "resources/read", params: {} });
    expect(replies.at(-1)?.message).toMatchObject({ jsonrpc: "2.0", id: 7, error: { code: -32602 } });
    await sendFromFrame({ jsonrpc: "2.0", id: 8, method: "unknown/method" });
    expect(replies.at(-1)?.message).toMatchObject({ jsonrpc: "2.0", id: 8, error: { code: -32601 } });

    // 8. ui/size-changed clamps height
    await sendFromFrame({ jsonrpc: "2.0", method: "ui/notifications/size-changed", params: { height: 520 } });
    const frameWrapper = iframe.parentElement as HTMLElement;
    expect(frameWrapper.style.height).toBe("520px");

    // 9. ui/message forwards text to onSendMessage
    await sendFromFrame({
      jsonrpc: "2.0",
      id: 9,
      method: "ui/message",
      params: { role: "user", content: [{ type: "text", text: "Apply filter" }] },
    });
    expect(onSendMessage).toHaveBeenCalledWith("Apply filter");
    expect(replies.at(-1)?.message).toEqual({ jsonrpc: "2.0", id: 9, result: {} });
  });
});
