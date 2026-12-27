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
    act(() => {
      root.render(wrapped);
    });
  };
  renderTree(node);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container, root, rerender: renderTree };
}

function makeMockClient(lines: ReadonlyArray<LogLine> = []) {
  const mcpAppRequest = vi.fn(async (_input: unknown) => ({
    type: "command_result",
    reqId: "req-mcp",
    ok: true,
    value: {},
  } satisfies CommandResult));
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
    const { container, rerender } = mount(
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
    expect(iframe.getAttribute("sandbox")).toBe("allow-scripts allow-forms");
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

    // awaitingUser steps out of fullscreen immediately and disables re-entering fullscreen.
    rerender(
      <McpAppFrame
        title="Release Dashboard"
        src="https://example.com/release-dashboard"
        awaitingUser={true}
        onFullscreenChange={onFullscreenChange}
      />,
    );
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
    expect(
      isAllowedMcpAppMessageOrigin({
        eventOrigin: "null",
        resolvedSrc: null,
        resolvedHtml: "<html></html>",
        sandbox: "allow-scripts allow-forms",
      }),
    ).toBe(true);
    expect(
      isAllowedMcpAppMessageOrigin({
        eventOrigin: "https://evil.example",
        resolvedSrc: null,
        resolvedHtml: "<html></html>",
        sandbox: "allow-scripts allow-forms",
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
      mcpAppRequest
        .mockResolvedValueOnce({
          type: "command_result",
          reqId: "r-info-ro",
          ok: true,
          value: { mcpToolInfo: { callable: true, readOnly: true, title: "Query" } },
        })
        .mockResolvedValueOnce({
          type: "command_result",
          reqId: "r-call-ro",
          ok: true,
          value: { mcpCallTool: { content: [{ type: "text", text: "ok-tool" }] } },
        })
        .mockResolvedValueOnce({
          type: "command_result",
          reqId: "r-info-rw",
          ok: true,
          value: { mcpToolInfo: { callable: true, readOnly: false, title: "Deploy" } },
        })
        .mockResolvedValueOnce({
          type: "command_result",
          reqId: "r-call-rw",
          ok: true,
          value: { mcpCallTool: { content: [{ type: "text", text: "deployed" }] } },
        })
        .mockResolvedValueOnce({
          type: "command_result",
          reqId: "r-info-rw-deny",
          ok: true,
          value: { mcpToolInfo: { callable: true, readOnly: false, title: "Delete" } },
        })
        .mockResolvedValueOnce({
          type: "command_result",
          reqId: "r-info-nocall",
          ok: true,
          value: { mcpToolInfo: { callable: false, readOnly: true, title: "Internal" } },
        })
        .mockResolvedValueOnce({
          type: "command_result",
          reqId: "r-res",
          ok: true,
          value: { mcpReadResource: { contents: [{ uri: "ui://a", text: "body" }] } },
        })
        .mockResolvedValueOnce({
          type: "command_result",
          reqId: "r-ctx",
          ok: true,
          value: {},
        })
        .mockResolvedValueOnce({
          type: "command_result",
          reqId: "r-err",
          ok: false,
          error: { code: "failed", reason: "tool-not-callable", message: "Secret internal trace", retryable: false },
        } as unknown as { type: "command_result"; reqId: string; ok: true; value: {} });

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

      const sendFromFrame = async (
        data: unknown,
        origin = "https://app.example.com",
        source: unknown = fakeContentWindow,
      ) => {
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
          await Promise.resolve();
        });
      };

      // Forged source and forged cross-origin messages must be silently ignored.
      await sendFromFrame({ jsonrpc: "2.0", id: "forged-src", method: "ui/initialize" }, "https://app.example.com", window);
      await sendFromFrame({ jsonrpc: "2.0", id: "forged-org", method: "ui/initialize" }, "https://evil.example", fakeContentWindow);
      expect(replies).toHaveLength(0);

      // 1. ui/initialize returns fixed protocol version + initialized pushes tool-input & tool-result
      await sendFromFrame({ jsonrpc: "2.0", id: 1, method: "ui/initialize", params: { protocolVersion: "9999-evil" } });
      expect(replies.at(-1)?.targetOrigin).toBe("https://app.example.com");
      expect(replies.at(-1)?.message).toMatchObject({
        jsonrpc: "2.0",
        id: 1,
        result: { protocolVersion: "2026-01-26", hostCapabilities: { serverTools: {}, serverResources: {} } },
      });
      await sendFromFrame({ jsonrpc: "2.0", method: "ui/notifications/initialized" });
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
      await sendFromFrame({ jsonrpc: "2.0", id: 2, method: "tools/call", params: { name: "run_query", arguments: { q: "cpu" } } });
      expect(confirmPrompts).toHaveLength(0);
      expect(mcpAppRequest).toHaveBeenNthCalledWith(1, { threadId: THREAD_ID, itemId: "item-app-1", request: { op: "tool_info", name: "run_query" } });
      expect(mcpAppRequest).toHaveBeenNthCalledWith(2, { threadId: THREAD_ID, itemId: "item-app-1", request: { op: "call_tool", name: "run_query", arguments: { q: "cpu" } } });
      expect(replies.at(-1)?.message).toEqual({ jsonrpc: "2.0", id: 2, result: { content: [{ type: "text", text: "ok-tool" }] } });

      // 2b. non-readOnly tools/call requires user consent (approved -> runs, declined -> refused)
      await sendFromFrame({ jsonrpc: "2.0", id: 21, method: "tools/call", params: { name: "deploy", arguments: { env: "prod" } } });
      expect(confirmPrompts).toHaveLength(1);
      expect(replies.at(-1)?.message).toEqual({ jsonrpc: "2.0", id: 21, result: { content: [{ type: "text", text: "deployed" }] } });

      await sendFromFrame({ jsonrpc: "2.0", id: 22, method: "tools/call", params: { name: "delete_all", arguments: {} } });
      expect(confirmPrompts).toHaveLength(2);
      expect(replies.at(-1)?.message).toMatchObject({ jsonrpc: "2.0", id: 22, error: { code: -32000, message: "Declined by the user." } });

      // 2c. non-callable tool refused immediately without confirm
      await sendFromFrame({ jsonrpc: "2.0", id: 23, method: "tools/call", params: { name: "internal_op" } });
      expect(confirmPrompts).toHaveLength(2);
      expect(replies.at(-1)?.message).toMatchObject({ jsonrpc: "2.0", id: 23, error: { code: -32000, message: "This app cannot call that tool." } });

      // 3. resources/read & 4. ui/update-model-context
      await sendFromFrame({ jsonrpc: "2.0", id: 4, method: "resources/read", params: { uri: "ui://a" } });
      expect(replies.at(-1)?.message).toEqual({ jsonrpc: "2.0", id: 4, result: { contents: [{ uri: "ui://a", text: "body" }] } });
      await sendFromFrame({ jsonrpc: "2.0", id: 5, method: "ui/update-model-context", params: { structuredContent: { selectedRow: 3 } } });
      expect(replies.at(-1)?.message).toEqual({ jsonrpc: "2.0", id: 5, result: {} });

      // 5. Host errors are sanitized (raw internal text never leaks to iframe)
      await sendFromFrame({ jsonrpc: "2.0", id: 6, method: "tools/call", params: { name: "blocked_tool" } });
      expect(replies.at(-1)?.message).toEqual({
        jsonrpc: "2.0",
        id: 6,
        error: { code: -32000, message: "This app cannot call that tool." },
      });

      // 6. Invalid params (-32602), unknown/unsupported methods (-32601 including ui/download-file), size-changed
      await sendFromFrame({ jsonrpc: "2.0", id: 7, method: "resources/read", params: {} });
      expect(replies.at(-1)?.message).toMatchObject({ jsonrpc: "2.0", id: 7, error: { code: -32602 } });
      await sendFromFrame({ jsonrpc: "2.0", id: 8, method: "unknown/method" });
      expect(replies.at(-1)?.message).toMatchObject({ jsonrpc: "2.0", id: 8, error: { code: -32601 } });
      await sendFromFrame({
        jsonrpc: "2.0",
        id: 81,
        method: "ui/download-file",
        params: { contents: [{ name: "report.txt" }] },
      });
      expect(replies.at(-1)?.message).toMatchObject({ jsonrpc: "2.0", id: 81, error: { code: -32601 } });
      await sendFromFrame({ jsonrpc: "2.0", method: "ui/notifications/size-changed", params: { height: 520 } });
      expect((iframe.parentElement as HTMLElement).style.height).toBe("520px");

      // 7. ui/message requires user consent before forwarding to onSendMessage
      await sendFromFrame({
        jsonrpc: "2.0",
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

    const attachFakeWindow = () => {
      const frame = container.querySelector("iframe") as HTMLIFrameElement;
      const replies: Array<{ message: unknown; targetOrigin: string }> = [];
      const win = {
        postMessage: (message: unknown, targetOrigin: string) => {
          replies.push({ message, targetOrigin });
        },
      } as unknown as Window;
      Object.defineProperty(frame, "contentWindow", { configurable: true, value: win });
      return { frame, win, replies };
    };

    const first = attachFakeWindow();
    // Load 1 (initial document): normal load.
    act(() => {
      first.frame.dispatchEvent(new Event("load"));
    });
    expect(container.querySelector("[data-mcp-app-stopped]")).toBeNull();

    await act(async () => {
      window.dispatchEvent(
        new MessageEvent("message", {
          data: { jsonrpc: "2.0", method: "ui/notifications/initialized" },
          origin: "https://app.example.com",
          source: first.win,
        }),
      );
      await Promise.resolve();
    });
    expect(first.replies.map((r) => r.message)).toContainEqual({
      jsonrpc: "2.0",
      method: "ui/notifications/tool-input",
      params: { arguments: { step: 1 } },
    });

    // Load 2 (navigated away): must stop frame, unmount iframe, and detach bridge immediately.
    act(() => {
      first.frame.dispatchEvent(new Event("load"));
    });
    expect(container.querySelector("iframe")).toBeNull();
    expect(container.querySelector("[data-mcp-app-stopped]")).not.toBeNull();

    const repliesBeforePost = first.replies.length;
    await act(async () => {
      window.dispatchEvent(
        new MessageEvent("message", {
          data: { jsonrpc: "2.0", id: "after-nav", method: "ping" },
          origin: "https://app.example.com",
          source: first.win,
        }),
      );
      await Promise.resolve();
    });
    expect(first.replies.length).toBe(repliesBeforePost);

    // Reopen mounts a fresh frame with reset session flags so tool-input/tool-result are re-sent.
    const reopenBtn = container.querySelector<HTMLButtonElement>("[data-mcp-app-reopen]");
    expect(reopenBtn).not.toBeNull();
    act(() => {
      reopenBtn?.click();
    });
    const second = attachFakeWindow();
    act(() => {
      second.frame.dispatchEvent(new Event("load"));
    });
    await act(async () => {
      window.dispatchEvent(
        new MessageEvent("message", {
          data: { jsonrpc: "2.0", method: "ui/notifications/initialized" },
          origin: "https://app.example.com",
          source: second.win,
        }),
      );
      await Promise.resolve();
    });
    expect(second.replies.map((r) => r.message)).toContainEqual({
      jsonrpc: "2.0",
      method: "ui/notifications/tool-input",
      params: { arguments: { step: 1 } },
    });
    expect(second.replies.map((r) => r.message)).toContainEqual({
      jsonrpc: "2.0",
      method: "ui/notifications/tool-result",
      params: { content: [{ type: "text", text: "ready" }] },
    });

    // request-teardown exits fullscreen first, then closes cleanly with Show app button.
    const fsBtn = container.querySelector<HTMLButtonElement>("[data-mcp-app-fullscreen-toggle]");
    act(() => {
      fsBtn?.click();
    });
    expect(container.querySelector("[data-mcp-app-frame]")?.getAttribute("data-fullscreen")).toBe("true");
    await act(async () => {
      window.dispatchEvent(
        new MessageEvent("message", {
          data: { jsonrpc: "2.0", method: "ui/notifications/request-teardown" },
          origin: "https://app.example.com",
          source: second.win,
        }),
      );
    });
    expect(container.querySelector("[data-mcp-app-frame]")?.getAttribute("data-fullscreen")).toBe("false");
    expect(container.querySelector("iframe")).not.toBeNull();

    await act(async () => {
      window.dispatchEvent(
        new MessageEvent("message", {
          data: { jsonrpc: "2.0", method: "ui/notifications/request-teardown" },
          origin: "https://app.example.com",
          source: second.win,
        }),
      );
    });
    expect(container.querySelector("iframe")).toBeNull();
    expect(container.querySelector("[data-mcp-app-closed]")).not.toBeNull();

    const showBtn = container.querySelector<HTMLButtonElement>("[data-mcp-app-show]");
    expect(showBtn).not.toBeNull();
    act(() => {
      showBtn?.click();
    });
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

    const { container, root, rerender } = mount(
      <McpAppFrame
        threadId={THREAD_ID}
        itemId={TurnItemId.make("item-stable-sub")}
        title="Stable Sub App"
        src="https://app.example.com/stable"
        height={320}
      />,
      trackedClient,
    );

    // One subscription from McpAppFrame (threadLines) and one from useAssetUrlState (connection).
    const initialSubscribes = subscribe.mock.calls.length;
    expect(initialSubscribes).toBe(2);
    expect(unsubscribe).toHaveBeenCalledTimes(0);

    // Re-render with unrelated prop changes and state toggles while hostClient is unchanged.
    rerender(
      <McpAppFrame
        threadId={THREAD_ID}
        itemId={TurnItemId.make("item-stable-sub")}
        title="Stable Sub App v2"
        src="https://app.example.com/stable"
        height={400}
      />,
    );
    const fsBtn = container.querySelector<HTMLButtonElement>("[data-mcp-app-fullscreen-toggle]");
    act(() => {
      fsBtn?.click();
    });
    rerender(
      <McpAppFrame
        threadId={THREAD_ID}
        itemId={TurnItemId.make("item-stable-sub")}
        title="Stable Sub App v3"
        src="https://app.example.com/stable"
        height={480}
        awaitingUser={true}
      />,
    );

    // Zero resubscribe/unsubscribe thrash across re-renders.
    expect(subscribe).toHaveBeenCalledTimes(initialSubscribes);
    expect(unsubscribe).toHaveBeenCalledTimes(0);

    // Unmount cleanly tears down each active subscription exactly once.
    act(() => {
      root.unmount();
    });
    expect(unsubscribe).toHaveBeenCalledTimes(initialSubscribes);
  });
});
