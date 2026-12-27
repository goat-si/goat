// Walks the shared definitions and builders of the work log's labels, so a label added there without a translation fails here.
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  computerUseDisplayInput,
  computerUseResult,
  computerUseRun,
  COMPUTER_USE_RUN_STATUS_LABELS,
} from "@goat2/client/runtime/work-log/computerUse";
import {
  commandlessCommandLabel,
  commandVerb,
  contextCompactionLabel,
  formatCommandActionsLabel,
  resolveWorkEntryToolPresentation,
} from "@goat2/client/runtime/work-log/presentation";
import { turnItemWorkLogEntry } from "@goat2/client/runtime/work-log/turnItemEntry";
import {
  GOAT_MCP_TOOL_NAMES,
  resolveGoatMcpToolDefinition,
} from "@goat2/client/runtime/shared/goatMcpToolPresentation";
import { formatReadToolLabel, formatSearchToolLabel } from "@goat2/client/runtime/shared/toolActivityLabels";
import { formatThreadLaunchFailureLabel, providerErrorPresentation, type ProviderErrorItem } from "@goat2/client/work-log";
import {
  describeUserInputResponder,
  OrchestrationV2TurnItem,
  ProviderRequestKind,
  type OrchestrationV2CommandAction,
  type OrchestrationV2ProjectedTurnItem,
  type UserInputAttachmentAnswerPayload,
} from "@goat2/contracts";
import { dynamicToolTitle } from "@goat2/client/runtime/shared/toolActivity";
import * as DateTime from "effect/DateTime";
import { beforeAll, describe, expect, it } from "vitest";
import { fileChangeRowLabel } from "../components/chat/fileChangeInlineDiff.logic";
import { getQuestionAnswerAttribution } from "../timeline/workLogUserInput";
import { loadWebLocale, SUPPORTED_WEB_LOCALES, type WebLocale } from "./index.ts";
import { localizeWorkLabel } from "./workLabels.ts";

/** A built label and the values in it that every language keeps. */
type Built = readonly [label: string, ...values: string[]];

const LIFECYCLES = [undefined, "inProgress", "completed", "failed", "declined", "stopped", "idle"] as const;
const toolLabel = (toolName: string, status: (typeof LIFECYCLES)[number], input: unknown = {}, output?: unknown): string => {
  const presentation = resolveWorkEntryToolPresentation({
    label: toolName,
    toolTitle: toolName,
    toolData: { toolName, input, output },
    ...(status === undefined ? {} : { toolLifecycleStatus: status }),
  });
  if (!presentation) throw new Error("no presentation for " + toolName);
  return presentation.displayName;
};

const TARGET_TOOLS = ["link_pull_request", "unlink_pull_request", "watch_pull_request", "unwatch_pull_request"];
function goatToolLabels(): Built[] {
  const names = [...GOAT_MCP_TOOL_NAMES].filter((name) => resolveGoatMcpToolDefinition(name) !== null);
  return [
    ...names.flatMap((name): Built[] => [
      [resolveGoatMcpToolDefinition(name)!.displayName],
      ...LIFECYCLES.map((status): Built => [toolLabel(name, status)]),
    ]),
    ...TARGET_TOOLS.flatMap((name) => LIFECYCLES.map((status): Built => [toolLabel(name, status, { number: 12 }), "PR #12"])),
    [toolLabel("link_pull_request", "completed", { url: "https://gitlab.com/a/b/-/merge_requests/7" }), "MR #7"],
  ];
}

const item = (fields: Record<string, unknown>) => fields as unknown as OrchestrationV2TurnItem;
const rowOf = (fields: Record<string, unknown>) =>
  ({
    item: item({ id: "item", runId: null, title: null, status: "completed", startedAt: null, updatedAt: DateTime.makeUnsafe(0), ...fields }),
  }) as unknown as OrchestrationV2ProjectedTurnItem;
