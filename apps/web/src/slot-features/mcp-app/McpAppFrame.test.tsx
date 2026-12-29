// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ThreadId, TurnItemId } from "@goat2/contracts";
import type { HostClient } from "../../host/client.ts";
import type { HostSnapshot } from "@goat2/client";
import { HostProvider } from "../../host/HostProvider.tsx";
import type { CommandBody, CommandResult, LogLine } from "../../host/wire.ts";
import {
  completeConfirmDialogClose,
  readConfirmDialogState,
  resetConfirmDialogForTests,
  respondToConfirmDialog,
  subscribeConfirmDialogHost,
} from "../../confirmDialog.ts";
import { McpAppFrame, isAllowedMcpAppMessageOrigin, sanitizeMcpAppUrl } from "./McpAppFrame.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const THREAD_ID = ThreadId.make("t-mcp-app");
const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  resetConfirmDialogForTests();
  vi.restoreAllMocks();
});

function mount(
  node: React.ReactElement,
  client: HostClient | null = null,
): { container: HTMLDivElement; root: Root; rerender: (next: React.ReactElement) => void } {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const renderTree = (element: React.ReactElement) => {
    const wrapped = client
      ? createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: element,
        })
      : element;
    act(() => root.render(wrapped));
  };
  renderTree(node);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container, root, rerender: renderTree };
}

function success(reqId: string, value: NonNullable<CommandResult["value"]>): CommandResult {
  return { type: "command_result", reqId, ok: true, value };
}

// Exercise a tool error with a code outside the host's current command error union.
const toolFailure = () => ({
  type: "command_result",
  reqId: "r-err",
  ok: false,
  error: { code: "failed", reason: "tool-not-callable", message: "Secret internal trace", retryable: false },
} as const);

function makeMockClient(lines: ReadonlyArray<LogLine> = []) {
  const mcpAppRequest = vi.fn(async (_input: unknown): Promise<CommandResult | ReturnType<typeof toolFailure>> =>
    success("req-mcp", {}),
  );
  const command = vi.fn(async (_body: CommandBody) => ({
    type: "command_result",
    reqId: "req-1",
    ok: true,
  } satisfies CommandResult));
  const snapshot = {
    connection: "open",
    state: {
      cards: {},
      threads: {
        [THREAD_ID]: { lines },
      },
      hostStatus: null,
    },
  } as unknown as HostSnapshot;
  const client = {
    command,
    mcpAppRequest,
    getSnapshot: () => snapshot,
    subscribe: () => () => {},
    setDocumentHidden: () => {},
  } as unknown as HostClient;
  return { client, mcpAppRequest, command };
}

function loadFrame(iframe: HTMLIFrameElement) {
  act(() => {
    iframe.dispatchEvent(new Event("load"));
  });
}

function attachFrame(container: HTMLElement, ticks: 1 | 3) {
  const iframe = container.querySelector("iframe")!;
  const replies: Array<{ message: unknown; targetOrigin: string }> = [];
  Object.defineProperty(iframe, "contentWindow", {
    configurable: true,
    value: {
      postMessage(message: unknown, targetOrigin: string) {
        replies.push({ message, targetOrigin });
      },
    },
  });
  // Keep the old source available even when navigation removes the iframe.
  const win = iframe.contentWindow!;
  const dispatch = (
    request: { method: string; id?: number | string; params?: unknown },
    origin = "https://app.example.com",
    source: MessageEventSource = win,
  ) => {
    const data = { jsonrpc: "2.0", ...request };
    window.dispatchEvent(new MessageEvent("message", { data, origin, source }));
  };
  const send = (...args: Parameters<typeof dispatch>) => act(async () => {
    dispatch(...args);
    for (let i = 0; i < ticks; i++) await Promise.resolve();
  });
  const teardown = () => act(async () => dispatch({ method: "ui/notifications/request-teardown" }));
  return { iframe, replies, send, teardown };
}

