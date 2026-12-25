// Module-level helpers of V1ThreadTimeline (split out to keep the timeline under the file-size budget).
import { use, type ReactNode } from "react";
import { RunId, type OrchestrationV2RunStatus } from "@goat2/contracts";
import type { ThreadCard } from "@goat2/contracts-rs";
import type { ChatMessage } from "../types.ts";
import { HtmlRenderFrame } from "../components/chat/deferredTimelineParts.tsx";
import type { MessagesTimelineRow, TimelineLatestRun } from "../components/chat/MessagesTimeline.logic.ts";
import { TimelineRowCtx } from "../components/chat/timelineRowContext.ts";
import { screenCellImagesByToolItem } from "./screenCellThumbnails.tsx";
import type { Goat2RunSummary, Goat2ThreadInput } from "./projectThread.ts";
import { ComputerUseApprovalReceipt } from "../cua/ComputerUseApprovalReceipt.tsx";
import { ComputerUseEscStopHistoryLine } from "../cua/ComputerUseEscStopNotice.tsx";
import type { CuaLocale } from "../cua/cuaCopy.ts";
import type { ComputerUseHistoryEntry } from "./cuaReceipts.ts";

export const RUN_STATUS: Record<string, OrchestrationV2RunStatus> = {
  completed: "completed",
  failed: "failed",
  interrupted: "interrupted",
  // The host lost track of the run (e.g. across a restart): v1 shows that as an interruption.
  unknown: "interrupted",
};

export const latestRunCache = new WeakMap<ReadonlyArray<Goat2RunSummary>, TimelineLatestRun | null>();

/** The run a thread's card says is active (P0 "A running thread looks finished"). The card and the timeline fold the
 * same log, but they arrive on separate subscriptions, so the card can be ahead of the loaded lines (its run.started
 * not here yet) while the sidebar already says running. The card counts only when it has folded at least as far as the
 * newest loaded line (`appliedSeq`); a log that is newer than the card decides alone, so a finished run never turns
 * back into a working one. GOAT 1 drew the working row from the same thread state its list used
 * (ChatView.tsx:1458 isWorking from derivePhase(runtime), session-logic.ts:965 @ 916b5ccc1b2). A card with
 * `status: "running"` and no `activeRunId` (an older or relayed card) is running with an unknown run. */
export function cardActiveRun(
  card: Pick<ThreadCard, "status" | "activeRunId" | "activeRunStartedAt" | "appliedSeq" | "fenced"> | null | undefined,
  lines: ReadonlyArray<{ readonly seq: number }>,
): { readonly runId: string | null; readonly startedAt: string | null } | null {
  if (!card || (card.fenced !== undefined && card.fenced !== null)) return null;
  const newestSeq = lines.at(-1)?.seq ?? 0;
  if (newestSeq > card.appliedSeq) return null;
  if (card.activeRunId) return { runId: card.activeRunId, startedAt: card.activeRunStartedAt ?? null };
  return card.status === "running" ? { runId: null, startedAt: null } : null;
}

export function latestRunOf(runs: ReadonlyArray<Goat2RunSummary>): TimelineLatestRun | null {
  if (latestRunCache.has(runs)) return latestRunCache.get(runs) ?? null;
  const run = runs.at(-1);
  const result = run
    ? {
        runId: RunId.make(run.runId),
        status: run.finishedAt === null ? "running" as const : (RUN_STATUS[run.outcome ?? "unknown"] ?? "interrupted" as const),
        startedAt: run.startedAt,
        completedAt: run.finishedAt,
      }
    : null;
  latestRunCache.set(runs, result);
  return result;
}

export const screenCellImagesCache = new WeakMap<Goat2ThreadInput["lines"], ReturnType<typeof screenCellImagesByToolItem>>();

