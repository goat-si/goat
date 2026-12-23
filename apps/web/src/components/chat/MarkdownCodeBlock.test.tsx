// @vitest-environment jsdom
import { act, Suspense } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

const highlight = vi.hoisted(() => ({ codeToHtml: vi.fn((code: string) => "<pre class=\"lit\">" + code + "</pre>"), ready: null as Promise<unknown> | null }));
vi.mock("../../lib/syntaxHighlighting", () => ({
  getSyntaxHighlighterPromise: () => (highlight.ready ??= Promise.resolve({ codeToHtml: highlight.codeToHtml })),
  useSyntaxHighlighterLease: () => {},
}));

import { resolveDiffThemeName } from "../../lib/diffRendering";
import { noteIdleReclaimCandidate } from "../../lib/idleMemoryReclaim";
import { SuspenseShikiCodeBlock } from "./MarkdownCodeBlock";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

async function mount() {
  const container = document.createElement("div");
  const root = createRoot(container);
  const render = (className = "language-ts") => act(async () => root.render(
    <Suspense fallback="plain"><SuspenseShikiCodeBlock className={className} code="const a = 1;" themeName={resolveDiffThemeName("light")} isStreaming={false} /></Suspense>,
  ));
  await render();
  return { container, render, unmount: () => act(async () => root.unmount()) };
}

it("highlights a finished block once until a deep reclaim pass, which leaves the one on screen alone", async () => {
  const first = await mount();
  expect(first.container.querySelector("pre.lit")).not.toBeNull();
  await first.unmount();
  const second = await mount();
  noteIdleReclaimCandidate("thread-switch");
  expect(highlight.codeToHtml).toHaveBeenCalledTimes(1);

  const shown = second.container.querySelector("pre.lit");
  for (const reason of ["window-hidden", "memory-watchdog"] as const) {
    noteIdleReclaimCandidate(reason);
    await second.render("language-ts extra");
    expect(second.container.querySelector("pre.lit")).toBe(shown);
  }
  expect(highlight.codeToHtml).toHaveBeenCalledTimes(1);
  await second.unmount();

  const third = await mount();
  expect(third.container.querySelector("pre.lit")).not.toBeNull();
  expect(highlight.codeToHtml).toHaveBeenCalledTimes(2);
  await third.unmount();
});
