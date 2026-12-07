// Lifted from GOAT 1 `apps/web/src/components/pullRequest/pullRequestPresentation.tsx`
// (:78-290), `PullRequestChecksPopover.tsx` (:56-129), `pullRequestDetail.logic.ts` (:52-116),
// and `PullRequestListRow.tsx` (:15-135) @ 916b5ccc1b2, typed against `@goat2/contracts-rs`.
import { useState } from "react";
import { webT, useWebT, getWebLocale, type WebTranslationKey } from "../../../../i18n/index.ts";
import { safeHttpUrl } from "../safeHttpUrl.ts";
import type {
  MergeCapabilities,
  PullRequestCheck,
  PullRequestCheckStatus,
  PullRequestChecksState,
  PullRequestDetail,
  PullRequestMergeability,
  PullRequestReviewDecision,
  PullRequestState,
  PullRequestSummary,
} from "@goat2/contracts-rs";
import {
  CircleCheckIcon,
  CircleDashedIcon,
  CircleDotIcon,
  CircleSlashIcon,
  CircleStopIcon,
  CircleXIcon,
  UserCheckIcon,
  UserRoundIcon,
  UserRoundXIcon,
} from "../../../components/solar";
import {
  PULL_REQUEST_STATE_PRESENTATION,
  PullRequestGlyph,
  type PullRequestStatePresentation,
} from "../../../components/pullRequest/pullRequestIcons";
import { Badge } from "../../../components/ui/badge";
import { Button } from "../../../components/ui/button";
import { ScrollArea } from "../../../components/ui/scroll-area";
import { Spinner } from "../../../components/ui/spinner";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { cn } from "../../../lib/utils";

export type PullRequestMergeMethod = "merge" | "squash" | "rebase" | "fast-forward";

export const PULL_REQUEST_MERGE_METHOD_LABELS: Readonly<Record<PullRequestMergeMethod, string>> = {
  get merge() { return webT("pullRequest.merge"); },
  get squash() { return webT("pullRequest.squashMerge"); },
  get rebase() { return webT("pullRequest.rebaseMerge"); },
  get "fast-forward"() { return webT("pullRequest.fastForwardMerge"); },
};

export function allowedMergeMethods(capabilities?: MergeCapabilities): PullRequestMergeMethod[] {
  if (!capabilities) return ["squash", "merge", "rebase"];
  const methods: PullRequestMergeMethod[] = [];
  if (capabilities.squash) methods.push("squash");
  if (capabilities.merge) methods.push("merge");
  if (capabilities.rebase) methods.push("rebase");
  if (capabilities["fast-forward"]) methods.push("fast-forward");
  return methods;
}

export function resolvePrStatePresentation(input: {
  readonly state: PullRequestState;
  readonly isDraft: boolean;
}): PullRequestStatePresentation {
  const state = input.state === "merged" ? "merged" : input.state === "closed" ? "closed" : input.isDraft ? "draft" : "open";
  const keys = { merged: "threadPr.state.merged", closed: "threadPr.state.closed", draft: "threadPr.state.draft", open: "threadPr.state.open" } as const;
  return { ...PULL_REQUEST_STATE_PRESENTATION[state], label: webT(keys[state]) };
}

interface CheckStatusPresentation {
  readonly labelKey: WebTranslationKey;
  readonly Icon: typeof CircleCheckIcon | typeof Spinner;
  readonly toneClassName: string;
}

const CHECK_STATUS_MAP: Readonly<Record<string, CheckStatusPresentation>> = {
  pending: { labelKey: "browser.preview.statusRunning", Icon: Spinner, toneClassName: "text-warning-foreground" },
  "action-required": {
    labelKey: "pullRequest.awaitAction",
    Icon: CircleDotIcon,
    toneClassName: "text-warning-foreground",
  },
  success: {
    labelKey: "pullRequest.passed",
    Icon: CircleCheckIcon,
    toneClassName: "text-success-foreground",
  },
  failure: { labelKey: "botHome.tasks.statusFailed", Icon: CircleXIcon, toneClassName: "text-destructive" },
  cancelled: {
    labelKey: "secret.badge.cancelled",
    Icon: CircleStopIcon,
    toneClassName: "text-muted-foreground/70",
  },
  skipped: {
    labelKey: "fleetUpdates.dialog.statusSkipped",
    Icon: CircleSlashIcon,
    toneClassName: "text-muted-foreground/70",
  },
  neutral: {
    labelKey: "pullRequest.neutral",
    Icon: CircleDashedIcon,
    toneClassName: "text-muted-foreground/70",
  },
};

