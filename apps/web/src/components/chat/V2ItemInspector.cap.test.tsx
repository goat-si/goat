// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
const state = vi.hoisted(() => ({ copy: vi.fn() }));
vi.mock("../../state/queries", () => ({ useTurnItemDetail: () => ({ data: null, isPending: false, error: null }) }));
vi.mock("../../state/v2ItemSupport", () => ({ useV2ItemSupport: () => ({}) }));
vi.mock("./CommandOutputPanel", () => ({ useCommandOutputStreaming: () => false, CommandOutputPanel: () => null }));
vi.mock("./timelineRowContext", () => ({ useInitialOutputReady: () => {} }));
vi.mock("~/hooks/useCopyToClipboard", () => ({ useCopyToClipboard: () => ({ copyToClipboard: state.copy, isCopied: false }) }));
import { V2ItemInspector } from "./V2ItemInspector";
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
it("bounds tool output in the card and copies the entire output", async () => {
  const text = "x".repeat(2 * 1024 * 1024) + "END";
  const item = { type: "dynamic_tool", toolName: "example", input: null, output: text, status: "completed", id: "item", threadId: "thread" };
  const projectedItem = { item, sourceThreadId: "thread", sourceItemId: "item" };
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => root.render(createElement(V2ItemInspector, { environmentId: "env" as never, projectedItem: projectedItem as never, onOpenThread: vi.fn() })));
  const output = container.querySelector(".scroll-edge-fade")!;
  expect(output.textContent).toContain("END");
  expect(output.textContent!.length).toBeLessThan(66_000);
  expect(output.textContent).toContain("2097155 bytes total");
  await act(async () => (container.querySelector('[aria-label="Copy output"]') as HTMLElement).click());
  expect(state.copy).toHaveBeenCalledWith(text, undefined);
  await act(async () => root.unmount());
  container.remove();
});
