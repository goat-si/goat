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

/** Holds what the page sends of one kind until it is let go. With "hold", what is sent after that waits again. */
const holdFrames = (fake: { send(frame: never): void }, type: string) => {
  const held: Array<() => void> = [];
  const send = fake.send.bind(fake) as (frame: { type: string; path?: string }) => void;
  let holding = true;
  vi.spyOn(fake as { send(frame: { type: string }): void }, "send").mockImplementation((frame) => {
    if (holding && frame.type === type) held.push(() => send(frame)); else send(frame);
  });
  const letGo = async (then?: "hold") => { holding = then === "hold"; await act(async () => { for (const go of held.splice(0)) go(); }); };
  return Object.assign(letGo, { waiting: () => held.length });
};
const openFile = async (container: HTMLElement, name: string) => { await act(async () => { findButtonContaining(container, name)?.click(); }); };
/** The files the page says were not saved. */
const notSaved = (container: HTMLElement) => [...container.querySelectorAll("[data-memory-not-saved]")].map((item) => item.getAttribute("data-memory-not-saved"));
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

/** Every save fails until the returned function is called. */
const fillDisk = (memory: NonNullable<Awaited<ReturnType<typeof renderMemoryPage>>["memory"]>) => {
  const handle = memory.handleCommand.bind(memory);
  let full = true;
  vi.spyOn(memory, "handleCommand").mockImplementation((frame) => full && frame.type === "memory_write_file"
    ? { type: "command_result", ok: false, error: { code: "internal", reason: "disk_full", message: "The disk is full.", retryable: false } } as never
    : handle(frame));
  return () => { full = false; };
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
  expect(notSaved(container)).toEqual(["USER.md"]);
  // The other file still has its edit, and says there what happened.
  await act(async () => { findButton(container, "Open file")?.click(); });
  await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("Mine for USER"));
  expect(container.querySelector("[data-memory-conflict-banner]")).not.toBeNull();
  expect(notSaved(container)).toEqual([]);
  await act(async () => { findButton(container, "Keep mine")?.click(); });
  await waitForCondition(() => expect(container.querySelector("[data-memory-editor]")).toBeNull());
  await openFile(container, "MEMORY.md");
  await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("Mine for MEMORY"));
  expect(notSaved(container)).toEqual([]);
});

it("names a file whose save failed while another one was open, and gives the reason there", async () => {
  const { container, root, fake, client, memory } = await twoEdits();
  const freeDisk = fillDisk(memory!);
  const answer = holdFrames(fake as never, "memory_write_file");
  await act(async () => { findButton(container, "Done")?.click(); });
  await openFile(container, "MEMORY.md");
  await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("Mine for MEMORY"));
  await answer();
  await waitForCondition(() => expect(findButton(container, "Done")).toBeTruthy());
  expect(container.textContent).not.toContain("The disk is full.");
  expect(getEditorMarkdown(container)).toContain("Mine for MEMORY");
  expect(notSaved(container)).toEqual(["USER.md"]);

  await openFile(container, "USER.md");
  await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("Mine for USER"));
  expect(container.textContent).toContain("The disk is full.");
  expect(notSaved(container)).toEqual([]);
  // Writing on does not hide the reason, and it is still there after another page.
  await act(async () => { setEditorMarkdown(container, getEditorMarkdown(container) + "\n- And more\n"); });
  const page = (node: ReactNode) => act(async () => {
    root.render(createElement(HostProvider, { value: { client, rawTransport: fake, now: () => new Date(), desktop: false, build: null }, children: node }));
  });
  await page(createElement("p", null, "Usage"));
  await page(createElement(MemorySettingsMain));
  await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("And more"));
  expect(container.textContent).toContain("The disk is full.");

  freeDisk();
  await act(async () => { findButton(container, "Done")?.click(); });
  await waitForCondition(() => expect(container.querySelector("[data-memory-editor]")).toBeNull());
  await openFile(container, "MEMORY.md");
  await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("Mine for MEMORY"));
  expect(notSaved(container)).toEqual([]);
  expect(container.textContent).not.toContain("The disk is full.");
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

