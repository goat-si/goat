import { useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { page, userEvent } from "vitest/browser";
import { afterEach, expect, it, vi } from "vitest";
import { V1Boundary } from "../V1Boundary.tsx";
import { ComposerPromptEditor, type ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { ComposerTriggerMenu } from "./ComposerTriggerMenu.tsx";
import { useComposerTriggers } from "./useComposerTriggers.ts";

let cleanup: (() => void) | undefined;
afterEach(() => { cleanup?.(); cleanup = undefined; });

it("lets an unclaimed Escape reach the workspace shortcut from the rich editor", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const onKeyDown = vi.fn((event: KeyboardEvent) => event.defaultPrevented);
  window.addEventListener("keydown", onKeyDown);
  cleanup = () => {
    window.removeEventListener("keydown", onKeyDown);
    root.unmount();
    host.remove();
  };
  root.render(<ComposerPromptEditor value="draft" placeholder="Message" sendShortcut="enter" onChange={() => {}} onSubmit={() => {}} />);

  await page.getByRole("textbox").click();
  await userEvent.keyboard("{Escape}");
  expect(onKeyDown).toHaveBeenCalledOnce();
  expect(onKeyDown).toHaveReturnedWith(false);
});

it("finds an issue in the # picker and inserts its issue link", async () => {
  const issue = { host: "github.com", repository: "acme/repo", number: 72, title: "Fix search", url: "https://github.com/acme/repo/issues/72", state: "open" as const, stateReason: null, body: "", commentCount: 0, author: null, labels: [], assignees: [] };
  const port = {
    async listPullRequests() { return { scopeId: "repo", host: "github.com", repository: "acme/repo", items: [], truncated: false, continues: false }; },
    async getPullRequest() { throw new Error("not found"); },
    async searchIssues() { return { items: [], hasMore: false, incomplete: false }; },
    getIssue: vi.fn(async () => issue),
  };
  const host = document.createElement("div"); host.style.marginTop = "400px"; document.body.append(host);
  const root = createRoot(host); cleanup = () => { root.unmount(); host.remove(); document.querySelectorAll("body > [data-v1-portal]").forEach((el) => el.remove()); };
  function Screen() {
    const [value, setValue] = useState("");
    const editor = useRef<ComposerEditorHandle | null>(null);
    const triggers = useComposerTriggers({ cwd: "/repo", threadId: null, sideChatAvailable: false, canFork: false, editorRef: editor, pullRequestPort: port });
    return <V1Boundary><form data-chat-composer-form="true"><ComposerTriggerMenu open={triggers.open} triggerKind={triggers.trigger?.kind ?? null} items={triggers.items} highlightedIndex={triggers.highlightedIndex} isLoading={triggers.isLoading} emptyMessage={triggers.emptyMessage} onHighlightIndex={triggers.setHighlightedIndex} onSelect={triggers.selectItem} onDismiss={triggers.dismiss} /><ComposerPromptEditor ref={editor} value={value} placeholder="Message" sendShortcut="enter" onChange={setValue} onSubmit={() => {}} onTriggerEvent={triggers.onTriggerEvent} onEditorKeyDown={triggers.onEditorKeyDown} /><output data-testid="value">{value}</output></form></V1Boundary>;
  }
  root.render(<Screen />);
  await page.getByRole("textbox").fill("#72");
  await expect.element(page.getByText("#72 Fix search")).toBeVisible();
  expect(port.getIssue).toHaveBeenCalledWith(expect.objectContaining({ issue: { host: "github.com", repository: "acme/repo", number: 72 } }));
  await page.getByText("#72 Fix search").click();
  await expect.element(page.getByTestId("value")).toHaveTextContent("[#72 Fix search](https://github.com/acme/repo/issues/72)");
});