describe("McpAppFrame", () => {
  it("sanitizes URLs and rejects javascript: and file: schemes", () => {
    expect(sanitizeMcpAppUrl("https://example.com/widget")).toBe("https://example.com/widget");
    expect(sanitizeMcpAppUrl("/api/assets/app.html")).toBe("/api/assets/app.html");
    expect(sanitizeMcpAppUrl("javascript:alert(1)")).toBeNull();
    expect(sanitizeMcpAppUrl("file:///etc/passwd")).toBeNull();
    expect(sanitizeMcpAppUrl("ui://server/view")).toBeNull();

    const { container } = mount(<McpAppFrame title="Unsafe Widget" src="javascript:alert(1)" />);
    expect(container.querySelector("iframe")).toBeNull();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("invalid or blocked");
  });

  it("renders sandboxed iframe with allow-scripts allow-forms, fullscreen toggle, Escape exit, and awaitingUser guard", () => {
    const onFullscreenChange = vi.fn();
    const dashboard = {
      title: "Release Dashboard",
      src: "https://example.com/release-dashboard",
      onFullscreenChange,
    };
    const { container, rerender } = mount(<McpAppFrame {...dashboard} />);

    expect(container.textContent).toContain("Release Dashboard");
    expect(container.querySelector("[data-mcp-app-skeleton]")?.getAttribute("role")).toBe("status");

    const iframe = container.querySelector("iframe")!;
    expect(iframe).not.toBeNull();
    expect(iframe.getAttribute("sandbox")).toBe("allow-scripts allow-forms");
    expect(iframe.getAttribute("title")).toBe("Release Dashboard");
    expect(iframe.getAttribute("src")).toBe("https://example.com/release-dashboard");

    loadFrame(iframe);
    expect(container.querySelector("[data-mcp-app-skeleton]")).toBeNull();

    const fsBtn = container.querySelector<HTMLButtonElement>("[data-mcp-app-fullscreen-toggle]");
    expect(fsBtn?.getAttribute("aria-pressed")).toBe("false");

    act(() => fsBtn?.click());
    expect(onFullscreenChange).toHaveBeenCalledWith(true);
    expect(fsBtn?.getAttribute("aria-pressed")).toBe("true");
    expect(container.querySelector("[data-mcp-app-frame]")?.getAttribute("data-fullscreen")).toBe("true");

    // awaitingUser steps out of fullscreen immediately and disables re-entering fullscreen.
    rerender(<McpAppFrame {...dashboard} awaitingUser />);
    expect(onFullscreenChange).toHaveBeenLastCalledWith(false);
    expect(fsBtn?.disabled).toBe(true);
    expect(container.querySelector("[data-mcp-app-frame]")?.getAttribute("data-fullscreen")).toBe("false");
  });

  it("renders unavailable state when no URL, HTML, or app is provided", () => {
    const { container } = mount(<McpAppFrame />);
    expect(container.querySelector("iframe")).toBeNull();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("unavailable");
  });

  it("bridges JSON-RPC 2.0 with tool_info/consent checks, tool-input/result delivery, sanitized errors, and origin/source validation", async () => {
    const inline = { resolvedSrc: null, resolvedHtml: "<html></html>", sandbox: "allow-scripts allow-forms" };
    const remote = {
      resolvedSrc: "https://app.example.com/view",
      resolvedHtml: null,
      sandbox: "allow-scripts allow-same-origin",
    };
    expect(isAllowedMcpAppMessageOrigin({ ...inline, eventOrigin: "null" })).toBe(true);
    expect(isAllowedMcpAppMessageOrigin({ ...inline, eventOrigin: "https://evil.example" })).toBe(false);
    expect(isAllowedMcpAppMessageOrigin({ ...remote, eventOrigin: "null" })).toBe(false);
    expect(isAllowedMcpAppMessageOrigin({ ...remote, eventOrigin: "https://app.example.com" })).toBe(true);

    const { client, mcpAppRequest } = makeMockClient();
    const onSendMessage = vi.fn().mockResolvedValue(undefined);
    const confirmDecisions: boolean[] = [true, false, true];
    const confirmPrompts: string[] = [];
    const unsubscribeConfirm = subscribeConfirmDialogHost(() => {
      const current = readConfirmDialogState();
      if (current.status === "confirming") {
        confirmPrompts.push(current.message);
        respondToConfirmDialog(confirmDecisions.shift() ?? false);
        completeConfirmDialogClose();
      }
    });
    try {
      const toolInfo = (id: string, title: string, readOnly: boolean, callable = true) =>
        success(id, { mcpToolInfo: { callable, readOnly, title } });
      const toolResult = (id: string, text: string) =>
        success(id, { mcpCallTool: { content: [{ type: "text", text }] } });
      mcpAppRequest
        .mockResolvedValueOnce(toolInfo("r-info-ro", "Query", true))
        .mockResolvedValueOnce(toolResult("r-call-ro", "ok-tool"))
        .mockResolvedValueOnce(toolInfo("r-info-rw", "Deploy", false))
        .mockResolvedValueOnce(toolResult("r-call-rw", "deployed"))
        .mockResolvedValueOnce(toolInfo("r-info-rw-deny", "Delete", false))
        .mockResolvedValueOnce(toolInfo("r-info-nocall", "Internal", true, false))
        .mockResolvedValueOnce(success("r-res", { mcpReadResource: { contents: [{ uri: "ui://a", text: "body" }] } }))
        .mockResolvedValueOnce(success("r-ctx", {}))
        .mockResolvedValueOnce(toolFailure());

      const { container } = mount(
        <McpAppFrame
          threadId={THREAD_ID}
          conversationThreadId={THREAD_ID}
          itemId={TurnItemId.make("item-app-1")}
          title="Metrics App"
          src="https://app.example.com/metrics"
          toolArguments={{ metric: "cpu" }}
          toolResult={{ content: [{ type: "text", text: "98%" }] }}
          onSendMessage={onSendMessage}
        />,
        client,
      );

      const { iframe, replies, send: sendFromFrame } = attachFrame(container, 3);
      // Forged source and forged cross-origin messages must be silently ignored.
      await sendFromFrame({ id: "forged-src", method: "ui/initialize" }, "https://app.example.com", window);
      await sendFromFrame({ id: "forged-org", method: "ui/initialize" }, "https://evil.example");
      expect(replies).toHaveLength(0);

      // 1. ui/initialize returns fixed protocol version + initialized pushes tool-input & tool-result
      await sendFromFrame({ id: 1, method: "ui/initialize", params: { protocolVersion: "9999-evil" } });
      expect(replies.at(-1)?.targetOrigin).toBe("https://app.example.com");
      expect(replies.at(-1)?.message).toMatchObject({
        jsonrpc: "2.0",
        id: 1,
        result: { protocolVersion: "2026-01-26", hostCapabilities: { serverTools: {}, serverResources: {} } },
      });
      await sendFromFrame({ method: "ui/notifications/initialized" });
      expect(replies.map((r) => r.message)).toContainEqual({
        jsonrpc: "2.0",
        method: "ui/notifications/tool-input",
        params: { arguments: { metric: "cpu" } },
      });
      expect(replies.map((r) => r.message)).toContainEqual({
        jsonrpc: "2.0",
        method: "ui/notifications/tool-result",
        params: { content: [{ type: "text", text: "98%" }] },
      });

      // 2a. readOnly tools/call checks tool_info first and runs without confirm
      await sendFromFrame({ id: 2, method: "tools/call", params: { name: "run_query", arguments: { q: "cpu" } } });
      expect(confirmPrompts).toHaveLength(0);
      expect(mcpAppRequest).toHaveBeenNthCalledWith(1, { threadId: THREAD_ID, itemId: "item-app-1", request: { op: "tool_info", name: "run_query" } });
      expect(mcpAppRequest).toHaveBeenNthCalledWith(2, { threadId: THREAD_ID, itemId: "item-app-1", request: { op: "call_tool", name: "run_query", arguments: { q: "cpu" } } });
      expect(replies.at(-1)?.message).toEqual({ jsonrpc: "2.0", id: 2, result: { content: [{ type: "text", text: "ok-tool" }] } });

      // 2b. non-readOnly tools/call requires user consent (approved -> runs, declined -> refused)
      await sendFromFrame({ id: 21, method: "tools/call", params: { name: "deploy", arguments: { env: "prod" } } });
      expect(confirmPrompts).toHaveLength(1);
      expect(replies.at(-1)?.message).toEqual({ jsonrpc: "2.0", id: 21, result: { content: [{ type: "text", text: "deployed" }] } });

      await sendFromFrame({ id: 22, method: "tools/call", params: { name: "delete_all", arguments: {} } });
      expect(confirmPrompts).toHaveLength(2);
      expect(replies.at(-1)?.message).toMatchObject({ jsonrpc: "2.0", id: 22, error: { code: -32000, message: "Declined by the user." } });

      // 2c. non-callable tool refused immediately without confirm
      await sendFromFrame({ id: 23, method: "tools/call", params: { name: "internal_op" } });
      expect(confirmPrompts).toHaveLength(2);
      expect(replies.at(-1)?.message).toMatchObject({ jsonrpc: "2.0", id: 23, error: { code: -32000, message: "This app cannot call that tool." } });

      // 3. resources/read & 4. ui/update-model-context
      await sendFromFrame({ id: 4, method: "resources/read", params: { uri: "ui://a" } });
      expect(replies.at(-1)?.message).toEqual({ jsonrpc: "2.0", id: 4, result: { contents: [{ uri: "ui://a", text: "body" }] } });
      await sendFromFrame({ id: 5, method: "ui/update-model-context", params: { structuredContent: { selectedRow: 3 } } });
      expect(replies.at(-1)?.message).toEqual({ jsonrpc: "2.0", id: 5, result: {} });

      // 5. Host errors are sanitized (raw internal text never leaks to iframe)
      await sendFromFrame({ id: 6, method: "tools/call", params: { name: "blocked_tool" } });
      expect(replies.at(-1)?.message).toEqual({
        jsonrpc: "2.0",
        id: 6,
        error: { code: -32000, message: "This app cannot call that tool." },
      });

      // 6. Invalid params (-32602), unknown/unsupported methods (-32601 including ui/download-file), size-changed
      await sendFromFrame({ id: 7, method: "resources/read", params: {} });
      expect(replies.at(-1)?.message).toMatchObject({ jsonrpc: "2.0", id: 7, error: { code: -32602 } });
      await sendFromFrame({ id: 8, method: "unknown/method" });
      expect(replies.at(-1)?.message).toMatchObject({ jsonrpc: "2.0", id: 8, error: { code: -32601 } });
      await sendFromFrame({ id: 81, method: "ui/download-file", params: { contents: [{ name: "report.txt" }] } });
      expect(replies.at(-1)?.message).toMatchObject({ jsonrpc: "2.0", id: 81, error: { code: -32601 } });
      await sendFromFrame({ method: "ui/notifications/size-changed", params: { height: 520 } });
      expect((iframe.parentElement as HTMLElement).style.height).toBe("520px");

      // 7. ui/message requires user consent before forwarding to onSendMessage
      await sendFromFrame({
        id: 9,
        method: "ui/message",
        params: { role: "user", content: [{ type: "text", text: "Apply filter" }] },
      });
      expect(confirmPrompts).toHaveLength(3);
      expect(onSendMessage).toHaveBeenCalledWith("Apply filter");
      expect(replies.at(-1)?.message).toEqual({ jsonrpc: "2.0", id: 9, result: {} });
    } finally {
      unsubscribeConfirm();
    }
  });

  it("stops and detaches bridge on second load (navigation guard), resets session on reopen, and handles request-teardown cleanly", async () => {
    const { client } = makeMockClient();
    const { container } = mount(
      <McpAppFrame
        threadId={THREAD_ID}
        conversationThreadId={THREAD_ID}
        itemId={TurnItemId.make("item-nav-1")}
        title="Nav Guard App"
        src="https://app.example.com/nav"
        toolArguments={{ step: 1 }}
        toolResult={{ content: [{ type: "text", text: "ready" }] }}
      />,
      client,
    );

    const inputNotification = {
      jsonrpc: "2.0",
      method: "ui/notifications/tool-input",
      params: { arguments: { step: 1 } },
    };
    const first = attachFrame(container, 1);
    // Load 1 (initial document): normal load.
    loadFrame(first.iframe);
    expect(container.querySelector("[data-mcp-app-stopped]")).toBeNull();

    await first.send({ method: "ui/notifications/initialized" });
    expect(first.replies.map((r) => r.message)).toContainEqual(inputNotification);

    // Load 2 (navigated away): must stop frame, unmount iframe, and detach bridge immediately.
    loadFrame(first.iframe);
    expect(container.querySelector("iframe")).toBeNull();
    expect(container.querySelector("[data-mcp-app-stopped]")).not.toBeNull();

    const repliesBeforePost = first.replies.length;
    await first.send({ id: "after-nav", method: "ping" });
    expect(first.replies.length).toBe(repliesBeforePost);

    // Reopen mounts a fresh frame with reset session flags so tool-input/tool-result are re-sent.
    const reopenBtn = container.querySelector<HTMLButtonElement>("[data-mcp-app-reopen]");
    expect(reopenBtn).not.toBeNull();
    act(() => reopenBtn?.click());
    const second = attachFrame(container, 1);
    loadFrame(second.iframe);
    await second.send({ method: "ui/notifications/initialized" });
    expect(second.replies.map((r) => r.message)).toContainEqual(inputNotification);
    expect(second.replies.map((r) => r.message)).toContainEqual({
      jsonrpc: "2.0",
      method: "ui/notifications/tool-result",
      params: { content: [{ type: "text", text: "ready" }] },
    });

    // request-teardown exits fullscreen first, then closes cleanly with Show app button.
    const fsBtn = container.querySelector<HTMLButtonElement>("[data-mcp-app-fullscreen-toggle]");
    act(() => fsBtn?.click());
    expect(container.querySelector("[data-mcp-app-frame]")?.getAttribute("data-fullscreen")).toBe("true");
    await second.teardown();
    expect(container.querySelector("[data-mcp-app-frame]")?.getAttribute("data-fullscreen")).toBe("false");
    expect(container.querySelector("iframe")).not.toBeNull();

    await second.teardown();
    expect(container.querySelector("iframe")).toBeNull();
    expect(container.querySelector("[data-mcp-app-closed]")).not.toBeNull();

    const showBtn = container.querySelector<HTMLButtonElement>("[data-mcp-app-show]");
    expect(showBtn).not.toBeNull();
    act(() => showBtn?.click());
    expect(container.querySelector("iframe")).not.toBeNull();
  });

  it("keeps useSyncExternalStore subscription stable across re-renders without unsubscribe/resubscribe thrash", () => {
    const unsubscribe = vi.fn();
    const subscribe = vi.fn(() => unsubscribe);
    const { client } = makeMockClient();
    const trackedClient = {
      ...client,
      subscribe,
    } as unknown as HostClient;

    const app = {
      threadId: THREAD_ID,
      itemId: TurnItemId.make("item-stable-sub"),
      src: "https://app.example.com/stable",
    };
    const { container, root, rerender } = mount(
      <McpAppFrame {...app} title="Stable Sub App" height={320} />,
      trackedClient,
    );

    // One subscription from McpAppFrame (threadLines) and one from useAssetUrlState (connection).
    const initialSubscribes = subscribe.mock.calls.length;
    expect(initialSubscribes).toBe(2);
    expect(unsubscribe).toHaveBeenCalledTimes(0);

    // Re-render with unrelated prop changes and state toggles while hostClient is unchanged.
    rerender(<McpAppFrame {...app} title="Stable Sub App v2" height={400} />);
    const fsBtn = container.querySelector<HTMLButtonElement>("[data-mcp-app-fullscreen-toggle]");
    act(() => fsBtn?.click());
    rerender(<McpAppFrame {...app} title="Stable Sub App v3" height={480} awaitingUser />);

    // Zero resubscribe/unsubscribe thrash across re-renders.
    expect(subscribe).toHaveBeenCalledTimes(initialSubscribes);
    expect(unsubscribe).toHaveBeenCalledTimes(0);

    // Unmount cleanly tears down each active subscription exactly once.
    act(() => root.unmount());
    expect(unsubscribe).toHaveBeenCalledTimes(initialSubscribes);
  });
});
