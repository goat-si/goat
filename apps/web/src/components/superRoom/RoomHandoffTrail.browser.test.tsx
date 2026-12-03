import { EnvironmentId, ThreadId, type SuperRoomView } from "@goat/contracts";
import { expect, it, vi } from "vite-plus/test";
import { render } from "../../../test/render";
import { RoomHandoffTrail } from "./RoomHandoffTrail";

it("follows original and result links and offers actions for the exact receiving member", async () => {
  const onChange = vi.fn();
  const onJump = vi.fn();
  const view = (delivery: SuperRoomView["deliveries"][number]) => (
    <RoomHandoffTrail
      sender="OpenCode"
      name={(handle) => handle}
      deliveries={[delivery]}
      status={{
        queued: "Queued",
        done: "Delivered",
        running: "Running",
        stopped: "Stopped",
        failed: "Failed",
        limited: "Limited",
      }}
      environmentId={EnvironmentId.make("local")}
      members={[]}
      disabled={false}
      onChange={onChange}
      onJump={onJump}
      onMention={() => {}}
    />
  );
  const queued = {
    seq: 11,
    rootSeq: 2,
    resultSeq: null,
    threadId: ThreadId.make("review-thread"),
    handle: "Codex",
    state: "queued" as const,
    tokens: null,
    detail: null,
    retryable: false,
    cancellableAttempt: 0,
  };
  await using screen = await render(view(queued));
  await screen.getByText("OpenCode → Codex · Queued").click();
  await screen.getByRole("button", { name: "Original request" }).click();
  expect(onJump).toHaveBeenCalledWith(2);
  await screen.getByRole("button", { name: "Cancel handoff" }).click();
  expect(onChange).toHaveBeenCalledWith({
    kind: "cancelHandoff",
    handle: "Codex",
    seq: 11,
    attempt: 0,
  });
  await screen.rerender(
    view({ ...queued, state: "running", cancellableAttempt: null, runningAttempt: 1 }),
  );
  await screen.getByRole("button", { name: "Stop", exact: true }).click();
  expect(onChange).toHaveBeenCalledWith({
    kind: "stopHandoff",
    handle: "Codex",
    seq: 11,
    attempt: 1,
  });
  await screen.rerender(
    view({
      ...queued,
      state: "failed",
      detail: "Unavailable",
      cancellableAttempt: null,
      retryable: true,
    }),
  );
  await screen.getByRole("button", { name: "Retry" }).click();
  expect(onChange).toHaveBeenCalledWith({ kind: "retry", handle: "Codex", seq: 11 });
  await expect
    .element(screen.getByRole("button", { name: "Cancel handoff" }))
    .not.toBeInTheDocument();
  await screen.rerender(
    view({ ...queued, state: "done", resultSeq: 20, cancellableAttempt: null }),
  );
  await screen.getByRole("button", { name: "View result" }).click();
  expect(onJump).toHaveBeenCalledWith(20);
  await expect.element(screen.getByRole("link", { name: "Open thread" })).toBeVisible();
});
