import { describe, expect, it } from "vite-plus/test";

import { ThreadId, TurnItemId, type OrchestrationV2TurnItem } from "@goat2/contracts";
import * as DateTime from "effect/DateTime";

import {
  formatCommandActionsLabel,
  resolveViewedImageAsset,
  resolveWorkEntryToolPresentation,
  toolItemForDisplay,
  type WorkLogPresentationEntry,
  workEntryIndicatesToolFailure,
  workEntryDisplayIndicatesToolFailure,
  workEntryIndicatesToolSuccess,
  workEntriesViewedImagePaths,
  workEntriesViewedImages,
  workEntryViewedImagePath,
  toolGroupAction,
  summarizeToolGroup,
  toolGroupSummaryKind,
} from "./presentation.js";

function commandItem(
  fields: Partial<Extract<OrchestrationV2TurnItem, { type: "command_execution" }>> = {},
): OrchestrationV2TurnItem {
  return {
    id: TurnItemId.make("command"),
    threadId: ThreadId.make("thread"),
    runId: null,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: 1,
    status: "completed",
    title: null,
    startedAt: null,
    completedAt: null,
    updatedAt: DateTime.makeUnsafe("2026-09-08T00:00:00.000Z"),
    type: "command_execution",
    input: 'rg "command not found"',
    ...fields,
  };
}

describe("workEntryIndicatesToolFailure", () => {
  const base = {
    id: "w1",
    createdAt: "2026-01-01T00:00:00.000Z",
    label: "Read",
  };

  it.each([
    [{ exitCode: 2 }, true],
    [{ output: "sh: missing-command: command not found" }, true],
    [{ output: `${"x".repeat(32_768)} command not found` }, false],
  ] as const)(
    "preserves command failure state after removing displayed output: %j",
    (fields, failed) => {
      const structuredPayload = commandItem(fields);
      const entry: WorkLogPresentationEntry = {
        ...base,
        tone: "tool",
        itemType: "command_execution",
        toolLifecycleStatus: "completed",
        structuredPayload,
      };
      expect(workEntryDisplayIndicatesToolFailure(entry)).toBe(failed);
      expect(workEntryIndicatesToolSuccess(entry)).toBe(!failed);
      expect(JSON.stringify(toolItemForDisplay(structuredPayload))).not.toContain('"output":');
    },
  );

  it.each([
    "logs/app.log:12: Error: ENOENT: no such file or directory",
    "fixtures/ci.txt:3: Process exited with exit code 2",
  ])("trusts a zero exit code over failure text in the output and command: %s", (output) => {
    const entry: WorkLogPresentationEntry = {
      ...base,
      tone: "tool",
      itemType: "command_execution",
      toolLifecycleStatus: "completed",
      command: 'rg -n "ENOENT|exit code" logs fixtures',
      structuredPayload: commandItem({ output, exitCode: 0, outputIndicatesFailure: true }),
    };
    expect(workEntryIndicatesToolFailure(entry)).toBe(false);
    expect(workEntryDisplayIndicatesToolFailure(entry)).toBe(false);
  });

  it("ignores failure phrases in reasoning text", () => {
    const entry: WorkLogPresentationEntry = {
      ...base,
      label: "Thinking",
      tone: "thinking",
      itemType: "reasoning",
      toolLifecycleStatus: "completed",
      detail: "That exit code 2 is just from listing the deleted directory, which is expected.",
    };
    expect(workEntryIndicatesToolFailure(entry)).toBe(false);
    expect(workEntryDisplayIndicatesToolFailure(entry)).toBe(false);
  });

  it("does not treat error text in a command as rendered failure", () => {
    const entry = {
      ...base,
      label: "Ran command",
      tone: "tool",
      toolLifecycleStatus: "completed",
      command: 'rg "file not found"',
      detail: "Found 3 matches",
    } satisfies WorkLogPresentationEntry;

    expect(workEntryDisplayIndicatesToolFailure(entry)).toBe(false);

    expect(workEntryIndicatesToolFailure(entry)).toBe(true);
    expect(workEntryDisplayIndicatesToolFailure({ ...entry, detail: "File not found" })).toBe(true);
  });
});

