import {
  NodeId,
  ProviderDriverKind,
  ProviderThreadId,
  ProviderTurnId,
  RunId,
  ThreadId,
  TurnItemId,
} from "@goat/contracts";
import * as DateTime from "effect/DateTime";
import { expect, it } from "vite-plus/test";
import { buildAcpStandardToolTurnItem } from "./subagentTranscript.ts";
import { acpFileChangeGitPatch, acpToolCallDiffPatch } from "./toolDiff.ts";

it("keeps every native and structured patch in a mixed tool call", () => {
  const result = acpToolCallDiffPatch([
    { type: "diff", patch: { text: "diff --git a/a b/a\n@@ -1 +1 @@\n-a\n+A\n" } },
    { type: "diff", patch: { text: "diff --git a/b b/b\n@@ -1 +1 @@\n-b\n+B\n" } },
    { type: "diff", path: "c", oldText: "c\n", newText: "C\n" },
  ]);
  expect(result).toContain("diff --git a/a b/a");
  expect(result).toContain("diff --git a/b b/b");
  expect(result).toContain('diff --git "a/c" "b/c"');
  expect(result).toContain("-c\n+C");
});

it("formats ACP v1, v2, and pre-rendered unified diffs as workspace-relative git patches", () => {
  const v1 = acpFileChangeGitPatch(
    [
      {
        type: "diff",
        path: "/repo/src/app.ts",
        oldText: "const a = 1;\n",
        newText: "const a = 2;\n",
      },
      {
        type: "diff",
        path: "/repo/src/new.ts",
        oldText: null,
        newText: "export const ok = true;\n",
      },
    ],
    "/repo",
  );
  expect(v1).toBe(
    [
      "diff --git a/src/app.ts b/src/app.ts",
      "--- a/src/app.ts",
      "+++ b/src/app.ts",
      "@@ -1,1 +1,1 @@",
      "-const a = 1;",
      "+const a = 2;",
      "diff --git a/src/new.ts b/src/new.ts",
      "new file mode 100644",
      "--- /dev/null",
      "+++ b/src/new.ts",
      "@@ -0,0 +1,1 @@",
      "+export const ok = true;",
      "",
    ].join("\n"),
  );

  const v2 = acpFileChangeGitPatch(
    [
      {
        type: "diff",
        changes: [{ operation: "modify", path: "/repo/src/large.ts" }],
        patch: { format: "git_patch", text: "@@ -200,1 +200,1 @@\n-old\n+new\n" },
      },
    ],
    "/repo",
  );
  expect(v2).toBe(
    [
      "diff --git a/src/large.ts b/src/large.ts",
      "--- a/src/large.ts",
      "+++ b/src/large.ts",
      "@@ -200,1 +200,1 @@",
      "-old",
      "+new",
      "",
    ].join("\n"),
  );

  const preRendered = acpFileChangeGitPatch(
    [
      {
        type: "diff",
        path: "/repo/src/edit.ts",
        patch: {
          text: "--- /repo/src/edit.ts\n+++ /repo/src/edit.ts\n@@ -10,1 +10,1 @@\n-x\n+y\n",
        },
      },
    ],
    "/repo",
  );
  expect(preRendered).toBe(
    [
      "diff --git a/src/edit.ts b/src/edit.ts",
      "--- a/src/edit.ts",
      "+++ b/src/edit.ts",
      "@@ -10,1 +10,1 @@",
      "-x",
      "+y",
      "",
    ].join("\n"),
  );

  expect(
    acpFileChangeGitPatch([{ type: "diff", path: "/repo/a.ts", patch: { format: "omitted" } }]),
  ).toBeUndefined();
  expect(
    acpFileChangeGitPatch([
      {
        type: "diff",
        path: "/repo/a.ts",
        oldText: "a",
        newText: "b",
        patch: { format: "snippet", text: "@@ -1,1 +1,1 @@ snippet, line unknown\n-a\n+b\n" },
      },
    ]),
  ).toBeUndefined();
});

it("attaches git patch to standard ACP file_change items mid-turn and omits it on failure", () => {
  const now = DateTime.makeUnsafe("2026-12-01T14:00:00.000Z");
  const base = {
    id: TurnItemId.make("item-1"),
    threadId: ThreadId.make("thread-1"),
    runId: RunId.make("run-1"),
    nodeId: NodeId.make("node-1"),
    providerThreadId: ProviderThreadId.make("pt-1"),
    providerTurnId: ProviderTurnId.make("pturn-1"),
    nativeItemRef: {
      driver: ProviderDriverKind.make("antigravity"),
      nativeId: "call-1",
      strength: "strong" as const,
    },
    parentItemId: null,
    ordinal: 1,
    status: "completed" as const,
    title: "Edit file",
    startedAt: now,
    completedAt: now,
    updatedAt: now,
  };
  const content = [
    {
      type: "diff",
      path: "/repo/src/a.ts",
      oldText: "old\n",
      newText: "new\n",
    },
  ];
  const patch = acpFileChangeGitPatch(content, "/repo");
  const item = buildAcpStandardToolTurnItem({
    base,
    toolCall: {
      toolCallId: "call-1",
      kind: "edit",
      status: "completed",
      data: { content },
    },
    status: "completed",
    title: "Edit file",
    rawInput: undefined,
    rawInputRecord: undefined,
    rawOutput: undefined,
    changes: [],
    path: "/repo/src/a.ts",
    diffText: acpToolCallDiffPatch(content),
    workspaceRoot: "/repo",
    monitorCommand: undefined,
    projectAsCommandExecution: false,
    inputVariant: "",
  });
  expect(item.type).toBe("file_change");
  if (item.type === "file_change") {
    expect(item.patch).toBe(patch);
    expect(item.patch).toContain("diff --git a/src/a.ts b/src/a.ts");
  }
  const failed = buildAcpStandardToolTurnItem({
    base: { ...base, status: "failed" },
    toolCall: {
      toolCallId: "call-1",
      kind: "edit",
      status: "failed",
      data: { content },
    },
    status: "failed",
    title: "Edit file",
    rawInput: undefined,
    rawInputRecord: undefined,
    rawOutput: "Target not found",
    changes: [],
    path: "/repo/src/a.ts",
    diffText: "Target not found",
    workspaceRoot: "/repo",
    monitorCommand: undefined,
    projectAsCommandExecution: false,
    inputVariant: "",
  });
  expect(failed.type).toBe("file_change");
  if (failed.type === "file_change") {
    expect(failed.patch).toBeUndefined();
  }
});
