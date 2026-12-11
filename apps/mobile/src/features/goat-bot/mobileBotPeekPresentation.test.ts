import type { OrchestrationV2ProjectedTurnItem } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import {
  buildMobilePeekActivity,
  formatMobileStepDuration,
  humanizeMobileToolName,
  presentMobilePeekStep,
} from "./mobileBotPeekPresentation";

function projected(
  id: string,
  item: Record<string, unknown>,
  position = 0,
): OrchestrationV2ProjectedTurnItem {
  return {
    position,
    visibility: "local",
    sourceThreadId: "worker-1",
    sourceItemId: id,
    item: {
      id,
      threadId: "worker-1",
      runId: "run-1",
      ordinal: position,
      status: "completed",
      ...item,
    },
  } as unknown as OrchestrationV2ProjectedTurnItem;
}

describe("mobileBotPeekPresentation", () => {
  it("strips /bin/zsh -lc and leading cd prefixes and classifies simple read commands", () => {
    const gitStatus = presentMobilePeekStep(
      projected("cmd-1", {
        type: "command_execution",
        input: '/bin/zsh -lc "cd ~/.cache/goat2/scratch && git status -s"',
        exitCode: 0,
      }).item,
    );
    expect(gitStatus).toEqual({
      key: "run-1/cmd-1",
      label: "Ran git status -s",
      kind: "run",
      active: false,
    });

    const catFile = presentMobilePeekStep(
      projected("cmd-2", {
        type: "command_execution",
        input: '/bin/zsh -lc "cat /Users/jun/repo/apps/mobile/src/App.tsx"',
        exitCode: 0,
      }).item,
    );
    expect(catFile?.label).toBe("Read src/App.tsx");
    expect(catFile?.kind).toBe("read");

    const rgSearch = presentMobilePeekStep(
      projected("cmd-3", {
        type: "command_execution",
        input: 'bash -lc "rg MobileBotPeek apps/mobile"',
        status: "running",
      }).item,
      { active: true },
    );
    expect(rgSearch?.label).toBe("Searching MobileBotPeek");
    expect(rgSearch?.kind).toBe("read");
    expect(rgSearch?.active).toBe(true);
  });

  it("humanizes goat-direct.goat_call, Universal Code Mode (goat_run / code.run), mcp__* and snake_case tools", () => {
    const threadRead = presentMobilePeekStep(
      projected("mcp-1", {
        type: "dynamic_tool",
        toolName: "goat-direct.goat_call",
        input: { path: "thread.read", args: { threadId: "thr_1" } },
      }).item,
    );
    expect(threadRead?.label).toBe("Read a GOAT thread");
    expect(threadRead?.label).not.toContain("goat-direct");
    expect(threadRead?.kind).toBe("read");

    const codeModeDirect = presentMobilePeekStep(
      projected("mcp-2", {
        type: "dynamic_tool",
        toolName: "goat_run",
        input: { code: "return 1;" },
      }).item,
    );
    expect(codeModeDirect?.label).toBe("Ran code mode");
    expect(codeModeDirect?.kind).toBe("run");

    const codeModeWrapped = presentMobilePeekStep(
      projected("mcp-3", {
        type: "dynamic_tool",
        toolName: "goat-direct.goat_call",
        input: { path: "code.run", args: { code: "return 1;" } },
        status: "running",
      }).item,
      { active: true },
    );
    expect(codeModeWrapped?.label).toBe("Running code mode");
    expect(codeModeWrapped?.kind).toBe("run");

    const genericMcp = humanizeMobileToolName("mcp__github_enterprise__list_pull_requests");
    expect(genericMcp.label).toBe("List pull requests");
    expect(genericMcp.label).not.toContain("mcp__");

    const snakeBuiltin = humanizeMobileToolName("grep_search", { active: true });
    expect(snakeBuiltin).toEqual({ label: "Searching files", kind: "read" });
  });

  it("handles file_change, file_search, web_search, subagent, and filters report tools and user messages", () => {
    const fileEdit = presentMobilePeekStep(
      projected("fc-1", {
        type: "file_change",
        fileName: "/repo/apps/mobile/src/features/goat-bot/MobileBotPeek.tsx",
      }).item,
    );
    expect(fileEdit?.label).toBe("Edited goat-bot/MobileBotPeek.tsx");
    expect(fileEdit?.kind).toBe("edit");

    const fileSearch = presentMobilePeekStep(
      projected("fs-1", {
        type: "file_search",
        pattern: "MobileBotWorkRow",
      }).item,
    );
    expect(fileSearch?.label).toBe("Searched MobileBotWorkRow");
    expect(fileSearch?.kind).toBe("read");

    const webSearch = presentMobilePeekStep(
      projected("ws-1", {
        type: "web_search",
        patterns: ["hermes intl"],
      }).item,
    );
    expect(webSearch?.label).toBe("Searched hermes intl");
    expect(webSearch?.kind).toBe("read");

    const subagent = presentMobilePeekStep(
      projected("sa-1", {
        type: "subagent",
        title: "A-Gate Auditor",
        prompt: "Review the plan",
      }).item,
    );
    expect(subagent?.label).toBe("Started A-Gate Auditor");

    // Report tools (direct, canonical alias, goat_call wrapper, OpenCode-prefixed) are excluded (GOAT 1 parity).
    for (const candidate of [
      { toolName: "goat_thread_report_result", input: { summary: "done" } },
      { toolName: "goat_channel_task_report", input: { summary: "done" } },
      { toolName: "goat-thr1_goat_thread_report_result", input: { summary: "done" } },
      { toolName: "goat-direct.goat_call", input: { path: "thread.report_result", args: {} } },
      { toolName: "goat-direct.goat_call", input: { path: "channel.task.report", args: {} } },
    ]) {
      const reportCall = presentMobilePeekStep(
        projected("rep-1", {
          type: "dynamic_tool",
          ...candidate,
        }).item,
      );
      expect(reportCall, JSON.stringify(candidate)).toBeNull();
    }

    // Server-classified commandActions win over raw piped shell input (GOAT 1 parity).
    const pipedRead = presentMobilePeekStep(
      projected("cmd-pipe", {
        type: "command_execution",
        input: "nl -ba apps/mobile/src/App.tsx | sed -n '1,80p'",
        commandActions: [{ type: "read", path: "/repo/apps/mobile/src/App.tsx" }],
        exitCode: 0,
      }).item,
    );
    expect(pipedRead?.label).toBe("Read src/App.tsx");
    expect(pipedRead?.kind).toBe("read");
  });

  it("groups contiguous tool steps into folds interleaved with assistant messages and strips boilerplate", () => {
    const rows: OrchestrationV2ProjectedTurnItem[] = [
      projected("u-1", { type: "user_message", text: "Worker brief stays in thread" }, 0),
      projected(
        "cmd-1",
        {
          type: "command_execution",
          input: '/bin/zsh -lc "git status -s"',
          startedAt: "2026-12-09T12:00:00.000Z",
          updatedAt: "2026-12-09T12:00:08.000Z",
        },
        1,
      ),
      projected(
        "mcp-1",
        {
          type: "dynamic_tool",
          toolName: "goat-direct.goat_call",
          input: { path: "thread.read" },
          toolSummary: "Created At: 2026-12-09\nCompleted At: 2026-12-09\nChecked thread",
          startedAt: "2026-12-09T12:00:08.000Z",
          updatedAt: "2026-12-09T12:00:15.000Z",
        },
        2,
      ),
      projected("msg-1", { type: "assistant_message", text: "Found two issues." }, 3),
      projected(
        "cmd-2",
        {
          type: "command_execution",
          input: "pnpm test",
          status: "running",
          startedAt: "2026-12-09T12:00:20.000Z",
          updatedAt: "2026-12-09T12:00:25.000Z",
        },
        4,
      ),
    ];

    const entries = buildMobilePeekActivity(rows, 20);
    expect(entries).toHaveLength(3);
    expect(entries[0]?.kind).toBe("work");
    if (entries[0]?.kind === "work") {
      expect(entries[0].completedSteps.map((s) => s.label)).toEqual([
        "Ran git status -s",
        "Read a GOAT thread · Checked thread",
      ]);
      expect(entries[0].durationLabel).toBe("15s");
      expect(entries[0].isRunning).toBe(false);
    }
    expect(entries[1]).toEqual({
      kind: "message",
      key: "msg-1",
      text: "Found two issues.",
    });
    expect(entries[2]?.kind).toBe("work");
    if (entries[2]?.kind === "work") {
      expect(entries[2].isRunning).toBe(true);
      expect(entries[2].runningSteps.map((s) => s.label)).toEqual(["Running pnpm test"]);
    }

    // Empty/whitespace assistant messages do not split contiguous tool folds; limit <= 0 returns [].
    const withEmpty = buildMobilePeekActivity(
      [
        projected("c-a", { type: "command_execution", input: "git status" }, 0),
        projected("m-empty", { type: "assistant_message", text: "   " }, 1),
        projected("c-b", { type: "command_execution", input: "git diff" }, 2),
      ],
      20,
    );
    expect(withEmpty).toHaveLength(1);
    expect(withEmpty[0]?.kind === "work" ? withEmpty[0].completedSteps : []).toHaveLength(2);
    expect(buildMobilePeekActivity(rows, 0)).toEqual([]);
  });

  it("formats durations with plain Hermes-safe arithmetic", () => {
    expect(formatMobileStepDuration(0)).toBe("<1s");
    expect(formatMobileStepDuration(9_400)).toBe("9s");
    expect(formatMobileStepDuration(75_000)).toBe("1m 15s");
    expect(formatMobileStepDuration(3_660_000)).toBe("1h 1m");
  });
});
