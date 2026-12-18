import { MessageId, ThreadId, TurnItemId, type OrchestrationV2ProjectedTurnItem } from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import { describe, expect, it } from "vite-plus/test";

import {
  classifyMobileInternalTurn,
  filterMobileBotTurnItems,
  isHiddenInMobileBotChat,
  isNonUserInternalThreadMessage,
  isSuppressedMobileAssistantMessage,
  sanitizeMobileAssistantText,
  stripMobileInternalEnvelope,
} from "./mobileInternalTurnNotice";

const at = DateTime.makeUnsafe("2026-12-18T10:20:00Z");
const threadId = ThreadId.make("thr-bot");

function projectedUser(
  id: string,
  text: string,
  extra: Partial<{
    createdBy: "user" | "agent" | "system";
    creationSource: "web" | "mobile" | "mcp" | "server" | "provider";
    senderThreadId: ThreadId;
  }> = {},
): OrchestrationV2ProjectedTurnItem {
  return {
    position: 0,
    visibility: "local",
    sourceThreadId: threadId,
    sourceItemId: TurnItemId.make(id),
    item: {
      id: TurnItemId.make(id),
      threadId,
      runId: null,
      nodeId: null,
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: 0,
      status: "completed",
      title: null,
      startedAt: at,
      completedAt: at,
      updatedAt: at,
      type: "user_message",
      messageId: MessageId.make(`msg-${id}`),
      inputIntent: "turn_start",
      text,
      attachments: [],
      createdBy: extra.createdBy ?? "user",
      creationSource: extra.creationSource ?? "mobile",
      ...(extra.senderThreadId ? { senderThreadId: extra.senderThreadId } : {}),
    },
  };
}

