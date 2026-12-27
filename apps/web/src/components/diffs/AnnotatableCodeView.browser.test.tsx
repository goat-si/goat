// A line comment being written stays while the diff panel is closed, on another tab or loading again.
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { useComposerDraftStore } from "../../composerDraftStore";
import { HostClient } from "../../host/client.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import { OfflineTransport } from "../../host/transport.ts";
import { buildFileDiffRenderKey, getRenderablePatch, resolveFileDiffPath } from "../../lib/diffRendering";
import { V1Boundary } from "../../V1Boundary.tsx";
import { AnnotatableCodeView } from "./AnnotatableCodeView";

vi.setConfig({ testTimeout: 60_000, expect: { poll: { timeout: 20_000 } } });

const patchOf = (path: string, line: string) =>
  `diff --git a/${path} b/${path}\n--- a/${path}\n+++ b/${path}\n@@ -1,2 +1,2 @@\n-const a = 1;\n+${line}\n const c = 4;\n`;

function filesOf(patch: string) {
  const rendered = getRenderablePatch(patch, "kept-comment:" + patch.length);
  if (rendered?.kind !== "files") throw new Error("expected files");
  return rendered.files.map((fileDiff) => ({
    fileDiff, filePath: resolveFileDiffPath(fileDiff), fileKey: buildFileDiffRenderKey(fileDiff), fileVersion: 1, collapsed: false,
  }));
}

let end = () => {};
afterEach(() => end());

function mount() {
  const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  const row = document.createElement("div");
  row.style.cssText = "width:800px;height:500px";
  document.body.append(row);
  const root = createRoot(row);
  end = () => { act(() => root.unmount()); client.close(); row.remove(); };
  const show = (node: ReactNode) => act(async () => root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary style={{ height: "100%" }}>{node}</V1Boundary></HostProvider>,
  ));
  return { row, show };
}

const target = (thread: string) => scopeThreadRef("env" as EnvironmentId, thread as ThreadId);
const view = (thread: string, files: ReturnType<typeof filesOf>, pending: ReadonlyArray<ReturnType<typeof filesOf>[number]["fileDiff"]> = []) => (
  <AnnotatableCodeView codeViewKey="k" files={files} pendingFiles={pending} sectionId="branch" sectionTitle="Branch"
    composerDraftTarget={target(thread)} className="h-full overflow-auto" options={{ diffStyle: "unified" }}
    renderHeaderFilenameSuffix={() => null} renderHeaderPrefix={() => null} onRevealSearchMatch={() => {}} />
);

async function comment(row: HTMLElement, text: string) {
  const gutter = () => row.querySelector("diffs-container")?.shadowRoot?.querySelector<HTMLElement>('[data-column-number="1"][data-line-type="change-addition"]') ?? null;
  await expect.poll(gutter).not.toBeNull();
  const rect = gutter()!.getBoundingClientRect();
  const at = { bubbles: true, composed: true, clientX: rect.x + 4, clientY: rect.y + 4, pointerId: 1, pointerType: "mouse", button: 0 };
  gutter()!.dispatchEvent(new PointerEvent("pointermove", at));
  const add = () => row.querySelector("diffs-container")?.shadowRoot?.querySelector<HTMLElement>("[data-utility-button]") ?? null;
  await expect.poll(add).not.toBeNull();
  add()!.dispatchEvent(new PointerEvent("pointerdown", at));
  document.dispatchEvent(new PointerEvent("pointerup", at));
  if (text) await page.getByRole("textbox", { name: /Comment on lines/ }).fill(text);
}
const box = () => page.getByRole("textbox", { name: /Comment on lines/ });

it("keeps the comment over an empty list and a closed panel, for its own thread only", async () => {
  const { row, show } = mount();
  const files = filesOf(patchOf("src/a.ts", "const a = 2;"));
  await show(view("t-1", files));
  await comment(row, "Why two?");
  await show(view("t-1", []));
  await show(view("t-1", files));
  await expect.element(box()).toHaveValue("Why two?");
  await show(null);
  await show(view("t-2", files));
  await expect.poll(() => row.querySelector("diffs-container")).not.toBeNull();
  expect(row.querySelector("textarea")).toBeNull();
  await show(null);
  await show(view("t-1", files));
  await expect.element(box()).toHaveValue("Why two?");
  await page.getByRole("button", { name: "Comment", exact: true }).click();
  expect(useComposerDraftStore.getState().getComposerDraft(target("t-1"))?.reviewComments?.map((c) => c.text)).toEqual(["Why two?"]);
  await show(null);
  await show(view("t-1", files));
  await expect.poll(() => row.querySelector("diffs-container")).not.toBeNull();
  expect(row.querySelector("textarea")).toBeNull();
});

it("asks for a new line when the commented lines changed, and drops the text only on discard", async () => {
  const { row, show } = mount();
  await show(view("t-3", filesOf(patchOf("src/a.ts", "const a = 2;"))));
  await comment(row, "Why two?");
  const newer = filesOf(patchOf("src/a.ts", "const a = 30;"));
  await show(view("t-3", newer));
  await expect.element(page.getByText("Select a current line for this draft.")).toBeVisible();
  await expect.element(page.getByText("Why two?")).toBeVisible();
  await comment(row, "");
  await expect.element(box()).toHaveValue("Why two?");
  // Another file altogether: still there until it is thrown away.
  await show(view("t-3", filesOf(patchOf("src/other.ts", "const z = 1;"))));
  await expect.element(page.getByText("Why two?")).toBeVisible();
  await page.getByRole("button", { name: "Discard draft" }).click();
  await expect.poll(() => row.textContent?.includes("Why two?")).toBe(false);
});

it("keeps the comment while its file is still loading, also when other files are there already", async () => {
  const { row, show } = mount();
  const files = filesOf(patchOf("src/a.ts", "const a = 2;"));
  await show(view("t-5", files));
  await comment(row, "Why two?");
  const others = filesOf(patchOf("src/other.ts", "const z = 1;"));
  await show(view("t-5", others, files.map((file) => file.fileDiff)));
  await expect.poll(() => row.querySelector("diffs-container")).not.toBeNull();
  // Not known yet is not gone: nothing asks for a new line.
  expect(row.textContent).not.toContain("Select a current line for this draft.");
  await show(view("t-5", files));
  await expect.element(box()).toHaveValue("Why two?");
});
