// Deferring a request while the user types must leave focus in the composer.
import { goatBotPreviewText } from "@goat2/client/goat-bot-preview-text";
import type { KeyboardEvent, ReactNode, RefObject } from "react";
import type { RuntimeRequestId } from "@goat2/contracts";
import type {
  ThreadPendingApproval,
  ThreadPendingUserInput,
} from "../lib/threadRequests.ts";
import { ChevronLeftIcon, ChevronRightIcon, ExternalLinkIcon, LockIcon } from "../components/solar/index.tsx";
import type { WebTranslationKey } from "../i18n/index.ts";
import { cn } from "../lib/utils.ts";
import { allowComputerUsePane, canRequestHelperPermission } from "../host/computerUsePermissionRequest.ts";
import type {
  ComputerUsePermissionDockItem,
  ComputerUseResumeDockItem,
  Goat2DockRequests,
} from "./requests.ts";

export type UserInputQueueKind = "secret" | "handoff" | "signin" | "decision" | "resend" | "question" | "request";
export type DockQueueKind = "permission" | "resume" | "approval" | UserInputQueueKind;
export type DockQueueEntry =
  | { readonly kind: "permission"; readonly requestId: RuntimeRequestId; readonly item: ComputerUsePermissionDockItem }
  | { readonly kind: "resume"; readonly requestId: RuntimeRequestId; readonly item: ComputerUseResumeDockItem }
  | { readonly kind: "approval"; readonly requestId: RuntimeRequestId; readonly item: ThreadPendingApproval }
  | { readonly kind: UserInputQueueKind; readonly requestId: RuntimeRequestId; readonly item: ThreadPendingUserInput };

export const DOCK_QUEUE_TYPE_LABEL_KEYS: Readonly<Record<DockQueueKind, WebTranslationKey>> = {
  permission: "dock.pager.type.permission",
  resume: "dock.pager.type.resume",
  approval: "dock.approval.header",
  secret: "dock.secret.header",
  handoff: "dock.handoff.header",
  signin: "dock.pager.type.signin",
  decision: "dock.decision.header",
  resend: "dock.pager.type.resend",
  question: "dock.question.header",
  request: "dock.request.header",
};

const USER_INPUT_PRIORITY: Readonly<Record<UserInputQueueKind, number>> = {
  secret: 3,
  handoff: 4,
  signin: 5,
  decision: 6,
  resend: 7,
  question: 8,
  request: 9,
};

function classifyUserInputKind(requestId: string, dock: Goat2DockRequests): UserInputQueueKind {
  if (dock.secretRequests.has(requestId)) return "secret";
  if (dock.handoffRequests.has(requestId)) return "handoff";
  if (dock.signinRequests.has(requestId)) return "signin";
  if (dock.decisionOptionIds.has(requestId)) return "decision";
  if (dock.resendRequests.has(requestId)) return "resend";
  return dock.unloaded.has(requestId) ? "request" : "question";
}

export function buildUnifiedDockQueue(dock: Goat2DockRequests): ReadonlyArray<DockQueueEntry> {
  const sortedInputs = dock.userInputs
    .map((item, order) => {
      const kind = classifyUserInputKind(item.requestId, dock);
      return { kind, requestId: item.requestId, item, priority: USER_INPUT_PRIORITY[kind], order };
    })
    .sort((a, b) => a.priority - b.priority || a.order - b.order);
  return [
    ...dock.computerUsePermissions.map((item) => ({ kind: "permission" as const, requestId: item.requestId, item })),
    ...dock.computerUseResumes.map((item) => ({ kind: "resume" as const, requestId: item.requestId, item })),
    ...dock.approvals.map((item) => ({ kind: "approval" as const, requestId: item.requestId, item })),
    ...sortedInputs.map(({ kind, requestId, item }) => ({ kind, requestId, item })),
  ];
}

