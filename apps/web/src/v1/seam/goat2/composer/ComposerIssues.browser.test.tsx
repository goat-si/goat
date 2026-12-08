import { useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { page } from "vitest/browser";
import { afterEach, expect, it } from "vitest";
import { ComposerPromptEditor, type ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { ComposerTriggerMenu } from "./ComposerTriggerMenu.tsx";
import { useComposerTriggers } from "./useComposerTriggers.ts";

let cleanup: (() => void) | undefined;
afterEach(() => { cleanup?.(); cleanup = undefined; });

it("finds an issue in the # picker and inserts its issue link", async () => {
  const issue = { number: 72, title: "Fix search", url: "https://github.com/acme/repo/issues/72", state: "open" as const };
  const port = {
    async listPullRequests() { return { host: "github.com", repository: "acme/repo", items: [], hasMore: false }; },
    async getPullRequest() { throw new Error("not found"); },
    async searchIssues() { return { items: [issue], hasMore: false, incomplete: false }; },
  };
  const host = document.createElement("div"); document.body.append(host);
  const root = createRoot(host); cleanup = () => { root.unmount(); host.remove(); };
  function Screen() {
    const [value, setValue] = useState("");
    const editor = useRef<ComposerEditorHandle | null>(null);
    const triggers = useComposerTriggers({ cwd: "/repo", threadId: null, sideChatAvailable: false, canFork: false, editorRef: editor, pullRequestPort: port });
    return <><ComposerTriggerMenu open={triggers.open} triggerKind={triggers.trigger?.kind ?? null} items={triggers.items} highlightedIndex={triggers.highlightedIndex} isLoading={triggers.isLoading} emptyMessage={triggers.emptyMessage} onHighlightIndex={triggers.setHighlightedIndex} onSelect={triggers.selectItem} onDismiss={triggers.dismiss} /><ComposerPromptEditor ref={editor} value={value} placeholder="Message" sendShortcut="enter" onChange={setValue} onSubmit={() => {}} onTriggerEvent={triggers.onTriggerEvent} onEditorKeyDown={triggers.onEditorKeyDown} /><output data-testid="value">{value}</output></>;
  }
  root.render(<Screen />);
  await page.getByRole("textbox").fill("#72");
  await expect.element(page.getByText("#72 Fix search")).toBeVisible();
  await page.getByText("#72 Fix search").click();
  await expect.element(page.getByTestId("value")).toHaveTextContent("[#72 Fix search](https://github.com/acme/repo/issues/72)");
});