const FALLBACK_CHECK_STATUS: CheckStatusPresentation = {
  labelKey: "handoff.status.pending",
  Icon: CircleDashedIcon,
  toneClassName: "text-muted-foreground/70",
};

export function pullRequestCheckStatusLabel(
  check: Pick<PullRequestCheck, "status" | "url" | "placeholder" | "required">,
): string {
  if (check.placeholder === true && check.required === true && check.status === "pending") return webT("pullRequest.expectedWaiting");
  if (
    check.status === "action-required" &&
    check.url !== null &&
    /\/actions\/runs\/\d+(?:\/|$)/u.test(check.url)
  ) {
    return webT("pullRequest.awaitApproval");
  }
  return webT((CHECK_STATUS_MAP[check.status] ?? FALLBACK_CHECK_STATUS).labelKey);
}

/** Missing required contexts are pending; unavailable policy leaves the provider checks unchanged. */
export function mergeRequiredContexts(checks: ReadonlyArray<PullRequestCheck>, requiredContexts?: ReadonlyArray<string>, policy?: { readonly state: "complete" | "incomplete" | "unknown"; readonly contexts: ReadonlyArray<{ readonly name: string; readonly appId: number | null }>; readonly checkApps: ReadonlyArray<{ readonly name: string; readonly url: string | null; readonly appId: number }> }): ReadonlyArray<PullRequestCheck> {
  if (policy !== undefined) {
    if (policy.state !== "complete") return checks;
    const used = new Set<number>();
    const missing: PullRequestCheck[] = [];
    const counts = new Map<string, number>();
    for (const context of policy.contexts) counts.set(context.name, (counts.get(context.name) ?? 0) + 1);
    for (const context of policy.contexts) {
      const match = checks.findIndex((check) => {
        if (check.name !== context.name || check.required === false) return false;
        if (context.appId === null) return true;
        if (check.required === true && counts.get(context.name) === 1) return true;
        if (check.url === null) return false;
        if (checks.filter((other) => other.name === check.name && other.url === check.url).length !== 1) return false;
        const ids = new Set(policy.checkApps.filter((app) => app.name === check.name && app.url === check.url).map((app) => app.appId));
        return ids.size === 1 && ids.has(context.appId);
      });
      if (match < 0) missing.push({ name: context.name, status: "pending", description: null, url: null, required: true, placeholder: true });
      else used.add(match);
    }
    return [...checks.map((check, index) => used.has(index) ? { ...check, required: true } : check), ...missing];
  }
  if (requiredContexts === undefined) return checks;
  const required = new Set(requiredContexts);
  // GitHub can report a same-named check from a different app as explicitly non-required.
  const seen = new Set(checks.filter((check) => check.required !== false).map((check) => check.name));
  return [...checks.map((check) => required.has(check.name) && check.required !== false ? { ...check, required: true } : check),
    ...[...required].filter((name) => !seen.has(name)).map((name) => ({ name, status: "pending" as const, description: null, url: null, required: true, placeholder: true }))];
}

export function PullRequestCheckStatusIcon({ status }: { readonly status: PullRequestCheckStatus }) {
  const presentation = CHECK_STATUS_MAP[status] ?? FALLBACK_CHECK_STATUS;
  return (
    <presentation.Icon
      aria-hidden
      className={cn("size-3.5 shrink-0", presentation.toneClassName)}
    />
  );
}

interface ChecksStatePresentation {
  readonly label: string;
  readonly shortLabel: string;
  readonly Icon: typeof CircleCheckIcon;
  readonly toneClassName: string;
}