export function dockQueueSummary(entry: DockQueueEntry): string {
  if (entry.kind === "approval") return entry.item.detail ?? entry.item.reason ?? "";
  if (entry.kind === "permission") return entry.item.missingPermissions ?? entry.item.detail ?? "";
  if (entry.kind === "resume") return entry.item.summary;
  return entry.item.questions[0]?.question.split("\n")[0] ?? "";
}

export function openDefaultComputerUseSettings(
  missingPermissions?: string | null,
  onNavigateSettings?: () => void,
): void {
  const desktop = typeof window !== "undefined" ? window.goat2Desktop : undefined;
  const rawPlatform = (
    desktop?.platform ??
    (typeof navigator !== "undefined" ? navigator.platform : "")
  ).toLowerCase();
  const isMac = rawPlatform === "darwin" || rawPlatform.includes("mac");
  if (isMac) {
    const lower = (missingPermissions ?? "").toLowerCase();
    const pane: "accessibility" | "screen-recording" =
      lower.includes("screen") && !lower.includes("access")
        ? "screen-recording"
        : "accessibility";
    // The helper raises macOS's own prompt first (its switch appears in System Settings) and the
    // guide then points at that helper copy, never at the main GOAT 2 app. Without a helper to ask,
    // Settings > Computer use explains why (standalone host, no helper) when it can be opened.
    if (canRequestHelperPermission(desktop)) {
      void allowComputerUsePane(pane, desktop, {
        via: "guide",
        openWithoutHelper: onNavigateSettings === undefined,
      }).then(({ outcome, opened }) => {
        if (!opened && outcome?.outcome !== "requested") onNavigateSettings?.();
      });
      return;
    }
    if (typeof desktop?.openPermissionGuide === "function") {
      void desktop.openPermissionGuide(pane);
      return;
    }
    if (typeof desktop?.openSystemSettings === "function") {
      void desktop.openSystemSettings(pane);
      return;
    }
  }
  onNavigateSettings?.();
}

type Translate = (key: WebTranslationKey, vars?: Readonly<Record<string, string | number>>) => string;

const PAGER_BTN_CLASS =
  "inline-flex size-6 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-40";

export const UTILITY_BTN_CLASS =
  "inline-flex h-6 shrink-0 cursor-pointer items-center rounded-md px-2 text-xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-40";

// Every request starts 10px below the line above it, alone or in the open list. Approval and Computer Use bodies bring no
// space of their own, the other bodies do.
export const BARE_KINDS: ReadonlySet<DockQueueKind> = new Set(["permission", "resume", "approval"]);
export const QUESTION_KINDS: ReadonlySet<DockQueueKind> = new Set(["decision", "resend", "question", "request"]);

/** The code cell under an approval brings its own space below, and a question brings 4px of the 10px below. */
function expandedItemPadding(kind: DockQueueKind): string | undefined {
  if (BARE_KINDS.has(kind)) return "py-2.5 has-[>[data-code-cell-approval-drawer]]:pb-0";
  return QUESTION_KINDS.has(kind) ? "pb-1.5" : undefined;
}

function DockDeferButton({ onDefer, className, t }: { readonly onDefer: () => void; readonly className?: string; readonly t: Translate }) {
  return (
    <button type="button" data-dock-defer="" onClick={onDefer} className={cn(UTILITY_BTN_CLASS, className)}>
      {t("dock.defer.notNow")}
    </button>
  );
}