const ITEM_FIELDS: Readonly<Record<string, Record<string, unknown>>> = {
  file_change: { fileName: "a.ts" },
  command_execution: { input: "ls" },
  checkpoint: { files: [] },
  error: { failure: { class: "provider_error", message: "boom" } },
  dynamic_tool: { toolName: null, input: {} },
};
function turnItemLabels(): Built[] {
  const types = OrchestrationV2TurnItem.members.map((member) => member.fields.type.literal);
  expect(types.length).toBeGreaterThan(20);
  const labels = (fields: Record<string, unknown>, ...toolNames: string[]): Built[] => {
    const entry = turnItemWorkLogEntry(rowOf(fields));
    const values = ["a.ts", "src", "useThing"];
    // A tool without a title shows its own name.
    return [entry.label, entry.toolTitle ?? "Tool"].filter((label) => !toolNames.includes(label)).flatMap((label): Built[] => [
      [label, ...values],
      [label.charAt(0).toUpperCase() + label.slice(1), ...values],
    ]);
  };
  return [
    // A system notice shows the host's own message.
    ...types.filter((type) => type !== "system_notice").flatMap((type) => labels({ type, ...ITEM_FIELDS[type] })),
    ...labels({ type: "file_change", fileName: "a.ts", changes: [{ path: "a.ts" }, { path: "b.ts" }] }),
    ...labels({ type: "file_search", input: { pattern: "useThing", path: "src" } }),
    ...labels({ type: "dynamic_tool", toolName: "read", input: { path: "src/a.ts" } }, "read"),
    ...labels({ type: "dynamic_tool", toolName: "read", input: {} }, "read"),
    ...labels({ type: "user_input_request", questionAnswer: { answers: {} } }),
    ...ProviderRequestKind.literals.map((requestKind): Built => {
      const { detail } = turnItemWorkLogEntry(rowOf({ type: "approval_request", requestKind }));
      return [detail ?? ""];
    }),
  ];
}

function fileLabels(): Built[] {
  const read = (path: string): OrchestrationV2CommandAction => ({ type: "read", path });
  const list = (path?: string): OrchestrationV2CommandAction => ({ type: "list", ...(path ? { path } : {}) });
  const search = (query?: string, path?: string): OrchestrationV2CommandAction =>
    ({ type: "search", ...(query ? { query } : {}), ...(path ? { path } : {}) });
  const runs: ReadonlyArray<ReadonlyArray<OrchestrationV2CommandAction>> = [
    [read("a.ts")],
    [read("a.ts"), read("b.ts"), read("c.ts")],
    [read(".")],
    [list()],
    [list("src")],
    [list("src"), list("docs")],
    [search()],
    [search(), search("foo")],
    [search("foo")],
    [search("foo", "src")],
    [search("foo bar", "src"), search("baz")],
    [search(undefined, "src")],
    [search("foo", "src"), read("a.ts")],
    [read("a.ts"), read("b.ts"), list(), search("foo", "src")],
  ];
  const change = (operations: string[]) =>
    fileChangeRowLabel({
      type: "file_change",
      fileName: "a.ts",
      changes: operations.map((operation, index) => ({ path: index === 0 ? "src/a.ts" : "src/b" + index + ".ts", operation })),
    } as unknown as Extract<OrchestrationV2TurnItem, { type: "file_change" }>);
  const values = ["foo bar", "foo", "a.ts", "src", "**/*.ts"];
  return [
    ...runs.flatMap((actions) => [false, true].map((active): Built => [formatCommandActionsLabel(actions, { active }), ...values])),
    [formatReadToolLabel(""), ...values],
    [formatReadToolLabel("", 2), ...values],
    [formatReadToolLabel("a.ts", 2), ...values],
    ...[{ glob: "**/*.ts" }, { glob: "**/*.ts", path: "src" }, { query: "foo", path: "src" }, { path: "src" }, { query: "foo" }]
      .map((input): Built => [formatSearchToolLabel({ input }) ?? "", ...values]),
    ...[["add"], ["delete"], ["move"], ["update"], ["add", "add"], ["add", "delete", "move"]].map((operations): Built => [change(operations), ...values]),
    ["src/a.ts +2 more", "src/a.ts"],
  ];
}

