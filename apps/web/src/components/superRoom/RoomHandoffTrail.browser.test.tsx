import "~/index.css";
import { EnvironmentId, ThreadId, type SuperRoomView } from "@goat/contracts";
import { expect, it, vi } from "vite-plus/test";
import { page } from "vite-plus/test/browser";
import { render } from "../../../test/render";
import { RoomExecutionLayout } from "./RoomExecutionLayout";
import { RoomHandoffTrail } from "./RoomHandoffTrail";

const approval = vi.hoisted(() => ({ read: vi.fn(), respond: vi.fn() }));
vi.mock("../../state/session", () => ({ useEnvironmentScope: () => true }));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => approval.respond }));
vi.mock("../../state/threads", async () => {
  const { Atom } = await import("effect/reactivity");
  const requests = Atom.make({
    approvals: [
      {
        requestId: "request-7",
        requestKind: "command",
        detail: "Run tests",
        responseCapability: "live",
      },
    ],
    userInputs: [],
  });
  return {
    childThreadApprovalsAtom: () => Atom.make([]),
    environmentThreadDetails: {
      errorAtom: () => Atom.make(null),
      pendingRequestsAtom: (ref: unknown) => {
        approval.read(ref);
        return requests;
      },
    },
    threadEnvironment: { respondToApproval: {} },
  };
});

it("follows original and result links and offers actions for the exact receiving member", async () => {
  const onChange = vi.fn();
  const onJump = vi.fn();
  const view = (delivery: SuperRoomView["deliveries"][number]) => (
    <RoomExecutionLayout>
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
    </RoomExecutionLayout>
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
  const open = screen.getByRole("button", { name: "View execution details" });
  await open.click();
  const dialog = page.getByRole("complementary", { name: "View execution details" });
  await dialog.getByRole("button", { name: "Original request" }).click();
  expect(onJump).toHaveBeenCalledWith(2);
  await open.click();
  await dialog.getByRole("button", { name: "Cancel handoff" }).click();
  expect(onChange).toHaveBeenCalledWith({
    kind: "cancelHandoff",
    handle: "Codex",
    seq: 11,
    attempt: 0,
  });
  await screen.rerender(
    view({ ...queued, state: "running", cancellableAttempt: null, runningAttempt: 1 }),
  );
  expect(approval.read).toHaveBeenCalledWith({ environmentId: "local", threadId: "review-thread" });
  approval.respond.mockResolvedValue({ _tag: "Success" });
  await expect.element(dialog.getByText("Run tests")).toBeVisible();
  await dialog.getByRole("button", { name: "Approve", exact: true }).click();
  expect(approval.respond).toHaveBeenCalledWith({
    environmentId: "local",
    input: { threadId: "review-thread", requestId: "request-7", decision: "accept" },
  });
  await dialog.getByRole("button", { name: "Stop", exact: true }).click();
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
  await dialog.getByRole("button", { name: "Retry" }).click();
  expect(onChange).toHaveBeenCalledWith({ kind: "retry", handle: "Codex", seq: 11 });
  await expect
    .element(dialog.getByRole("button", { name: "Cancel handoff" }))
    .not.toBeInTheDocument();
  await screen.rerender(
    view({ ...queued, state: "done", resultSeq: 20, cancellableAttempt: null }),
  );
  await dialog.getByRole("button", { name: "View result" }).click();
  expect(onJump).toHaveBeenCalledWith(20);
  await screen.rerender(
    view({
      ...queued,
      state: "stopped",
      detail: "Missing required results: @b (#11).",
      cancellableAttempt: null,
    }),
  );
  await expect
    .element(screen.getByText("Missing required results: @b (#11).", { exact: true }))
    .toBeVisible();
  await open.click();
  await expect.element(dialog.getByRole("button", { name: "Retry" })).not.toBeInTheDocument();
  await dialog.getByRole("button", { name: "Close" }).click();
  await expect.element(screen.getByRole("link")).not.toBeInTheDocument();
});
