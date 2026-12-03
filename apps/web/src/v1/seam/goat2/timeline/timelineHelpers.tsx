// Module-level helpers of V1ThreadTimeline (split out to keep the timeline under the file-size budget).
import { use, type ReactNode } from "react";
import { RunId, type OrchestrationV2RunStatus } from "@goat/contracts";
import type { ThreadCard } from "@goat2/contracts-rs";
import type { ChatMessage } from "../../../types.ts";
import { HtmlRenderFrame } from "../../../components/chat/HtmlRenderFrame.tsx";
import type { MessagesTimelineRow, TimelineLatestRun } from "../../../components/chat/MessagesTimeline.logic.ts";
import { TimelineRowCtx } from "../../../components/chat/timelineRowContext.ts";
import { screenCellImagesByToolItem } from "./screenCellThumbnails.tsx";
import type { Goat2RunSummary, Goat2ThreadInput } from "./projectThread.ts";
import { ComputerUseApprovalReceipt, ComputerUseEscStopHistoryLine, type CuaLocale } from "../cua/index.ts";
import type { ComputerUseHistoryEntry } from "./cuaReceipts.ts";

export const RUN_STATUS: Record<string, OrchestrationV2RunStatus> = {
  completed: "completed",
  failed: "failed",
  interrupted: "interrupted",
  // The host lost track of the run (e.g. across a restart): v1 shows that as an interruption.
  unknown: "interrupted",
};

export const latestRunCache = new WeakMap<ReadonlyArray<Goat2RunSummary>, TimelineLatestRun | null>();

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
