// Screenshots of the composer's queue banner with a host wake (a pull request watch update) and a board wake shown as
// compact notice rows next to a person's message, in light and dark, with the app's tokens.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { page } from "vitest/browser";
import type { QueuedInput } from "@goat2/contracts-rs";
import { ComposerQueuedMessages } from "./ComposerQueuedMessages";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const QUEUED: QueuedInput[] = [
  {
    inputId: "wake",
    text: "Updates on 3 pull requests GOAT is watching for you, oldest first: #4301 checks passed, #4302 1 new comment, #4303 was merged",
    mode: "followup",
    source: { kind: "system" },
  },
  {
    inputId: "board",
    text: "[board wake] Your board.wait on board brd_thr_4f2a has a matching event after seq 12. Read it with board.read.",
    mode: "followup",
    source: { kind: "system" },
    creationSource: "server",
  },
  { inputId: "agent", text: "Rebase onto goat2 and push again", mode: "followup", source: { kind: "system" }, createdBy: "agent", senderThreadId: "thr_parent" },
  { inputId: "person", text: "Also update the changelog when you are done", mode: "followup", source: { kind: "user" } },
];

for (const theme of ["light", "dark"] as const) {
  it(theme + ": a host wake is a compact notice row", async () => {
    await page.viewport(900, 400);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    const host = document.createElement("div");
    host.setAttribute("data-v1", "");
    host.style.cssText = "width:720px;padding:24px;background:var(--goat2-canvas)";
    document.body.append(host);
    const root = createRoot(host);
    try {
      await act(async () =>
        root.render(<ComposerQueuedMessages queued={QUEUED} threadId="t" running run={async () => ({ ok: true }) as never} edit={() => {}} />),
      );
      const notice = host.querySelector('[data-queued-row-kind="system"]');
      expect(notice?.textContent).toContain("Updates on 3 pull requests");
      expect(notice?.querySelector('[aria-label="Edit queued message"], [aria-label="Reorder queued message (arrow keys)"]')).toBeNull();
      const board = host.querySelectorAll('[data-queued-row-kind="system"]')[1];
      expect(board?.textContent).toBe("Board update");
      expect(host.textContent).not.toContain("[board wake]");
      expect(host.querySelectorAll('[data-queued-row-kind="user"]')).toHaveLength(2);
      await page.screenshot({ element: host, path: "../../../../.vitest/queued-system-notice-" + theme + ".png" });
    } finally {
      act(() => root.unmount());
      host.remove();
    }
  });
}