describe("resolveWorkEntryToolPresentation", () => {
  const toolEntry = (
    toolName: string,
    input: unknown,
    output: unknown,
  ): WorkLogPresentationEntry => ({
    id: toolName,
    createdAt: "2026-10-24T00:00:00.000Z",
    tone: "tool",
    label: toolName,
    toolLifecycleStatus: "completed",
    itemType: "dynamic_tool",
    toolData: { input, output },
    structuredPayload: {
      ...commandItem(),
      type: "dynamic_tool",
      title: null,
      toolName,
      input,
      output,
    } as OrchestrationV2TurnItem,
  });

  it.each([
    [
      "pull_request.link",
      "goat.link_pull_request",
      { url: "https://github.com/goat-si/goat/pull/1041" },
      {},
      "PR #1041",
    ],
    [
      "ssh.thread_launch",
      "goat.goat_ssh_thread_launch",
      { host: "worker-a", message: "go" },
      { threadId: "t1" },
      "worker-a",
    ],
  ])(
    "labels and summarizes a goat_call to %s as the direct call",
    (path, direct, args, value, detail) => {
      const wrapped = toolEntry("goat.goat_call", { path, args }, { status: "ok", value });
      const plain = toolEntry(direct, args, value);
      expect(resolveWorkEntryToolPresentation(wrapped)).toEqual(
        resolveWorkEntryToolPresentation(plain),
      );
      expect(summarizeToolGroup([wrapped])).toEqual(summarizeToolGroup([plain]));
      expect(
        [
          resolveWorkEntryToolPresentation(wrapped)?.displayName,
          summarizeToolGroup([wrapped]).summary,
        ].join(" "),
      ).toContain(detail);
    },
  );

  it("summarizes repeated code mode runs as code mode, never as environment preference updates", () => {
    const run = (id: string) => ({ ...toolEntry("goat.goat_run", { code: "return 1;" }, { status: "ok" }), id });
    const summary = summarizeToolGroup([run("run-1"), run("run-2")]).summary;
    expect(summary).toBe("Ran code mode 2 times");
    expect(summary).not.toContain("environment preferences");
  });

  it("shows returned MCP errors as failures even in the live activity row", () => {
    const entry: WorkLogPresentationEntry = {
      id: "clone",
      createdAt: "2026-09-19T00:00:00.000Z",
      tone: "tool",
      label: "T3-code.goat_project_clone",
      toolLifecycleStatus: "inProgress",
      itemType: "dynamic_tool",
      toolData: { output: { isError: true } },
    };
    expect(resolveWorkEntryToolPresentation(entry)?.displayName).toBe(
      "Failed to clone a repository",
    );
    expect(workEntryDisplayIndicatesToolFailure(entry)).toBe(true);
    expect(workEntryIndicatesToolSuccess(entry)).toBe(false);
    const childFailure = {
      ...entry,
      label: "T3-code.task_status",
      toolLifecycleStatus: "completed" as const,
      toolData: { output: { taskId: "child", status: "failed", summary: "command not found" } },
    };
    expect(workEntryDisplayIndicatesToolFailure(childFailure)).toBe(false);
    expect(workEntryIndicatesToolSuccess(childFailure)).toBe(true);
  });
  it.each([
    "mcp__t3-code__preview_click",
    "mcp__t3_code__preview_click",
    "mcp__t3code__preview_click",
    "T3-code.preview_click",
    "t3-code · preview_click completed",
    "t3_code/preview_click",
    "preview_click",
  ])("recognizes browser tool names across providers: %s", (label) => {
    expect(resolveWorkEntryToolPresentation({ label })).toEqual({
      displayName: "Clicking in the preview browser",
      icon: "browser",
    });
  });

  it("uses structured MCP identity when the provider supplies a custom title", () => {
    expect(
      resolveWorkEntryToolPresentation({
        label: "Tool call complete",
        toolTitle: "Inspect the current page",
        toolData: { server: "t3-code", tool: "preview_snapshot", result: { title: "Example" } },
      }),
    ).toEqual({ displayName: "Taking a snapshot of the preview page", icon: "browser" });
  });

  it("uses the summary's state only when the provider omitted a lifecycle status", () => {
    const entry = { label: "T3-code.preview_click" };
    expect(resolveWorkEntryToolPresentation(entry, "inProgress")?.displayName).toBe(
      "Clicking in the preview browser",
    );
    expect(resolveWorkEntryToolPresentation(entry, "completed")?.displayName).toBe(
      "Clicked in the preview browser",
    );
    expect(
      resolveWorkEntryToolPresentation({ ...entry, toolLifecycleStatus: "completed" }, "inProgress")
        ?.displayName,
    ).toBe("Clicked in the preview browser");
    expect(
      resolveWorkEntryToolPresentation({ ...entry, toolLifecycleStatus: "failed" }, "completed")
        ?.displayName,
    ).toBe("Failed to click in the preview browser");
  });

  it.each([
    ["https://github.com/acme/web/pull/7", "PR #7"],
    ["https://gitlab.com/acme/web/-/merge_requests/7", "MR #7"],
  ])("names a linked change request with its host's term (%s)", (url, target) => {
    expect(
      resolveWorkEntryToolPresentation({
        label: "T3-code.link_pull_request",
        toolLifecycleStatus: "completed",
        toolData: { arguments: { url } },
      })?.displayName,
    ).toMatch(new RegExp(` ${target}$`));
  });

  it("does not brand unknown tools or another server's matching tool name", () => {
    for (const label of [
      "mcp__github__preview_click",
      "t3-code.unknown_tool",
      "t3-code.toString",
      "Search files",
    ]) {
      expect(resolveWorkEntryToolPresentation({ label })).toBeNull();
    }
    expect(
      resolveWorkEntryToolPresentation({
        label: "preview_click",
        toolData: { server: "another-server", tool: "preview_click" },
      }),
    ).toBeNull();
  });

  it("includes title, host, and concise error detail on failed thread.launch rows", () => {
    const remoteFailure = toolEntry(
      "goat.goat_call",
      {
        path: "thread.launch",
        args: { title: "Fix remote worktree", host: "lidge" },
      },
      {
        status: "error",
        error: {
          code: "invalid_request",
          reason: "invalid_params",
          message: "missing field `baseRef`",
        },
      },
    );
    expect(resolveWorkEntryToolPresentation(remoteFailure)?.displayName).toBe(
      'Failed to launch "Fix remote worktree" on lidge: missing field `baseRef`',
    );

    const framedErrorBody = JSON.stringify({
      status: "error",
      error: { reason: "peer_offline", message: "Host lidge is offline" },
    });
    const framedFailure = toolEntry(
      "goat.goat_thread_launch",
      { title: "Verify Linux suite", host: "lidge" },
      [
        {
          type: "text",
          text: `<untrusted_tool_output_012345abcdef tool="thread.launch">\n${framedErrorBody}\n</untrusted_tool_output_012345abcdef>`,
        },
      ],
    );
    expect(resolveWorkEntryToolPresentation(framedFailure)?.displayName).toBe(
      'Failed to launch "Verify Linux suite" on lidge: Host lidge is offline',
    );

    const localTitleOnly = toolEntry(
      "goat.goat_call",
      { path: "thread.launch", args: { title: "Local refactor" } },
      { status: "error", error: { reason: "project_not_found" } },
    );
    expect(resolveWorkEntryToolPresentation(localTitleOnly)?.displayName).toBe(
      'Failed to launch "Local refactor": project_not_found',
    );

    const bareFailure: WorkLogPresentationEntry = {
      id: "bare-launch-fail",
      createdAt: "2026-12-18T00:00:00.000Z",
      tone: "tool",
      label: "goat.goat_thread_launch",
      toolLifecycleStatus: "failed",
      itemType: "dynamic_tool",
      toolData: { input: {}, output: { isError: true } },
    };
    expect(resolveWorkEntryToolPresentation(bareFailure)?.displayName).toBe(
      "Failed to launch a project thread",
    );

    // Redacts credentials, ignores malformed untrusted frames, prefers structured errors over
    // unrelated leading text blocks, and never leaks arbitrary entry.detail text.
    const secretFailure = toolEntry(
      "goat.goat_call",
      { path: "thread.launch", args: { title: "Auth check", host: "lidge" } },
      {
        status: "error",
        error: {
          message: "rejected Bearer tok_supersecretvalue12345 for https://bot:hunter2@git.example/repo",
        },
      },
    );
    const secretLabel = resolveWorkEntryToolPresentation(secretFailure)?.displayName ?? "";
    expect(secretLabel).toContain("Bearer [REDACTED]");
    expect(secretLabel).not.toContain("tok_supersecretvalue12345");
    expect(secretLabel).not.toContain("hunter2");

    const malformedFrameFailure = toolEntry(
      "goat.goat_thread_launch",
      { title: "Truncated frame", host: "lidge" },
      [
        {
          type: "text",
          text: '<untrusted_tool_output_012345abcdef tool="thread.launch">\n{"status":"error","error":{"message":"cut"}}',
        },
      ],
    );
    expect(
      resolveWorkEntryToolPresentation({ ...malformedFrameFailure, toolLifecycleStatus: "failed" })
        ?.displayName,
    ).toBe('Failed to launch "Truncated frame" on lidge');

    const multiBlockFailure = toolEntry(
      "goat.goat_thread_launch",
      { title: "Multi block", host: "lidge" },
      [
        { type: "text", text: "unrelated diagnostic note" },
        {
          type: "text",
          text: JSON.stringify({
            status: "error",
            error: { reason: "remote_target_folder_required", message: "Need cwd or projectId" },
          }),
        },
      ],
    );
    expect(resolveWorkEntryToolPresentation(multiBlockFailure)?.displayName).toBe(
      'Failed to launch "Multi block" on lidge: Need cwd or projectId',
    );

    const detailFallbackAttempt: WorkLogPresentationEntry = {
      ...bareFailure,
      detail: "Bearer secret_detail_token_99999",
    };
    expect(resolveWorkEntryToolPresentation(detailFallbackAttempt)?.displayName).toBe(
      "Failed to launch a project thread",
    );
  });
});

