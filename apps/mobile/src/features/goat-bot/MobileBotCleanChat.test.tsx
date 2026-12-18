// @vitest-environment jsdom
import {
  buildGoatBotTimeline,
  goatBotConversationPreview,
  goatBotItemReaders,
} from "@goat2/client-runtime/goatBot";
import { MessageId, ThreadId, TurnItemId, type OrchestrationV2ProjectedTurnItem } from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import { describe, expect, it } from "vite-plus/test";

import { filterMobileBotTurnItems } from "../../lib/mobileInternalTurnNotice";

const threadId = ThreadId.make("thr-bot-clean");

function item(
  id: string,
  atIso: string,
  type: "user_message" | "assistant_message",
  text: string,
  extra: Record<string, unknown> = {},
): OrchestrationV2ProjectedTurnItem {
  const at = DateTime.makeUnsafe(atIso);
  const base = {
    id: TurnItemId.make(id),
    threadId,
    runId: null,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: 0,
    status: "completed" as const,
    title: null,
    startedAt: at,
    completedAt: at,
    updatedAt: at,
    messageId: MessageId.make(`msg-${id}`),
  };
  return {
    position: 0,
    visibility: "local",
    sourceThreadId: threadId,
    sourceItemId: base.id,
    item:
      type === "user_message"
        ? ({
            ...base,
            type: "user_message",
            inputIntent: "turn_start",
            text,
            attachments: [],
            createdBy: "user",
            creationSource: "mobile",
            ...extra,
          } as OrchestrationV2ProjectedTurnItem["item"])
        : ({
            ...base,
            type: "assistant_message",
            text,
            streaming: false,
            ...extra,
          } as OrchestrationV2ProjectedTurnItem["item"]),
  };
}

