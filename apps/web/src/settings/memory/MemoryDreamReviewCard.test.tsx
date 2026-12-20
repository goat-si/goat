// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { MemoryDreamReviewCard } from "./MemoryDreamReviewCard.tsx";
import { cleanups, renderV2ConnectedMemoryPage } from "./__tests__/memoryPageTestHarness.tsx";

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  if (root) act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
});

function renderCard(resolve = vi.fn(async () => true), reload = vi.fn(async () => {})) {
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  const review = {
    proposal: {
      runId: "dream-1",
      at: "2026-12-02T00:00:00Z",
      baseSha256: "abc123",
      proposedContent: "Be clear.",
      unifiedDiff: "+Be clear.",
    },
    loading: false,
    resolving: false,
    error: null,
    resolve,
    reload,
  };
  act(() => root?.render(createElement(MemoryDreamReviewCard, { review })));
  return { resolve, reload };
}

function renderError(reload = vi.fn(async () => {})) {
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  const review = {
    proposal: null,
    loading: false,
    resolving: false,
    error: "Offline",
    resolve: vi.fn(async () => false),
    reload,
  };
  act(() => root?.render(createElement(MemoryDreamReviewCard, { review })));
  return reload;
}

describe("MemoryDreamReviewCard", () => {
  it("renders the real proposal with neutral actions and resolves approve/dismiss", () => {
    const { resolve } = renderCard();
    expect(container?.querySelector("section")?.getAttribute("aria-label")).toBe("Review proposed MEMORY.md changes");
    expect(container?.querySelector("h2")?.textContent).toBe("Proposed memory");
    expect(container?.querySelector("[data-memory-dream-review-diff]")?.textContent).toBe("+Be clear.");
    expect(container?.querySelector("[data-memory-dream-review-pending]")?.textContent).toContain("Proposed ");
    act(() => container?.querySelector<HTMLButtonElement>("[data-memory-dream-review-approve]")?.click());
    expect(resolve).toHaveBeenCalledWith(true);
    act(() => container?.querySelector<HTMLButtonElement>("[data-memory-dream-review-dismiss]")?.click());
    expect(resolve).toHaveBeenCalledWith(false);
  });

  it("offers retry when the proposal lookup fails", () => {
    const reload = renderError();
    expect(container?.textContent).toContain("Could not check the dreaming proposal. Offline");
    act(() => container?.querySelector("button")?.click());
    expect(reload).toHaveBeenCalledTimes(1);
  });
  it("reviews staged MEMORY.md dreaming proposals through the live wire", async () => {
    const { container, v2Memory } = await renderV2ConnectedMemoryPage();
    const proposal = {
      runId: "dream-review-1",
      at: "2026-12-02T00:00:00Z",
      baseSha256: "abc123",
      proposedContent: "# Global rules\n\n- Be concise.",
      unifiedDiff: "+- Be concise.",
    };
    await act(async () => {
      v2Memory.setDreamReviewForTest(proposal);
      await Promise.resolve();
    });
    expect(container.querySelector("[data-memory-dream-review]")).not.toBeNull();
    expect(container.querySelector("[data-memory-dream-review-diff]")?.textContent).toBe(proposal.unifiedDiff);

    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-memory-dream-review-approve]")?.click();
      await Promise.resolve();
    });
    expect(container.querySelector("[data-memory-dream-review]")).toBeNull();
    const approved = v2Memory.handleCommand({
      type: "memory_read_file",
      reqId: "r-approved",
      clientRequestId: "c-approved",
      path: "MEMORY.md",
    });
    expect(approved.ok && approved.value?.memoryFile?.content).toBe(proposal.proposedContent);

    await act(async () => {
      v2Memory.setDreamReviewForTest({ ...proposal, runId: "dream-review-2", proposedContent: "# Do not apply" });
      await Promise.resolve();
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-memory-dream-review-dismiss]")?.click();
      await Promise.resolve();
    });
    expect(container.querySelector("[data-memory-dream-review]")).toBeNull();
    const dismissed = v2Memory.handleCommand({
      type: "memory_read_file",
      reqId: "r-dismissed",
      clientRequestId: "c-dismissed",
      path: "MEMORY.md",
    });
    expect(dismissed.ok && dismissed.value?.memoryFile?.content).toBe(proposal.proposedContent);
  });
});