function statusLabels(): Built[] {
  const statuses = ["inProgress", "completed", "failed", "declined", "stopped", "idle"] as const;
  const compaction = (status: string, tokens = {}): Built =>
    [contextCompactionLabel({ status, ...tokens } as Parameters<typeof contextCompactionLabel>[0]), "12.3K", "4.5K"];
  const provider = (fields: Partial<ProviderErrorItem>): Built[] => {
    const { label, detail } = providerErrorPresentation({
      type: "error",
      status: "failed",
      failure: { class: "provider_error", message: "503" },
      ...fields,
    });
    return [[label], [detail, "ms"], [detail.replace("503", ""), "ms"]];
  };
  const retry = { attempt: 2, maxAttempts: 3, retryDelayMs: 5_500 };
  return [
    ...statuses.flatMap((status): Built[] => [
      [commandVerb(status)],
      [commandlessCommandLabel({ itemType: "command_execution", label: "Command" }, status) ?? ""],
    ]),
    ...["running", "completed", "failed", "cancelled", "interrupted"].map((status) => compaction(status)),
    compaction("completed", { beforeTokenCount: 12_300, afterTokenCount: 4_500 }),
    ...provider({}),
    ...provider({ failure: { class: "usage_limit", message: "503" } }),
    ...(["running", "completed", "failed", "cancelled"] as const).flatMap((status) => provider({ status, retry })),
    ...provider({ status: "running", retry: { attempt: 1, maxAttempts: null, retryDelayMs: 250 } }),
    ...provider({ status: "failed", failure: { class: "usage_limit", message: "503" }, retry }),
    ...[{}, { title: "Fix it" }, { host: "mini" }, { title: "Fix it", host: "mini" }].flatMap((input) =>
      [undefined, { isError: true, error: "E42" }].map((output): Built => [formatThreadLaunchFailureLabel(input, output), "Fix it", "mini", "E42"])),
    [dynamicToolTitle("js", {}) ?? ""],
    [dynamicToolTitle("cua_repl.js", {}) ?? ""],
    [dynamicToolTitle("Skill", { skill: "review" }) ?? "", "review"],
  ];
}

const computerUseSource = readFileSync(
  resolve(dirname(fileURLToPath(import.meta.url)), "../../../../packages/goat2-client/runtime/work-log/computerUse.ts"),
  "utf8",
);
/** The keys of a private table of computerUse.ts, so a new action or reason joins this walk by itself. */
function sharedKeys(table: string): string[] {
  const body = new RegExp("const " + table + ": Readonly<Record<string, string>> = \\{([\\s\\S]*?)\\n\\};").exec(computerUseSource)?.[1] ?? "";
  const keys = [...body.matchAll(/^ {2}(\w+):/gmu)].map((match) => match[1]!);
  expect(keys.length, table).toBeGreaterThan(2);
  return keys;
}
function computerUseLabels(): Built[] {
  const values = ["Finder", "cmd+s", "Enter", "AXMoved", "AXGroup", "tree children unsupported"];
  const run = (tool: string, input: unknown): Built[] => {
    const { summary, target } = computerUseRun(item({ type: "dynamic_tool", toolName: "cua-driver." + tool, input }))!;
    return [[summary, ...values], ...(target === null ? [] : [[target, ...values] as const])];
  };
  const wait = computerUseRun(item({ type: "dynamic_tool", toolName: "cua-driver.wait_for_window_settle", input: {} }));
  const note = (outcome: string, reason: string): Built =>
    [computerUseResult(wait, "succeeded", { settle: { outcome, reason } }).note ?? "", ...values];
  const typed = (text: string): Built => [(computerUseDisplayInput("cua-driver.type_text", { text }) as { text: string }).text];
  return [
    ...sharedKeys("SUMMARIES").flatMap((tool) => run(tool, { pid: 1 })),
    ...["click", "double_click", "right_click"].flatMap((tool) => [
      ...run(tool, { element_index: 4 }),
      ...run(tool, { pid: 5, window_id: 7, x: 10, y: 20 }),
    ]),
    ...["", "a", "hunter2"].flatMap((text) => run("type_text", { text })),
    ...run("press_key", {}),
    ...run("press_key", { key: "s", modifiers: ["cmd"] }),
    ...run("press_key", { key: "Enter" }),
    ...run("hotkey", {}),
    ...run("hotkey", { keys: ["cmd", "s"] }),
    ...run("scroll", {}),
    ...["up", "down", "left", "right"].flatMap((direction) => run("scroll", { direction })),
    ...run("launch_app", {}),
    ...run("launch_app", { name: "Finder" }),
    typed("a"),
    typed("hunter2"),
    ...sharedKeys("SETTLE_REASONS").map((reason) => note("unsupported", reason)),
    note("pending", "deadline"),
    note("destroyed", "window_destroyed"),
    note("unsupported", ""),
    note("unsupported", "observer_unavailable"),
    note("unsupported", "notification_unsupported:AXMoved"),
    note("unsupported", "private_or_unknown_focus:tree_children_unsupported:AXGroup"),
    ...Object.values(COMPUTER_USE_RUN_STATUS_LABELS).map((label): Built => [label]),
  ];
}