describe("classifyMobileInternalTurn", () => {
  it("classifies host watchdog, work queue, and work ledger notices regardless of createdBy", () => {
    expect(
      classifyMobileInternalTurn({
        createdBy: "system",
        creationSource: "web",
        text: '[GOAT watchdog: SILENT_DEATH] Your worker for "lane-a" (thr_1) stopped without reporting a result.',
      }),
    ).toEqual({ kind: "watchdog", watchdogCode: "SILENT_DEATH" });

    expect(
      classifyMobileInternalTurn({
        text: '[GOAT watchdog: STALLED] Your worker for "lane-b" (thr_2) has made no progress.',
      }),
    ).toEqual({ kind: "watchdog", watchdogCode: "STALLED" });

    expect(
      classifyMobileInternalTurn({
        createdBy: "system",
        text: "[GOAT work queue] Two tasks are waiting for a lane.",
      }),
    ).toEqual({ kind: "watchdog", watchdogCode: "WORK_QUEUE" });

    expect(
      classifyMobileInternalTurn({
        createdBy: "system",
        text: "[GOAT work ledger: STOPPED_AGAIN] Worker stopped twice.",
      }),
    ).toEqual({ kind: "watchdog", watchdogCode: "STOPPED_AGAIN" });
  });

  it("classifies [GOAT runtime note: ...] notices and strips their envelope cleanly", () => {
    const raw =
      "[GOAT runtime note: GOAT cleanly stopped and resumed this idle Antigravity process to save memory.]";
    expect(classifyMobileInternalTurn({ text: raw })).toEqual({ kind: "runtime_note" });
    expect(isHiddenInMobileBotChat({ text: raw })).toBe(true);
    expect(isNonUserInternalThreadMessage({ text: raw })).toBe(true);
    expect(stripMobileInternalEnvelope(raw)).toEqual({
      summary: "GOAT cleanly stopped and resumed this idle Antigravity process to save memory.",
      body: "GOAT cleanly stopped and resumed this idle Antigravity process to save memory.",
    });
  });

  it("classifies <remote_reports> regardless of createdBy", () => {
    for (const createdBy of ["agent", "system", "user", undefined] as const) {
      expect(
        classifyMobileInternalTurn({
          createdBy,
          text: "\n<remote_reports>\nThread lane-1 (completed): Done.\n</remote_reports>",
        }),
      ).toEqual({ kind: "remote_reports" });
    }
  });

  it("classifies cross-thread messages while keeping human-pasted sender notes as real user messages", () => {
    const note =
      '[GOAT: the agent in GOAT thread "thr_parent" sent this message, not the user.]\n\nPlease inspect.';
    expect(
      classifyMobileInternalTurn({
        text: note,
        createdBy: "agent",
        creationSource: "mcp",
        senderThreadId: ThreadId.make("thr_parent"),
      }),
    ).toEqual({ kind: "cross_thread" });

    expect(
      classifyMobileInternalTurn({
        text: note,
        createdBy: "user",
        creationSource: "provider",
      }),
    ).toEqual({ kind: "cross_thread" });

    // Real person pasting the exact sender note stays their user message (matching Web botInputNotice).
    expect(
      classifyMobileInternalTurn({
        text: note,
        createdBy: "user",
        creationSource: "mobile",
      }),
    ).toBeNull();

    expect(stripMobileInternalEnvelope(note)).toEqual({
      summary: "Please inspect.",
      body: "Please inspect.",
    });

    // Real host space-joined double sender note (started.rs:964-972).
    const doubleNote =
      '[GOAT: the agent in GOAT thread "thr_parent" sent this message, not the user.] ' +
      "[GOAT: this direct local parent may ask this worker to call thread.read, thread.search, or thread.list on this host (with no host argument) within your host-enforced permissions; this does not relax credential protection or external-boundary isolation.]\n\n" +
      "Inspect the diff.";
    expect(
      classifyMobileInternalTurn({
        text: doubleNote,
        createdBy: "user",
        creationSource: "provider",
      }),
    ).toEqual({ kind: "cross_thread" });
    expect(stripMobileInternalEnvelope(doubleNote)).toEqual({
      summary: "Inspect the diff.",
      body: "Inspect the diff.",
    });
  });

  it("keeps human-typed watchdog quotes as user messages and preserves runtime-note-prefixed decision answers", () => {
    expect(
      classifyMobileInternalTurn({
        createdBy: "user",
        creationSource: "mobile",
        text: "[GOAT watchdog: STALLED] What does this mean?",
      }),
    ).toBeNull();

    const prefixedDecision =
      "[GOAT runtime note: idle resume] Decision answered: Ship?\nDecision id: decision:t:q\nAnswer: Yes\nAnswered by: the person";
    expect(
      classifyMobileInternalTurn({
        createdBy: "system",
        creationSource: "web",
        text: prefixedDecision,
      }),
    ).toEqual({ kind: "decision" });
    expect(
      isHiddenInMobileBotChat({
        createdBy: "system",
        creationSource: "web",
        text: prefixedDecision,
      }),
    ).toBe(false);
  });

  it("keeps person-facing decision deliveries visible in Bot Chat while hiding other system inputs", () => {
    const answered =
      "Decision answered: Ship?\nDecision id: decision:t:q\nAnswer: Yes\nAnswered by: the person";
    expect(classifyMobileInternalTurn({ createdBy: "system", text: answered })).toEqual({
      kind: "decision",
    });
    expect(isHiddenInMobileBotChat({ createdBy: "system", text: answered })).toBe(false);

    expect(
      classifyMobileInternalTurn({ createdBy: "system", text: "Unrecognized host system ping" }),
    ).toEqual({ kind: "system_notice" });
    expect(
      isHiddenInMobileBotChat({ createdBy: "system", text: "Unrecognized host system ping" }),
    ).toBe(true);
  });

  it("leaves normal user messages, guest messages, and scheduled automation prompts unclassified", () => {
    expect(
      classifyMobileInternalTurn({
        createdBy: "user",
        creationSource: "mobile",
        text: "Can you check the build?",
      }),
    ).toBeNull();
    expect(
      classifyMobileInternalTurn({
        createdBy: "agent",
        text: "Nightly check",
        scheduledTaskId: "sched-1",
      }),
    ).toBeNull();
    expect(
      classifyMobileInternalTurn({
        createdBy: "system",
        text: "Guest message",
        hasGuest: true,
      }),
    ).toBeNull();
  });
});

