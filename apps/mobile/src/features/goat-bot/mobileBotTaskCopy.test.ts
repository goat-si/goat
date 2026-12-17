import {
  goatBotRowTime,
  goatBotTaskWait,
  presentTaskStatus,
  taskAttemptLabel,
} from "@goat2/client-runtime/goatBot";
import type { ChannelTaskStatus } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import { fallbackTranslate } from "../../i18n/safeGT";
import { koreanGt, latinWords } from "./koreanGt.test-support";
import {
  localizedMorePullRequests,
  localizedPullRequestLink,
  localizedPullRequestName,
  localizedPullRequestState,
  localizedRowTime,
  localizedTaskAttempt,
  localizedTaskAttention,
  localizedTaskStatus,
  localizedTaskStatusLabel,
  localizedTaskWait,
  localizedWorkKind,
} from "./mobileBotTaskCopy";

const STATUSES: ReadonlyArray<ChannelTaskStatus> = [
  "received",
  "dispatching",
  "running",
  "waiting_input",
  "completed",
  "failed",
  "cancelled",
];

type Needs = Parameters<typeof goatBotTaskWait>[0];
const needs = (kind: string): Needs["observed"] =>
  ({ needsYou: [{ kind }] }) as unknown as Needs["observed"];
// One input per branch of the shared reader that names what a task waits on the person for.
const WAITS: ReadonlyArray<Needs> = [
  { status: "running", openQuestionCount: 0, observed: needs("approval") },
  { status: "running", openQuestionCount: 1 },
  { status: "running", openQuestionCount: 0, observed: needs("sign_in") },
  { status: "running", openQuestionCount: 0, observed: needs("usage_limit") },
  { status: "waiting_input", openQuestionCount: 0 },
  { status: "completed", openQuestionCount: 0, observed: needs("approval") },
];

