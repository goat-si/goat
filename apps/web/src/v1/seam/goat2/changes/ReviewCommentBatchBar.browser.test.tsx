import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { userEvent } from "vitest/browser";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import type { HostClient } from "../../../../host/client.ts";
import type { ReviewCommentContext } from "../../../reviewCommentContext.ts";
import { useComposerDraftStore } from "../../composerDraftStore.ts";
import { V1Boundary } from "../../V1Boundary.tsx";
import { ReviewCommentBatchBar } from "./ReviewCommentBatchBar.tsx";
import { threadCommentTarget } from "./threadReviewComments.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
vi.setConfig({ testTimeout: 90_000, expect: { poll: { timeout: 30_000 } } });

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const fn of cleanups.splice(0).reverse()) fn();
  document.body.innerHTML = "";
});

function makeComment(id: string, filePath: string, rangeLabel: string): ReviewCommentContext {
  return {
    id,
    sectionId: "turn:run-1",
    sectionTitle: "Turn 1",
    filePath,
    startIndex: 4,
    endIndex: 4,
    rangeLabel,
    text: `Fix ${id}`,
    diff: "+const value = 1;",
  };
}

function mountBar(props: {
  readonly threadId: string;
  readonly sendThreadId: string;
  readonly machine?: { readonly nodeId: string; readonly name: string } | null;
  readonly fenced?: boolean;
}) {
  const sendMessage = vi.fn();
  const fakeClient = { sendMessage, setDocumentHidden: vi.fn() } as unknown as HostClient;
  const host = document.createElement("div");
  document.body.append(host);
  const root: Root = createRoot(host);
  act(() => {
    root.render(
      <HostProvider value={{ client: fakeClient, now: () => new Date(), desktop: false, build: null }}>
        <V1Boundary>
          <ReviewCommentBatchBar {...props} />
        </V1Boundary>
      </HostProvider>,
    );
  });
  cleanups.push(() => {
    act(() => root.unmount());
    host.remove();
  });
  return { host, sendMessage };
}

describe("ReviewCommentBatchBar (Chromium)", () => {
  it("opens via DisclosureFold when comments arrive, sends batched payload with remote machine ref, and clears sent IDs", async () => {
    const threadId = "t-batch-send";
    const remoteMachine = { nodeId: "node-remote-1", name: "mac-studio" };
    const { host, sendMessage } = mountBar({
      threadId,
      sendThreadId: "remote-raw-id",
      machine: remoteMachine,
    });

    const fold = host.querySelector<HTMLElement>("[data-goat-disclosure]");
    expect(fold?.getAttribute("data-goat-disclosure")).toBe("closed");
    expect(host.querySelector("[data-changes-review-batch-bar]")).toBeNull();

    const store = useComposerDraftStore.getState();
    act(() => {
      store.addReviewComment(threadCommentTarget(threadId), makeComment("c1", "src/a.ts", "+4"));
      store.addReviewComment(threadCommentTarget(threadId), makeComment("c2", "src/b.ts", "+12"));
    });

    expect(fold?.getAttribute("data-goat-disclosure")).toBe("open");
    const countText = host.querySelector("[data-changes-review-batch-count]")?.textContent;
    expect(countText).toContain("2 line comments");
    expect(countText).toContain("2 files");

    const sendBtn = host.querySelector<HTMLButtonElement>("[data-changes-review-batch-send]");
    expect(sendBtn).not.toBeNull();
    await userEvent.click(sendBtn as HTMLButtonElement);

    expect(sendMessage).toHaveBeenCalledTimes(1);
    const [target, payload, mode] = sendMessage.mock.calls[0] ?? [];
    expect(target).toEqual({ threadId: "remote-raw-id", machine: remoteMachine });
    expect(mode).toBe("followup");
    expect(String(payload)).toContain("<review_comment");
    expect(String(payload)).toContain("Fix c1");
    expect(String(payload)).toContain("Fix c2");

    expect(
      useComposerDraftStore.getState().getComposerDraft(threadCommentTarget(threadId))?.reviewComments ?? [],
    ).toEqual([]);
  });

  it("requires 2-step confirmation to clear comments and disables send on fenced threads", async () => {
    const threadId = "t-batch-clear";
    const store = useComposerDraftStore.getState();
    store.addReviewComment(threadCommentTarget(threadId), makeComment("c1", "src/a.ts", "+4"));

    const { host, sendMessage } = mountBar({
      threadId,
      sendThreadId: threadId,
      fenced: true,
    });

    const sendBtn = host.querySelector<HTMLButtonElement>("[data-changes-review-batch-send]");
    expect(sendBtn?.disabled).toBe(true);

    // First click reveals Confirm / Cancel without clearing yet.
    const clearBtn = host.querySelector<HTMLButtonElement>("[data-changes-review-batch-clear]");
    await userEvent.click(clearBtn as HTMLButtonElement);
    expect(host.querySelector("[data-changes-review-batch-confirm-clear]")).not.toBeNull();
    expect(
      useComposerDraftStore.getState().getComposerDraft(threadCommentTarget(threadId))?.reviewComments.length,
    ).toBe(1);

    // Cancel keeps comments intact.
    await userEvent.click(
      host.querySelector<HTMLButtonElement>("[data-changes-review-batch-cancel-clear]") as HTMLButtonElement,
    );
    expect(host.querySelector("[data-changes-review-batch-clear]")).not.toBeNull();
    expect(
      useComposerDraftStore.getState().getComposerDraft(threadCommentTarget(threadId))?.reviewComments.length,
    ).toBe(1);

    // Clear -> Confirm clear removes them cleanly.
    await userEvent.click(
      host.querySelector<HTMLButtonElement>("[data-changes-review-batch-clear]") as HTMLButtonElement,
    );
    await userEvent.click(
      host.querySelector<HTMLButtonElement>("[data-changes-review-batch-confirm-clear]") as HTMLButtonElement,
    );
    expect(
      useComposerDraftStore.getState().getComposerDraft(threadCommentTarget(threadId))?.reviewComments ?? [],
    ).toEqual([]);
    expect(sendMessage).not.toHaveBeenCalled();
  });
});