describe("commands that only inspect files", () => {
  const entry = (
    id: string,
    input: string,
    commandActions: Extract<
      OrchestrationV2TurnItem,
      { type: "command_execution" }
    >["commandActions"],
  ): WorkLogPresentationEntry => ({
    id,
    createdAt: "2026-01-01T00:00:00.000Z",
    label: "Ran command",
    tone: "tool",
    command: input,
    itemType: "command_execution",
    toolLifecycleStatus: "completed",
    structuredPayload: commandItem({ input, ...(commandActions ? { commandActions } : {}) }),
  });

  it("takes the row kind from the command's actions and keeps real commands as commands", () => {
    expect(toolGroupAction(entry("r", "cat a.ts", [{ type: "read", path: "a.ts" }]))).toBe("read");
    expect(toolGroupAction(entry("l", "ls src", [{ type: "list", path: "src" }]))).toBe("list");
    expect(toolGroupAction(entry("s", "rg foo", [{ type: "search", query: "foo" }]))).toBe(
      "code-search",
    );
    expect(
      toolGroupAction(
        entry("m", "rg foo && cat a.ts", [
          { type: "search", query: "foo" },
          { type: "read", path: "a.ts" },
        ]),
      ),
    ).toBe("code-search");
    expect(toolGroupAction(entry("c", "vp test run", []))).toBe("command");
    expect(toolGroupAction(entry("u", "vp test run", undefined))).toBe("command");
  });

  it("labels each kind with its file or query", () => {
    expect(formatCommandActionsLabel([{ type: "read", path: "src/a.ts" }])).toBe("Read src/a.ts");
    expect(
      formatCommandActionsLabel([
        { type: "read", path: "a.ts" },
        { type: "read", path: "b.ts" },
      ]),
    ).toBe("Read a.ts +1 more");
    expect(formatCommandActionsLabel([{ type: "list", path: "apps/web" }])).toBe("Listed apps/web");
    expect(formatCommandActionsLabel([{ type: "list", path: "." }])).toBe("Listed files");
    expect(
      formatCommandActionsLabel([{ type: "list", path: "provider" }], {
        formatPath: (path) => `repo/${path}`,
      }),
    ).toBe("Listed provider");
    expect(
      formatCommandActionsLabel([{ type: "search", query: "useEffect", path: "apps/web/src" }]),
    ).toBe("Searched useEffect in src");
    expect(
      formatCommandActionsLabel(
        [
          { type: "search", query: "foo", path: "src" },
          { type: "read", path: "/repo/src/a.ts" },
        ],
        { active: true, formatPath: (path) => path.replace("/repo/", "") },
      ),
    ).toBe("Searching foo in src, reading src/a.ts");
  });

  it("summarizes reads by distinct file and merges exploration kinds", () => {
    const reads = [
      entry("r1", "cat a.ts", [{ type: "read", path: "a.ts" }]),
      entry("r2", "sed -n 1,40p a.ts", [{ type: "read", path: "a.ts" }]),
      entry("r3", "cat b.ts c.ts", [
        { type: "read", path: "b.ts" },
        { type: "read", path: "c.ts" },
      ]),
    ];
    expect(summarizeToolGroup(reads).summary).toBe("Read 3 files");
    expect(toolGroupSummaryKind(reads)).toBe("read");
    expect(
      summarizeToolGroup([
        ...reads,
        entry("l1", "ls", [{ type: "list" }]),
        entry("s1", "rg foo", [{ type: "search", query: "foo" }]),
        entry("c1", "vp test run", []),
      ]).summary,
    ).toBe("Explored 3 files, 1 search, 1 list and ran 1 command");
    expect(
      toolGroupSummaryKind([...reads, entry("s2", "rg foo", [{ type: "search", query: "foo" }])]),
    ).toBe("code-search");
  });

  it("counts each kind a mixed command ran without counting the command twice", () => {
    const listAndRead = entry("m1", "ls src && cat a.ts", [
      { type: "list", path: "src" },
      { type: "read", path: "a.ts" },
    ]);
    expect(summarizeToolGroup([listAndRead]).summary).toBe("Explored 1 file, 1 list");
    expect(
      summarizeToolGroup([
        listAndRead,
        entry("s1", "rg foo src && rg bar src", [
          { type: "search", query: "foo", path: "src" },
          { type: "search", query: "bar", path: "src" },
        ]),
        entry("c1", "vp test run", []),
        entry("c2", "git status", []),
        {
          id: "w1",
          createdAt: "2026-01-01T00:00:00.000Z",
          label: "Search",
          tone: "tool",
          itemType: "web_search",
        },
      ]).summary,
    ).toBe("Explored 1 file, 2 searches, 1 list, ran 2 commands, and searched the web 1 time");
  });
});