it("does not show the error of a late save in the editor of another file, where nothing is written yet", async () => {
  const { container, fake, memory } = await renderMemoryPage("memory");
  fillDisk(memory!);
  await openFile(container, "USER.md");
  await waitForCondition(() => expect(findButton(container, "Edit")).toBeTruthy());
  await openEditor(container);
  await act(async () => { setEditorMarkdown(container, getEditorMarkdown(container) + "\n- Mine for USER\n"); });
  const answer = holdFrames(fake as never, "memory_write_file");
  await act(async () => { findButton(container, "Done")?.click(); });
  await openFile(container, "MEMORY.md");
  await waitForCondition(() => expect(findButton(container, "Edit")).toBeTruthy());
  await openEditor(container);
  await answer();
  await waitForCondition(() => expect(notSaved(container)).toEqual(["USER.md"]));
  expect(container.querySelector("[data-memory-editor]")).not.toBeNull();
  expect(container.textContent).not.toContain("The disk is full.");
  // Another view of the page names it too, and leads there.
  await switchTab(container, "configure");
  expect(notSaved(container)).toEqual(["USER.md"]);
  await act(async () => { findButton(container, "Open file")?.click(); });
  await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("Mine for USER"));
  expect(container.textContent).toContain("The disk is full.");
  // In a narrow window the file stands in place of the list.
  expect(container.querySelector("[data-settings-list-detail]")?.getAttribute("data-settings-detail-open")).toBe("true");
});

/** An edit whose save is on its way while the person left Memory and came back. */
const savedAndBack = async (file = "USER.md") => {
  const made = await renderMemoryPage("memory");
  const { container, root, client, fake } = made;
  const page = (node: ReactNode) => act(async () => {
    root.render(createElement(HostProvider, { value: { client, rawTransport: fake, now: () => new Date(), desktop: false, build: null }, children: node }));
  });
  await openFile(container, file);
  await waitForCondition(() => expect(findButton(container, "Edit")).toBeTruthy());
  await openEditor(container);
  await write(container, "First line");
  const answer = holdFrames(fake as never, "memory_write_file");
  await act(async () => { findButton(container, "Done")?.click(); });
  await page(createElement("p", null, "Usage"));
  await page(createElement(MemorySettingsMain));
  await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("First line"));
  return { ...made, answer, page };
};
const write = (container: HTMLElement, line: string) => act(async () => { setEditorMarkdown(container, getEditorMarkdown(container) + "\n- " + line + "\n"); });
const saveAndClose = async (container: HTMLElement) => {
  await act(async () => { findButton(container, "Done")?.click(); });
  await waitForCondition(() => expect(container.querySelector("[data-memory-editor], [data-memory-conflict-banner]")).toBeNull());
};

it("goes on from its own save with what was written while it was on its way", async () => {
  // Another file than the one the page opens by itself.
  const { container, answer, page } = await savedAndBack("MEMORY.md");
  await write(container, "Second line");
  await answer();
  expect(getEditorMarkdown(container)).toContain("Second line");
  // The file still opens with the newer text after another page.
  await page(createElement("p", null, "Usage"));
  await page(createElement(MemorySettingsMain));
  await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("Second line"));
  await saveAndClose(container);
  await waitForCondition(() => expect(container.textContent).toContain("Second line"));
  expect(container.textContent).toContain("First line");
});

it("sees no other device in its own save when the next one was sent before the answer", async () => {
  const { container, answer } = await savedAndBack();
  await write(container, "Second line");
  await act(async () => { findButton(container, "Done")?.click(); });
  await answer();
  await waitForCondition(() => expect(container.querySelector("[data-memory-editor], [data-memory-conflict-banner]")).toBeNull());
  await waitForCondition(() => expect(container.textContent).toContain("Second line"));
});

it("closes the editor on a text that was saved meanwhile, and the next edit starts from it", async () => {
  const { container, answer } = await savedAndBack();
  await answer();
  await waitForCondition(() => expect(findButton(container, "Edit")).toBeTruthy());
  await waitForCondition(() => expect(container.textContent).toContain("First line"));
  await openEditor(container);
  await write(container, "Second line");
  await saveAndClose(container);
  await waitForCondition(() => expect(container.textContent).toContain("Second line"));
});

