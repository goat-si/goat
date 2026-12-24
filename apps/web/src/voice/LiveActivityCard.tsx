// One thing the agent did during the call, as a card in the transcript: a subject, a state and a destination.
// A card states only what has evidence (a receipt, an id, a result). Sends and other actions that leave the call
// wait here for an on-screen decision with the exact text; nothing is approved by voice. Names that come from
// the workspace (thread titles, tool names, hosts) are data: bounded, redacted and rendered as text.
import { memo, useState } from "react";
import type { LiveActivity } from "@goat2/client/live-transcript";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { LiveIcon, type LiveIconName } from "./liveVoiceIcons.tsx";
import { approveLiveVoiceActivity, cancelLiveVoiceActivity, declineLiveVoiceActivity } from "./liveVoiceSession.ts";
import { useLiveTimelineItem, useLiveTimelineLookup } from "./liveVoiceTimeline.ts";

const KIND_ICON: Readonly<Record<LiveActivity["activity"], LiveIconName>> = {
  thread_search: "search",
  thread_read: "fileText",
  thread_send: "send",
  thread_dispatch: "branch",
  mcp_call: "plug",
  computer_use: "pointer",
  browser: "globe",
  memory: "book",
  notice: "checkCircle",
  tool: "wrench",
};

const KIND_LABEL: Readonly<Record<LiveActivity["activity"], WebTranslationKey>> = {
  thread_search: "liveVoiceOrb.kindThreadSearch",
  thread_read: "liveVoiceOrb.kindThreadRead",
  thread_send: "liveVoiceOrb.kindThreadSend",
  thread_dispatch: "liveVoiceOrb.kindThreadDispatch",
  mcp_call: "liveVoiceOrb.kindMcpCall",
  computer_use: "liveVoiceOrb.kindComputerUse",
  browser: "liveVoiceOrb.kindBrowser",
  memory: "liveVoiceOrb.kindMemory",
  notice: "liveVoiceOrb.kindNotice",
  tool: "liveVoiceOrb.kindTool",
};

type T = ReturnType<typeof useWebT>;

/** When an approved text reaches its thread. An action this build does not know is shown as the host names it. */
const APPROVAL_ACTION: Readonly<Record<string, WebTranslationKey>> = {
  "thread.send:queue": "liveVoiceOrb.approveQueue",
  "thread.send:steer": "liveVoiceOrb.approveSteer",
};

/** The card's one-line title. Client cards carry a catalog key; a host job carries its own title as data. */
export function liveActivityTitle(item: LiveActivity, t: T): string {
  // A host job that waits for the person names the thread its text goes to, like a send of this page.
  const thread = item.state === "needs_approval" && item.approval?.digest ? item.links?.find((link) => link.kind === "thread")?.label : undefined;
  if (thread) return t("liveVoiceOrb.approveSendTitle", { thread });
  if (item.title.key.startsWith("liveVoiceOrb.")) return t(item.title.key as WebTranslationKey, item.title.params);
  const hostTitle = item.title.params?.["title"];
  return typeof hostTitle === "string" && hostTitle.trim() ? hostTitle : t(KIND_LABEL[item.activity]);
}

const THREAD_STATUS: Readonly<Record<string, WebTranslationKey>> = {
  running: "liveVoiceOrb.statusRunning",
  needs_you: "liveVoiceOrb.statusNeedsYou",
  idle: "liveVoiceOrb.statusIdle",
  failed: "liveVoiceOrb.statusFailed",
  error: "liveVoiceOrb.statusFailed",
};

/** A thread's status in words. A status this build does not know is left out, never shown as a raw code. */
export function liveThreadStatusLabel(status: string | undefined, t: T): string | null {
  const key = status ? THREAD_STATUS[status] : undefined;
  return key ? t(key) : null;
}

function threadIdOf(targetRef: string | undefined): string | null {
  return targetRef?.startsWith("thread:") ? targetRef.slice("thread:".length) : null;
}

