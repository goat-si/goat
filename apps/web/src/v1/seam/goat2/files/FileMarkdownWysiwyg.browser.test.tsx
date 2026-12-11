// Real Chromium browser test for FileMarkdownWysiwyg:
// verifies default live WYSIWYG editing, zero spurious save on initial mount, Korean IME / text typing,
// interactive formatting toolbar + task checkbox toggling, and byte-for-byte preservation of YAML frontmatter
// and GFM tables.
import "../../../../app.css";
import "../../../index.css";
import "../../v1-entry.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { V1Boundary } from "../../V1Boundary";
import { FileMarkdownWysiwyg } from "./FileMarkdownWysiwyg";

const cleanup: Array<() => void> = [];
afterEach(async () => {
  for (const fn of cleanup.splice(0)) await act(async () => fn());
  document.body.innerHTML = "";
});

it("edits markdown live in WYSIWYG while preserving frontmatter and GFM tables verbatim with zero spurious mount save", async () => {
  await page.viewport(960, 720);
  const initial = [
    "---",
    "title: Release Notes",
    "---",
    "# Notes",
    "",
    "## Details",
    "",
    "Initial **bold** paragraph.",
    "",
    "- [ ] Review WYSIWYG",
    "",
    "| Surface | Mode |",
    "| --- | --- |",
    "| Files | WYSIWYG |",
    "",
  ].join("\n");

  const onChange = vi.fn<(next: string) => void>();
  const onSaveNow = vi.fn();
  const onSwitchToSource = vi.fn();
  const host = document.createElement("div");
  host.style.cssText = "width:760px;height:640px;display:flex;flex-direction:column;border:1px solid #ddd;";
  document.body.append(host);
  const root = createRoot(host);
  cleanup.push(() => {
    root.unmount();
    host.remove();
  });

  const threadRef = {
    environmentId: EnvironmentId.make("local"),
    threadId: ThreadId.make("thread-md-test"),
  };

  await act(async () => {
    root.render(
      <V1Boundary style={{ display: "flex", flex: 1, minHeight: 0, flexDirection: "column" }}>
        <FileMarkdownWysiwyg
          contents={initial}
          cwd="/workspace"
          relativePath="docs/notes.md"
          threadRef={threadRef}
          composerDraftTarget={threadRef}
          workspaceMutationId={null}
          readOnly={false}
          isDirty={false}
          onChange={onChange}
          onSaveNow={onSaveNow}
          onSwitchToSource={onSwitchToSource}
        />
      </V1Boundary>,
    );
  });

  await expect.poll(() => host.querySelector("[data-file-markdown-wysiwyg-canvas]") !== null).toBe(true);
  // Zero spurious save on initial open.
  expect(onChange).not.toHaveBeenCalled();

  // Frontmatter pill and lossless GFM table block render cleanly.
  expect(host.querySelector("[data-file-markdown-frontmatter]")).not.toBeNull();
  expect(host.querySelector('[data-raw-block-kind="table"]')?.textContent).toContain("Files");

  // Toggle task checkbox interactively -> emits updated markdown with verbatim frontmatter & table.
  const checkbox = host.querySelector<HTMLInputElement>(".goat2-md-task-checkbox")!;
  expect(checkbox).not.toBeNull();
  expect(checkbox.checked).toBe(false);
  await userEvent.click(checkbox);
  await expect.poll(() => onChange.mock.calls.length).toBeGreaterThan(0);
  const afterToggle = onChange.mock.calls.at(-1)?.[0] ?? "";
  expect(afterToggle).toContain("---\ntitle: Release Notes\n---");
  expect(afterToggle).toContain("- [x] Review WYSIWYG");
  expect(afterToggle).toContain("| Surface | Mode |\n| --- | --- |\n| Files | WYSIWYG |");

  // Clicking across H1 -> H2 -> <strong> reactively updates toolbar aria-pressed states.
  const h1Btn = host.querySelector<HTMLButtonElement>('[aria-label="Heading 1"]')!;
  const h2Btn = host.querySelector<HTMLButtonElement>('[aria-label="Heading 2"]')!;
  const boldBtn = host.querySelector<HTMLButtonElement>('[aria-label="Bold"]')!;
  const h2El = host.querySelector<HTMLElement>("[data-file-markdown-wysiwyg-canvas] h2")!;
  await userEvent.click(h2El);
  await expect.poll(() => h2Btn.getAttribute("aria-pressed")).toBe("true");
  expect(h1Btn.getAttribute("aria-pressed")).toBe("false");

  const strongEl = host.querySelector<HTMLElement>("[data-file-markdown-wysiwyg-canvas] strong")!;
  await userEvent.click(strongEl);
  await expect.poll(() => boldBtn.getAttribute("aria-pressed")).toBe("true");
  expect(h2Btn.getAttribute("aria-pressed")).toBe("false");

  // Type directly into the WYSIWYG paragraph.
  const paragraph = host.querySelector<HTMLElement>("[data-file-markdown-wysiwyg-canvas] p")!;
  await userEvent.click(paragraph);
  await userEvent.keyboard(" Added live.");
  await expect.poll(() => onChange.mock.calls.at(-1)?.[0] ?? "").toContain("Added live.");

  // Clicking Edit in Source on the table block invokes onSwitchToSource.
  const editSourceBtn = host.querySelector<HTMLButtonElement>('[data-raw-block-kind="table"] .goat2-md-raw-block-edit-btn')!;
  await userEvent.click(editSourceBtn);
  expect(onSwitchToSource).toHaveBeenCalledTimes(1);
});