it("still reports a change of another device after its own save", async () => {
  const { container, answer, memory } = await savedAndBack();
  await write(container, "Second line");
  await answer();
  memory?.simulateRemoteEdit("USER.md", "# User Preferences\n\n- From another device\n", "ui");
  await act(async () => { findButton(container, "Done")?.click(); });
  await waitForCondition(() => expect(container.querySelector("[data-memory-conflict-banner]")).not.toBeNull());
  expect(getEditorMarkdown(container)).toContain("Second line");
});

it("does not take the revision of one file into the open editor of another when its save asks something late", async () => {
  const { container, fake, memory } = await renderMemoryPage("memory");
  const handle = memory!.handleCommand.bind(memory);
  vi.spyOn(memory!, "handleCommand").mockImplementation((frame) => frame.type === "memory_write_file" && frame.path === "USER.md"
    ? { type: "command_result", ok: false, error: { code: "failed_precondition", reason: "memory_shrink_refused", message: "Too much is gone.", retryable: false, details: { path: "USER.md", oldBytes: 9000, newBytes: 90, dropPercent: 99 } } } as never
    : handle(frame));
  await openFile(container, "USER.md");
  await waitForCondition(() => expect(findButton(container, "Edit")).toBeTruthy());
  await openEditor(container);
  await write(container, "Mine for USER");
  const answer = holdFrames(fake as never, "memory_write_file");
  await act(async () => { findButton(container, "Done")?.click(); });
  await openFile(container, "MEMORY.md");
  await waitForCondition(() => expect(findButton(container, "Edit")).toBeTruthy());
  await openEditor(container);
  await answer();
  await waitForCondition(() => expect(notSaved(container)).toEqual(["USER.md"]));
  await write(container, "Mine for MEMORY");
  await saveAndClose(container);
  await waitForCondition(() => expect(container.textContent).toContain("Mine for MEMORY"));
  // The question waits with its own file.
  await openFile(container, "USER.md");
  await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("Mine for USER"));
  expect(findButton(container, "Save anyway")).toBeTruthy();
});

const FOREIGN = "# User Preferences\n\n- From another device\n";
/** Another device saved while the save of this one was on its way. */
const foreignSave = async () => {
  const made = await savedAndBack();
  made.memory!.simulateRemoteEdit("USER.md", FOREIGN, "ui");
  return { ...made, onHost: () => (made.memory!.handleCommand({ type: "memory_read_file", path: "USER.md" } as never) as { value: { memoryFile: { content: string } } }).value.memoryFile.content };
};

it("never writes a cancelled edit over the version of another device that was opened after it", async () => {
  const { container, answer, onHost } = await foreignSave();
  await act(async () => { findButton(container, "Cancel")?.click(); });
  await waitForCondition(() => expect(container.querySelector("[data-memory-markdown-body]")?.textContent).toContain("From another device"));
  await openEditor(container);
  await write(container, "Second line");
  await answer("hold");
  expect(answer.waiting()).toBe(0);
  expect(onHost()).toBe(FOREIGN);
  expect(container.querySelector("[data-memory-conflict-banner]")).toBeNull();
  await act(async () => { findButton(container, "Done")?.click(); });
  await answer();
  await waitForCondition(() => expect(container.querySelector("[data-memory-editor]")).toBeNull());
  expect(onHost()).toContain("From another device");
  expect(onHost()).toContain("Second line");
  expect(onHost()).not.toContain("First line");
});

it("sends nothing more after a conflict, also when the version of the other device is loaded and changed", async () => {
  const { container, answer, onHost } = await foreignSave();
  await write(container, "Second line");
  await act(async () => { findButton(container, "Done")?.click(); });
  expect(findButton(container, "Saving…")).toBeTruthy();
  // The second Done waits for the answer to the first one.
  expect(answer.waiting()).toBe(1);
  await answer("hold");
  await waitForCondition(() => expect(container.querySelector("[data-memory-conflict-banner]")).not.toBeNull());
  expect(getEditorMarkdown(container)).toContain("Second line");
  await act(async () => { findButton(container, "Load theirs")?.click(); });
  await write(container, "Third line");
  expect(answer.waiting()).toBe(0);
  expect(onHost()).toBe(FOREIGN);
});