describe("workEntryViewedImagePath", () => {
  it("omits failed image reads from viewed-image previews", () => {
    const base: WorkLogPresentationEntry = {
      id: "read-image",
      createdAt: "2026-01-01T00:00:00.000Z",
      tone: "tool",
      label: "Read",
      detail: "screenshots/missing.png",
      viewedImagePath: "screenshots/missing.png",
      itemType: "dynamic_tool",
    };
    expect(workEntryViewedImagePath({ ...base, toolLifecycleStatus: "failed" })).toBeNull();
    expect(workEntryViewedImagePath({ ...base, toolLifecycleStatus: "completed" })).toBe(
      "screenshots/missing.png",
    );
  });

  it("withholds a Read's image preview until the Read has finished", () => {
    const read: WorkLogPresentationEntry = {
      id: "read",
      createdAt: "2026-01-01T00:00:00.000Z",
      label: "Read",
      tone: "tool",
      itemType: "dynamic_tool",
      viewedImagePath: "/repo/out/later3.png",
    };

    expect(workEntryViewedImagePath({ ...read, toolLifecycleStatus: "inProgress" })).toBeNull();
    expect(workEntryViewedImagePath({ ...read, toolLifecycleStatus: "completed" })).toBe(
      "/repo/out/later3.png",
    );
  });
});