// The title row of a card keeps the corner free: 88px holds "Not now" in every language. An approval's buttons stand at the
// bottom, below the corner when they are beside the text.
const CORNER_CLEARANCE = cn(
  "@min-[560px]:[&_[data-composer-banner-layout=approval]>[data-slot=composer-banner-actions]]:self-end",
  "@min-[560px]:[&_[data-composer-banner-layout=approval]>[data-slot=composer-banner-actions]]:pt-8",
  "[&_[data-composer-banner-layout=approval]_[role=group]>:first-child]:pr-22",
  "[&_[data-composer-banner-layout=approval]_[role=group]>:first-child>:first-child]:shrink",
  "[&_:is([data-cua-approval-headline],[data-cua-resume-headline])]:pr-22",
  "[&_:is([data-cua-approval-headline],[data-cua-resume-headline])]:break-keep",
  "[&_:is([data-cua-approval-headline],[data-cua-resume-headline])]:wrap-anywhere",
  "[&_:is([data-secret-system-header]>:first-child,[data-secret-receipt])]:pr-22",
  "[&_:is([data-handoff-card]_div:has(>h3),[data-mcp-sign-in-card]_h3)]:pr-22",
  "[&_[data-handoff-card]_h3]:whitespace-normal [&_[data-handoff-card]_h3]:line-clamp-2",
);

function deferPlace(kind: DockQueueKind): string {
  // A question's title row has buttons of its own. It is a flex box, so it ends exactly where the float begins.
  if (QUESTION_KINDS.has(kind)) return "relative float-right mt-1.5 mr-2 ml-1 max-sm:mt-2";
  return cn("absolute z-1", BARE_KINDS.has(kind) ? "-top-1 right-0" : "top-1.5 right-3");
}

/** The open request. When it is the only one, "Not now" stands in the card's top corner, level with its title. */
export function DockCard({ kind, total, onDefer, t, children }: {
  readonly kind: DockQueueKind;
  readonly total: number;
  readonly onDefer: () => void;
  readonly t: Translate;
  readonly children: ReactNode;
}) {
  // With more requests the pager has the button. The permission card has a "Not now" of its own.
  const inCorner = total === 1 && kind !== "permission";
  return (
    <div
      className={cn(
        "relative",
        inCorner && ["min-h-8 has-[[data-handoff-card]]:*:data-dock-defer:top-2", CORNER_CLEARANCE],
        inCorner && QUESTION_KINDS.has(kind) && "[&_[data-question-card]>:first-child]:pr-0",
      )}
    >
      {inCorner ? <DockDeferButton onDefer={onDefer} className={deferPlace(kind)} t={t} /> : null}
      {children}
    </div>
  );
}

export interface DockQueueHeaderProps {
  readonly activeKind: DockQueueKind;
  readonly activeIndex: number;
  readonly total: number;
  readonly activeTypeLabel: string;
  readonly expandedAll: boolean;
  readonly canPagePrev: boolean;
  readonly canPageNext: boolean;
  readonly prevBtnRef: RefObject<HTMLButtonElement | null>;
  readonly nextBtnRef: RefObject<HTMLButtonElement | null>;
  readonly onKeyDown: (event: KeyboardEvent<HTMLDivElement>) => void;
  readonly onPrev: () => void;
  readonly onNext: () => void;
  readonly onToggleExpandAll: () => void;
  readonly onDefer: () => void;
  readonly t: Translate;
}

