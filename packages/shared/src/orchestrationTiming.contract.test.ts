import { describe, expect, it } from "vite-plus/test";

import { OrchestrationV2ExecutionNode, isOrchestrationV2WorkActive } from "@goat2/contracts";
import { isWorkActiveStatus } from "@goat2/client/orchestration-timing";

describe("orchestration timing contract parity", () => {
  it("treats exactly the contract's active statuses as active", () => {
    const statuses = OrchestrationV2ExecutionNode.fields.status.literals;
    expect(statuses.length).toBeGreaterThan(0);
    for (const status of statuses) {
      expect(isWorkActiveStatus(status), status).toBe(isOrchestrationV2WorkActive(status));
    }
  });
});