function StateSlot({ item, spin, t }: { readonly item: LiveActivity; readonly spin: boolean; readonly t: T }) {
  switch (item.state) {
    case "running":
      return (
        <span className="goat2-live-act-state" data-spin={spin ? "" : undefined}>
          <LiveIcon name="ring" size={14} />
        </span>
      );
    case "accepted":
      return (
        <span className="goat2-live-act-state">
          <LiveIcon name="ring" size={14} />
          <span>{t("liveVoiceOrb.cardAccepted")}</span>
        </span>
      );
    case "needs_approval":
    case "needs_input":
      return (
        <span className="goat2-live-act-state" data-needs="">
          <span className="goat2-live-needs-dot" aria-hidden="true" />
          <span>{t(item.state === "needs_approval" ? "liveVoiceOrb.jumpNeedsOk" : "liveVoiceOrb.cardNeedsInput")}</span>
        </span>
      );
    case "done":
      return (
        <span className="goat2-live-act-state">
          <LiveIcon name="check" size={14} />
        </span>
      );
    case "failed":
      return (
        <span className="goat2-live-act-state" data-failed="">
          <LiveIcon name="alert" size={14} />
        </span>
      );
    case "declined":
    case "cancelled":
      return (
        <span className="goat2-live-act-state">
          <LiveIcon name="slash" size={14} />
        </span>
      );
    case "unknown":
      return (
        <span className="goat2-live-act-state">
          <LiveIcon name="ring" size={14} />
          <span>{t("liveVoiceOrb.cardUnknown")}</span>
        </span>
      );
  }
}

export interface LiveActivityCardProps {
  readonly id: string;
  /** Only the newest running card turns its spinner. */
  readonly spin: boolean;
  readonly onPreviewThread: (threadId: string, anchor: HTMLElement) => void;
}

