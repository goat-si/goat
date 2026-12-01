// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { MemoryFileDocument } from "../../host/memory.ts";
import { MemoryFileView } from "./MemoryFileView.tsx";

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function makeDoc(content: string): MemoryFileDocument {
  return {
    path: "USER.md",
    kind: "l1",
    content,
    revision: "rev-1",
    bytes: content.length,
    updatedAt: "2026-12-01T12:00:00.000Z",
    synced: true,
    virtualMerged: false,
    conflicts: [],
    history: [],
  };
}

describe("MemoryFileView anti-slop blockquote and typography polish", () => {
  it("renders blockquotes with a full neutral 1px perimeter and zero one-sided left accent bar", () => {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    const onEdit = vi.fn();
    const onForgetFile = vi.fn();
    const onToggleHistory = vi.fn();
    const onForgetHistoryLine = vi.fn();

    const doc = makeDoc([
      "# User Preferences",
      "",
      "Prefers concise explanations with clear examples.",
      "",
      "> Always verify tests before reporting completion.",
      "",
      "## History",
      "",
      "- 2026-12-01: Switched default editor to Neovim.",
    ].join("\n"));

    act(() => {
      root.render(
        <MemoryFileView
          file={doc}
          loading={false}
          loadingHistory={false}
          error={null}
          showHistory={false}
          nowMs={Date.parse("2026-12-01T12:05:00.000Z")}
          onToggleHistory={onToggleHistory}
          onEdit={onEdit}
          onForgetFile={onForgetFile}
          onForgetHistoryLine={onForgetHistoryLine}
        />,
      );
    });
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    const quote = container.querySelector<HTMLElement>("blockquote");
    expect(quote).not.toBeNull();
    // Neutral surface step + full 1px border perimeter, never a one-sided 2px left accent bar.
    expect(quote?.style.borderLeftWidth).not.toBe("2px");
    expect(quote?.style.border).toContain("1px solid");
    expect(quote?.style.borderRadius).toBe("8px");
    expect(quote?.style.padding).toBe("10px 12px");

    const paragraph = container.querySelector<HTMLElement>("[data-memory-markdown-body] p");
    expect(paragraph?.style.lineHeight).toBe("1.55");
    expect(paragraph?.style.maxWidth).toBe("65ch");

    act(() => {
      container.querySelector<HTMLButtonElement>("[data-memory-history-toggle]")?.click();
    });
    expect(onToggleHistory).toHaveBeenCalledTimes(1);

    act(() => {
      container.querySelector<HTMLButtonElement>("[data-memory-forget-file]")?.click();
    });
    expect(onForgetFile).toHaveBeenCalledTimes(1);

    act(() => {
      container.querySelector<HTMLButtonElement>("[data-memory-forget-history-line]")?.click();
    });
    expect(onForgetHistoryLine).toHaveBeenCalledTimes(1);
  });
});
