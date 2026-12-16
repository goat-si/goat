import type { LiveActivity } from "@goat2/client/live-transcript";
import type { LiveV2Payload, LiveV2ServerFrame } from "@goat2/contracts-rs";
import { currentLiveCall, openStagedLiveCall, type LiveTarget } from "../../state/liveCall";
import { dispatchLive, beginLiveEpoch, resetLiveTimeline } from "../../state/liveTimeline";

export interface ShowcaseLiveStage {
  readonly surface: "sheet" | "pill";
  readonly appearance: "light" | "dark" | null;
}

/** "live", "live-pill", "live-dark", "live-pill-light": the staged Live call and how to show it. */
export function parseShowcaseLiveStage(scene: string | null): ShowcaseLiveStage | null {
  const parts = scene?.trim().split("-") ?? [];
  if (parts[0] !== "live" || parts.slice(1).some((p) => p !== "pill" && p !== "dark" && p !== "light"))
    return null;
  return {
    surface: parts.includes("pill") ? "pill" : "sheet",
    appearance: parts.includes("dark") ? "dark" : parts.includes("light") ? "light" : null,
  };
}

const SESSION = { sessionId: "showcase-live", epoch: "e1", scopeRevision: 0 };
const REPLY =
  "지금 세 개가 돌고 있어요. Live mobile PR은 liveSpeech와 liveRtc 테스트를 다시 돌리는 중이고, " +
  "자막은 이제 한 번 말한 내용이 끝까지 한 문단으로 보입니다. 번들 점검 스레드는 방금 끝났고, " +
  "check:ratchets와 oxlint 둘 다 통과했어요. " +
  "Web panel lane is still waiting on its browser test, so nothing there needs you yet.";

/**
 * A call drawn from seeded data for captures: no microphone, no host session, no media. The
 * conversation and the host cards are v2 server frames reduced by the same timeline reducer a
 * real call uses; the two cards a v2 frame cannot carry yet are staged as local activities.
 */
export function stageShowcaseLiveCall(target: LiveTarget, stage: ShowcaseLiveStage): boolean {
  const current = currentLiveCall();
  if (current && !current.staged) return false;
  resetLiveTimeline();
  beginLiveEpoch(SESSION);
  let seq = 0;
  let atMs = 1_000;
  const frame = (payload: LiveV2Payload) => {
    const next: LiveV2ServerFrame = { v: 2, ...SESSION, seq: ++seq, payload };
    dispatchLive({ kind: "frame", frame: next, atMs: (atMs += 400) });
  };
  const caption = (
    role: "user" | "assistant",
    segmentId: string,
    op: "append" | "final",
    text: string,
  ) =>
    frame({
      kind: "caption",
      turnId: "t" + segmentId,
      role,
      segmentId,
      utteranceId: segmentId,
      rev: 1,
      op,
      text,
      ...(role === "assistant" ? { outputGeneration: "g" + segmentId } : {}),
    });
  const work = (
    jobId: string,
    state: "succeeded" | "running",
    activity: LiveActivity["activity"],
    title: string,
    summary?: string,
  ) =>
    frame({
      kind: "work",
      jobId,
      revision: 1,
      state,
      targetRef: String(target.threadId),
      title,
      activity,
      links: [],
      actions: [],
      ...(summary ? { summary } : {}),
    });
  const local = (activity: Omit<LiveActivity, "kind" | "revision" | "startedAtMs">) =>
    dispatchLive({
      kind: "activity",
      activity: { kind: "activity", revision: 1, startedAtMs: (atMs += 400), ...activity },
    });
  const about = { threadId: String(target.threadId), title: target.title };
  caption("user", "u1", "final", "지금 실행 중인 스레드 뭐 있어?");
  work("job-search", "succeeded", "thread_search", "스레드 12개 확인", "Live mobile PR\n번들 점검\nWeb panel lane");
  local({
    id: "run-live-mobile",
    activity: "thread_send",
    state: "running",
    title: { key: "live.card.thread.running", params: { thread: target.title, step: "pnpm test liveSpeech liveRtc" } },
    target: about,
    rows: [{ label: "rg -n transcript_delta apps/mobile/src" }, { label: "pnpm test liveSpeech liveRtc" }],
  });
  caption("assistant", "a1", "final", REPLY);
  caption("user", "u2", "final", "응, 테스트 스레드에 보내 줘.");
  local({
    id: "send-summary",
    activity: "thread_send",
    state: "needs_approval",
    title: { key: "live.card.send", params: { thread: target.title } },
    target: about,
    requestId: "req-send-summary",
    actions: ["approve", "decline"],
    approval: {
      risk: "external",
      text: "Live mobile PR 점검 결과: liveSpeech, liveRtc 테스트 통과. check:ratchets, oxlint 통과.",
    },
  });
  caption("assistant", "a2", "append", "보낼 내용을 화면에 띄웠어요. 확인하고 보내기를 눌러 주세요");
  openStagedLiveCall(target, {
    expanded: stage.surface === "sheet",
    phase: "speaking",
    startedAtMs: Date.now() - 134_000,
  });
  return true;
}
