// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import type { LogLine } from "../host/wire.ts";
import { useBotPendingTimeline } from "./useBotPendingTimeline.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

type Input = Parameters<typeof useBotPendingTimeline>[0];
type Output = ReturnType<typeof useBotPendingTimeline>;

const entry = (id: string) => ({ clientRequestId: id, text: id, status: "failed", error: null, createdAt: "2026-12-23T00:00:00Z", target: { threadId: "t1" } }) as unknown as Input["botOutbox"][number];

function mount(over: Partial<Input> = {}) {
  let input: Input = {
    chatKey: "t1",
    hasThread: true,
    thread: { queued: [], steering: [], starting: [], acceptedClientRequestIds: new Set(["done"]) },
    view: { caughtUp: true, lines: [] },
    botOutbox: [entry("done"), entry("lost")],
    running: false,
    fenced: false,
    connection: "open",
    client: { discard: vi.fn() },
    onRetry: vi.fn(),
    copyOutboxToComposer: vi.fn(),
    ...over,
  };
  let output: Output | undefined;
  function Probe({ value }: { value: Input }) {
    output = useBotPendingTimeline(value);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  const update = (next: Partial<Input>): Output => {
    input = { ...input, ...next };
    act(() => root.render(<Probe value={input} />));
    if (!output) throw new Error("the probe did not render");
    return output;
  };
  return { update, unmount: () => act(() => root.unmount()) };
}

it("lists only unlogged sends, and their actions call the latest handlers", () => {
  const chat = mount();
  chat.update({});
  const onRetry = vi.fn();
  const { outbox, pending } = chat.update({ onRetry });
  expect(outbox.map((o) => o.clientRequestId)).toEqual(["lost"]);
  expect(pending.map((p) => p.id)).toEqual(["lost"]);
  pending[0]?.outbox?.onRetry?.();
  expect(onRetry).toHaveBeenCalledWith("lost");
  chat.unmount();
});

// Only the compiler caches here, as in the shipped app: the plain unit project has nothing to hold the arrays.
it("keeps pending while log lines arrive and the parent renders with new handlers", ({ task, skip }) => {
  if (task.file.projectName !== "unit-compiled") skip("React Compiler is off in this project");
  const chat = mount();
  const first = chat.update({});
  const line = { type: "run.started", runId: "r1", inputIds: [], seq: 1, at: "2026-12-23T00:00:00Z" } as unknown as LogLine;
  const next = chat.update({ view: { caughtUp: true, lines: [line] }, onRetry: vi.fn() });
  expect(next.pending).toBe(first.pending);
  expect(next.outbox).toBe(first.outbox);
  expect(chat.update({ running: true }).pending).not.toBe(first.pending);
  chat.unmount();
});

it("keeps pending on every render while a live steer is held out of the queue banner", ({ task, skip }) => {
  if (task.file.projectName !== "unit-compiled") skip("React Compiler is off in this project");
  const chat = mount({ running: true });
  chat.update({});
  const steer = { inputId: "i1", clientRequestId: "c1", hasClientRequestId: true, text: "steer", at: "2026-12-23T00:00:00Z", source: { kind: "user" }, phase: "accepted" };
  const thread = { queued: [steer], steering: [steer], starting: [], acceptedClientRequestIds: new Set<string>() } as unknown as Input["thread"];
  const held = chat.update({ thread });
  expect(held.queued).toEqual([]);
  expect(held.pending.map((p) => p.id)).toContain("c1");
  // A keystroke renders the chat again with nothing new for the timeline.
  expect(chat.update({ onRetry: vi.fn() }).pending).toBe(held.pending);
  chat.unmount();
});
