// GOAT 2 seam (lane goat2_pr_presentation_parity S6): the ≡ details card's linked pull requests in GOAT 1's shape
// (v1 components/chat/ThreadDetailsThreadPrRows.tsx:31,69 -> ThreadDetailsPrRows.tsx -> ThreadDetailsPrRow.tsx:440-505
// @916b5ccc1b2): the current pull request as a row with its state glyph and a two-line title, under it "#N" and the
// checks glyph with passed/total, then "Show N more" for the others (each a one-line "#N: title" row). A row opens the
// pull request. Read-only: GOAT 1's Merge / Ready / Fix row actions wait for the host's pull request writes (lane cc-07);
// the chevron at the end of the "#N" line opens the existing checks and link menu (checks list, open on host, unlink).
import { useState, type ReactNode } from "react";
import type { PullRequestDetail, PullRequestSummary } from "@goat2/contracts-rs";
import { ChevronDownIcon, ChevronUpIcon } from "../../../components/solar";
import { ThreadDetailsControl } from "../../../components/chat/ThreadDetailsControl";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { cn } from "../../../lib/utils";
import { useWebT } from "../../../../i18n/index.ts";
import { V1Boundary } from "../../V1Boundary";
import { pullRequestKey, summaryToRef } from "./forgePort.ts";
import {
  deriveChecksState,
  pullRequestChecksCountLabel,
  pullRequestChecksStatePresentation,
  resolvePrStatePresentation,
} from "./pullRequestPresentation.tsx";
import { HintTooltip } from "../HintTooltip.tsx";
import { pullRequestCardClickProps, systemBrowserClickModifier } from "./pullRequestExternalClick.ts";

function StateIcon({ pr }: { readonly pr: PullRequestSummary }) {
  const state = resolvePrStatePresentation({ state: pr.state, isDraft: pr.isDraft });
  return <state.Icon aria-hidden className={cn("size-4 shrink-0", state.toneClassName)} />;
}

export function V1ThreadPrRows({
  pullRequests,
  detailsByKey,
  onOpenPullRequest,
  moreControl,
}: {
  readonly pullRequests: ReadonlyArray<PullRequestSummary>;
  readonly detailsByKey: Readonly<Record<string, PullRequestDetail>>;
  readonly onOpenPullRequest: (summary: PullRequestSummary) => void;
  readonly moreControl?: ReactNode;
}) {
  const webT = useWebT();
  const [expanded, setExpanded] = useState(false);
  const current = pullRequests[0];
  if (!current) return null;
  const rest = pullRequests.slice(1);
  const detail = detailsByKey[pullRequestKey(summaryToRef(current))];
  const checksState = (detail?.checks ? deriveChecksState(detail.checks) : null) ?? current.checksState ?? null;
  const checks = checksState !== null && current.state === "open" && !current.isDraft ? pullRequestChecksStatePresentation(checksState) : null;
  const checksCount = detail?.checks ? pullRequestChecksCountLabel(detail.checks) : null;
  const state = resolvePrStatePresentation({ state: current.state, isDraft: current.isDraft });
  return (
    <V1Boundary data-thread-pr-chip="" data-thread-pr-rows="" data-thread-pr-count={String(pullRequests.length)} className="flex min-w-0 flex-col">
      <div className="pb-1.5">
        <Tooltip>
          <TooltipTrigger
            render={
              <ThreadDetailsControl
                type="button"
                variant="ghost"
                size="sm"
                part="row"
                multiline="relaxed"
                className="w-full items-start [&>svg]:mt-px"
                data-thread-pr-row={String(current.number)}
                aria-label={"#" + current.number + " " + state.label + ": " + current.title}
                {...pullRequestCardClickProps(current.url, () => onOpenPullRequest(current))}
              />
            }
          >
            <StateIcon pr={current} />
            <span className="min-w-0 flex-1 text-left line-clamp-2 whitespace-normal leading-4.5">{current.title}</span>
          </TooltipTrigger>
          <TooltipPopup side="top">
            <span className="block">{"#" + current.number + " · " + state.label + " · " + current.baseBranch + " ← " + current.headBranch}</span>
            <span data-pr-system-browser-hint="" className="block text-muted-foreground">
              {webT("threadPr.systemBrowserClickHint", { modifier: systemBrowserClickModifier() })}
            </span>
          </TooltipPopup>
        </Tooltip>
        <div data-thread-pr-meta="" className="flex h-5 min-w-0 items-center gap-1 ps-9 pe-1 text-xs text-muted-foreground">
          <span className="me-1 shrink-0 tabular-nums">#{current.number}</span>
          {checks ? (
            <HintTooltip label={checks.label} describe>
              <span data-thread-pr-checks={checksState ?? ""} className="inline-flex min-w-0 items-center gap-1">
                <checks.Icon aria-hidden className={cn("size-3.5 shrink-0", checks.toneClassName)} />
                {checksCount ? <span className="tabular-nums">{checksCount}</span> : null}
                <span className="sr-only">{checks.shortLabel}</span>
              </span>
            </HintTooltip>
          ) : null}
          <span className="flex-1" />
          {moreControl}
        </div>
      </div>
      {rest.length > 0 && expanded ? (
        <div data-thread-details-pr-list="" className="flex flex-col">
          {rest.map((pr) => (
            <ThreadDetailsControl
              key={pullRequestKey(summaryToRef(pr))}
              type="button"
              variant="ghost"
              size="sm"
              part="row"
              className="w-full"
              data-thread-pr-row={String(pr.number)}
              aria-label={"#" + pr.number + " " + resolvePrStatePresentation({ state: pr.state, isDraft: pr.isDraft }).label + ": " + pr.title}
              {...pullRequestCardClickProps(pr.url, () => onOpenPullRequest(pr))}
            >
              <StateIcon pr={pr} />
              <span className="min-w-0 flex-1 truncate text-left">{"#" + pr.number + ": " + pr.title}</span>
            </ThreadDetailsControl>
          ))}
        </div>
      ) : null}
      {rest.length > 0 ? (
        <ThreadDetailsControl
          variant="ghost"
          size="sm"
          part="row"
          tone="muted"
          className="w-full active:scale-100"
          data-thread-pr-show-more=""
          aria-expanded={expanded}
          onClick={() => setExpanded(!expanded)}
        >
          {expanded ? <ChevronUpIcon aria-hidden className="size-4 shrink-0" /> : <ChevronDownIcon aria-hidden className="size-4 shrink-0" />}
          {expanded ? webT("threadPr.showLess") : webT("threadPr.showMoreOther", { count: rest.length })}
        </ThreadDetailsControl>
      ) : null}
    </V1Boundary>
  );
}