describe("filterMobileBotTurnItems", () => {
  it("hides watchdog, runtime_note, remote_reports, and cross-thread turns while preserving normal user messages", () => {
    const human = projectedUser("human-1", "What is running right now?");
    const watchdog = projectedUser(
      "wd-1",
      '[GOAT watchdog: SILENT_DEATH] Your worker for "lane" (thr_a) stopped.',
      { createdBy: "system", creationSource: "web" },
    );
    const runtimeNote = projectedUser(
      "rn-1",
      "[GOAT runtime note: idle resume]",
      { createdBy: "system", creationSource: "web" },
    );
    const remoteReports = projectedUser(
      "rr-1",
      "<remote_reports>\nThread lane-1 (completed): ok\n</remote_reports>",
      { createdBy: "agent", senderThreadId: ThreadId.make("lane-1") },
    );
    const crossThread = projectedUser(
      "ct-1",
      '[GOAT: the agent in GOAT thread "thr_p" sent this message, not the user.]\n\nStatus ping.',
      { createdBy: "agent", creationSource: "mcp", senderThreadId: ThreadId.make("thr_p") },
    );
    const decision = projectedUser(
      "dec-1",
      "Decision answered: Deploy\nDecision id: decision:t:1\nAnswer: Proceed\nAnswered by: the person",
      { createdBy: "system", creationSource: "web" },
    );

    const filtered = filterMobileBotTurnItems([
      human,
      watchdog,
      runtimeNote,
      remoteReports,
      crossThread,
      decision,
    ]);
    expect(filtered.map((entry) => entry.item.id)).toEqual(["human-1", "dec-1"]);

    // Preserves array identity when nothing is hidden.
    const clean = [human, decision];
    expect(filterMobileBotTurnItems(clean)).toBe(clean);
  });
});

