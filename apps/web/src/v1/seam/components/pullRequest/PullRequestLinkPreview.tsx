// Seam (lane F, wp7 / message markdown; lane goat2_pr_presentation_parity S5): replaces v1
// apps/web/src/components/pullRequest/PullRequestLinkPreview.tsx @916b5ccc1b2. A pull request link in a message gets
// GOAT 1's hover card after 350 ms: repository, #number, state glyph and word, the title, and the author with avatar.
// GOAT 2 reads the card from the shared pull request summary (seam state/pullRequests.ts useSharedPullRequestSummary,
// the host's pull_request_get), which is v1's own fallback when its preview read has not answered
// (PullRequestLinkPreview.tsx:113 `card = preview ?? summary`). Recorded GOAT 2 deltas, until the host serves v1's preview
// and activity reads (lane cc-07): no "opened <time>" (the summary has no creation time), and a link to a comment or
// commit shows the pull request itself rather than that comment or commit. When the card cannot be read the URL shows
// in a tooltip, as v1 does.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useState, type ComponentPropsWithoutRef, type ReactElement, type ReactNode } from "react";
import type { EnvironmentId } from "@goat/contracts";
import { PreviewCard, PreviewCardPopup, PreviewCardTrigger } from "../../../components/ui/preview-card";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { cn } from "../../../lib/utils";
import { useSharedPullRequestSummary } from "../../state/pullRequests";
import { resolvePullRequestState } from "./pullRequestPresentation";

type PullRequestLinkElement = ReactElement<ComponentPropsWithoutRef<"a"> | ComponentPropsWithoutRef<"button">>;

interface Actor {
  readonly login: string;
  readonly name?: string | null | undefined;
  readonly avatarUrl?: string | null | undefined;
}

/** v1 PullRequestActorAvatar (pullRequestPresentation.tsx:385-415 @916b5ccc1b2), verbatim. */
function PullRequestActorAvatar({ actor, className }: { actor: Actor | null; className?: string }) {
  const login = actor?.login ?? "ghost";
  const avatarUrl = actor?.avatarUrl ?? null;
  const [failedAvatarUrl, setFailedAvatarUrl] = useState<string | null>(null);
  return avatarUrl === null || failedAvatarUrl === avatarUrl ? (
    <span
      aria-hidden
      className={cn(
        "flex size-4 shrink-0 items-center justify-center rounded-full bg-muted text-3xs font-medium text-muted-foreground",
        className,
      )}
    >
      {[...login][0]?.toUpperCase()}
    </span>
  ) : (
    <img
      aria-hidden
      alt=""
      src={avatarUrl}
      loading="lazy"
      className={cn("size-4 shrink-0 rounded-full bg-muted object-cover", className)}
      onError={() => setFailedAvatarUrl(avatarUrl)}
    />
  );
}

export function PullRequestLinkPreview({
  link,
  originalUrl,
  target,
  fallback,
}: {
  readonly link: PullRequestLinkElement | ReactNode;
  readonly originalUrl?: string;
  readonly target?: { readonly environmentId: EnvironmentId; readonly input: unknown };
  readonly confirmBeforeOpen?: boolean;
  readonly onOpenPullRequest?: (targetUrl: string) => unknown;
  readonly onOpenFallback?: (targetUrl: string) => unknown;
  readonly fallback?: ReactNode;
} & Record<string, unknown>) {
  const [open, setOpen] = useState(false);
  const card = useSharedPullRequestSummary(
    open && target ? target.environmentId : null,
    open && target ? target.input : null,
  );
  if (!target || !originalUrl) return <>{link}</>;
  const showCard = card !== null || (open && fallback !== undefined);
  const state = card === null ? null : resolvePullRequestState({ state: card.state, isDraft: card.isDraft ?? false });
  const author = card?.author;
  const authorLabel =
    author === null
      ? "ghost"
      : author?.name && author.name !== author.login
        ? `${author.name} (@${author.login})`
        : (author?.login ?? null);
  return (
    <PreviewCard open={open} onOpenChange={setOpen}>
      <Tooltip open={open && !showCard ? undefined : false}>
        <PreviewCardTrigger
          render={<TooltipTrigger render={link as PullRequestLinkElement} />}
          delay={350}
          closeDelay={120}
        />
        <TooltipPopup side="top">{originalUrl}</TooltipPopup>
      </Tooltip>
      {showCard ? (
        <PreviewCardPopup align="center" className="w-80 max-w-[calc(100vw-2rem)]">
          <div className="p-3" data-pull-request-preview="">
            {card === null ? (
              fallback
            ) : (
              <div className="min-w-0">
                <div className="flex min-w-0 items-center gap-1.5 text-2xs text-muted-foreground">
                  <span className="min-w-0 truncate">{card.repository}</span>
                  <span className="shrink-0">#{card.number}</span>
                  <span aria-hidden>·</span>
                  {state === null ? null : (
                    <span className="inline-flex shrink-0 items-center gap-1">
                      <state.Icon aria-hidden className={`size-3 ${state.toneClassName}`} />
                      {state.label}
                    </span>
                  )}
                </div>
                <p className="mt-1 text-sm font-medium leading-snug text-foreground text-pretty">{card.title}</p>
                {author === undefined ? null : (
                  <div className="mt-2 flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
                    <PullRequestActorAvatar actor={author ?? null} className="size-4" />
                    <span className="min-w-0 truncate">{authorLabel}</span>
                  </div>
                )}
              </div>
            )}
          </div>
        </PreviewCardPopup>
      ) : null}
    </PreviewCard>
  );
}
