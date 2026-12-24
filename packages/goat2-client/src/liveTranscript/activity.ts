import type { LiveV2Work } from "@goat2/contracts-rs";
import type { LiveActivity, LiveActivityState, LiveActivityKind } from "./types.ts";
import { graphemePrefix } from "./normalize.ts";

const states: Record<LiveV2Work["state"], LiveActivityState | null> = {
  proposed: null,
  needs_confirmation: "needs_approval",
  accepted: "accepted",
  running: "running",
  needs_input: "needs_input",
  succeeded: "done",
  failed: "failed",
  declined: "declined",
  expired: "declined",
  cancelled: "cancelled",
  unknown: "unknown",
};

export function workToLiveActivity(
  work: LiveV2Work,
  atMs: number,
  previous?: LiveActivity,
): LiveActivity | null {
  if (previous && previous.revision >= work.revision) return previous;
  const state = states[work.state];
  if (!state) return null;
  const preview = work.links.find((link) => link.kind === "preview");
  const detail = graphemePrefix(work.summary?.split(/\r?\n/u).slice(0, 5).join("\n") ?? "", 240);
  return {
    kind: "activity",
    id: work.jobId,
    revision: work.revision,
    activity: work.activity ?? "tool",
    state,
    title: { key: "live.work.title", params: { title: work.title } },
    targetRef: work.targetRef,
    links: work.links,
    actions: work.actions,
    startedAtMs: previous?.startedAtMs ?? atMs,
    ...(preview && { preview: { targetRef: preview.targetRef, alt: preview.label } }),
    ...(detail && { detail, rows: detail.split("\n").map((label) => ({ label })) }),
    ...(work.requestId && { requestId: work.requestId }),
    // The text is shown and approved whole: never shortened like the detail above.
    ...(work.approval && state === "needs_approval" && { approval: { ...work.approval, risk: "external" as const } }),
    ...(work.noticeId && { noticeId: work.noticeId }),
    ...(work.resultCode && { resultCode: work.resultCode }),
    ...(["done", "failed", "declined", "cancelled"].includes(state) && { endedAtMs: atMs }),
  };
}

export function legacyActivity(
  callId: string,
  activity: LiveActivityKind,
  state: LiveActivityState,
  atMs: number,
  revision: number,
): LiveActivity {
  return {
    kind: "activity",
    id: callId,
    activity,
    state,
    startedAtMs: atMs,
    revision,
    title: { key: "live.activity." + activity },
  };
}