const CHECKS_STATE_MAP: Readonly<Record<string, ChecksStatePresentation>> = {
  passing: {
    get label() { return webT("threadPr.checks.passingLabel"); },
    get shortLabel() { return webT("threadPr.worst.checksPassed"); },
    Icon: CircleCheckIcon,
    toneClassName: "text-success-foreground",
  },
  failing: {
    get label() { return webT("threadPr.checks.failingLabel"); },
    get shortLabel() { return webT("threadPr.worst.checksFailed"); },
    Icon: CircleXIcon,
    toneClassName: "text-destructive",
  },
  pending: {
    get label() { return webT("threadPr.checks.pendingLabel"); },
    get shortLabel() { return webT("threadPr.worst.checksPending"); },
    Icon: CircleDotIcon,
    toneClassName: "text-warning-foreground",
  },
};

export function pullRequestChecksStatePresentation(state: PullRequestChecksState): ChecksStatePresentation {
  return CHECKS_STATE_MAP[state] ?? {
    label: webT("pullRequest.checksUnknown"),
    get shortLabel() { return webT("threadPr.worst.checksPending"); },
    Icon: CircleDashedIcon,
    toneClassName: "text-muted-foreground",
  };
}

/** v1 pullRequestPresentation.tsx:282-290 @ 916b5ccc1b2 */
export function deriveChecksState(checks: ReadonlyArray<PullRequestCheck>): PullRequestChecksState | null {
  if (checks.length === 0) return null;
  const statuses = new Set<string>(checks.map((check) => check.status));
  if (statuses.has("failure") || statuses.has("cancelled")) return "failing";
  if (statuses.has("pending") || statuses.has("action-required")) return "pending";
  return statuses.has("success") ? "passing" : null;
}

/** v1 pullRequestDetail.logic.ts groupPullRequestChecks */
export function groupPullRequestChecks(checks: ReadonlyArray<PullRequestCheck>): {
  readonly attention: ReadonlyArray<PullRequestCheck>;
  readonly running: ReadonlyArray<PullRequestCheck>;
  readonly completed: ReadonlyArray<PullRequestCheck>;
} {
  const attention: PullRequestCheck[] = [];
  const running: PullRequestCheck[] = [];
  const completed: PullRequestCheck[] = [];
  for (const check of checks) {
    if (check.status === "failure" || check.status === "cancelled" || check.status === "action-required") {
      attention.push(check);
    } else if (check.status === "pending") {
      running.push(check);
    } else {
      completed.push(check);
    }
  }
  return { attention, running, completed };
}

export function summarizePullRequestChecks(checks: ReadonlyArray<PullRequestCheck>): string {
  if (checks.length === 0) return webT("pullRequest.noChecks");
  const failed = checks.filter((c) => c.status === "failure" || c.status === "cancelled").length;
  const pending = checks.filter((c) => c.status === "pending" || c.status === "action-required").length;
  const passed = checks.filter((c) => c.status === "success").length;
  const parts: string[] = [];
  if (failed > 0) parts.push(webT(failed === 1 ? "pullRequest.failingOne" : "pullRequest.failingOther", { count: failed }));
  if (pending > 0) parts.push(webT(pending === 1 ? "pullRequest.pendingOne" : "pullRequest.pendingOther", { count: pending }));
  if (passed > 0) parts.push(webT(passed === 1 ? "pullRequest.passingOne" : "pullRequest.passingOther", { count: passed }));
  return parts.length > 0 ? parts.join(", ") : webT(checks.length === 1 ? "pullRequest.checksOne" : "pullRequest.checksOther", { count: checks.length });
}

export function pullRequestChecksCountLabel(checks: ReadonlyArray<PullRequestCheck>): string | null {
  if (checks.length === 0) return null;
  const passed = checks.filter((c) => c.status === "success").length;
  return `${passed}/${checks.length}`;
}

export function PullRequestReviewDecisionGlyph({
  decision,
}: {
  readonly decision: PullRequestReviewDecision;
}) {
  const t = useWebT();
  const presentation =
    decision === "approved"
      ? { Icon: UserCheckIcon, label: t("threadPr.worst.approved"), toneClassName: "text-success-foreground" }
      : decision === "changes-requested"
        ? { Icon: UserRoundXIcon, label: t("threadPr.worst.changesRequested"), toneClassName: "text-warning-foreground" }
        : { Icon: UserRoundIcon, label: t("pullRequest.awaitReview"), toneClassName: "text-muted-foreground/60" };
  return (
    <Tooltip>
      <TooltipTrigger render={<span className="inline-flex shrink-0" />}>
        <presentation.Icon aria-hidden className={cn("size-3.5", presentation.toneClassName)} />
        <span className="sr-only">{presentation.label}</span>
      </TooltipTrigger>
      <TooltipPopup>{presentation.label}</TooltipPopup>
    </Tooltip>
  );
}

