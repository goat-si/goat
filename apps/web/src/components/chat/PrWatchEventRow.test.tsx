// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { TimelineRowActivityCtx, TimelineRowCtx, type TimelineRow, type TimelineRowSharedState } from "./timelineRowContext.ts";
import { UserMessageRow } from "./TimelineUserMessageRow.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

// The exact texts goat2-host-core core/pr_watch.rs and core/pr_watch/batch.rs send.
const url = (n: number) => `https://github.com/goat-si/goat/pull/${n}`;
const merged = (n: number) => `Pull request #${n} (${url(n)}) was merged, so GOAT stopped watching it.`;
const BATCH_NOTE =
  "Look into each item and act on it as your task requires. These PRs stay linked and watched, so do not link, watch, or list them again. End your turn when you are done, and GOAT wakes you on the next change. When you hand the work back to the user, call goat_pull_request_unwatch for each watched PR first so the thread returns to their inbox.";
const PROGRESS_NOTE =
  "Look into each item and act on it as your task requires. This PR stays linked and watched, so do not link, watch, or list it again. End your turn when you are done, and GOAT wakes you on the next change. When you hand the work back to the user, call goat_pull_request_unwatch first so the thread returns to their inbox.";
const batch = (parts: string[]) =>
  `Updates on ${parts.length} pull requests GOAT is watching for you, oldest first:\n\n${parts.join("\n\n")}\n\n${BATCH_NOTE}`;
const update = (n: number, lines: string[]) =>
  `Update on pull request #${n} (${url(n)}), which GOAT is watching for you:\n${lines.join("\n")}\n\n${PROGRESS_NOTE}`;

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

function renderMessage(text: string, createdBy: "system" | "user" = "system") {
  const row = {
    kind: "message",
    id: "m1",
    createdAt: "2026-12-10T00:02:00.000Z",
    message: { id: "m1", role: "user", text, createdBy, createdAt: "2026-12-10T00:02:00.000Z", inputIntent: "steer", streaming: false },
  } as unknown as Extract<TimelineRow, { kind: "message" }>;
  const ctx = { timestampFormat: "24-hour", workflowOpening: null } as unknown as TimelineRowSharedState;
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(
    <TimelineRowCtx value={ctx}>
      <TimelineRowActivityCtx value={{
        isWorking: false, isCompacting: false, isRevertingCheckpoint: false, activeTurnInProgress: false,
        awaitingUser: false, isPreparingWorktree: false, providerStartingLabel: null, latestRunId: null,
        liveAnswerPreview: null, backgroundWorktreeSetup: null,
      }}>
        <UserMessageRow row={row} />
      </TimelineRowActivityCtx>
    </TimelineRowCtx>,
  ));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

function toggle(host: HTMLElement) {
  const button = host.querySelector<HTMLElement>('[data-pr-watch-wake] [role="button"]');
  expect(button).not.toBeNull();
  act(() => button!.click());
  return button!;
}

describe("PrWatchEventRow", () => {
  it("folds a batch of merged pull requests into one line, never a user bubble or the agent's instructions", () => {
    const host = renderMessage(batch([4833, 4844, 4849, 4854].map(merged)));
    const row = host.querySelector("[data-pr-watch-wake]");
    expect(row).not.toBeNull();
    expect(host.querySelector('[data-user-message-attribution="pr-watch"]')).not.toBeNull();
    expect(host.querySelector(".bg-message")).toBeNull();
    expect(host.textContent).toContain("4 PR updates · Merged #4833, #4844, #4849, #4854");
    expect(host.textContent).not.toContain("Steer");
    expect(host.textContent).not.toContain("Look into each item");
    expect(host.querySelector("[data-pr-watch-items]")).toBeNull();
  });

  it("opens to each pull request as one link with its status, still without the instructions", () => {
    const host = renderMessage(batch([4833, 4844].map(merged)));
    expect(toggle(host).getAttribute("aria-expanded")).toBe("true");
    const links = [...host.querySelectorAll<HTMLAnchorElement>("[data-pr-watch-item] > div > a")];
    expect(links.map((link) => [link.textContent, link.getAttribute("href")])).toEqual([
      ["#4833", url(4833)],
      ["#4844", url(4844)],
    ]);
    // The link is one piece of text, never "(", the URL and ")" on lines of their own.
    expect(host.textContent).not.toContain("(");
    expect(host.textContent).not.toContain("https://");
    expect(host.textContent).not.toMatch(/Look into each item|hand the work back/);
  });

  it("names a single pull request's checks and lists failing checks with their links", () => {
    let host = renderMessage(update(4856, ["- All 25 checks passed on 1a2b3c4."]));
    expect(host.textContent).toContain("PR #4856 · All 25 checks passed");
    cleanup?.();
    host = renderMessage(update(7, ["- Checks failed on abcdef1:", "  - Rust / test (required) https://github.com/goat-si/goat/actions/runs/1"]));
    expect(host.textContent).toContain("PR #7 · 1 check failed");
    toggle(host);
    const failed = host.querySelector('[data-pr-watch-event="checks_failed"]');
    expect(failed?.textContent).toContain("Rust / test (required)");
    expect(failed?.querySelector("a")?.getAttribute("href")).toBe("https://github.com/goat-si/goat/actions/runs/1");
  });

  it("summarizes conflicts and a mixed batch", () => {
    let host = renderMessage(update(9, ["- The branch now conflicts with goat2."]));
    expect(host.textContent).toContain("PR #9 · Conflicts with goat2");
    cleanup?.();
    host = renderMessage(batch([...[1, 2, 3, 4, 5].map(merged), update(4856, ["- All 3 checks passed."]).replace(`\n\n${PROGRESS_NOTE}`, "")]));
    expect(host.textContent).toContain("6 PR updates · Merged (5), Checks passed #4856");
  });

  it("keeps a comment's own list inside the comment and out of the collapsed line", () => {
    const host = renderMessage(update(5, ["- 1 new comment:", "  - alice: Please fix:", "- the parser", "- the tests https://x.test/c1"]));
    expect(host.textContent).toContain("PR #5 · 1 new comment");
    expect(host.textContent).not.toContain("the parser");
    toggle(host);
    const comment = host.querySelector('[data-pr-watch-event="comment"]');
    expect(comment?.textContent).toContain("- the parser");
    expect(comment?.querySelector("a")?.getAttribute("href")).toBe("https://x.test/c1");
  });

  it("leaves a person's own message alone, even one that quotes the host's words exactly", () => {
    const host = renderMessage(merged(4833), "user");
    expect(host.querySelector("[data-pr-watch-wake]")).toBeNull();
    expect(host.textContent).toContain("was merged, so GOAT stopped watching it.");
  });

  it("leaves a person's message that mentions a pull request as their bubble", () => {
    const host = renderMessage("Please look at pull request #12");
    expect(host.querySelector("[data-pr-watch-wake]")).toBeNull();
    expect(host.textContent).toContain("Please look at pull request #12");
  });
});