describe("Mobile Bot Chat clean inline feed", () => {
  it("hides watchdog, runtime note, remote_reports, and cross-thread updates completely from Bot Chat rows and preview", () => {
    const turnItems = [
      item("u-1", "2026-12-18T10:15:00Z", "user_message", "진행 상황 알려줘"),
      item("b-1", "2026-12-18T10:15:05Z", "assistant_message", "현재 W1-A 진행 중입니다."),
      item(
        "wd-1",
        "2026-12-18T10:18:08Z",
        "user_message",
        '[GOAT watchdog: SILENT_DEATH] Your worker for "[bot-sprint-fleet-hub]" (thr_a749) stopped at 2026-12-18T10:18:08Z without reporting a result.',
        { createdBy: "system", creationSource: "web" },
      ),
      item(
        "ct-1",
        "2026-12-18T10:19:00Z",
        "user_message",
        '[GOAT: the agent in GOAT thread "thr_worker" sent this message, not the user.]\n\nDone.',
        { createdBy: "agent", creationSource: "mcp", senderThreadId: ThreadId.make("thr_worker") },
      ),
      item(
        "rr-1",
        "2026-12-18T10:19:30Z",
        "user_message",
        "<remote_reports>\nThread thr_worker (completed): 12 tests green.\n</remote_reports>",
        { createdBy: "agent", senderThreadId: ThreadId.make("thr_worker") },
      ),
      item(
        "rn-1",
        "2026-12-18T10:20:00Z",
        "user_message",
        "[GOAT runtime note: GOAT cleanly stopped and resumed this idle Antigravity process to save memory.]",
        { createdBy: "system", creationSource: "web" },
      ),
    ];

    const rows = buildGoatBotTimeline({
      visibleTurnItems: filterMobileBotTurnItems(turnItems),
      pendingInputs: [],
      readers: goatBotItemReaders,
      taskId: null,
      conversationOnly: true,
      answerReferences: true,
    });

    const contentRows = rows.filter((row) => row.kind !== "day");
    expect(contentRows.map((row) => ({ kind: row.kind, id: row.id }))).toEqual([
      { kind: "user", id: "u-1" },
      { kind: "bot", id: "b-1" },
    ]);
    // No watchdog/cross-thread/remote_reports/runtime_note appears as a user bubble OR event row.
    expect(rows.some((row) => row.kind === "event")).toBe(false);
    expect(rows.filter((row) => row.kind === "user")).toHaveLength(1);

    // Home tile preview shows the real bot reply, never "You: [GOAT watchdog: ...]".
    const preview = goatBotConversationPreview({
      rows,
      lastVisitedAt: "2026-12-18T10:10:00Z",
      active: false,
    });
    expect(preview?.text).toBe("현재 W1-A 진행 중입니다.");
  });

  it("suppresses leaked NO_REPLY + <USER_REQUEST> + <ADDITIONAL_METADATA> assistant bubbles including fenced code inside protocol blocks", () => {
    const leakedReply = [
      "NO_REPLY",
      "user",
      "<USER_REQUEST>",
      '[GOAT watchdog: SILENT_DEATH] Your worker for "[demo-lane] sample worker" (thr_worker_demo_01) stopped at 2026-12-18T10:36:11Z without reporting a result. Treat that work as failed: read its log, then retry it or tell the person.',
      "Silent worker recap (thr_worker_demo_01, completed silently): 5 command(s) (0 failed), 0 file edit(s), 4 other tool call(s).",
      "```ts",
      "const leakedCode = true;",
      "```",
      "Last assistant note: recap summary.",
      "</USER_REQUEST>",
      "<ADDITIONAL_METADATA>",
      "The current local time is: 2026-12-18T19:38:44+09:00.",
      "</ADDITIONAL_METADATA>",
    ].join("\n");

    const turnItems = [
      item("u-1", "2026-12-18T10:35:00Z", "user_message", "상태 확인해줘"),
      item("b-ok", "2026-12-18T10:35:10Z", "assistant_message", "정상 확인 완료했습니다."),
      item("b-leak", "2026-12-18T10:38:44Z", "assistant_message", leakedReply),
      item(
        "b-partial",
        "2026-12-18T10:39:00Z",
        "assistant_message",
        "정상 응답 본문입니다.\n\n<USER_REQUEST>\n[GOAT watchdog: STALLED]\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is: 2026-12-18T19:39:00+09:00.\n</ADDITIONAL_METADATA>",
      ),
    ];

    const rows = buildGoatBotTimeline({
      visibleTurnItems: filterMobileBotTurnItems(turnItems),
      pendingInputs: [],
      readers: goatBotItemReaders,
      taskId: null,
      conversationOnly: true,
      answerReferences: true,
    });

    const botRows = rows.filter((row) => row.kind === "bot");
    expect(botRows.map((row) => ({ id: row.id, text: row.text }))).toEqual([
      { id: "b-ok", text: "정상 확인 완료했습니다." },
      { id: "b-partial", text: "정상 응답 본문입니다." },
    ]);
  });

  it("strips runtime-note prefixes from decision deliveries so they render as decision events, never user bubbles", () => {
    const prefixedAnswered =
      "[GOAT runtime note: idle resume] Decision answered: Ship?\nDecision id: decision:t:1\nAnswer: Yes\nAnswered by: the person";
    const doublePrefixedWithdrawn =
      "[GOAT runtime note: idle resume] [GOAT runtime note: retry] Decision withdrawn: Old ask\nDecision id: decision:t:2";
    const turnItems = [
      item("d-1", "2026-12-18T10:40:00Z", "user_message", prefixedAnswered, {
        createdBy: "system",
        creationSource: "web",
      }),
      item("d-2", "2026-12-18T10:41:00Z", "user_message", doublePrefixedWithdrawn, {
        createdBy: "system",
        creationSource: "web",
      }),
    ];
    const filtered = filterMobileBotTurnItems(turnItems);
    const rows = buildGoatBotTimeline({
      visibleTurnItems: filtered,
      pendingInputs: [],
      readers: goatBotItemReaders,
      taskId: null,
      conversationOnly: true,
      answerReferences: true,
    });
    expect(rows.filter((row) => row.kind === "user")).toHaveLength(0);
    expect(rows.filter((row) => row.kind === "event").map((row) => row.text)).toEqual([
      "Answered · Yes",
      "Question closed",
    ]);
    expect(
      goatBotConversationPreview({
        rows,
        lastVisitedAt: "2026-12-18T10:00:00Z",
        active: false,
      }),
    ).toBeNull();
  });
});
