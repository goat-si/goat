// @vitest-environment jsdom
// An unsaved edit of a memory file waits with its file, and a late answer about another file does not touch it.
import { act, createElement, type ReactNode } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { HostProvider } from "../../host/HostProvider.tsx";
import { MemorySettingsMain } from "../MemorySettingsPage.tsx";
import {
  cleanups,
  findButton,
  findButtonContaining,
  getEditorMarkdown,
  openEditor,
  renderMemoryPage,
  setEditorMarkdown,
  switchTab,
  waitForCondition,
} from "./__tests__/memoryPageTestHarness.tsx";
// Loaded lazily by the page; here first, so that no test pays for it.
import "./MemoryEditor.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
vi.setConfig({ testTimeout: 30_000 });

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

it("keeps an unsaved edit over another view and another page, and saves it against the revision it began with", async () => {
  const { container, root, fake, client, memory } = await renderMemoryPage("memory");
  await act(async () => { findButtonContaining(container, "USER.md")?.click(); });
  await waitForCondition(() => expect(findButton(container, "Edit")).toBeTruthy());
  await openEditor(container);
  await act(async () => { setEditorMarkdown(container, getEditorMarkdown(container) + "\n- Half a line\n"); });
  await switchTab(container, "configure");
  await switchTab(container, "overview");
  await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("Half a line"));

  const page = (node: ReactNode) => act(async () => {
    root.render(createElement(HostProvider, { value: { client, rawTransport: fake, now: () => new Date(), desktop: false, build: null }, children: node }));
  });
  await page(createElement("p", null, "Usage"));
  expect(container.textContent).toBe("Usage");
  memory?.simulateRemoteEdit("USER.md", "# User Preferences\n\n- From another device\n", "ui");
  await page(createElement(MemorySettingsMain));
  await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("Half a line"));
  await act(async () => { findButton(container, "Done")?.click(); });
  await waitForCondition(() => expect(container.querySelector("[data-memory-conflict-banner]")).not.toBeNull());
  await act(async () => { findButton(container, "Keep mine")?.click(); });
  await waitForCondition(() => {
    expect(container.querySelector("[data-memory-editor]")).toBeNull();
    expect(container.textContent).toContain("Half a line");
  });
  await page(createElement("p", null, "Usage"));
  await page(createElement(MemorySettingsMain));
  await waitForCondition(() => expect(findButton(container, "Edit")).toBeTruthy());
  expect(container.querySelector("[data-memory-editor]")).toBeNull();
});

/** Holds what the page sends of one kind until it is let go. */
const holdFrames = (fake: { send(frame: never): void }, type: string) => {
  const held: Array<() => void> = [];
  const send = fake.send.bind(fake) as (frame: { type: string; path?: string }) => void;
  let holding = true;
  vi.spyOn(fake as { send(frame: { type: string }): void }, "send").mockImplementation((frame) => {
    if (holding && frame.type === type) held.push(() => send(frame)); else send(frame);
  });
  return async () => { holding = false; await act(async () => { for (const go of held.splice(0)) go(); }); };
};
const openFile = async (container: HTMLElement, name: string) => { await act(async () => { findButtonContaining(container, name)?.click(); }); };
const twoEdits = async () => {
  const page = await renderMemoryPage("memory");
  const { container } = page;
  for (const [file, line] of [["MEMORY.md", "Mine for MEMORY"], ["USER.md", "Mine for USER"]] as const) {
    await openFile(container, file);
    await waitForCondition(() => expect(findButton(container, "Edit")).toBeTruthy());
    await openEditor(container);
    await act(async () => { setEditorMarkdown(container, getEditorMarkdown(container) + "\n- " + line + "\n"); });
  }
  return page;
};

it("shows a late conflict only on the file it is about", async () => {
  const { container, fake, memory } = await twoEdits();
  memory?.simulateRemoteEdit("USER.md", "# User Preferences\n\n- From another device\n", "ui");
  const answer = holdFrames(fake as never, "memory_write_file");
  await act(async () => { findButton(container, "Done")?.click(); });
  await openFile(container, "MEMORY.md");
  await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("Mine for MEMORY"));
  await answer();
  // The button reads Saving until the answer is dealt with.
  await waitForCondition(() => expect(findButton(container, "Done")).toBeTruthy());
  expect(container.querySelector("[data-memory-conflict-banner]")).toBeNull();
  expect(getEditorMarkdown(container)).toContain("Mine for MEMORY");
  // The other file still has its edit, and says there what happened.
  await openFile(container, "USER.md");
  await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("Mine for USER"));
  await act(async () => { findButton(container, "Done")?.click(); });
  await waitForCondition(() => expect(container.querySelector("[data-memory-conflict-banner]")).not.toBeNull());
});

it("never takes the text of one file into the edit of another one that is still being read", async () => {
  const { container, fake } = await twoEdits();
  const read = holdFrames(fake as never, "memory_read_file");
  // USER.md is open. MEMORY.md is chosen and not read yet, but its edit is here already.
  await openFile(container, "MEMORY.md");
  if (container.querySelector("[data-memory-editor]")) {
    await act(async () => { setEditorMarkdown(container, getEditorMarkdown(container) + "\n- typed too early\n"); });
  }
  await read();
  await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("Mine for MEMORY"));
  expect(getEditorMarkdown(container)).not.toContain("Mine for USER");
  await act(async () => { findButton(container, "Done")?.click(); });
  await waitForCondition(() => expect(container.querySelector("[data-memory-editor]")).toBeNull());
  expect(container.textContent).toContain("Mine for MEMORY");
  await openFile(container, "USER.md");
  await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("Mine for USER"));
});