export function PullRequestStateGlyph({
  state,
  isDraft,
  className,
}: {
  readonly state: PullRequestState;
  readonly isDraft: boolean;
  readonly className?: string;
}) {
  useWebT();
  const presentation = resolvePrStatePresentation({ state, isDraft });
  return (
    <Tooltip>
      <TooltipTrigger render={<span className="inline-flex shrink-0" />}>
        <presentation.Icon
          role="img"
          aria-label={presentation.label}
          className={cn("size-4 shrink-0", presentation.toneClassName, className)}
        />
      </TooltipTrigger>
      <TooltipPopup>{presentation.label}</TooltipPopup>
    </Tooltip>
  );
}

export function PullRequestConflictGlyph({
  state,
  isDraft,
  mergeability,
  baseBranch,
  className,
}: {
  readonly state: PullRequestState;
  readonly isDraft: boolean;
  readonly mergeability?: PullRequestMergeability | undefined;
  readonly baseBranch?: string | undefined;
  readonly className?: string;
}) {
  const t = useWebT();
  if (state !== "open" || isDraft || mergeability !== "conflicting") return null;
  const label = baseBranch ? t("pullRequest.conflictsWith", { branch: baseBranch }) : t("pullRequest.hasConflicts");
  return (
    <Tooltip>
      <TooltipTrigger render={<span className="inline-flex shrink-0" />}>
        <PullRequestGlyph.conflicting
          role="img"
          aria-label={label}
          className={cn("size-3.5 shrink-0 text-destructive", className)}
        />
      </TooltipTrigger>
      <TooltipPopup>{label}</TooltipPopup>
    </Tooltip>
  );
}

export function PullRequestDiffStat({
  additions,
  deletions,
  className,
}: {
  readonly additions: number;
  readonly deletions: number;
  readonly className?: string;
}) {
  return (
    <span className={cn("inline-flex shrink-0 items-center gap-1 font-mono text-2xs tabular-nums", className)}>
      <span className="text-diff-addition">+{additions}</span>
      <span className="text-diff-deletion">-{deletions}</span>
    </span>
  );
}