export const LiveActivityCard = memo(function LiveActivityCard({ id, spin, onPreviewThread }: LiveActivityCardProps) {
  const t = useWebT();
  const item = useLiveTimelineItem(id);
  const [toggled, setToggled] = useState<boolean | null>(null);
  const [busy, setBusy] = useState(false);
  if (!item || item.kind !== "activity") return null;
  const waiting = item.state === "needs_approval";
  // Only a card that shows the exact text can be approved. A job of an older host has none: it can be declined or opened.
  const approvable = waiting && item.approval !== undefined;
  const hostApproval = waiting && item.approval === undefined;
  const rows = item.rows ?? [];
  const threadId = item.target?.threadId ?? threadIdOf(item.links?.find((link) => link.kind === "thread")?.targetRef);
  const seconds = item.endedAtMs !== undefined ? Math.round((item.endedAtMs - item.startedAtMs) / 1_000) : 0;
  const action = waiting ? item.approval?.action : undefined;
  const actionKey = action ? APPROVAL_ACTION[action] : undefined;
  const meta = [actionKey ? t(actionKey) : action, item.meta?.machineName, item.meta?.model, seconds >= 3 ? t("liveVoiceOrb.durationSeconds", { n: seconds }) : null].filter(Boolean);
  const hasBody = waiting || rows.length > 0 || Boolean(item.detail) || meta.length > 0 || threadId !== null || item.state === "unknown";
  const open = hasBody && (toggled ?? waiting);
  const title = liveActivityTitle(item, t);
  return (
    <div
      className="goat2-live-card"
      data-live-activity={item.activity}
      data-live-activity-state={item.state}
      data-live-voice-confirm-card={approvable ? "" : undefined}
      data-open={open ? "" : undefined}
    >
      <button
        type="button"
        className="goat2-live-act-row"
        aria-expanded={hasBody ? open : undefined}
        disabled={!hasBody}
        onClick={() => setToggled(!open)}
      >
        <LiveIcon name={KIND_ICON[item.activity]} />
        <span className="goat2-live-act-title" data-failed={item.state === "failed" ? "" : undefined}>
          {title}
        </span>
        <StateSlot item={item} spin={spin} t={t} />
        {hasBody ? (
          <span className="goat2-live-act-chevron">
            <LiveIcon name="chevronRight" size={14} />
          </span>
        ) : null}
      </button>
      {open ? (
        <div className="goat2-live-act-body">
          {meta.length > 0 ? <div className="goat2-live-act-meta">{meta.join(" · ")}</div> : null}
          {approvable ? (
            <div className="goat2-live-act-payload" data-live-voice-confirm-text="">
              {item.approval?.text}
            </div>
          ) : null}
          {hostApproval ? <div className="goat2-live-act-meta">{t("liveVoiceOrb.approveElsewhere")}</div> : null}
          {!approvable && rows.length > 0 ? (
            <ul className="goat2-live-act-rows">
              {rows.slice(0, 5).map((row, index) => (
                <li key={row.threadId ?? index}>
                  {row.threadId ? (
                    <button
                      type="button"
                      className="goat2-live-act-thread"
                      data-live-thread-row={row.threadId}
                      onClick={(event) => onPreviewThread(row.threadId ?? "", event.currentTarget)}
                    >
                      <span className="goat2-live-act-thread-title">{row.label}</span>
                      {liveThreadStatusLabel(row.status, t) ? <span className="goat2-live-act-thread-status">{liveThreadStatusLabel(row.status, t)}</span> : null}
                    </button>
                  ) : (
                    <span className="goat2-live-act-line">{row.label}</span>
                  )}
                </li>
              ))}
            </ul>
          ) : null}
          {!approvable && rows.length === 0 && item.detail ? <div className="goat2-live-act-line">{item.detail}</div> : null}
          <div className="goat2-live-actions">
            {threadId && !approvable ? (
              <button type="button" className="goat2-live-btn" data-live-card-open="" onClick={(event) => onPreviewThread(threadId, event.currentTarget)}>
                {t("liveVoiceOrb.openThread")}
              </button>
            ) : null}
            {item.state === "unknown" ? <span className="goat2-live-act-meta">{t("liveVoiceOrb.cardHandedOff")}</span> : null}
            {item.actions?.includes("cancel") && (item.state === "running" || item.state === "accepted") ? (
              <button type="button" className="goat2-live-btn" onClick={() => cancelLiveVoiceActivity(item.id)}>
                {t("liveVoiceOrb.cancelJob")}
              </button>
            ) : null}
            {approvable || (hostApproval && item.requestId && item.actions?.includes("decline")) ? (
              <button
                type="button"
                className="goat2-live-btn"
                data-live-voice-confirm-decline=""
                disabled={busy}
                onClick={() => declineLiveVoiceActivity(item.id, item.revision)}
              >
                {t("liveVoiceOrb.declineSend")}
              </button>
            ) : null}
            {approvable ? (
              <button
                type="button"
                className="goat2-live-btn goat2-live-btn-primary"
                data-live-voice-confirm-approve=""
                disabled={busy}
                onClick={() => {
                  setBusy(true);
                  void approveLiveVoiceActivity(item.id, item.revision).finally(() => setBusy(false));
                }}
              >
                {t("liveVoiceOrb.approveSend")}
              </button>
            ) : null}
          </div>
        </div>
      ) : null}
    </div>
  );
});

/** Three or more read-only cards of one reply, as one row; expanding shows each card. */
export function LiveActivityGroup({
  memberIds,
  onPreviewThread,
}: {
  readonly memberIds: readonly string[];
  readonly onPreviewThread: (threadId: string, anchor: HTMLElement) => void;
}) {
  const t = useWebT();
  const [open, setOpen] = useState(false);
  const lookup = useLiveTimelineLookup();
  const summary = memberIds
    .map((id) => lookup.get(id))
    .map((item) => (item?.kind === "activity" ? liveActivityTitle(item, t) : null))
    .filter(Boolean)
    .join(", ");
  return (
    <div className="goat2-live-act-group" data-live-activity-group="" data-open={open ? "" : undefined}>
      <button type="button" className="goat2-live-card goat2-live-act-row" aria-expanded={open} onClick={() => setOpen(!open)}>
        <LiveIcon name="checkCircle" />
        <span className="goat2-live-act-title">{t("liveVoiceOrb.cardGroup", { n: memberIds.length, summary })}</span>
        <span className="goat2-live-act-chevron">
          <LiveIcon name="chevronRight" size={14} />
        </span>
      </button>
      {open ? memberIds.map((id) => <LiveActivityCard key={id} id={id} spin={false} onPreviewThread={onPreviewThread} />) : null}
    </div>
  );
}