export function DockQueueHeader({
  activeKind,
  activeIndex,
  total,
  activeTypeLabel,
  expandedAll,
  canPagePrev,
  canPageNext,
  prevBtnRef,
  nextBtnRef,
  onKeyDown,
  onPrev,
  onNext,
  onToggleExpandAll,
  onDefer,
  t,
}: DockQueueHeaderProps) {
  const spaceBelow = !expandedAll && BARE_KINDS.has(activeKind) && "mb-2.5";
  return (
    <div
      role="group"
      aria-label={t("dock.pager.aria")}
      data-dock-pager=""
      data-dock-pager-index={String(activeIndex + 1)}
      data-dock-pager-total={String(total)}
      onKeyDown={onKeyDown}
      className={cn("flex items-center justify-between gap-2 border-b border-border/60 px-2.5 py-1 text-xs text-muted-foreground", spaceBelow)}
    >
      <div className="flex min-w-0 items-center gap-1">
        <button
          ref={prevBtnRef}
          type="button"
          data-dock-pager-prev=""
          aria-label={t("dock.pager.prevAria")}
          disabled={!canPagePrev}
          onClick={onPrev}
          className={PAGER_BTN_CLASS}
        >
          <ChevronLeftIcon aria-hidden="true" className="size-3.5" />
        </button>
        <span
          data-dock-pager-label=""
          aria-live="polite"
          className="min-w-0 truncate px-1 font-medium tabular-nums text-foreground/90"
        >
          {t("dock.pager.label", {
            index: activeIndex + 1,
            total,
            type: activeTypeLabel,
          })}
        </span>
        <button
          ref={nextBtnRef}
          type="button"
          data-dock-pager-next=""
          aria-label={t("dock.pager.nextAria")}
          disabled={!canPageNext}
          onClick={onNext}
          className={PAGER_BTN_CLASS}
        >
          <ChevronRightIcon aria-hidden="true" className="size-3.5" />
        </button>
      </div>
      <div className="flex shrink-0 items-center gap-1">
        <button
          type="button"
          data-dock-expand-toggle=""
          aria-pressed={expandedAll}
          onClick={onToggleExpandAll}
          className={UTILITY_BTN_CLASS}
        >
          {expandedAll ? t("dock.pager.collapseAll") : t("dock.pager.expandAll")}
        </button>
        <DockDeferButton onDefer={onDefer} t={t} />
      </div>
    </div>
  );
}

export interface DockDeferredCapProps {
  readonly count: number;
  readonly activeTypeLabel: string;
  readonly onReview: () => void;
  /** Says that a request arrived while the dock was folded. */
  readonly mark?: ReactNode;
  /** What a message does while the request is folded. It wraps, so that a narrow box shows all of it. */
  readonly note?: string;
  readonly t: Translate;
}

export function DockDeferredCap({ count, activeTypeLabel, onReview, mark, note, t }: DockDeferredCapProps) {
  const label =
    count > 1
      ? t("dock.defer.capMany", { count, type: activeTypeLabel })
      : t("dock.defer.capOne", { type: activeTypeLabel });
  return (
    <div
      data-dock-deferred-cap=""
      className={cn("flex w-full min-w-0 items-center justify-between gap-2 px-3 text-xs text-muted-foreground", note ? "min-h-8 py-1" : "h-8")}
    >
      <span className={cn("flex min-w-0 items-center gap-2", note ? "flex-wrap gap-y-0" : "truncate")}>
        {mark ?? (
          <span
            aria-hidden="true"
            className="size-1.5 shrink-0 rounded-full"
            style={{ backgroundColor: "var(--signal-needs)" }}
          />
        )}
        <span className={"truncate font-medium text-foreground/90"}>{label}</span>
        {note ? <span className="min-w-0">{note}</span> : null}
      </span>
      <button
        type="button"
        data-dock-defer-expand=""
        onClick={onReview}
        className="inline-flex h-6 shrink-0 cursor-pointer items-center rounded-md border border-(--control-border) bg-(--surface-row-hover) px-[calc(--spacing(2)-1px)] text-xs font-medium text-foreground transition-colors hover:bg-(--surface-row-selected) focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
      >
        {t("dock.defer.review")}
      </button>
    </div>
  );
}

export interface DockExpandedStackItem {
  readonly requestId: string;
  readonly kind: DockQueueKind;
  readonly index: number;
  readonly typeLabel: string;
  readonly summary: string;
  readonly active: boolean;
  readonly content: ReactNode | null;
}