it("replaces the version of another device only after Keep mine", async () => {
  const { container, answer, onHost } = await foreignSave();
  await answer();
  await waitForCondition(() => expect(container.querySelector("[data-memory-conflict-banner]")).not.toBeNull());
  expect(onHost()).toBe(FOREIGN);
  await act(async () => { findButton(container, "Keep mine")?.click(); });
  await waitForCondition(() => expect(container.querySelector("[data-memory-editor]")).toBeNull());
  expect(onHost()).toContain("First line");
});

const NO_SAVE = {
  "memory is full": { code: "failed_precondition", reason: "memory_store_full", message: "Memory is full.", retryable: false },
  "no answer came": { code: "unknown_outcome", reason: "no_answer", message: "No answer from the host yet.", retryable: false },
  "the connection closed": { code: "unknown_outcome", reason: "disconnected", message: "Lost the connection before the host answered.", retryable: false },
  "the page would lose most of its text": { code: "failed_precondition", reason: "memory_shrink_refused", message: "Too much is gone.", retryable: false, details: { path: "USER.md", oldBytes: 9000, newBytes: 90, dropPercent: 99 } },
};
it.each(Object.entries(NO_SAVE))("asks about the other device again when Keep mine did not save because %s", async (_why, error) => {
  const { container, answer, memory, onHost } = await foreignSave();
  const banner = () => container.querySelector("[data-memory-conflict-banner]");
  const question = () => container.querySelector("[data-memory-shrink-confirm]");
  await answer();
  await waitForCondition(() => expect(banner()).not.toBeNull());
  const handle = memory!.handleCommand.bind(memory);
  const failing = vi.spyOn(memory!, "handleCommand").mockImplementation((frame) => (frame.type === "memory_write_file" && !frame.allowShrink ? { type: "command_result", ok: false, error } as never : handle(frame)));
  await act(async () => { findButton(container, "Keep mine")?.click(); });
  const asks = error.reason === "memory_shrink_refused";
  if (asks) {
    // One question at a time. Going on with the text brings the other one back.
    await waitForCondition(() => expect(question()).not.toBeNull());
    expect(banner()).toBeNull();
    await act(async () => { findButton(container, "Keep editing")?.click(); });
  }
  await waitForCondition(() => expect(banner()).not.toBeNull());
  await write(container, "Second line");
  expect(banner()).not.toBeNull();
  expect(findButton(container, "Done")?.disabled).toBe(true);
  expect(onHost()).toBe(FOREIGN);
  if (!asks) failing.mockImplementation(handle);
  await act(async () => { findButton(container, "Keep mine")?.click(); });
  if (asks) {
    await waitForCondition(() => expect(question()).not.toBeNull());
    await act(async () => { findButton(container, "Save anyway")?.click(); });
  }
  await waitForCondition(() => expect(container.querySelector("[data-memory-editor]")).toBeNull());
  expect(onHost()).toContain("Second line");
  expect(onHost()).not.toContain("From another device");
});

it("only creates a deleted file with Keep mine, and shows the text of one that was written again", async () => {
  const { container, answer, memory } = await savedAndBack();
  const command = (frame: object) => memory!.handleCommand(frame as never) as { value?: { memoryFile?: { content: string } } };
  const onHost = () => command({ type: "memory_read_file", path: "USER.md" }).value?.memoryFile?.content;
  command({ type: "memory_remove_file", path: "USER.md" });
  await answer();
  await waitForCondition(() => expect(container.textContent).toContain("Deleted on another device"));
  command({ type: "memory_write_file", path: "USER.md", content: "# From an agent" });
  await act(async () => { findButton(container, "Keep mine")?.click(); });
  await waitForCondition(() => expect(container.textContent).toContain("Changed on another device"));
  expect(onHost()).toBe("# From an agent");
  expect(getEditorMarkdown(container)).toContain("First line");
  // Without a new file it is made again.
  command({ type: "memory_remove_file", path: "USER.md" });
  await act(async () => { findButton(container, "Keep mine")?.click(); });
  await waitForCondition(() => expect(container.textContent).toContain("Deleted on another device"));
  await act(async () => { findButton(container, "Keep mine")?.click(); });
  await waitForCondition(() => expect(container.querySelector("[data-memory-editor]")).toBeNull());
  expect(onHost()).toContain("First line");
});

