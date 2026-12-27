// The notice of a memory file that was not saved, measured under the app stylesheet: a narrow page shows the list or the file.
import "../../index.css";
import "../../app.css";
import { act } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { cleanups, findButton, findButtonContaining, getEditorMarkdown, openEditor, renderMemoryPage, setEditorMarkdown, waitForCondition } from "./__tests__/memoryPageTestHarness.tsx";
import "./MemoryEditor.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => { for (const cleanup of cleanups.splice(0)) cleanup(); vi.restoreAllMocks(); });

const click = (element: HTMLElement | null) => act(async () => { element!.click(); });
const visible = (container: HTMLElement, selector: string) => [...container.querySelectorAll(selector)].filter((item) => item.getClientRects().length > 0);

it.each([[420, 1], [1000, 0]])("at %i px, back at the list, the open file counts as not seen: %i notice", async (width, notices) => {
  const { container, fake, memory } = await renderMemoryPage("memory");
  container.style.width = width + "px";
  const handle = memory!.handleCommand.bind(memory);
  vi.spyOn(memory!, "handleCommand").mockImplementation((frame) => frame.type === "memory_write_file"
    ? { type: "command_result", ok: false, error: { code: "internal", reason: "disk_full", message: "The disk is full.", retryable: false } } as never
    : handle(frame));
  await click(findButtonContaining(container, "USER.md"));
  await waitForCondition(() => expect(findButton(container, "Edit")).toBeTruthy());
  await openEditor(container);
  await act(async () => { setEditorMarkdown(container, getEditorMarkdown(container) + "\n- Mine for USER\n"); });
  const held: Array<() => void> = [];
  const send = fake.send.bind(fake);
  vi.spyOn(fake, "send").mockImplementation((frame) => { if (frame.type === "memory_write_file") held.push(() => send(frame)); else send(frame); });
  await click(findButton(container, "Done"));
  await click(container.querySelector<HTMLElement>("[data-settings-ld-back]"));
  await act(async () => { for (const go of held) go(); });
  await waitForCondition(() => expect(findButton(container, "Done")).toBeTruthy());
  expect(visible(container, '[data-memory-not-saved="USER.md"]')).toHaveLength(notices);
  expect(visible(container, "[data-memory-editor]")).toHaveLength(notices === 1 ? 0 : 1);
  if (notices === 0) return;
  await click(findButton(container, "Open file"));
  expect(visible(container, "[data-memory-editor]")).toHaveLength(1);
  expect(visible(container, "[data-memory-not-saved]")).toHaveLength(0);
  expect(container.textContent).toContain("The disk is full.");
});
