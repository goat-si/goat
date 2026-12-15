// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, expect, it, vi } from "vitest";
import type { QueuedInput } from "@goat2/contracts-rs";
import { QueuedMessages } from "./QueuedMessages.tsx";
import { setWebLocaleForTest } from "../i18n/index.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const child: QueuedInput = { inputId: "child", text: "Child result", mode: "followup", source: { kind: "child", threadId: "child-thread" } };
const human: QueuedInput = { inputId: "human", text: "Human message", mode: "followup", source: { kind: "user" } };
const container = document.createElement("div");
const root = createRoot(container);
afterEach(() => { act(() => root.render(null)); setWebLocaleForTest(null); });
beforeAll(async () => {
  await import("../composer/ComposerQueuedMessages.tsx");
  await act(async () => {
    root.render(<QueuedMessages queued={[human]} threadId="t" running run={vi.fn()} edit={() => {}} />);
    await Promise.resolve();
  });
  act(() => root.render(null));
});

it("protects child rows and shows the waiting hint when a child wake is queued", async () => {
  const run = vi.fn();
  await act(async () => { root.render(<QueuedMessages queued={[human]} threadId="t" running run={run} edit={() => {}} />); });
  expect(container.textContent).not.toContain("Runs after child task results");
  await act(async () => { root.render(<QueuedMessages queued={[human, child, { ...human, inputId: "later" }]} threadId="t" running run={run} edit={() => {}} />); });
  expect(container.textContent?.match(/Runs after child task results/g)).toHaveLength(2);
  const childRow = [...container.querySelectorAll("div")].find((node) => node.textContent === "Child result");
  expect(childRow?.querySelector('[role="button"], button')).toBeNull();
  expect(container.querySelectorAll('[aria-label="Delete queued message"]')).toHaveLength(2);
  await act(async () => {
    setWebLocaleForTest("ko");
    root.render(<QueuedMessages queued={[human, child]} threadId="t" running run={run} edit={() => {}} />);
  });
  expect(container.textContent).toContain("하위 작업 결과 처리 후 실행");
});

it("leaves a refused steer queued until the user clicks next turn", async () => {
  const run = vi.fn().mockResolvedValueOnce({ ok: false, error: { reason: "steer_refused" } }).mockResolvedValueOnce({ ok: true });
  await act(async () => { root.render(<QueuedMessages queued={[human]} threadId="t" running run={run} edit={() => {}} />); });
  await act(async () => { (container.querySelector('[aria-label="Steer now"]') as HTMLElement).click(); });
  expect(container.textContent).toContain("The active run may be stopping; this message stays queued.");
  expect(run).toHaveBeenCalledTimes(1);
  const next = [...container.querySelectorAll("button")].find((button) => button.textContent === "Send on next turn");
  expect(next).toBeDefined();
  await act(async () => { next!.click(); });
  expect(run).toHaveBeenLastCalledWith({ type: "resume_queue", threadId: "t" });
});

it("offers Send now on the first human row when a child wake leads a stopped queue", async () => {
  const run = vi.fn().mockResolvedValue({ ok: true });
  await act(async () => { root.render(<QueuedMessages queued={[child, human]} threadId="t" running={false} run={run} edit={() => {}} />); });
  const sendNow = container.querySelector('[aria-label="Send now (the queue resumes from the first message)"]') as HTMLElement | null;
  expect(sendNow).not.toBeNull();
  await act(async () => { sendNow!.click(); });
  expect(run).toHaveBeenCalledWith({ type: "resume_queue", threadId: "t" });
});

it("allows human-only arrow reorder [h1,h2,c]->[h2,h1,c] while blocking crossing a child wake", async () => {
  const run = vi.fn().mockResolvedValue({ ok: true });
  const h1: QueuedInput = { ...human, inputId: "h1", text: "First" };
  const h2: QueuedInput = { ...human, inputId: "h2", text: "Second" };
  await act(async () => { root.render(<QueuedMessages queued={[h1, h2, child]} threadId="t" running run={run} edit={() => {}} />); });
  const grips = [...container.querySelectorAll('[aria-label="Reorder queued message (arrow keys)"]')] as HTMLElement[];
  expect(grips).toHaveLength(2);
  // h2 ArrowDown toward child is blocked (no command sent).
  await act(async () => { grips[1]!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true })); });
  expect(run).not.toHaveBeenCalled();
  // h2 ArrowUp swaps with h1 -> [h2, h1, child].
  await act(async () => { grips[1]!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true })); });
  expect(run).toHaveBeenCalledWith({ type: "reorder_queued", threadId: "t", inputIds: ["h2", "h1", "child"] });
});

