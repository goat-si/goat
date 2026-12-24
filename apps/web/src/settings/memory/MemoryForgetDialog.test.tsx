// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { MemoryForgetDialog, type MemoryForgetDialogTarget } from "./MemoryForgetDialog.tsx";
import { containsForbiddenJargon, type MemoryForgetPurgeScope } from "./memoryViewModel.ts";

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function mountDialog(options: {
  readonly target: MemoryForgetDialogTarget | null;
  readonly busy?: boolean;
  readonly error?: string | null;
  readonly purgeScope?: MemoryForgetPurgeScope | null;
  readonly hasGitDir?: boolean;
}) {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const onCancel = vi.fn();
  const onConfirm = vi.fn();

  act(() => {
    root.render(
      <MemoryForgetDialog
        target={options.target}
        busy={options.busy ?? false}
        error={options.error ?? null}
        purgeScope={options.purgeScope}
        hasGitDir={options.hasGitDir}
        onCancel={onCancel}
        onConfirm={onConfirm}
      />,
    );
  });

  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });

  return { container, onCancel, onConfirm };
}

describe("MemoryForgetDialog anti-slop blockquote, purge scope, and .git warning", () => {
  it("renders sentence quote with full neutral 1px border perimeter and zero left accent bar", () => {
    const target: MemoryForgetDialogTarget = {
      kind: "sentence",
      path: "USER.md",
      sentence: "Prefers keyboard shortcuts for switching modes.",
    };
    const { container, onCancel, onConfirm } = mountDialog({ target });

    const dialog = container.querySelector<HTMLElement>('[role="dialog"]');
    expect(dialog).not.toBeNull();
    expect(dialog?.textContent).toContain("Permanently forget this line?");

    const quote = dialog?.querySelector<HTMLElement>("blockquote");
    expect(quote).not.toBeNull();
    expect(quote?.style.borderLeftWidth).not.toBe("2px");
    expect(quote?.style.border).toContain("1px solid");
    expect(quote?.style.borderRadius).toBe("max(1px, calc(var(--radius-control) - 2px))");
    expect(quote?.style.padding).toBe("10px 12px");

    act(() => {
      container.querySelector<HTMLButtonElement>("[data-memory-forget-confirm]")?.click();
    });
    expect(onConfirm).toHaveBeenCalledWith(target);

    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(onCancel).toHaveBeenCalledTimes(1);
    expect(containsForbiddenJargon(container.textContent ?? "")).toBe(false);
    expect(container.textContent).not.toContain("—");
  });

  it("renders file forget confirmation, respects busy state, and displays errors", () => {
    const target: MemoryForgetDialogTarget = {
      kind: "file",
      path: "projects/goat2.md",
    };
    const { container, onCancel } = mountDialog({
      target,
      busy: true,
      error: "Host rejected request.",
    });

    expect(container.textContent).toContain("Permanently forget this memory file?");
    expect(container.textContent).toContain("projects/goat2.md");
    expect(container.querySelector('[role="alert"]')?.textContent).toBe("Host rejected request.");

    const confirmBtn = container.querySelector<HTMLButtonElement>("[data-memory-forget-confirm]");
    expect(confirmBtn?.disabled).toBe(true);
    expect(confirmBtn?.textContent).toContain("Forgetting…");

    // Escape does not dismiss while busy.
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(onCancel).not.toHaveBeenCalled();
  });

  it("renders exact purge scope summary and .git warning callout with full 1px border", () => {
    const target: MemoryForgetDialogTarget = {
      kind: "file",
      path: "USER.md",
    };
    const purgeScope: MemoryForgetPurgeScope = {
      fileCount: 2,
      historyVersionCount: 5,
      syncedDeviceCount: 2,
      totalDeviceCount: 3,
      hasGitDir: true,
    };
    const { container } = mountDialog({ target, purgeScope });

    const scopeBox = container.querySelector<HTMLElement>("[data-memory-forget-scope]");
    expect(scopeBox).not.toBeNull();
    expect(scopeBox?.textContent).toBe(
      "Purge scope: 2 files, 5 history versions, search index, and 2/3 synced devices.",
    );

    const gitWarn = container.querySelector<HTMLElement>("[data-memory-forget-git-warning]");
    expect(gitWarn).not.toBeNull();
    expect(gitWarn?.textContent).toContain(".git folder");
    expect(gitWarn?.style.border).toContain("1px solid");
    expect(gitWarn?.style.borderLeftWidth).not.toBe("2px");
    expect(containsForbiddenJargon(container.textContent ?? "")).toBe(false);
    expect(container.textContent).not.toContain("—");
  });
});

it("bounds the confirmation and keeps actions outside the scrolling warning text", () => {
  const { container } = mountDialog({ target: { kind: "sentence", path: "Notes.md", sentence: "Long note. ".repeat(200) } });
  const dialog = container.querySelector<HTMLElement>("[role=dialog]")!;
  const body = dialog.querySelector("blockquote")!.parentElement!.parentElement!;
  expect(dialog.style.maxHeight).toBeTruthy();
  expect(body.style.overflowY).toBe("auto");
  expect(body.contains(dialog.querySelector("[data-memory-forget-confirm]"))).toBe(false);
});