describe("a bot task row's words", () => {
  it("names every task status as the shared reader does in English, and in Korean without English", () => {
    for (const status of STATUSES) {
      expect(localizedTaskStatus(status, false, fallbackTranslate)).toBe(presentTaskStatus(status).label);
      expect(localizedTaskStatusLabel(presentTaskStatus(status).label, fallbackTranslate)).toBe(
        presentTaskStatus(status).label,
      );
      expect(latinWords(localizedTaskStatus(status, false, koreanGt))).toEqual([]);
      expect(localizedTaskStatusLabel(presentTaskStatus(status).label, koreanGt)).toBe(
        localizedTaskStatus(status, false, koreanGt),
      );
    }
    // A task the person marked done reads as done whatever its run says.
    expect(localizedTaskStatus("running", true, koreanGt)).toBe("완료");
    expect(localizedTaskStatus("failed", true, fallbackTranslate)).toBe("Done");
  });

  it("localizes every reason a task waits on the person", () => {
    const reasons = WAITS.map((input) => goatBotTaskWait(input));
    expect(reasons).toEqual([
      "Waiting for your approval",
      "Waiting for your answer",
      "Waiting for you to sign in",
      "Paused on a usage limit",
      "Waiting for you",
      "Waiting for your approval",
    ]);
    for (const reason of reasons) {
      expect(reason).not.toBeNull();
      const text = reason ?? "";
      expect(localizedTaskWait(text, fallbackTranslate)).toBe(text);
      expect(latinWords(localizedTaskWait(text, koreanGt))).toEqual([]);
    }
    expect(localizedTaskWait("Waiting for your answer", koreanGt)).toBe("답변 대기 중");
    // A reason the reader adds later shows as it came, never as an empty line.
    expect(localizedTaskWait("Waiting on a new thing", koreanGt)).toBe("Waiting on a new thing");
  });

  it("gives the row time the shared scale, compact and spoken, in both languages", () => {
    const now = Date.parse("2026-12-17T12:00:00.000Z");
    const ago = (ms: number) => goatBotRowTime(new Date(now - ms).toISOString(), now);
    const cases = [
      [ago(20_000), { text: "방금", spoken: "방금 전" }],
      [ago(5 * 60_000), { text: "5분", spoken: "5분 전" }],
      [ago(60 * 60_000), { text: "1시간", spoken: "1시간 전" }],
      [ago(3 * 86_400_000), { text: "3일", spoken: "3일 전" }],
    ] as const;
    for (const [shared, korean] of cases) {
      expect(shared).not.toBeNull();
      // English stays exactly what web and the shared reader say.
      expect(localizedRowTime(shared?.text ?? "", fallbackTranslate)).toEqual(shared);
      expect(localizedRowTime(shared?.text ?? "", koreanGt)).toEqual(korean);
    }
    expect(localizedRowTime("", koreanGt)).toEqual({ text: "", spoken: "" });
  });

  it("reads Done · 1h · Chore in Korean with no English left", () => {
    const line = [
      localizedTaskStatus("completed", false, koreanGt),
      localizedRowTime("1h", koreanGt).text,
      localizedWorkKind("chore", koreanGt),
    ].join(" · ");
    expect(line).toBe("완료 · 1시간 · 일반 작업");
    expect(latinWords(line)).toEqual([]);
    expect(localizedWorkKind("coding", koreanGt)).toBe("코딩");
    expect(localizedWorkKind("chore", fallbackTranslate)).toBe("Chore");
  });

  it("localizes a card's attention line part by part and leaves unknown parts alone", () => {
    expect(localizedTaskAttention("2 questions · 1 approval", fallbackTranslate)).toBe(
      "2 questions · 1 approval",
    );
    expect(latinWords(localizedTaskAttention("2 questions · 1 approval", koreanGt))).toEqual([]);
    for (const part of [
      "Sign-in needed",
      "Usage limit: resume needed",
      "Usage limit: resumes after reset",
      "Finished without a report",
    ]) {
      expect(localizedTaskAttention(part, fallbackTranslate)).toBe(part);
      expect(latinWords(localizedTaskAttention(part, koreanGt))).toEqual([]);
    }
    expect(localizedTaskAttention("Something new", koreanGt)).toBe("Something new");
  });

  it("names pull request chips, their states and the uncounted rest", () => {
    const chip = {
      key: "goat-si/goat#42",
      number: 42,
      state: "merged",
      text: "#42",
      stateLabel: "Merged",
      accessibleName: "Pull request goat-si/goat#42, merged",
    } as const;
    expect(localizedPullRequestName(chip, fallbackTranslate)).toBe("Pull request goat-si/goat#42, Merged");
    expect(localizedPullRequestName(chip, koreanGt)).toBe("풀 리퀘스트 goat-si/goat#42, 병합됨");
    for (const state of ["open", "merged", "closed", "unknown"] as const)
      expect(latinWords(localizedPullRequestState(state, koreanGt))).toEqual([]);
    // "Open" the state is not "Open" the verb.
    expect(localizedPullRequestState("open", koreanGt)).toBe("열림");
    expect(localizedMorePullRequests(1, fallbackTranslate)).toBe("1 more pull request");
    expect(localizedMorePullRequests(5, fallbackTranslate)).toBe("5 more pull requests");
    expect(latinWords(localizedMorePullRequests(5, koreanGt))).toEqual([]);
  });

  it("localizes a retried task's attempt and a card's pull request links", () => {
    const attempt = taskAttemptLabel(3);
    expect(attempt).toBe("Attempt 3");
    expect(localizedTaskAttempt(attempt ?? "", fallbackTranslate)).toBe("Attempt 3");
    expect(localizedTaskAttempt(attempt ?? "", koreanGt)).toBe("3번째 시도");
    expect(localizedPullRequestLink("#42", koreanGt)).toBe("#42");
    for (const detail of ["merged", "closed", "watching"]) {
      const korean = localizedPullRequestLink(`#42 · ${detail}`, koreanGt);
      expect(korean.startsWith("#42 · ")).toBe(true);
      expect(latinWords(korean)).toEqual([]);
    }
    expect(localizedPullRequestLink("#42 · draft", koreanGt)).toBe("#42 · draft");
  });
});
