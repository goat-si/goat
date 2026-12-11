// Real Chromium browser test for FileMarkdownWysiwyg:
// verifies default live WYSIWYG editing, zero spurious save on initial mount, Korean IME / text typing,
// interactive formatting toolbar + task checkbox toggling, and byte-for-byte preservation of YAML frontmatter
// and GFM tables.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { V1Boundary } from "../V1Boundary";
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

it("guards Mod+S against IME keyCode 229 / active composition and defers external reloads until composition ends", async () => {
  await page.viewport(960, 720);
  // Include YAML frontmatter and noncanonical tilde code fence to ensure codec normalization
  // and incoming frontmatter never break deferred sync or leak into a local composition commit.
  const initial = [
    "---",
    "title: Original Title",
    "---",
    "# Notes",
    "",
    "Initial paragraph.",
    "",
    "~~~ts",
    "const x = 1;",
    "~~~",
    "",
  ].join("\n");
  const externalDiskUpdate = [
    "---",
    "title: Disk Title",
    "---",
    "# Notes",
    "",
    "Updated from disk.",
    "",
  ].join("\n");

  const onChange = vi.fn<(next: string) => void>();
  const onSaveNow = vi.fn();
  const host = document.createElement("div");
  host.style.cssText = "width:760px;height:480px;display:flex;flex-direction:column;";
  document.body.append(host);
  const root = createRoot(host);
  cleanup.push(() => {
    root.unmount();
    host.remove();
  });

  const threadRef = {
    environmentId: EnvironmentId.make("local"),
    threadId: ThreadId.make("thread-md-ime"),
  };

  const renderDoc = async (contents: string, isDirty = false) => {
    await act(async () => {
      root.render(
        <V1Boundary style={{ display: "flex", flex: 1, minHeight: 0, flexDirection: "column" }}>
          <FileMarkdownWysiwyg
            contents={contents}
            cwd="/workspace"
            relativePath="docs/ime.md"
            threadRef={threadRef}
            composerDraftTarget={threadRef}
            workspaceMutationId={null}
            readOnly={false}
            isDirty={isDirty}
            onChange={onChange}
            onSaveNow={onSaveNow}
          />
        </V1Boundary>,
      );
    });
  };

  await renderDoc(initial);
  await expect.poll(() => host.querySelector("[data-file-markdown-wysiwyg-canvas]") !== null).toBe(true);
  const canvas = host.querySelector<HTMLElement>("[data-file-markdown-wysiwyg-canvas]")!;

  // 1. Mod+S with WebKit IME keyCode 229 (isComposing=false) must NOT trigger save.
  const imeSaveEvent = new KeyboardEvent("keydown", {
    key: "s",
    code: "KeyS",
    metaKey: true,
    isComposing: false,
    bubbles: true,
    cancelable: true,
  });
  Object.defineProperty(imeSaveEvent, "keyCode", { value: 229, configurable: true });
  canvas.dispatchEvent(imeSaveEvent);
  expect(imeSaveEvent.defaultPrevented).toBe(true);
  expect(onSaveNow).not.toHaveBeenCalled();

  // 2. While compositionstart is active, both Mod+S and external disk reloads are deferred.
  canvas.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true, data: "한" }));
  const midCompSave = new KeyboardEvent("keydown", {
    key: "s",
    code: "KeyS",
    metaKey: true,
    bubbles: true,
    cancelable: true,
  });
  canvas.dispatchEvent(midCompSave);
  expect(midCompSave.defaultPrevented).toBe(true);
  expect(onSaveNow).not.toHaveBeenCalled();

  await renderDoc(externalDiskUpdate, false);
  // Editor content must remain intact during active composition.
  expect(canvas.textContent).toContain("Initial paragraph.");
  expect(canvas.textContent).not.toContain("Updated from disk.");

  // 3. Once composition ends without a local edit, the deferred external reload applies cleanly
  //    even when the original document contained noncanonical Markdown (~~~ fence) and different frontmatter.
  canvas.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: "" }));
  await expect.poll(() => canvas.textContent ?? "").toContain("Updated from disk.");

  // 4. If an external reload with new frontmatter arrives mid-composition and the user commits a local edit,
  //    the local edit wins AND keeps the applied frontmatter ("Disk Title"), not the unapplied incoming one.
  const paragraph = canvas.querySelector<HTMLElement>("p")!;
  await userEvent.click(paragraph);
  canvas.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true, data: "가" }));
  await renderDoc("---\ntitle: Unapplied Incoming Title\n---\n# Notes\n\nStale disk overwrite.\n", false);
  expect(canvas.textContent).not.toContain("Stale disk overwrite.");
  document.execCommand("insertText", false, " 가");
  canvas.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: "가" }));
  await expect.poll(() => onChange.mock.calls.at(-1)?.[0] ?? "").toContain("가");
  const emitted = onChange.mock.calls.at(-1)?.[0] ?? "";
  expect(emitted).toContain("title: Disk Title");
  expect(emitted).not.toContain("title: Unapplied Incoming Title");
  expect(canvas.textContent).not.toContain("Stale disk overwrite.");

  // 5. After that local edit is saved (isDirty=false, contents=emitted), a subsequent external reload
  //    arriving during a new cancelled composition must still apply cleanly (baseline advances on save/compositionstart).
  await renderDoc(emitted, false);
  canvas.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true, data: "나" }));
  await renderDoc("---\ntitle: Post-Save Disk Title\n---\n# Notes\n\nReloaded after save.\n", false);
  expect(canvas.textContent).not.toContain("Reloaded after save.");
  canvas.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: "" }));
  await expect.poll(() => canvas.textContent ?? "").toContain("Reloaded after save.");

  // 6. Outside composition, Mod+S saves normally.
  const normalSave = new KeyboardEvent("keydown", {
    key: "s",
    code: "KeyS",
    metaKey: true,
    bubbles: true,
    cancelable: true,
  });
  canvas.dispatchEvent(normalSave);
  expect(normalSave.defaultPrevented).toBe(true);
  expect(onSaveNow).toHaveBeenCalledTimes(1);
});
