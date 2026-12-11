// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

const state = vi.hoisted(() => ({ text: "", copy: vi.fn() }));
vi.mock("../../state/query", () => ({ useEnvironmentQuery: () => ({ data: { output: { text: state.text, truncated: false }, running: false }, error: null }) }));
vi.mock("../../hooks/useTheme", () => ({ useTheme: () => ({ resolvedTheme: "dark" }) }));
vi.mock("./timelineRowContext", () => ({ useInitialOutputReady: () => {} }));
vi.mock("~/hooks/useCopyToClipboard", () => ({ useCopyToClipboard: () => ({ copyToClipboard: state.copy, isCopied: false }) }));
import { CommandOutputPanel } from "./CommandOutputPanel";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
it("bounds the rendered command tail while copying the full output", async () => {
  state.text = "a".repeat(2 * 1024 * 1024) + "THE END";
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => root.render(createElement(CommandOutputPanel, { environmentId: "env" as never, threadId: "thread" as never, itemId: "item" as never })));
  const output = container.querySelector(".scroll-edge-fade")!;
  expect(output.textContent).toContain("THE END");
  expect(output.textContent!.length).toBeLessThan(66_000);
  // The panel follows the newest output, so the notice stays outside the scroller where it is always visible.
  expect(output.textContent).not.toContain("bytes in total");
  expect(container.textContent).toContain("Showing the end of the output (2097159 bytes in total). The beginning is hidden");
  await act(async () => (container.querySelector('[aria-label="Copy output"]') as HTMLElement).click());
  expect(state.copy).toHaveBeenCalledWith(state.text, undefined);
  await act(async () => root.unmount());
  container.remove();
});