export function DockExpandedStack({
  items,
  onSelect,
  t,
}: {
  readonly items: ReadonlyArray<DockExpandedStackItem>;
  readonly onSelect: (index: number) => void;
  readonly t: Translate;
}) {
  // A question's drawer keeps 4px at the sides, the others 12px. The other requests get the missing 8px beside a question.
  const besideQuestion = items.some((item) => item.active && QUESTION_KINDS.has(item.kind));
  return (
    <div
      data-dock-expanded-list=""
      className="max-h-72 overflow-y-auto divide-y divide-border/60"
    >
      {items.map((item) => (
        <div
          key={item.requestId}
          data-dock-expanded-item={item.requestId}
          data-dock-expanded-active={item.active ? "true" : undefined}
          className={cn(
            "min-w-0",
            besideQuestion && !item.active && "px-2",
            item.content && expandedItemPadding(item.kind),
          )}
        >
          {item.content ? (
            item.content
          ) : (
            <button
              type="button"
              data-dock-expanded-select={item.requestId}
              onClick={() => onSelect(item.index)}
              className="flex w-full min-w-0 cursor-pointer items-center justify-between gap-2 px-3 py-2.5 text-left text-xs transition-colors hover:bg-accent/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
            >
              <span className="flex min-w-0 items-center gap-2 truncate">
                <span className="shrink-0 font-medium tabular-nums text-muted-foreground">
                  {item.index + 1}.
                </span>
                <span className="shrink-0 font-medium text-foreground">{item.typeLabel}</span>
                <span className="min-w-0 truncate text-muted-foreground">{goatBotPreviewText(item.summary)}</span>
              </span>
              <span className="shrink-0 font-medium text-foreground/80">
                {t("dock.defer.review")}
              </span>
            </button>
          )}
        </div>
      ))}
    </div>
  );
}

export function DockSigninDrawer({
  prompt,
  url,
  disabled,
  isResponding,
  onAccept,
  onCancel,
  t,
}: {
  readonly prompt: string;
  readonly url: string | null;
  readonly disabled: boolean;
  readonly isResponding: boolean;
  readonly onAccept: () => void;
  readonly onCancel: () => void;
  readonly t: Translate;
}) {
  return (
    <div className="flex w-full flex-col gap-2 px-3 py-2.5">
      <div className="flex items-start gap-2">
        <span className="mt-0.5 inline-flex size-4 shrink-0 items-center justify-center text-muted-foreground">
          <LockIcon className="size-4" aria-hidden />
        </span>
        <div className="min-w-0 flex-1">
          <p className="text-xs font-medium text-foreground">{t("dock.signin.header")}</p>
          <p className="mt-0.5 whitespace-pre-wrap break-words text-xs text-muted-foreground">
            {prompt}
          </p>
        </div>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        {url ? (
          <a
            href={url}
            target="_blank"
            rel="noopener noreferrer"
            data-signin-open-url=""
            className="inline-flex h-8 shrink-0 items-center gap-1.5 rounded-(--radius-control) border border-(--control-border) bg-(--surface-row-hover) px-[calc(--spacing(2.5)-1px)] text-xs font-medium text-foreground transition-colors hover:bg-(--surface-row-selected) focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          >
            <ExternalLinkIcon className="size-3.5" aria-hidden />
            <span>{t("dock.signin.openPage")}</span>
          </a>
        ) : null}
        <button
          type="button"
          data-signin-accept=""
          disabled={disabled || isResponding}
          onClick={onAccept}
          className="inline-flex h-8 shrink-0 cursor-pointer items-center rounded-(--radius-control) border border-foreground bg-foreground px-3 text-xs font-medium text-background transition-opacity hover:opacity-90 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-40"
        >
          {isResponding ? t("dock.signin.continuing") : t("dock.signin.continue")}
        </button>
        <button
          type="button"
          data-signin-cancel=""
          disabled={disabled || isResponding}
          onClick={onCancel}
          className="inline-flex h-8 shrink-0 cursor-pointer items-center rounded-(--radius-control) border border-(--control-border) bg-(--surface-row-hover) px-[calc(--spacing(2.5)-1px)] text-xs font-medium text-muted-foreground transition-colors hover:bg-(--surface-row-selected) hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-50"
        >
          {t("dock.signin.cancel")}
        </button>
      </div>
    </div>
  );
}

