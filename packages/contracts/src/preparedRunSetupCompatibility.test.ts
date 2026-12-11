import { describe, expect, it } from "@effect/vitest";
import * as Schema from "effect/Schema";

import { OrchestrationV2Command, OrchestrationV2ProviderFailure } from "./orchestrationV2.ts";

describe("prepared run setup compatibility", () => {
  it("preserves optional setup approval details and accepts legacy failures", () => {
    const codec = Schema.toCodecJson(OrchestrationV2ProviderFailure);
    const decode = Schema.decodeUnknownSync(codec);
    const encode = Schema.encodeSync(codec);
    const legacy = { class: "permission_error", message: "Approval required", code: null, retryable: true };
    const approval = { name: "Setup", command: "make setup", digest: "a".repeat(64) };

    expect(encode(decode(legacy))).toEqual(legacy);
    expect(encode(decode({ ...legacy, setupScriptApproval: approval }))).toEqual({
      ...legacy,
      setupScriptApproval: approval,
    });
    expect(() => decode({ ...legacy, setupScriptApproval: { ...approval, digest: 1 } })).toThrow();
    expect(decode({ ...legacy, setupScriptApproval: null }).setupScriptApproval).toBeUndefined();
  });

  it("preserves optional skipSetup on retries and accepts legacy commands", () => {
    const codec = Schema.toCodecJson(OrchestrationV2Command);
    const decode = Schema.decodeUnknownSync(codec);
    const encode = Schema.encodeSync(codec);
    const legacy = { type: "prepared-run.retry", commandId: "c", threadId: "t", runId: "r" };

    expect(encode(decode(legacy))).toEqual(legacy);
    for (const skipSetup of [true, false]) {
      expect(encode(decode({ ...legacy, skipSetup }))).toEqual({ ...legacy, skipSetup });
    }
    expect(decode({ ...legacy, skipSetup: null })).toMatchObject({ skipSetup: undefined });
    expect(() => decode({ ...legacy, skipSetup: "true" })).toThrow();
  });
});
