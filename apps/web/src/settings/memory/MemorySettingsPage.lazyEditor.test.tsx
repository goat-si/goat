// @vitest-environment jsdom
// PR-057: Settings > Memory loads the rich editor (TipTap starter kit, ProseMirror plugins, the markdown codec) when a
// file is opened, not with the page, and Edit then shows it.
import { act } from "react";
import { afterEach, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  vi.doUnmock("./MemoryEditor.tsx");
  vi.restoreAllMocks();
  vi.resetModules();
});

it("loads the memory editor when a file is opened, not with the page, and Edit shows it", async () => {
  vi.resetModules();
  const evaluated = vi.fn();
  vi.doMock("./MemoryEditor.tsx", async (importOriginal) => {
    evaluated();
    return importOriginal();
  });
  const harness = await import("./__tests__/memoryPageTestHarness.tsx");
  cleanups = harness.cleanups;
  const { container } = await harness.renderV2ConnectedMemoryPage();
  expect(evaluated).not.toHaveBeenCalled();

  const file = container.querySelector<HTMLButtonElement>("[data-memory-file-item]");
  expect(file).not.toBeNull();
  await act(async () => {
    file?.click();
    await vi.dynamicImportSettled();
  });
  await vi.waitFor(() => expect(evaluated).toHaveBeenCalledTimes(1), { timeout: 10_000 });

  const findEdit = () => [...container.querySelectorAll("button")].find((button) => button.textContent?.trim() === "Edit");
  await vi.waitFor(() => expect(findEdit()).toBeDefined(), { timeout: 10_000 });
  await act(async () => {
    findEdit()?.click();
  });
  await vi.waitFor(() => expect(container.querySelector("[data-memory-editor]")).not.toBeNull(), { timeout: 10_000 });
}, 20_000);
