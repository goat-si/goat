// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { PreviewSessionCards, type PreviewCard } from "../preview-sessions/PreviewSessionStack.tsx";
import { noteBrowserOwner, reloadPersonHoldsForTests } from "./personHold.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

it.each(["person", "unknown"])("shows the browser picture when ownership is %s", async (owner) => {
  reloadPersonHoldsForTests();
  noteBrowserOwner({ type: "browser_tab_owner", subId: "s", threadId: "t-visibility", tabId: "tab-1", generation: 1, sequence: 1, owner });
  // An active card: ownership alone must not hide it (stopped cards are wiped for a different reason).
  const card: PreviewCard = { id: "card", threadId: "t-visibility", tabId: "tab-1", target: "example.test", thread: "Browser", status: "working", kind: "browser", image: "data:image/png;base64,AA==" };
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  try {
    await act(async () => root.render(<PreviewSessionCards cards={[card]} stopped={false} onStop={() => {}} onTakeOver={() => {}} onResume={() => {}} />));
    expect(container.querySelector("[data-browser-card-mask]")).toBeNull();
    expect(container.querySelector("img")).not.toBeNull();
  } finally {
    await act(async () => root.unmount());
    container.remove();
    reloadPersonHoldsForTests();
  }
});
