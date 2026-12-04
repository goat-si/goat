import { ThreadId, TurnItemId, type OrchestrationV2TurnItem } from "@goat/contracts";
import * as DateTime from "effect/DateTime";
import { expect, it } from "vite-plus/test";
import { providerErrorPresentation } from "./providerError.ts";

it("localizes stored and missing fallback titles, preserving provider titles and diagnostics", () => {
  const at = DateTime.makeUnsafe("2026-06-20T00:00:00Z");
  const item: Extract<OrchestrationV2TurnItem, { type: "error" }> = {
    id: TurnItemId.make("failure"),
    threadId: ThreadId.make("thread"),
    runId: null,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: 0,
    status: "failed",
    title: null,
    startedAt: at,
    completedAt: at,
    updatedAt: at,
    type: "error",
    failure: { class: "provider_error", message: "HTTP 403", code: null, retryable: false },
  };
  const translate = (message: string) => "localized: " + message;
  for (const title of [null, "Provider error", "API diagnostics"]) {
    expect(providerErrorPresentation({ ...item, title }, translate)).toEqual({
      label: title === "API diagnostics" ? title : "localized: Provider error",
      detail: "HTTP 403",
    });
  }
});
