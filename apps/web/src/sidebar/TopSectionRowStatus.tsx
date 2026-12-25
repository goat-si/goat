import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import { hasUnseenCompletion, resolveSidebarRowStatus, resolveThreadLastVisitedAt, withSidebarChildRequest, type SidebarChildAttention } from "../components/Sidebar.logic.ts";
import { observeSidebarSpinner } from "../components/sidebar/sidebarSpinner.ts";
import { CircleAlertIcon, CircleDotIcon, MessageCircleQuestionIcon, ShieldQuestionIcon, UserRoundIcon } from "../components/solar/index.tsx";
import { useWebT } from "../i18n/index.ts";
import { useUiStateStore } from "../uiStateStore.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";

export type TopSectionRowStatusKind = "working" | "waiting" | "approval" | "input" | "request" | "failed" | "done";

/** A section row's status as its project row resolves it (SidebarThreadRow topStatus): the lifecycle first, then an
 * unread completion. A card that needs the person but carries no request yet still reads as needs-input. */
export function topSectionRowStatus(thread: EnvironmentThreadShell, card: Goat2SidebarCard, lastVisitedAt: string | undefined, childAttention?: SidebarChildAttention): TopSectionRowStatusKind | null {
  const status = resolveSidebarRowStatus({ ...withSidebarChildRequest(thread, childAttention), lastVisitedAt });
  if (status === "failed" || status === "limited") return "failed";
  if (status !== "ready") return status;
  if (card.needsYou) return "input";
  return hasUnseenCompletion({ ...thread, lastVisitedAt }) ? "done" : null;
}

// The ink of the same state in SidebarThreadRow.tsx. Blue is unread alone (DESIGN.md §2.2).
const tone: Record<TopSectionRowStatusKind, string> = {
  working: "text-muted-foreground",
  waiting: "text-muted-foreground",
  approval: "text-(--fg-primary)",
  input: "text-(--fg-primary)",
  request: "text-(--fg-primary)",
  failed: "text-muted-foreground",
  done: "text-muted-foreground",
};
const label = {
  working: "sidebar.sections.status.working",
  waiting: "sidebar.sections.status.waiting",
  approval: "sidebar.sections.status.approval",
  input: "sidebar.sections.status.input",
  request: "sidebar.sections.status.request",
  failed: "sidebar.sections.status.failed",
  done: "sidebar.sections.status.done",
} as const;

const UnreadDot = () => <span aria-hidden data-top-unread-dot="" className="size-1.5 shrink-0 rounded-full bg-(--signal-unread)" />;

/** The status mark at the end of a top section row: the same icons and colours as the project rows (#6109). */
export function TopSectionRowStatus({ thread, card, threadKey, childAttention }: { thread: EnvironmentThreadShell; card: Goat2SidebarCard; threadKey: string; childAttention?: SidebarChildAttention | undefined }) {
  const t = useWebT();
  const localVisitedAt = useUiStateStore(state => state.threadLastVisitedAtById[threadKey]);
  const kind = topSectionRowStatus(thread, card, resolveThreadLastVisitedAt(thread.lastVisitedAt, localVisitedAt), childAttention);
  if (kind === null) return card.unread ? <UnreadDot /> : null;
  return (
    <span data-top-status={kind} className={"inline-flex shrink-0 items-center " + tone[kind]}>
      {kind === "working" ? (
        <svg ref={observeSidebarSpinner} data-sidebar-spinner="" aria-hidden viewBox="0 0 16 16" fill="none"
          className="block size-3.5 shrink-0 [contain:layout_paint]">
          <circle cx="8" cy="8" r="6" stroke="currentColor" strokeWidth="2" opacity="0.25" />
          <path d="M8 2a6 6 0 0 1 6 6" stroke="currentColor" strokeWidth="2" strokeLinecap="round" />
        </svg>
      ) : kind === "done" ? <UnreadDot />
        : kind === "input" ? <MessageCircleQuestionIcon aria-hidden className="size-4 shrink-0" />
        : kind === "request" ? <UserRoundIcon aria-hidden className="size-4 shrink-0" />
        : kind === "approval" ? <ShieldQuestionIcon aria-hidden className="size-3.5 shrink-0" />
        : kind === "failed" ? <CircleAlertIcon aria-hidden className="size-3.5 shrink-0" />
        : <CircleDotIcon aria-hidden className="size-3.5 shrink-0" />}
      <span className="sr-only">{t(label[kind])}</span>
    </span>
  );
}
