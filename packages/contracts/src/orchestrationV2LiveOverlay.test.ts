import { describe, expect, it } from "@effect/vitest";
import * as Schema from "effect/Schema";
import { OrchestrationV2RpcSchemas } from "./orchestrationV2.ts";

describe("negotiated live overlays", () => {
  it("decodes a full node overlay without a journal cursor", () => {
    const decode = Schema.decodeUnknownSync(
      Schema.toCodecJson(OrchestrationV2RpcSchemas.subscribeThread.output),
    );
    const overlay = decode({
      kind: "live-overlay",
      threadId: "thread-1",
      runId: "run-1",
      epoch: "epoch-1",
      revision: 1,
      payload: {
        kind: "node",
        node: {
          id: "node-1",
          threadId: "thread-1",
          runId: "run-1",
          parentNodeId: null,
          rootNodeId: "node-1",
          kind: "root_turn",
          status: "running",
          countsForRun: true,
          providerThreadId: null,
          providerTurnId: null,
          nativeItemRef: null,
          runtimeRequestId: null,
          checkpointScopeId: null,
          startedAt: null,
          completedAt: null,
        },
      },
    });
    expect(overlay.kind).toBe("live-overlay");
    expect("sequence" in overlay).toBe(false);
    expect(decode({ kind: "live-overlay-sync", epoch: "epoch-1" }).kind).toBe("live-overlay-sync");
    expect(decode({ kind: "live-overlay-reset" }).kind).toBe("live-overlay-reset");
  });
});