it("never replaces a newer Keep mine on a deleted file with the first one that arrives late", async () => {
  const { container, answer, memory } = await savedAndBack();
  const handle = memory!.handleCommand.bind(memory);
  handle({ type: "memory_remove_file", path: "USER.md" } as never);
  await answer();
  await waitForCondition(() => expect(container.querySelector("[data-memory-conflict-banner]")).not.toBeNull());
  let late: (() => void) | null = null;
  const lost = vi.spyOn(memory!, "handleCommand").mockImplementation((frame) => {
    if (frame.type !== "memory_write_file") return handle(frame);
    late = () => { handle(frame); };
    return { type: "command_result", ok: false, error: { code: "unknown_outcome", reason: "no_answer", message: "No answer from the host yet.", retryable: false } } as never;
  });
  await act(async () => { findButton(container, "Keep mine")?.click(); });
  await waitForCondition(() => expect(container.textContent).toContain("No answer from the host yet"));
  lost.mockImplementation(handle);
  await write(container, "Second line");
  await act(async () => { findButton(container, "Keep mine")?.click(); });
  await waitForCondition(() => expect(container.querySelector("[data-memory-editor], [data-memory-conflict-banner]")).toBeNull());
  late!();
  const read = handle({ type: "memory_read_file", path: "USER.md" } as never) as unknown as { value: { memoryFile: { content: string } } };
  expect(read.value.memoryFile.content).toContain("Second line");
});

it("says that the text waits for another Done when an earlier save had arrived without an answer", async () => {
  const { container, answer, memory } = await savedAndBack();
  const handle = memory!.handleCommand.bind(memory);
  const lost = vi.spyOn(memory!, "handleCommand").mockImplementation((frame) => {
    const result = handle(frame);
    return frame.type === "memory_write_file" ? { type: "command_result", ok: false, error: { code: "unknown_outcome", reason: "no_answer", message: "No answer from the host yet.", retryable: false } } as never : result;
  });
  await answer();
  await waitForCondition(() => expect(container.textContent).toContain("No answer from the host yet"));
  lost.mockImplementation(handle);
  await write(container, "Second line");
  await act(async () => { findButton(container, "Done")?.click(); });
  await waitForCondition(() => expect(container.textContent).toContain("Your latest text is not saved yet"));
  expect(container.querySelector("[data-memory-conflict-banner]")).toBeNull();
  expect(getEditorMarkdown(container)).toContain("Second line");
  await saveAndClose(container);
  await waitForCondition(() => expect(container.textContent).toContain("Second line"));
});

it("does not hold up the save of one file while another one is saved", async () => {
  const { container, fake } = await twoEdits();
  const answer = holdFrames(fake as never, "memory_write_file");
  await act(async () => { findButton(container, "Done")?.click(); });
  await openFile(container, "MEMORY.md");
  await waitForCondition(() => expect(getEditorMarkdown(container)).toContain("Mine for MEMORY"));
  await act(async () => { findButton(container, "Done")?.click(); });
  expect(answer.waiting()).toBe(2);
  await answer();
  await waitForCondition(() => expect(container.querySelector("[data-memory-editor]")).toBeNull());
});

it("shows the file list first after another tab in a narrow window", async () => {
  const { container } = await renderMemoryPage("memory");
  const fileShown = () => container.querySelector("[data-settings-list-detail]")?.getAttribute("data-settings-detail-open");
  await openFile(container, "USER.md");
  expect(fileShown()).toBe("true");
  await switchTab(container, "configure");
  await switchTab(container, "overview");
  expect(fileShown()).not.toBe("true");
});