it("renders as an attached ComposerBanner surface with collapse toggle and editing Cancel state", async () => {
  const run = vi.fn().mockResolvedValue({ ok: true });
  const onCancelEdit = vi.fn();
  const h1: QueuedInput = { ...human, inputId: "h1", text: "First" };
  const h2: QueuedInput = { ...human, inputId: "h2", text: "Second" };
  await act(async () => {
    root.render(
      <QueuedMessages
        queued={[h1, h2]}
        threadId="t"
        running
        run={run}
        edit={() => {}}
        editingInputId="h2"
        onCancelEdit={onCancelEdit}
      />,
    );
  });
  const surface = container.querySelector<HTMLElement>('[data-composer-banner-surface="attached"]');
  expect(surface).not.toBeNull();
  expect(surface?.getAttribute("data-composer-queued-messages")).toBe("true");
  expect(surface?.closest('[data-slot="composer-banner-attachment"]')).not.toBeNull();

  const editingRow = container.querySelector<HTMLElement>('li[aria-current="true"]');
  expect(editingRow?.textContent).toContain("Second");
  const cancelBtn = container.querySelector<HTMLButtonElement>('[aria-label="Cancel editing queued message"]');
  expect(cancelBtn).not.toBeNull();
  await act(async () => { cancelBtn!.click(); });
  expect(onCancelEdit).toHaveBeenCalledTimes(1);

  const toggle = container.querySelector<HTMLButtonElement>('[aria-label="Collapse queued messages"]');
  expect(toggle?.getAttribute("aria-expanded")).toBe("true");
  await act(async () => { toggle!.click(); });
  expect(container.querySelector('[aria-label="Expand queued messages"]')?.getAttribute("aria-expanded")).toBe("false");
});

it("shows a host wake as a compact notice with Steer now and Remove, and keeps an agent's system send a full row", async () => {
  const run = vi.fn().mockResolvedValue({ ok: true });
  const wake: QueuedInput = { inputId: "wake", text: "Updates on 3 pull requests GOAT is watching for you, oldest first:", mode: "followup", source: { kind: "system" } };
  const agent: QueuedInput = { inputId: "agent", text: "Agent instruction", mode: "followup", source: { kind: "system" }, createdBy: "agent", senderThreadId: "parent" };
  await act(async () => { root.render(<QueuedMessages queued={[wake, agent]} threadId="t" running run={run} edit={() => {}} />); });
  const notice = container.querySelector('[data-queued-row-kind="system"]') as HTMLElement;
  expect(notice.textContent).toContain("Updates on 3 pull requests");
  expect(notice.querySelector('[aria-label="Edit queued message"], [aria-label="Reorder queued message (arrow keys)"]')).toBeNull();
  expect(container.querySelectorAll('[data-queued-row-kind="user"]')).toHaveLength(1);
  await act(async () => { (notice.querySelector('[aria-label="Steer now"]') as HTMLElement).click(); });
  expect(run).toHaveBeenCalledWith({ type: "promote_to_steer", threadId: "t", inputId: "wake" });
  await act(async () => { (notice.querySelector('[aria-label="Delete queued message"]') as HTMLElement).click(); });
  expect(run).toHaveBeenCalledWith({ type: "cancel_queued", threadId: "t", inputId: "wake" });
});

it("shows a queued board wake as a calm Board update notice without the machine prompt, Edit or Steer", async () => {
  const run = vi.fn().mockResolvedValue({ ok: true });
  const board: QueuedInput = { inputId: "board", text: "[board wake] Your board.wait on board brd_thr_abc123 has a matching event after seq 7. Read it with board.read.", mode: "followup", source: { kind: "system" }, creationSource: "server" };
  await act(async () => { root.render(<QueuedMessages queued={[board]} threadId="t" running run={run} edit={() => {}} />); });
  const notice = container.querySelector('[data-queued-row-kind="system"]') as HTMLElement;
  expect(notice.textContent).toContain("Board update");
  expect(container.textContent).not.toMatch(/\[board wake\]|brd_thr_|board\.read/);
  expect(notice.querySelector('[aria-label="Steer now"], [aria-label="Edit queued message"]')).toBeNull();
  await act(async () => { (notice.querySelector('[aria-label="Delete queued message"]') as HTMLElement).click(); });
  expect(run).toHaveBeenCalledWith({ type: "cancel_queued", threadId: "t", inputId: "board" });
  await act(async () => { setWebLocaleForTest("ko"); root.render(<QueuedMessages queued={[board]} threadId="t" running={false} run={run} edit={() => {}} />); });
  expect(container.textContent).toContain("보드 업데이트");
  expect(container.querySelector('[aria-label="지금 보내기 (대기열은 첫 메시지부터 다시 보내요)"]')).not.toBeNull();
  // An agent's system send with the same text is its own message, so it keeps its full row and text.
  await act(async () => { setWebLocaleForTest(null); root.render(<QueuedMessages queued={[{ ...board, createdBy: "agent", senderThreadId: "parent" }]} threadId="t" running run={run} edit={() => {}} />); });
  expect(container.querySelector('[data-queued-row-kind="user"]')?.textContent).toContain("[board wake] Your board.wait");
});