/** v1 PullRequestChecksPopover.tsx:56-129 @ 916b5ccc1b2 */
export function PullRequestChecksList({
  checks,
  requiredContexts,
  requiredPolicy,
  onOpenExternal,
  onLoadLog,
}: {
  readonly onLoadLog?: ((url: string) => Promise<{ log: string | null; detail: string | null }>) | undefined;
  readonly checks: ReadonlyArray<PullRequestCheck>;
  readonly requiredContexts?: ReadonlyArray<string> | undefined;
  readonly requiredPolicy?: Parameters<typeof mergeRequiredContexts>[2] | undefined;
  readonly onOpenExternal?: ((url: string) => void) | undefined;
}) {
  const t = useWebT();
  const [showAll, setShowAll] = useState(false);
  const [logs, setLogs] = useState<Record<string, { open: boolean; state: "loading" | "done" | "error"; log?: string | null }>>({});
  const toggleLog = async (url: string) => {
    const current = logs[url];
    if (current) { setLogs((all) => ({ ...all, [url]: { ...current, open: !current.open } })); return; }
    if (!onLoadLog) return;
    setLogs((all) => ({ ...all, [url]: { open: true, state: "loading" } }));
    try { const value = await onLoadLog(url); const state = value.log === null && value.detail !== null && value.detail !== "log unavailable or expired" && value.detail !== "not a GitHub Actions job" ? "error" : "done"; setLogs((all) => ({ ...all, [url]: { open: all[url]?.open ?? false, state, log: value.log } })); }
    catch { setLogs((all) => ({ ...all, [url]: { open: all[url]?.open ?? false, state: "error" } })); }
  };
  const combined = mergeRequiredContexts(checks, requiredContexts, requiredPolicy);
  const { attention, running, completed } = groupPullRequestChecks(combined);
  const canCollapse = attention.length + running.length > 0 && completed.length > 0;
  const visibleChecks = [...attention, ...running, ...(showAll || !canCollapse ? completed : [])];
  const hasDetails = visibleChecks.some((check) => safeHttpUrl(check.url) !== null);

  if (combined.length === 0) {
    return <p className="text-muted-foreground text-xs">{t("pullRequest.noChecks")}</p>;
  }

  return (
    <div className="space-y-1.5">
      <ScrollArea className="-me-2 w-auto max-h-56">
        <ul
          className={cn(
            "grid gap-x-2 gap-y-1 pe-2",
            hasDetails
              ? "grid-cols-[auto_minmax(0,1fr)_auto_auto]"
              : "grid-cols-[auto_minmax(0,1fr)_auto]",
          )}
        >
          {visibleChecks.map((check, index) => {
            const safeCheckUrl = safeHttpUrl(check.url);
            return (
            <li
              key={`${index}:${check.name}`}
              className="col-span-full grid grid-cols-subgrid items-center text-xs"
            >
              <PullRequestCheckStatusIcon status={check.status} />
              <span className="flex min-w-0 items-center gap-1.5">
                <Tooltip>
                  <TooltipTrigger render={<span className="min-w-0 truncate">{check.name}</span>} />
                  <TooltipPopup side="top">{check.description ?? check.name}</TooltipPopup>
                </Tooltip>
                {/* GitHub marks a check the base branch requires; absent means unknown, so nothing is shown. */}
                {check.required === true ? (
                  <Badge variant="outline" size="sm" data-pr-check-required="">
                    {t("pullRequest.checkRequired")}
                  </Badge>
                ) : null}
              </span>
              <span className="justify-self-end whitespace-nowrap text-muted-foreground">
                {pullRequestCheckStatusLabel(check)}
              </span>
              {safeCheckUrl === null ? null : (
                <a
                  href={safeCheckUrl}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="text-primary hover:underline"
                  onClick={(event) => {
                    if (onOpenExternal) {
                      event.preventDefault();
                      onOpenExternal(safeCheckUrl);
                    }
                  }}
                >
                  {t("threadPr.details")}
                </a>
              )}
              {safeCheckUrl && onLoadLog && check.status === "failure" && /\/actions\/runs\/\d+\/job\/\d+\/?$/u.test(new URL(safeCheckUrl).pathname) ? (
                <div className="col-span-full space-y-1 pb-1" data-pr-check-log="">
                  <Button variant="ghost" size="xs" aria-expanded={logs[safeCheckUrl]?.open ?? false} onClick={() => { void toggleLog(safeCheckUrl); }}>
                    {logs[safeCheckUrl]?.open ? t("threadPr.hideLog") : t("threadPr.showLog")}
                  </Button>
                  {logs[safeCheckUrl]?.open ? (
                    logs[safeCheckUrl]?.state === "done" && logs[safeCheckUrl]?.log ? (
                      <pre className="max-h-56 overflow-auto whitespace-pre rounded-md border border-border/60 bg-muted/40 p-2 font-mono text-2xs leading-relaxed">{logs[safeCheckUrl]?.log}</pre>
                    ) : (
                      <p className="text-muted-foreground text-xs">{logs[safeCheckUrl]?.state === "loading" ? t("threadPr.logLoading") : logs[safeCheckUrl]?.state === "error" ? t("threadPr.logError") : t("threadPr.noLog")}</p>
                    )
                  ) : null}
                </div>
              ) : null}
            </li>
            );
          })}
        </ul>
      </ScrollArea>
      {canCollapse ? (
        <Button
          variant="ghost"
          size="xs"
          aria-expanded={showAll}
          onClick={() => setShowAll(!showAll)}
        >
          {showAll ? t("threadPr.showLess") : t(combined.length === 1 ? "pullRequest.showAllOne" : "pullRequest.showAllOther", { count: combined.length })}
        </Button>
      ) : null}
    </div>
  );
}

export type WorstPullRequestTone = "destructive" | "warning" | "success" | "info" | "muted";