export function cachedScreenCellImagesByToolItem(lines: Goat2ThreadInput["lines"]): ReturnType<typeof screenCellImagesByToolItem> {
  const cached = screenCellImagesCache.get(lines);
  if (cached) return cached;
  const computed = screenCellImagesByToolItem(lines);
  screenCellImagesCache.set(lines, computed);
  return computed;
}

export const noop = () => {};
export const NO_SUBSCRIBE = () => () => {};
export const READ_NULL_CARD = (): ThreadCard | null => null;
export const READ_FALSE = (): boolean => false;
export { useRemoteCheckpointControls } from "./remoteCheckpointControls.ts";
type RemotePanelsCapClient = { watchRemotePanelsCapability: (cb: (enabled: boolean | null) => void) => () => void };
const remotePanelsSubscribers = new WeakMap<RemotePanelsCapClient, (cb: () => void) => () => void>();
export function remotePanelsSubscriber(client: RemotePanelsCapClient | null): (cb: () => void) => () => void {
  if (!client) return NO_SUBSCRIBE;
  let sub = remotePanelsSubscribers.get(client);
  if (!sub) {
    sub = (cb) => client.watchRemotePanelsCapability(() => cb());
    remotePanelsSubscribers.set(client, sub);
  }
  return sub;
}
export const NO_OPTIMISTIC_MESSAGES: ReadonlyArray<ChatMessage> = [];
export const reportedUndecodable = new Set<string>();

export function renderComputerUseHistoryEntry(
  entry: ComputerUseHistoryEntry,
  options: {
    readonly botName?: string | null;
    readonly locale?: CuaLocale;
    readonly onResume?: () => void;
    readonly resuming?: boolean;
  },
): ReactNode {
  if (entry.kind === "approval_receipt") {
    return (
      <ComputerUseApprovalReceipt
        decision={entry.decision}
        botName={options.botName ?? "GOAT"}
        target={entry.target}
        timestampLabel={entry.timestampLabel}
        {...(options.locale !== undefined ? { locale: options.locale } : {})}
      />
    );
  }
  return (
    <ComputerUseEscStopHistoryLine
      targetSummary={entry.targetSummary}
      timestampLabel={entry.timestampLabel}
      {...(options.onResume !== undefined ? { onResume: options.onResume } : {})}
      {...(options.resuming !== undefined ? { resuming: options.resuming } : {})}
      {...(options.locale !== undefined ? { locale: options.locale } : {})}
    />
  );
}

export function DefaultHtmlRenderRow({
  row,
}: {
  readonly row: Extract<MessagesTimelineRow, { kind: "html-render" }>;
}) {
  const ctx = use(TimelineRowCtx);
  return (
    <HtmlRenderFrame
      key={row.htmlRender.attachmentId}
      environmentId={ctx.activeThreadEnvironmentId}
      htmlRender={row.htmlRender}
      threadRef={ctx.threadRef ?? undefined}
      onFullscreenChange={(fullscreen) => ctx.onAppFullscreenChange(row.id, fullscreen)}
    />
  );
}

/** Logs each item v1 cannot decode once per thread (reportedUndecodable). Called on every render (V1ThreadTimeline). */
export function reportUndecodableItems(threadId: string, undecodable: ReadonlyArray<{ readonly itemId: string }>): void {
  for (const bad of undecodable) {
    const key = `${threadId}:${bad.itemId}`;
    if (reportedUndecodable.has(key)) continue;
    reportedUndecodable.add(key);
    console.error("v1 timeline: an item v1 cannot decode", bad);
  }
}

// React Compiler cannot compile a component holding try/finally, so the fork guard is held in this module function.
// forkInFlightRef clears in the same microtask as before.
export async function forkFromTimeline(
  forkInFlightRef: { current: boolean },
  setForking: (forking: boolean) => void,
  fork: () => Promise<unknown>,
): Promise<void> {
  forkInFlightRef.current = true;
  setForking(true);
  try {
    await fork();
  } finally {
    forkInFlightRef.current = false;
    setForking(false);
  }
}