it("hides Steer now on a host wake when the running turn cannot take a steer, and shows the host's refusal", async () => {
  const wake: QueuedInput = { inputId: "wake", text: "Check goat-si/goat Full CI run", mode: "followup", source: { kind: "system" } };
  await act(async () => { root.render(<QueuedMessages queued={[wake]} threadId="t" running canPromoteToSteer={false} run={vi.fn()} edit={() => {}} />); });
  expect(container.querySelector('[aria-label="Steer now"]')).toBeNull();
  const run = vi.fn().mockResolvedValue({ ok: false, error: { reason: "steer_refused", message: "the active run is stopping; the message stays queued" } });
  await act(async () => { root.render(<QueuedMessages queued={[wake]} threadId="t" running run={run} edit={() => {}} />); });
  await act(async () => { (container.querySelector('[aria-label="Steer now"]') as HTMLElement).click(); });
  expect(container.querySelector('[data-queued-row-kind="system"] [role="status"]')?.textContent).toContain("the active run is stopping");
});

it("toggles Hold/Resume with expectedQueueRevision CAS, shows Held badge, avoids nested buttons, and resyncs on queue_revision_mismatch", async () => {
  const run = vi
    .fn()
    .mockResolvedValueOnce({
      ok: true,
      value: { threadId: "t", queueState: { threadId: "t", queueRevision: 5, held: true, items: [human] } },
    })
    .mockResolvedValueOnce({
      ok: false,
      error: {
        code: "conflict",
        reason: "queue_revision_mismatch",
        message: "stale revision",
        retryable: true,
        details: { expectedQueueRevision: 5, currentQueueRevision: 8 },
      },
    })
    .mockResolvedValueOnce({
      ok: true,
      value: { threadId: "t", queueState: { threadId: "t", queueRevision: 8, held: false, items: [human] } },
    });

  await act(async () => {
    root.render(
      <QueuedMessages
        queued={[human]}
        threadId="t"
        running
        queueHeld={false}
        queueRevision={4}
        run={run}
        edit={() => {}}
      />,
    );
  });

  // Header must never nest interactive <button> inside <button>.
  for (const btn of container.querySelectorAll("button")) {
    expect(btn.parentElement?.closest("button")).toBeNull();
  }

  const holdToggle = container.querySelector<HTMLButtonElement>("[data-queue-hold-toggle]");
  expect(holdToggle?.textContent).toContain("Hold");
  expect(container.querySelector("[data-queue-held-badge]")).toBeNull();

  // Click Hold -> sends hold_queue with expectedQueueRevision: 4 and flips to Held badge + Resume.
  await act(async () => { holdToggle!.click(); });
  expect(run).toHaveBeenNthCalledWith(1, {
    type: "hold_queue",
    threadId: "t",
    held: true,
    expectedQueueRevision: 4,
  });
  expect(container.querySelector("[data-queue-held-badge]")?.textContent).toBe("Held");
  expect(container.querySelector<HTMLButtonElement>("[data-queue-hold-toggle]")?.textContent).toContain("Resume");

  // Delete fails with queue_revision_mismatch -> automatically sends list_queued to resync & shows conflict status.
  await act(async () => {
    (container.querySelector('[aria-label="Delete queued message"]') as HTMLElement).click();
  });
  expect(run).toHaveBeenNthCalledWith(2, {
    type: "cancel_queued",
    threadId: "t",
    inputId: "human",
    expectedQueueRevision: 5,
  });
  expect(run).toHaveBeenNthCalledWith(3, { type: "list_queued", threadId: "t" });
  expect(container.querySelector("[data-queue-cas-conflict]")?.textContent).toContain(
    "Queue changed elsewhere; refreshed to the latest order.",
  );

  // Clicking the right-hand count/chevron toggle collapses and re-expands the queue.
  const expandToggle = container.querySelector<HTMLButtonElement>("[data-queue-expand-toggle]");
  expect(expandToggle).not.toBeNull();
  expect(expandToggle?.getAttribute("aria-expanded")).toBe("true");
  await act(async () => { expandToggle!.click(); });
  expect(expandToggle?.getAttribute("aria-expanded")).toBe("false");
  await act(async () => { expandToggle!.click(); });
  expect(expandToggle?.getAttribute("aria-expanded")).toBe("true");

  // A newer host card revision (9 > 8) with queueHeld=true overrides stale local resyncedHeld (false).
  act(() =>
    root.render(
      <QueuedMessages
        queued={[human]}
        threadId="t"
        running
        queueHeld={true}
        queueRevision={9}
        run={run}
        edit={() => {}}
      />,
    ),
  );
  expect(container.querySelector("[data-queue-held-badge]")?.textContent).toBe("Held");
  expect(container.querySelector<HTMLButtonElement>("[data-queue-hold-toggle]")?.textContent).toContain("Resume");
});