export interface WorstPullRequestStatus {
  readonly tone: WorstPullRequestTone;
  readonly dotClassName: string;
  readonly label: string;
  readonly severity: number;
}

function prKeyForStatus(summary: PullRequestSummary): string {
  return `${summary.host.toLowerCase()}/${summary.repository.toLowerCase()}#${summary.number}`;
}

function classifySinglePrStatus(
  summary: PullRequestSummary,
  detail?: PullRequestDetail,
): WorstPullRequestStatus {
  const effective = detail?.summary ?? summary;
  const checksState =
    (detail?.checks ? deriveChecksState(detail.checks) : null) ?? effective.checksState ?? null;

  if (checksState === "failing") {
    return {
      tone: "destructive",
      dotClassName: "bg-destructive",
      label: webT("threadPr.worst.checksFailed"),
      severity: 50,
    };
  }
  if (effective.state === "open" && !effective.isDraft && effective.mergeability === "conflicting") {
    return {
      tone: "destructive",
      dotClassName: "bg-destructive",
      label: webT("threadPr.worst.conflict"),
      severity: 45,
    };
  }
  if (effective.state === "open" && effective.reviewDecision === "changes-requested") {
    return {
      tone: "destructive",
      dotClassName: "bg-destructive",
      label: webT("threadPr.worst.changesRequested"),
      severity: 40,
    };
  }
  if (checksState === "pending") {
    return {
      tone: "warning",
      dotClassName: "bg-warning",
      label: webT("threadPr.worst.checksPending"),
      severity: 30,
    };
  }
  if (effective.state === "open" && !effective.isDraft) {
    const label =
      checksState === "passing"
        ? webT("threadPr.worst.checksPassed")
        : effective.reviewDecision === "approved"
          ? webT("threadPr.worst.approved")
          : webT("threadPr.worst.open");
    return {
      tone: "success",
      dotClassName: "bg-success",
      label,
      severity: 20,
    };
  }
  if (effective.state === "merged") {
    return {
      tone: "info",
      dotClassName: "bg-info",
      label: webT("threadPr.worst.merged"),
      severity: 10,
    };
  }
  if (effective.isDraft) {
    return {
      tone: "muted",
      dotClassName: "bg-muted-foreground",
      label: webT("threadPr.worst.draft"),
      severity: 5,
    };
  }
  return {
    tone: "muted",
    dotClassName: "bg-muted-foreground",
    label: webT("threadPr.worst.closed"),
    severity: 1,
  };
}

/**
 * Summarizes the single worst state across all linked PRs for the compact header chip dot.
 * Severity order: failing checks / merge conflict / changes requested -> pending checks ->
 * open/approved/passing -> merged -> draft/closed.
 */
export function deriveWorstPullRequestStatus(
  pullRequests: ReadonlyArray<PullRequestSummary>,
  detailsByKey?: Readonly<Record<string, PullRequestDetail>>,
): WorstPullRequestStatus {
  let worst: WorstPullRequestStatus | null = null;
  for (const pr of pullRequests) {
    const candidate = classifySinglePrStatus(pr, detailsByKey?.[prKeyForStatus(pr)]);
    if (worst === null || candidate.severity > worst.severity) {
      worst = candidate;
    }
  }
  return (
    worst ?? {
      tone: "muted",
      dotClassName: "bg-muted-foreground",
      label: webT("threadPr.worst.none"),
      severity: 0,
    }
  );
}

export function formatShortRelativeTime(iso: string | null | undefined): string {
  if (!iso) return "";
  const parsed = Date.parse(iso);
  if (Number.isNaN(parsed)) return "";
  const deltaSeconds = Math.max(0, Math.floor((Date.now() - parsed) / 1000));
  if (deltaSeconds < 60) return webT("providers.ago.justNow");
  const minutes = Math.floor(deltaSeconds / 60);
  if (minutes < 60) return webT("settings.memory.time.minutesAgo", { count: minutes });
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return webT("settings.memory.time.hoursAgo", { count: hours });
  const days = Math.floor(hours / 24);
  if (days < 30) return webT("settings.memory.time.daysAgo", { count: days });
  return new Date(parsed).toLocaleDateString(getWebLocale());
}
