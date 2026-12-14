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
// A client built before the excerpt existed.
const decodePreExcerpt = Schema.decodeUnknownSync(
  OrchestrationV2ThreadShellJson.mapFields(
    ({ latestAnswerExcerpt: _excerpt, ...fields }) => fields,
  ),
);

describe("latest answer excerpt on thread shells", () => {
  it("reads shells from servers before and after the excerpt, and older clients ignore it", () => {
    expect(decode(shell).latestAnswerExcerpt).toBeUndefined();
    const withExcerpt = { ...shell, latestAnswerExcerpt: "PR #12 is open." };
    expect(decode(withExcerpt).latestAnswerExcerpt).toBe("PR #12 is open.");
    expect(decodePreExcerpt(withExcerpt)).toMatchObject({
      id: "thread-test",
    });
  });
});

it("round trips confirmed persistence pauses and remains compatible with older shell caches", () => {
  const older = Schema.decodeUnknownSync(
    OrchestrationV2ThreadShellJson.mapFields(({ persistencePausedRunId: _run, ...fields }) => fields),
  );
  expect(decode(shell).persistencePausedRunId).toBeUndefined();
  for (const persistencePausedRunId of ["run-1", null]) {
    const encoded = Schema.encodeSync(OrchestrationV2ThreadShellJson)(decode({ ...shell, persistencePausedRunId }));
    expect(decode(encoded).persistencePausedRunId).toBe(persistencePausedRunId);
    expect(older(encoded)).not.toHaveProperty("persistencePausedRunId");
  }
  for (const persistencePausedRunId of [false, 42, " "]) {
    expect(() => decode({ ...shell, persistencePausedRunId })).toThrow();
  }
});

it("reads background wake state across older clients and servers", () => {
  const decodeOlder = Schema.decodeUnknownSync(
    OrchestrationV2ThreadShellJson.mapFields(
      ({ latestRunBackgroundWake: _wake, ...fields }) => fields,
    ),
  );
  expect(decode(shell).latestRunBackgroundWake).toBeUndefined();
  expect(decode({ ...shell, latestRunBackgroundWake: true }).latestRunBackgroundWake).toBe(true);
  expect(decodeOlder({ ...shell, latestRunBackgroundWake: true })).toMatchObject({
    id: "thread-test",
  });
  expect(() => decode({ ...shell, latestRunBackgroundWake: "true" })).toThrow();
});

it("decodes Cursor's session store directory beside older native metadata", () => {
  const decode = Schema.decodeUnknownSync(OrchestrationV2ProviderThreadNativeMetadata);
  expect(decode({ title: "Thread" }).cursorStoreCwd).toBeUndefined();
  expect(decode({ cursorStoreCwd: "/repo" }).cursorStoreCwd).toBe("/repo");
  const { cursorStoreCwd: _ignored, ...oldFields } =
    OrchestrationV2ProviderThreadNativeMetadata.fields;
  const olderClient = Schema.decodeUnknownSync(Schema.Struct(oldFields));
  expect(olderClient({ cursorStoreCwd: "/repo", title: "Thread" })).toEqual({ title: "Thread" });
});

it("refuses a Cursor session store directory that is not an absolute path", () => {
  const decode = Schema.decodeUnknownSync(OrchestrationV2ProviderThreadNativeMetadata);
  expect(() => decode({ cursorStoreCwd: "repo" })).toThrow();
  expect(() => decode({ cursorStoreCwd: "../other-project" })).toThrow();
  expect(() => decode({ cursorStoreCwd: "~/repo" })).toThrow();
  expect(decode({ cursorStoreCwd: "C:\\work\\repo" }).cursorStoreCwd).toBe("C:\\work\\repo");
  expect(decode({ cursorStoreCwd: "\\\\server\\share" }).cursorStoreCwd).toBe("\\\\server\\share");
});

it("carries a bot's work kind across older clients and servers, newer kinds included", () => {
  const decodeOlder = Schema.decodeUnknownSync(
    OrchestrationV2ThreadShellJson.mapFields(({ botWorkKind: _kind, ...fields }) => fields),
  );
  // A server before S1b, or a thread no bot started, sends no kind.
  expect(decode(shell).botWorkKind).toBeUndefined();
  expect(decode({ ...shell, botWorkKind: "coding" }).botWorkKind).toBe("coding");
  expect(decode({ ...shell, botWorkKind: "general" }).botWorkKind).toBe("general");
  // A kind a newer host writes still decodes; clients must not count it as coding.
  expect(decode({ ...shell, botWorkKind: "review" }).botWorkKind).toBe("review");
  expect(decodeOlder({ ...shell, botWorkKind: "coding" })).toMatchObject({ id: "thread-test" });
  expect(() => decode({ ...shell, botWorkKind: null })).toThrow();
  expect(() => decode({ ...shell, botWorkKind: 1 })).toThrow();
});