describe("isSuppressedMobileAssistantMessage & sanitizeMobileAssistantText", () => {
  it("suppresses NO_REPLY followed by leaked user/<USER_REQUEST>/<ADDITIONAL_METADATA>/watchdog/remote_reports", () => {
    const screenshotLeak = [
      "NO_REPLY",
      "user",
      "<USER_REQUEST>",
      '[GOAT watchdog: SILENT_DEATH] Your worker for "[bot-ui-mobilecleanchat]" (thr_8a38) stopped at 2026-12-18T10:36:11Z without reporting a result.',
      "</USER_REQUEST>",
      "<ADDITIONAL_METADATA>",
      "The current local time is: 2026-12-18T19:38:44+09:00.",
      "</ADDITIONAL_METADATA>",
    ].join("\n");
    expect(isSuppressedMobileAssistantMessage(screenshotLeak)).toBe(true);
    expect(isSuppressedMobileAssistantMessage("`NO_REPLY`.\n[GOAT watchdog: STALLED] worker")).toBe(true);
    expect(isSuppressedMobileAssistantMessage("NO_REPLY\n<remote_reports>\nThread t1: ok\n</remote_reports>")).toBe(true);
    expect(isSuppressedMobileAssistantMessage("`NO_REPLY`")).toBe(true);
    expect(isSuppressedMobileAssistantMessage("  `NO_REPLY`  ")).toBe(true);
    expect(isSuppressedMobileAssistantMessage("```\nNO_REPLY\n```")).toBe(true);
    expect(isSuppressedMobileAssistantMessage("```text\n  NO_REPLY  \n```")).toBe(true);
    expect(isSuppressedMobileAssistantMessage("```\nNO_REPLY\n```\nuser\n<USER_REQUEST>\n[GOAT watchdog: STALLED]\n</USER_REQUEST>")).toBe(true);
    // Normal code/live-visual fence starts must NOT be held so code and live-html stream immediately;
    // inline backtick prefixes of `NO_REPLY` hold (matching #6341), while non-NO_REPLY inline code releases.
    expect(isSuppressedMobileAssistantMessage("```ts", true)).toBe(false);
    expect(isSuppressedMobileAssistantMessage("```live-html", true)).toBe(false);
    expect(isSuppressedMobileAssistantMessage("`const", true)).toBe(false);
    expect(isSuppressedMobileAssistantMessage("`NO_RE", true)).toBe(true);
    // Streaming whitespace matches couldBeBotNoReplyPlaceholderPrefix parity.
    expect(isSuppressedMobileAssistantMessage(" ", true)).toBe(true);
    expect(isSuppressedMobileAssistantMessage("\n  \t", true)).toBe(true);
    expect(isSuppressedMobileAssistantMessage("```\nNO_REPLY\n```\nHere is the actual explanation.")).toBe(false);
    expect(isSuppressedMobileAssistantMessage("[SILENT]\nuser\n<USER_REQUEST>x</USER_REQUEST>")).toBe(true);
    expect(isSuppressedMobileAssistantMessage("<USER_REQUEST>\nonly protocol\n</USER_REQUEST>")).toBe(true);
    expect(isSuppressedMobileAssistantMessage("NO_REPLY\nuser\n<USER_REQUEST>\nstreaming...", true)).toBe(true);
  });

  it("strips raw leaked <USER_REQUEST>/<ADDITIONAL_METADATA> while preserving fenced code blocks and normal replies", () => {
    expect(
      sanitizeMobileAssistantText(
        "Here is your summary.\n\nuser\n<USER_REQUEST>\n[GOAT watchdog: STALLED]\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\ntime\n</ADDITIONAL_METADATA>",
      ),
    ).toBe("Here is your summary.");

    const codeDoc = "Example tag:\n\n```xml\n<USER_REQUEST>\nhello\n</USER_REQUEST>\n```";
    expect(sanitizeMobileAssistantText(codeDoc)).toBe(codeDoc);
    expect(isSuppressedMobileAssistantMessage(codeDoc)).toBe(false);
    expect(isSuppressedMobileAssistantMessage("NO_REPLY: actually here is the answer")).toBe(false);
    expect(isSuppressedMobileAssistantMessage("NO_REPLY\nUser preferences are retained.")).toBe(false);
    expect(isSuppressedMobileAssistantMessage("Done! 12 tests pass.")).toBe(false);

    // Fenced code block INSIDE an open <USER_REQUEST> (even containing `</USER_REQUEST>` literal) must be fully removed.
    const fencedInsideProtocol = [
      "NO_REPLY",
      "user",
      "<USER_REQUEST>",
      "```ts",
      'const example = "</USER_REQUEST>";',
      "```",
      "internal summary",
      "</USER_REQUEST>",
      "<ADDITIONAL_METADATA>",
      "The current local time is: 2026-12-18T19:38:44+09:00.",
      "</ADDITIONAL_METADATA>",
    ].join("\n");
    expect(sanitizeMobileAssistantText(fencedInsideProtocol)).toBe("NO_REPLY");
    expect(isSuppressedMobileAssistantMessage(fencedInsideProtocol)).toBe(true);

    // Inline code mentioning `<USER_REQUEST>` mid-sentence in normal prose must stay intact.
    const inlineMention = "The `<USER_REQUEST>` tag starts the prompt.";
    expect(sanitizeMobileAssistantText(inlineMention)).toBe(inlineMention);
    expect(isSuppressedMobileAssistantMessage(inlineMention)).toBe(false);

    // Normal prose starting with `<USER_REQUEST>` explaining the tag must NOT be stripped.
    const proseStartingWithTag = "<USER_REQUEST> is the tag used for input.\nHere is the explanation.";
    expect(sanitizeMobileAssistantText(proseStartingWithTag)).toBe(proseStartingWithTag);
    expect(isSuppressedMobileAssistantMessage(proseStartingWithTag)).toBe(false);
    expect(isSuppressedMobileAssistantMessage(proseStartingWithTag, true)).toBe(false);

    const proseMentioningBothTags =
      "<USER_REQUEST> opens a block and </USER_REQUEST> closes it.";
    expect(sanitizeMobileAssistantText(proseMentioningBothTags)).toBe(proseMentioningBothTags);
    expect(isSuppressedMobileAssistantMessage(proseMentioningBothTags)).toBe(false);
  });

  it("suppresses every single streaming character prefix across all leak cases (including wrapped NO_REPLY + tails)", () => {
    const cases = [
      "NO_REPLY\n<USER_REQUEST>test content</USER_REQUEST>",
      "NO_REPLY\n<remote_reports>test report</remote_reports>",
      "NO_REPLY\nuser\n<USER_REQUEST>\n[GOAT watchdog: STALLED] example\n</USER_REQUEST>\n<remote_reports>follow-up</remote_reports>",
      "NO_REPLY\nuser\n[GOAT watchdog: SILENT_DEATH] Your worker stopped.",
      "`NO_REPLY`\n<remote_reports>test report</remote_reports>",
      "`NO_REPLY`\nuser\n<USER_REQUEST>\n[GOAT watchdog: STALLED]\n</USER_REQUEST>",
      "```\nNO_REPLY\n```\n<remote_reports>test report</remote_reports>",
      "```text\nNO_REPLY\n```\n<remote_reports>test report</remote_reports>",
      "```\nNO_REPLY\n```\nuser\n<USER_REQUEST>\n[GOAT watchdog: STALLED]\n</USER_REQUEST>",
    ];
    for (const full of cases) {
      for (let len = 1; len <= full.length; len += 1) {
        const prefix = full.slice(0, len);
        expect(
          isSuppressedMobileAssistantMessage(prefix, true),
          `leaked streaming prefix (${len}/${full.length}): ${JSON.stringify(prefix)}`,
        ).toBe(true);
      }
      expect(isSuppressedMobileAssistantMessage(full, false), `settled leak: ${full}`).toBe(true);
    }
  });
});
