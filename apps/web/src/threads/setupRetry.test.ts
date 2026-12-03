import { expect, it } from "vitest";
import { setup, tick } from "../host/client.test-utils.ts";
import { setupSkipCommand } from "./setupRetry.ts";

it("sends the observed preparation run when skipping setup", async () => {
  const { client, fake } = setup();
  await tick(5);
  await client.command(setupSkipCommand("t-main", "observed-preparation"));
  expect(fake.received).toContainEqual(expect.objectContaining({
    type: "retry_thread", threadId: "t-main", skipSetup: true, expectedRunId: "observed-preparation",
  }));
});
