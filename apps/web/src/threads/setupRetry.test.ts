import { expect, it } from "vitest";
import { setup, tick } from "../host/client.test-utils.ts";
import { setupApproveCommand, setupSkipCommand } from "./setupRetry.ts";

it("sends the observed preparation run when skipping setup", async () => {
  const { client, fake } = setup();
  await tick(5);
  await client.command(setupSkipCommand("t-main", "observed-preparation"));
  expect(fake.received).toContainEqual(expect.objectContaining({
    type: "retry_thread", threadId: "t-main", skipSetup: true, expectedRunId: "observed-preparation",
  }));
});

it("approves exactly the refusal run and digest the user saw", async () => {
  const { client, fake } = setup();
  await tick(5);
  const digest = "c".repeat(64);
  await client.command(setupApproveCommand("t-main", "observed-preparation", digest));
  expect(fake.received).toContainEqual(expect.objectContaining({
    type: "approve_worktree_script", threadId: "t-main", expectedRunId: "observed-preparation", expectedDigest: digest,
  }));
});
