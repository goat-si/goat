// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../../i18n/index.ts";
import ko from "../../i18n/translations/ko.ts";
import ja from "../../i18n/translations/ja.ts";
import { ComposerStashBadge } from "../../composer/ComposerStashControls.tsx";
import { LargePasteStrip } from "../../composer/LargePasteStrip.tsx";
import { OutputLoadError, OUTPUT_NOT_KEPT } from "./OutputLoadError.tsx";
import { CodeCellApprovalContext } from "../../requests/CodeCellApprovalContext.tsx";
import { CheckpointRollbackButton } from "./CheckpointRollbackButton.tsx";
import { UserVideoAttachment } from "./UserVideoAttachment.tsx";
import { UserMessageContextReferenceChip } from "./UserMessageContextChips.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root;
let container: HTMLDivElement;
const catalog = (data: object, key: string) => (data as Record<string, string>)[key]!;
const mount = (element: React.ReactElement) => act(() => root.render(element));
beforeEach(async () => {
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  setWebLocaleForTest(null);
});

it("localizes an output failure in Korean", () => {
  mount(<OutputLoadError error="oops" />);
  expect(container.textContent).toBe(catalog(ko, "chat.outputLoadError").replace("{error}", "oops"));
});
it("localizes a missing video in Korean", () => {
  mount(<UserVideoAttachment file={{ id: "a", name: "clip.mp4", mimeType: "video/mp4", downloadable: false } as never} />);
  expect(container.textContent).toContain(catalog(ko, "chat.videoUnavailable"));
});
it("localizes the collapsed paste list in Korean and Japanese", async () => {
  const paste = { id: "a", label: "sample", text: "text", byteLength: 4, lineCount: 1, createdAt: "" };
  const element = <LargePasteStrip pastes={[paste as unknown as React.ComponentProps<typeof LargePasteStrip>["pastes"][number]]} onRemove={() => {}} />;
  mount(element);
  expect(container.querySelector("[role=list]")?.getAttribute("aria-label")).toBe(catalog(ko, "composer.collapsedPastedText"));
  await loadWebLocale("ja");
  act(() => setWebLocaleForTest("ja"));
  expect(container.querySelector("[role=list]")?.getAttribute("aria-label")).toBe(catalog(ja, "composer.collapsedPastedText"));
});
it("localizes the stash badge in Korean", () => {
  mount(<ComposerStashBadge count={1} menuOpen={false} onToggleMenu={() => {}} />);
  expect(container.textContent).toContain(catalog(ko, "composer.stash"));
});
it("localizes a capability chip in Korean", () => {
  mount(<UserMessageContextReferenceChip record={{ kind: "capability", capability: "browser", contextId: "x", label: "Browser" } as never} onExpandImage={() => {}} onExpandVideo={() => {}} onOpenFile={() => {}} />);
  expect(container.querySelector("[data-capability-reference]")?.getAttribute("aria-label")).toBe(catalog(ko, "chat.capabilityLabel").replace("{label}", ko["settings.skillsMcp.builtin.browser.label"]));
});

it("localizes code approval details in Korean", () => {
  mount(<CodeCellApprovalContext threadId="t" meta={{ cellId: "c", lineageId: "l", blockedStep: 0, blockedPath: "worktree.list", blockedLine: 3, blockedArgsSummary: "{}", completedSteps: [], scriptBlobId: "b" }} />);
  expect(container.querySelector("[data-code-cell-approval-context]")?.getAttribute("aria-label")).toBe(catalog(ko, "codeCell.approvalDetails"));
});
it("localizes unavailable output in Korean", () => {
  mount(<OutputLoadError error={OUTPUT_NOT_KEPT} />);
  expect(container.textContent).toBe(catalog(ko, "chat.outputNotKept"));
});
it("localizes the rollback action in Korean", () => {
  mount(<CheckpointRollbackButton ready sourceThreadId={undefined} onRollback={() => {}} />);
  expect(container.textContent).toContain(catalog(ko, "chat.rollBack"));
});
it("localizes the stash badge accessible name in Korean", () => {
  mount(<ComposerStashBadge count={1} menuOpen={false} onToggleMenu={() => {}} />);
  expect(container.querySelector("[data-prompt-stash-badge]")?.getAttribute("aria-label")).toBe(catalog(ko, "composer.stashOpenOne")?.replace("{count}", "1"));
});
