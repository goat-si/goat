// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { ComposerTriggerMenu } from "./ComposerTriggerMenu.tsx";
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
it("announces issue search before results arrive", () => {
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  try {
    act(() => root.render(<ComposerTriggerMenu open triggerKind="pull-request" items={[]} highlightedIndex={-1} isLoading={false} emptyMessage="" onHighlightIndex={() => {}} onSelect={() => {}} onDismiss={() => {}} {...{ issueSearchAvailable: true }} />));
    expect(document.querySelector('[role="listbox"]')?.getAttribute("aria-label")).toBe("Mention an issue or pull request");
  } finally { act(() => root.unmount()); host.remove(); }
});