describe("workEntriesViewedImages", () => {
  const read = (
    id: string,
    path: string,
    toolLifecycleStatus: NonNullable<WorkLogPresentationEntry["toolLifecycleStatus"]>,
  ): WorkLogPresentationEntry => ({
    id,
    createdAt: "2026-01-01T00:00:00.000Z",
    label: "Read",
    tone: "tool",
    itemType: "dynamic_tool",
    viewedImagePath: path,
    toolLifecycleStatus,
  });

  it("marks an image pending until a Read of it finishes", () => {
    expect(
      workEntriesViewedImages([
        read("done", "/repo/a.png", "completed"),
        read("running", "/repo/b.png", "inProgress"),
        read("missing", "/repo/c.png", "failed"),
        read("again", "/repo/a.png", "inProgress"),
      ]),
    ).toEqual([
      { path: "/repo/a.png", pending: false },
      { path: "/repo/b.png", pending: true },
    ]);
    expect(
      workEntriesViewedImages([
        read("running", "/repo/b.png", "inProgress"),
        read("done", "/repo/b.png", "completed"),
      ]),
    ).toEqual([{ path: "/repo/b.png", pending: false }]);
  });

  it("orders the finished images like the strip shows them", () => {
    expect(
      workEntriesViewedImagePaths([
        read("first", "/repo/a.png", "inProgress"),
        read("other", "/repo/b.png", "completed"),
        read("again", "/repo/a.png", "completed"),
      ]),
    ).toEqual(["/repo/a.png", "/repo/b.png"]);
  });
});

