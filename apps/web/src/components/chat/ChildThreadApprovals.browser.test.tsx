import "~/index.css";
import { GTProvider } from "gt-react";
import { page } from "vite-plus/test/browser";
import chinese from "../../i18n/translations/zh.json";
import type { ChildThreadApproval } from "@goat/client-runtime/state/thread-requests";
import { EnvironmentId, RuntimeRequestId, ThreadId } from "@goat/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult, Atom } from "effect/reactivity";
import { expect, it, vi } from "vite-plus/test";

import { render } from "../../../test/render";

const state = vi.hoisted(() => ({ respond: vi.fn(), approvalsAtom: null as unknown }));

vi.mock("../../state/session", () => ({ useEnvironmentScope: () => true }));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => state.respond }));
vi.mock("../../state/threads", () => ({
  childThreadApprovalsAtom: () => state.approvalsAtom,
  threadEnvironment: { respondToApproval: {} },
}));

import { ChildThreadApprovals } from "./ChildThreadApprovals";

function setup(options?: ChildThreadApproval["approval"]["options"]) {
  state.respond.mockReset();
  state.respond
    .mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error("Child environment offline"))))
    .mockResolvedValueOnce(AsyncResult.success(undefined));
  const thread = {
    environmentId: EnvironmentId.make("child-env"),
    threadId: ThreadId.make("child"),
  };
  state.approvalsAtom = Atom.make<ReadonlyArray<ChildThreadApproval>>([
    {
      thread,
      title: "Compile task",
      approval: {
        requestId: RuntimeRequestId.make("approval"),
        ...(options && { options }),
        requestKind: "command",
        detail: "Run compiler",
        createdAt: "2026-11-01T00:00:00.000Z",
        responseCapability: "live",
      },
    },
  ]);
  return thread;
}

it("shows a failed decision and clears the error when the user retries", async () => {
  const thread = setup();
  await using screen = await render(<ChildThreadApprovals threadRef={thread} />);
  await screen.getByRole("button", { name: "Approve", exact: true }).click();
  await expect.element(screen.getByRole("alert")).toHaveTextContent("Child environment offline");
  await screen.getByRole("button", { name: "Approve", exact: true }).click();
  await expect.element(screen.getByRole("alert")).not.toBeInTheDocument();
});

it("localizes the room approval card and keeps the scope of a provider grant visible", async () => {
  const thread = setup([
    { decision: "accept", label: "Approve" },
    { decision: "decline", label: "Decline" },
    { decision: "acceptForSession", label: "Allow *.mjs this session" },
  ]);
  await using screen = await render(
    <GTProvider locale="zh" translations={{ zh: chinese }}>
      <ChildThreadApprovals threadRef={thread} />
    </GTProvider>,
  );
  const card = screen.getByRole("region", { name: "Compile task 请求审批" });
  await expect.element(card.getByText("Run compiler")).toBeVisible();
  await expect.element(card.getByRole("button", { name: "批准" })).toBeVisible();
  await expect.element(card.getByRole("button", { name: "拒绝" })).toBeVisible();
  await card.getByRole("button", { name: "更多审批选项" }).click();
  await page.getByRole("menuitem", { name: "本次会话中允许 *.mjs" }).click();
  expect(state.respond).toHaveBeenCalledWith({
    environmentId: thread.environmentId,
    input: { threadId: thread.threadId, requestId: "approval", decision: "acceptForSession" },
  });
});
