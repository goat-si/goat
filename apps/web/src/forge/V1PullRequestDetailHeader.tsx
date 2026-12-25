import "../i18n/groups/providers.ts";
import { useWebLocale, useWebT, getWebLocale } from "../i18n/index";
// GOAT 2 seam: PR detail header pieces lifted from GOAT 1 (origin/dev, apps/web/src/components/pullRequest):
// PullRequestDetailLayout.tsx:9-57 (header body: author, updated, base <- head, files, diff stat),
// PullRequestCopyableCode.tsx (copyable head branch), pullRequestPresentation.tsx:383-470 (actor avatar/label),
// PullRequestSummarySection.tsx:83-101 + PullRequestSummaryTab.tsx:716-765 (Reviewers row) and
// PullRequestActionsMenu.tsx:401-420 + PullRequestDetailPanel.tsx:395-404 (Open on host / Copy link / Copy number).
// Only data pull_request_get already returns is shown. Review verdict rings, reviewer requests, merge and state
// actions need host methods GOAT 2 does not have yet (docs/backlog.md "PR detail parity").
import { useState, type ReactNode } from "react";
import type { PullRequestActor, PullRequestSummary } from "@goat2/contracts-rs";
import {
  ArrowLeftIcon,
  ArrowUpRightIcon,
  CopyIcon,
  EllipsisIcon,
  FileDiffIcon,
  LinkIcon,
  UsersIcon,
} from "../components/solar";
import { Button } from "../components/ui/button";
import { Menu, MenuItem, MenuPopup, MenuTrigger } from "../components/ui/menu";
import { toastManager } from "../components/ui/toast";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { useCopyToClipboard } from "../hooks/useCopyToClipboard";
import { useRelativeTimeState } from "../hooks/useRelativeTimeState";
import { cn } from "../lib/utils";
import { openExternalUrl } from "../surfaces";
import { safeHttpUrl } from "../safeHttpUrl.ts";
import { formatShortRelativeTime, PullRequestDiffStat } from "./pullRequestPresentation.tsx";

// v1 RelativeTime.tsx.
function RelativeTime({ timestamp }: { readonly timestamp: string }) {
  const t = useWebT();
  const locale = useWebLocale();
  const relative = useRelativeTimeState(timestamp);
  if (relative.status !== "relative") return null;
  return t("pullRequest.updated", { time: formatShortRelativeTime(timestamp, locale) });
}

// v1 pullRequestPresentation.tsx PullRequestActorAvatar.
export function PullRequestActorAvatar({
  actor,
  className,
}: {
  readonly actor: PullRequestActor | null;
  readonly className?: string;
}) {
  const login = actor?.login ?? "ghost";
  const label = actor?.name?.trim() || login;
  const avatarUrl = actor?.avatarUrl ?? null;
  const [failedAvatarUrl, setFailedAvatarUrl] = useState<string | null>(null);
  return avatarUrl === null || failedAvatarUrl === avatarUrl ? (
    <span
      aria-hidden
      data-pr-actor-avatar="fallback"
      className={cn(
        "flex size-4 shrink-0 items-center justify-center rounded-full border border-border/70 bg-muted text-[length:max(12px,0.75rem)] leading-none font-medium text-muted-foreground",
        className,
      )}
    >
      {[...label][0]?.toUpperCase()}
    </span>
  ) : (
    <img
      aria-hidden
      alt=""
      src={avatarUrl}
      loading="lazy"
      data-pr-actor-avatar="image"
      className={cn("size-4 shrink-0 rounded-full border border-border/50 bg-muted object-cover", className)}
      onError={() => setFailedAvatarUrl(avatarUrl)}
    />
  );
}