type Responder = NonNullable<Parameters<typeof describeUserInputResponder>[0]["respondedBy"]>;
function responderLabels(): Built[] {
  const responder = (fields: Record<string, unknown>) => ({ reason: "R1", ...fields }) as unknown as Responder;
  const agent = (fields: Record<string, unknown>) => responder({ type: "agent", threadId: "thr", environmentId: null, title: "Lead", ...fields });
  const responders = [
    responder({ type: "user" }),
    agent({}),
    agent({ environmentId: "env" }),
    agent({ relayedFromUser: true }),
    agent({ relayedFromUser: true, environmentId: "env" }),
    responder({ type: "client" }),
    responder({ type: "client", label: "Lead" }),
  ];
  return [
    [describeUserInputResponder({ status: "expired" })],
    [describeUserInputResponder({ status: "cancelled" })],
    [describeUserInputResponder({ decision: "cancel" })],
    [describeUserInputResponder({ decision: "cancel", respondedBy: responders[0]! })],
    [describeUserInputResponder({})],
    ...responders.flatMap((respondedBy): Built[] => {
      const attribution = getQuestionAnswerAttribution({ respondedBy } as unknown as UserInputAttachmentAnswerPayload);
      return [[describeUserInputResponder({ respondedBy }), "Lead"], ...(attribution === null ? [] : [[attribution, "Lead", "R1"] as const])];
    }),
  ];
}

const BUILDERS = { goatToolLabels, turnItemLabels, fileLabels, statusLabels, computerUseLabels, responderLabels };

// Names the languages keep, and the English words German shares.
const PRODUCT_NAMES = /\b(?:GOAT Bot|GOAT|goatclaw|OpenCodex|Codex Home|Code Mode|JavaScript|Webhook|MCP|HTML|SSH|ACP|PR|MR)\b/gu;
const GLOSSARY: Readonly<Record<string, RegExp>> = { ko: /\b(?:diff|git)\b/gu, zh: /\b(?:git|token)\b/gu, ja: /\b(?:git)\b/gu };
const GERMAN_WORDS = new Set(
  "an app apps alias bot bots browser code diff fork git host hosts hub in orchestrator remote review script start status tab tabs thread threads tokens tool upload webhook worktree worktrees client pull request requests snapshot screenshot workflow dialog element option plan skill text uploads web labels merge branches person theme fallback repository cloud checkpoint".split(" "),
);
/** Labels that read the same in a language. */
const SAME_WORD: Partial<Record<WebLocale, readonly string[]>> = {
  de: ["Tool", "Fork", "Skill: review"],
  es: ["Skill: review"],
  fr: ["Notification"],
  "pt-BR": ["Skill: review"],
};
const words = (text: string) => text.match(/[A-Za-z]{2,}/gu) ?? [];

/** The English words left in a translated label once its values and product names are taken out. */
function englishLeft(locale: WebLocale, [label, ...values]: Built, vocabulary: ReadonlySet<string>): string[] {
  const strip = (text: string) => values.reduce((rest, value) => rest.replaceAll(value, " "), text).replace(PRODUCT_NAMES, " ");
  const output = strip(localizeWorkLabel(label, locale));
  if (locale !== "de") return words(output.replace(GLOSSARY[locale] ?? /$^/u, " "));
  return words(output.replace(/[\p{L}-]*[^\x00-\x7F][\p{L}-]*/gu, " ")).filter(
    (word) => vocabulary.has(word.toLowerCase()) && !GERMAN_WORDS.has(word.toLowerCase()),
  );
}

