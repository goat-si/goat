// Owner bug 2026-12-11: a bot's file and folder links in chat open the right panel on a click, reveal in the file
// manager on Cmd/Ctrl+click, and offer Open in sidebar / Reveal / Open / Copy path on a right click. A thread on another
// machine passes no reveal or open, so none is drawn.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { userEvent } from "vitest/browser";
import { MarkdownFileLink } from "./MarkdownFileLink.tsx";

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
});

async function mount(node: React.ReactNode): Promise<HTMLElement> {
  const box = document.createElement("div");
  document.body.append(box);
  const root = createRoot(box);
  cleanups.push(() => {
    act(() => root.unmount());
    box.remove();
  });
  await act(async () => root.render(<p>Notes are in {node}.</p>));
  return box;
}

const FOLDER = "/Users/me/Docs/GEHI084";

function actions() {
  return {
    onOpenInPanel: vi.fn(),
    onReveal: vi.fn(),
    onOpen: vi.fn(),
    resolveCopyPaths: vi.fn(async () => ({ fullPath: FOLDER, relativePath: "GEHI084" })),
  };
}

const menuLabels = () =>
  [...document.querySelectorAll<HTMLElement>("[data-markdown-file-action]")].map((item) => item.textContent);

it("opens the panel on a click and reveals in the file manager on Cmd/Ctrl+click", async () => {
  const fns = actions();
  const box = await mount(
    <MarkdownFileLink label="📁 GEHI084" targetPath={FOLDER} panelPath={FOLDER} revealLabel="Reveal in Finder" {...fns} />,
  );
  const chip = box.querySelector<HTMLElement>("[data-markdown-file-link]")!;
  await userEvent.click(chip);
  expect(fns.onOpenInPanel).toHaveBeenCalledWith(FOLDER);
  expect(fns.onReveal).not.toHaveBeenCalled();
  await userEvent.click(chip, { modifiers: ["Meta"] } as never);
  await act(async () => {
    chip.dispatchEvent(new MouseEvent("click", { bubbles: true, ctrlKey: true }));
  });
  expect(fns.onReveal).toHaveBeenCalled();
  expect(fns.onOpenInPanel).toHaveBeenCalledTimes(1);
});

it("offers the file actions on a right click and runs the one chosen", async () => {
  const fns = actions();
  const box = await mount(
    <MarkdownFileLink
      label="📁 GEHI084"
      targetPath={FOLDER}
      panelPath={FOLDER}
      revealLabel="Reveal in Finder"
      openInEditorMenuLabel="Open in VS Code"
      {...fns}
    />,
  );
  const chip = box.querySelector<HTMLElement>("[data-markdown-file-link]")!;
  // The menu trigger leaves the chip on the sentence's line.
  expect(getComputedStyle(chip.parentElement!).display).toBe("contents");
  await userEvent.click(chip, { button: "right" });
  await expect.poll(menuLabels).toEqual(["Open in sidebar", "Reveal in Finder", "Open in VS Code", "Copy full path"]);
  await act(async () => document.querySelector<HTMLElement>("[data-markdown-file-action='reveal']")!.click());
  expect(fns.onReveal).toHaveBeenCalledTimes(1);
  await userEvent.click(chip, { button: "right" });
  await expect.poll(menuLabels).toContain("Copy full path");
  await act(async () => document.querySelector<HTMLElement>("[data-markdown-file-action='copy-full']")!.click());
  await expect.poll(() => fns.resolveCopyPaths.mock.calls.length).toBe(1);
  await userEvent.click(chip, { button: "right" });
  await expect.poll(menuLabels).toContain("Open in sidebar");
  await act(async () => document.querySelector<HTMLElement>("[data-markdown-file-action='open-in-sidebar']")!.click());
  expect(fns.onOpenInPanel).toHaveBeenCalledWith(FOLDER);
});

it("draws no Finder or open action for a thread on another machine", async () => {
  const onOpenInPanel = vi.fn();
  const box = await mount(
    <MarkdownFileLink label="📁 GEHI084" targetPath={FOLDER} panelPath={FOLDER} revealLabel="Reveal in Finder" onOpenInPanel={onOpenInPanel} />,
  );
  const chip = box.querySelector<HTMLElement>("[data-markdown-file-link]")!;
  await act(async () => {
    chip.dispatchEvent(new MouseEvent("click", { bubbles: true, metaKey: true }));
  });
  // Cmd+click without a reveal still opens the panel.
  expect(onOpenInPanel).toHaveBeenCalledWith(FOLDER);
  await userEvent.click(chip, { button: "right" });
  await expect.poll(menuLabels).toEqual(["Open in sidebar"]);
});