function normalizeLabelHex(color: string | null | undefined): string | null {
  if (!color) return null;
  const trimmed = color.trim().replace(/^#/u, "");
  if (/^[0-9a-f]{6}$/iu.test(trimmed) || /^[0-9a-f]{3}$/iu.test(trimmed)) {
    return `#${trimmed}`;
  }
  return null;
}

export function PullRequestLabelChip({
  label,
  className,
}: {
  readonly label: { readonly name: string; readonly color: string | null };
  readonly className?: string;
}) {
  const dotHex = normalizeLabelHex(label.color);
  return (
    <span
      data-pr-label-chip={label.name}
      className={cn(
        "inline-flex max-w-36 shrink-0 items-center gap-1.5 rounded-full bg-muted/60 px-2 py-0.5 text-[length:max(12px,0.75rem)] font-medium text-foreground/90",
        className,
      )}
    >
      <span
        aria-hidden
        className="size-1.5 shrink-0 rounded-full bg-muted-foreground/60"
        style={dotHex ? { backgroundColor: dotHex } : undefined}
      />
      {/* truncate clips at the line box: a snug line keeps descenders (g, p, y) inside it. */}
      <span className="truncate leading-snug">{label.name}</span>
    </span>
  );
}

function actorTooltip(actor: PullRequestActor | null): string {
  const login = actor?.login ?? "ghost";
  return actor?.name && actor.name !== login ? `${actor.name} (@${login})` : login;
}

// v1 pullRequestPresentation.tsx PullRequestActorLabel, without the profile link (no host profile URL in GOAT 2).
function PullRequestActorLabel({
  actor,
  variant = "label",
  showDisplayName = false,
  avatarClassName,
}: {
  readonly actor: PullRequestActor | null;
  readonly variant?: "label" | "avatar";
  readonly showDisplayName?: boolean;
  readonly avatarClassName?: string;
}) {
  const login = actor?.login ?? "ghost";
  const displayName = actor?.name?.trim() || null;
  const hasDistinctName = showDisplayName && displayName !== null && displayName.toLowerCase() !== login.toLowerCase();
  return (
    <Tooltip>
      <TooltipTrigger render={<span className="flex min-w-0 shrink" />}>
        <span className={cn("flex min-w-0 items-center", variant === "label" && "gap-1.5")}>
          <PullRequestActorAvatar actor={actor} className={cn("self-center", avatarClassName)} />
          {variant === "label" ? (
            <span className="inline-flex min-w-0 items-baseline gap-1 truncate">
              <span className="truncate font-medium text-foreground">
                {hasDistinctName ? displayName : login}
              </span>
              {hasDistinctName ? (
                <span className="shrink-0 text-muted-foreground">@{login}</span>
              ) : null}
            </span>
          ) : (
            <span className="sr-only">{login}</span>
          )}
        </span>
      </TooltipTrigger>
      <TooltipPopup side="bottom">{actorTooltip(actor)}</TooltipPopup>
    </Tooltip>
  );
}

// v1 PullRequestCopyableCode.tsx.
function PullRequestCopyableCode({
  value,
  target,
  copyLabel,
  copiedLabel,
}: {
  readonly value: string;
  readonly target: string;
  readonly copyLabel: string;
  readonly copiedLabel: string;
}) {
  const t = useWebT();
  const { copyToClipboard, isCopied } = useCopyToClipboard({ target, timeout: 1600 });
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <button
            type="button"
            className="relative grid w-fit min-w-0 max-w-full shrink cursor-pointer rounded-sm px-1 py-0.5 text-left outline-none transition-colors pointer-coarse:after:absolute pointer-coarse:after:size-full pointer-coarse:after:min-h-11 pointer-coarse:after:min-w-11 hover:bg-accent/45 hover:text-foreground focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring focus-visible:ring-offset-1 focus-visible:ring-offset-background"
            aria-label={isCopied ? copiedLabel : copyLabel}
            onClick={() => copyToClipboard(value)}
          />
        }
      >
        <code
          className={cn(
            "col-start-1 row-start-1 min-w-0 truncate transition-opacity duration-150 motion-reduce:transition-none",
            isCopied ? "opacity-0" : "opacity-100",
          )}
        >
          {value}
        </code>
        <span
          aria-hidden="true"
          className={cn(
            "col-start-1 row-start-1 truncate text-center transition-opacity duration-150 motion-reduce:transition-none",
            isCopied ? "opacity-100" : "opacity-0",
          )}
        >
          {t("settings.skillsMcp.copied")}
        </span>
      </TooltipTrigger>
      <TooltipPopup variant="code" side="top">
        {t("pullRequest.copyValue", { label: isCopied ? t("settings.skillsMcp.copied") : copyLabel, value })}
      </TooltipPopup>
    </Tooltip>
  );
}