describe("localizeWorkLabel", () => {
  beforeAll(async () => {
    await Promise.all(SUPPORTED_WEB_LOCALES.map((locale) => loadWebLocale(locale)));
  });

  for (const [name, build] of Object.entries(BUILDERS)) {
    it("translates every label of " + name + " into every language", () => {
      const built = build().filter(([label, ...values]) => words(values.reduce((rest, value) => rest.replaceAll(value, ""), label)).length > 0);
      expect(built.length).toBeGreaterThan(10);
      const vocabulary = new Set(built.flatMap(([label]) => words(label).map((word) => word.toLowerCase())));
      const problems: string[] = [];
      for (const entry of built) {
        const [label, ...values] = entry;
        expect(localizeWorkLabel(label, "en")).toBe(label);
        for (const locale of SUPPORTED_WEB_LOCALES) {
          if (locale === "en") continue;
          const output = localizeWorkLabel(label, locale);
          if (output === label && !SAME_WORD[locale]?.includes(label)) problems.push(locale + ": " + label);
          if (/\{\w+\}|workLabels\./u.test(output)) problems.push(locale + ": " + label + " => " + output);
          for (const value of values) if (label.includes(value) && !output.includes(value) && value !== "ms") problems.push(locale + " lost " + value + ": " + output);
        }
        for (const locale of ["ko", "de", "zh", "ja"] as const) {
          const left = englishLeft(locale, entry, vocabulary);
          if (left.length > 0) problems.push(locale + ": " + label + " => " + localizeWorkLabel(label, locale) + " [" + left.join(" ") + "]");
        }
      }
      expect([...new Set(problems)]).toEqual([]);
    });
  }

  it("reads naturally in Korean, German and Chinese", () => {
    const rows: ReadonlyArray<readonly [label: string, ko: string, de: string, zh: string]> = [
      ["Checked a GOAT thread's status", "GOAT 스레드 상태 확인", "Status eines GOAT-Threads prüfen", "查看 GOAT 线程状态"],
      ["Failed to read a GOAT thread", "GOAT 스레드 읽기 실패", "GOAT-Thread lesen: fehlgeschlagen", "读取 GOAT 线程：失败"],
      ["Declined to delete a project", "프로젝트 삭제 거절됨", "Projekt löschen: abgelehnt", "删除项目：已拒绝"],
      ["Stopped sending a message", "메시지 보내기 중단됨", "Nachricht senden: gestoppt", "发送消息：已停止"],
      ["Linked PR #12", "PR #12 연결", "PR #12 verknüpfen", "关联 PR #12"],
      ["Read thread", "스레드 읽기", "Thread lesen", "读取线程"],
      ["Read a.ts +2 more", "a.ts 외 2개 읽음", "a.ts +2 weitere gelesen", "已读取 a.ts 及另外 2 项"],
      ["Read file +2 more", "파일 3개 읽음", "Dateien gelesen: 3", "读取了 3 个文件"],
      ["Searched foo in src, read a.ts", "src에서 foo 검색, a.ts 읽음", "foo in src gesucht, a.ts gelesen", "已在 src 中搜索 foo，已读取 a.ts"],
      ["Changed 3 files", "파일 3개 변경", "3 Dateien geändert", "更改了 3 个文件"],
      ["503 Retrying in 5s.", "503 5초 후 다시 시도해요.", "503 In 5 Sek. folgt ein neuer Versuch.", "503 5 秒后重试。"],
      ["Click at 10, 20", "10, 20 위치 클릭", "Bei 10, 20 klicken", "点击 10, 20"],
    ];
    for (const [label, ko, de, zh] of rows) {
      expect([label, localizeWorkLabel(label, "ko"), localizeWorkLabel(label, "de"), localizeWorkLabel(label, "zh")]).toEqual([label, ko, de, zh]);
    }
    expect(localizeWorkLabel("Searched foo in src, read a.ts", "es")).toBe("Se buscó foo en src, se leyó a.ts");
  });

  it("keeps file names, queries and app names with spaces", () => {
    expect(localizeWorkLabel("Read My Notes/Plan B.pdf", "ko")).toBe("My Notes/Plan B.pdf 읽음");
    expect(localizeWorkLabel("Searched import { t } from in web", "ko")).toBe("web에서 import { t } from 검색");
    expect(localizeWorkLabel("Open Visual Studio Code", "ko")).toBe("Visual Studio Code 열기");
  });

  it("returns a title the builders did not write unchanged", () => {
    for (const title of [
      "",
      "toString",
      "__proto__",
      "Read the config and summarize it",
      "Read the config in src/app.ts",
      "Reading through the logs, then fixing the test",
      "Searched for usages of useWebT",
      "Searched the repository for usages",
      "Searched files for TODO comments",
      "Listed all open issues",
      "Created a helper for dates",
      "Edited the header, read a.ts",
      "Changed 3 files in the parser",
      "Failed to launch the dev server: port in use",
      "Failed to read a GOAT thread again",
      "Press the save button",
      "Open the settings page",
      "Click at the top, then wait",
      "Run a script that cleans up",
      "Retrying in a moment.",
      "mcp__linear__create_issue",
      "GitHub tool call failed",
      "코드 읽기",
    ]) {
      for (const locale of SUPPORTED_WEB_LOCALES) expect(localizeWorkLabel(title, locale)).toBe(title);
    }
  });
});
