import { REASONING_EFFORT_OPTION_IDS } from "@goat2/client/runtime/modelTraits";
import { expect, it } from "vite-plus/test";

import { REASONING_EFFORT_OPTION_IDS as threadExecutionIds } from "./state/threadExecution.ts";

// state/threadExecution.ts still declares its own list. Delete this test once it imports the moved one.
it("reads the same reasoning effort option ids in modelTraits and threadExecution", () => {
  expect(threadExecutionIds).toEqual(REASONING_EFFORT_OPTION_IDS);
});
