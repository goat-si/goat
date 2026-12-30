import * as Schema from "effect/Schema";
import { describe, expect, it } from "vite-plus/test";

import {
  OrchestrationV2ProviderThreadNativeMetadata,
  OrchestrationV2ThreadShellJson,
} from "./orchestrationV2.ts";

const shell = {
  id: "thread-test",
  projectId: "project-test",
  title: "Thread",
  providerInstanceId: "codex",
  modelSelection: { instanceId: "codex", model: "gpt-5.4" },
  runtimeMode: "full-access",
  interactionMode: "default",
  branch: null,
  worktreePath: null,
  activeProviderThreadId: null,
  lineage: { rootThreadId: "thread-test", parentThreadId: null, relationshipToParent: null },
  forkedFrom: null,
  createdBy: "user",
  creationSource: "mobile",
  latestRunId: null,
  activeRunId: null,
  status: "idle",
  pendingRuntimeRequest: null,
  latestVisibleMessage: null,
  latestUserMessageAt: null,
  hasActionableProposedPlan: false,
  itemCount: 0,
  visibleItemCount: 0,
  createdAt: "2026-10-01T00:00:00.000Z",
  updatedAt: "2026-10-01T00:00:00.000Z",
  archivedAt: null,
  settledOverride: null,
  settledAt: null,
  deletedAt: null,
};

const decode = Schema.decodeUnknownSync(OrchestrationV2ThreadShellJson);

describe("thread shell wire compatibility and path safety", () => {
  it("keeps additive shell fields compatible with older shell caches and clients", () => {
    const older = Schema.decodeUnknownSync(
      OrchestrationV2ThreadShellJson.mapFields(
        ({
          latestAnswerExcerpt: _excerpt,
          persistencePausedRunId: _run,
          latestRunBackgroundWake: _wake,
          botWorkKind: _kind,
          ...fields
        }) => fields,
      ),
    );
    const enriched = decode({
      ...shell,
      latestAnswerExcerpt: "PR #12 is open.",
      persistencePausedRunId: "run-1",
      latestRunBackgroundWake: true,
      botWorkKind: "review",
    });
    const encoded = Schema.encodeSync(OrchestrationV2ThreadShellJson)(enriched);
    expect(decode(encoded).persistencePausedRunId).toBe("run-1");
    expect(decode(encoded).botWorkKind).toBe("review");
    expect(older(encoded)).not.toHaveProperty("persistencePausedRunId");
    expect(older(encoded)).not.toHaveProperty("botWorkKind");
    expect(() => decode({ ...shell, persistencePausedRunId: " " })).toThrow();
    expect(() => decode({ ...shell, botWorkKind: null })).toThrow();
  });

  it("requires an absolute POSIX, Windows drive, or UNC path for cursorStoreCwd", () => {
    const decodeMeta = Schema.decodeUnknownSync(OrchestrationV2ProviderThreadNativeMetadata);
    expect(() => decodeMeta({ cursorStoreCwd: "repo" })).toThrow();
    expect(() => decodeMeta({ cursorStoreCwd: "../other-project" })).toThrow();
    expect(() => decodeMeta({ cursorStoreCwd: "~/repo" })).toThrow();
    expect(decodeMeta({ cursorStoreCwd: "/repo" }).cursorStoreCwd).toBe("/repo");
    expect(decodeMeta({ cursorStoreCwd: "C:\\work\\repo" }).cursorStoreCwd).toBe("C:\\work\\repo");
    expect(decodeMeta({ cursorStoreCwd: "\\\\server\\share" }).cursorStoreCwd).toBe(
      "\\\\server\\share",
    );
  });
});
