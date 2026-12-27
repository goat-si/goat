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

async function mountInspector(fields: Record<string, unknown>) {
  const item = { status: "completed", id: "item", threadId: "thread", ...fields };
  const projectedItem = { item, sourceThreadId: "thread", sourceItemId: "item" };
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => root.render(createElement(V2ItemInspector, { environmentId: "env" as never, projectedItem: projectedItem as never, onOpenThread: vi.fn() })));
  return { container, close: async () => { await act(async () => root.unmount()); container.remove(); } };
}

it("bounds tool output in the card and copies the entire output", async () => {
  const text = "x".repeat(2 * 1024 * 1024) + "END";
  const { container, close } = await mountInspector({ type: "dynamic_tool", toolName: "example", input: null, output: text });
  const output = container.querySelector(".scroll-edge-fade")!;
  expect(output.textContent).toContain("END");
  expect(output.textContent!.length).toBeLessThan(66_000);
  expect(output.textContent).not.toContain("bytes in total");
  expect(container.textContent).toContain("Showing the end of the output (2097155 bytes in total). The beginning is hidden");
  await act(async () => (container.querySelector('[aria-label="Copy output"]') as HTMLElement).click());
  expect(state.copy).toHaveBeenCalledWith(text, undefined);
  await close();
});

const LONG = "START" + "x".repeat(2 * 1024 * 1024) + "END";
it.each([
  ["a shell command", { type: "command_execution", input: LONG, output: null }, "Copy command", LONG],
  ["a named tool input", { type: "dynamic_tool", toolName: "write", input: { path: "a.txt", content: LONG }, output: null }, "Copy input", "path a.txt\ncontent " + LONG],
  ["a tool input that is JSON", { type: "dynamic_tool", toolName: "write", input: [1, LONG], output: null }, "Copy input", JSON.stringify([1, LONG], null, 2)],
  ["the error of a failed edit", { type: "file_change", status: "failed", fileName: "a.txt", diffStr: LONG }, "Copy output", LONG],
])("bounds %s and copies all of it", async (_name, fields, copyLabel, copied) => {
  const { container, close } = await mountInspector(fields);
  expect(container.textContent).toContain("END");
  expect(container.textContent).not.toContain("START");
  expect(container.textContent!.length).toBeLessThan(67_000);
  expect(container.textContent).toContain("bytes in total). The beginning is hidden");
  await act(async () => (container.querySelector('[aria-label="' + copyLabel + '"]') as HTMLElement).click());
  expect(state.copy).toHaveBeenLastCalledWith(copied, undefined);
  await close();
});