/** v1 PullRequestDetailLayout.tsx PullRequestDetailHeaderBody, fed from the GOAT 2 summary. */
export function V1PullRequestDetailMeta({ summary, status }: { readonly summary: PullRequestSummary; readonly status?: ReactNode }) {
  const t = useWebT();
  const files = summary.changedFiles;
  return (
    <div data-pr-detail-meta="" className="min-w-0">
      <div
        data-pr-detail-author-line=""
        className="flex min-h-5 min-w-0 items-center gap-1.5 whitespace-nowrap text-xs text-muted-foreground"
      >
        {status}
        <PullRequestActorLabel actor={summary.author ?? null} showDisplayName avatarClassName="size-5" />
        {summary.updatedAt ? (
          <>
            <span aria-hidden>·</span>
            <span>
              <RelativeTime timestamp={summary.updatedAt} />
            </span>
          </>
        ) : null}
      </div>
      <div className="mt-1 flex min-h-5 min-w-0 items-center gap-2 text-xs text-muted-foreground">
        <span
          data-pr-detail-branches=""
          className="flex min-w-0 flex-1 items-center gap-1.5 font-mono text-xs text-secondary-label"
        >
          <code className="min-w-0 truncate">{summary.baseBranch}</code>
          <ArrowLeftIcon aria-label={t("pullRequest.receivesChanges")} className="size-3.5 shrink-0 opacity-60" />
          <PullRequestCopyableCode
            key={summary.headBranch}
            value={summary.headBranch}
            target="branch name"
            copyLabel={t("pullRequest.copyBranch")}
            copiedLabel={t("pullRequest.branchCopied")}
          />
        </span>
        <span className="ml-auto inline-flex shrink-0 items-baseline justify-end gap-2">
          {files !== undefined ? (
            <span className="inline-flex min-w-16 items-baseline justify-end gap-1.5 tabular-nums">
              <FileDiffIcon aria-hidden className="size-3.5 self-center" />
              {t(files === 1 ? "files.countOne" : "common.memoryHistoryFilesOther", { count: files.toLocaleString(getWebLocale()) })}
            </span>
          ) : null}
          {summary.additions !== undefined && summary.deletions !== undefined ? (
            <PullRequestDiffStat additions={summary.additions} deletions={summary.deletions} />
          ) : null}
        </span>
      </div>
    </div>
  );
}

// v1 PullRequestSummarySection.tsx MetaRow.
function MetaRow({ icon, label, children }: { icon: ReactNode; label: string; children: ReactNode }) {
  return (
    <div className="grid min-h-7 min-w-0 grid-cols-[6rem_minmax(0,1fr)] items-center gap-2 text-xs sm:min-h-6">
      <span className="flex items-center gap-1.5 text-muted-foreground">
        {icon}
        {label}
      </span>
      <span className="min-w-0 text-foreground">{children}</span>
    </div>
  );
}

/** v1 PullRequestSummaryTab.tsx Reviewers row: requested reviewers as avatars, "None" when empty. */
export function V1PullRequestReviewersRow({
  reviewers,
  picker,
}: {
  readonly reviewers: ReadonlyArray<PullRequestActor> | undefined;
  readonly picker?: ReactNode;
}) {
  const t = useWebT();
  return (
    <div data-pr-detail-reviewers="">
      <MetaRow icon={<UsersIcon className="size-3.5" />} label={t("pullRequest.reviewers")}>
        <span className="flex min-w-0 flex-wrap items-center gap-1">
        {reviewers === undefined ? <span className="text-muted-foreground">{t("providers.state.unavailable")}</span> : reviewers.length === 0 ? (
          <span className="text-muted-foreground">{t("providers.details.none")}</span>
        ) : (
          <span className="flex items-center -space-x-1">
            {reviewers.map((reviewer) => (
              <span key={reviewer.login.toLowerCase()} className="relative rounded-full hover:z-10">
                <PullRequestActorLabel actor={reviewer} variant="avatar" />
              </span>
            ))}
          </span>
        )}
        {picker}
        </span>
      </MetaRow>
    </div>
  );
}

/** v1 PullRequestActionsMenu.tsx:401-420: Open on host, Copy link, Copy number, with v1's copy toasts. */
export function V1PullRequestDetailMenu({ summary, actions }: { readonly summary: PullRequestSummary; readonly actions?: ReactNode }) {
  const t = useWebT();
  const { copyToClipboard: copyReference } = useCopyToClipboard<string>({
    target: "pull request reference",
    onCopy: (label) => toastManager.add({ type: "success", title: t("pullRequest.referenceCopied", { label }) }),
    onError: (error, label) =>
      toastManager.add({ type: "error", title: t("pullRequest.referenceCopyFailed", { label }), description: error.message }),
  });
  const safeSummaryUrl = safeHttpUrl(summary.url);
  return (
    <Menu>
      <MenuTrigger
        render={<Button size="icon-xs" variant="ghost" aria-label={t("pullRequest.moreActions")} />}
      >
        <EllipsisIcon aria-hidden className="size-3.5" />
      </MenuTrigger>
      <MenuPopup align="end" side="bottom">
        {safeSummaryUrl ? (
          <MenuItem onClick={() => void openExternalUrl(safeSummaryUrl).catch(console.error)}>
            <ArrowUpRightIcon className="size-3.5" />
            {t("threadPr.openOnHost", { host: summary.host })}
          </MenuItem>
        ) : null}
        <MenuItem onClick={() => copyReference(summary.url, t("pullRequest.referenceLink"))}>
          <LinkIcon className="size-3.5" />
          {t("pullRequest.copyLink")}
        </MenuItem>
        <MenuItem onClick={() => copyReference(`#${summary.number}`, t("pullRequest.referenceNumber"))}>
          <CopyIcon className="size-3.5" />
          {t("pullRequest.copyNumber")}
        </MenuItem>
        {actions}
      </MenuPopup>
    </Menu>
  );
}