describe("resolveViewedImageAsset", () => {
  it("requests the file the agent read when its name holds %, # or ?", () => {
    const path = "/Users/me/.grok/sessions/%2FUsers%2Fme%2Fproject/shot #1?/1.jpg";
    expect(
      resolveViewedImageAsset(path, { threadId: ThreadId.make("thread"), workspaceRoot: "/repo" }),
    ).toEqual({
      resource: { _tag: "media-file", threadId: ThreadId.make("thread"), path },
      alt: "1.jpg",
      srcFragment: "",
    });
  });

  it("still decodes a file URL", () => {
    expect(
      resolveViewedImageAsset("file:///repo/my%20shot.png", { threadId: ThreadId.make("thread") })
        ?.resource.path,
    ).toBe("/repo/my shot.png");
  });
});

describe("summarizeToolGroup read counts", () => {
  const read = (id: string, filePath: string, offset?: number): WorkLogPresentationEntry => ({
    id,
    createdAt: "2026-11-27T00:00:00.000Z",
    label: "Read",
    tone: "tool",
    itemType: "dynamic_tool",
    toolTitle: "Read",
    toolLifecycleStatus: "completed",
    structuredPayload: {
      id: TurnItemId.make(id),
      threadId: ThreadId.make("thread"),
      runId: null,
      nodeId: null,
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: 0,
      status: "completed",
      title: null,
      startedAt: null,
      completedAt: null,
      updatedAt: DateTime.makeUnsafe("2026-11-27T00:00:00.000Z"),
      type: "dynamic_tool",
      toolName: "Read",
      input: offset === undefined ? { file_path: filePath } : { file_path: filePath, offset },
    },
  });

  it("counts a file read in several chunks once, as edits do", () => {
    expect(
      summarizeToolGroup([
        read("a1", "/repo/src/a.ts"),
        read("a2", "/repo/src/a.ts", 200),
        read("b", "/repo/src/b.ts"),
      ]).summary,
    ).toBe("Read 2 files");
  });
});
