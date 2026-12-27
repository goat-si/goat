// Seam (lane F, wp7 / message markdown; lane goat2_pr_presentation_parity S5): replaces v1
// apps/web/src/components/pullRequest/PullRequestLinkPreview.tsx @916b5ccc1b2. A pull request link in a message gets
// GOAT 1's hover card after 350 ms: repository, #number, state glyph and word, the title, and the author with avatar.
// GOAT 2 reads the card from the shared pull request summary (seam state/pullRequests.ts useSharedPullRequestSummary,
// the host's pull_request_get), which is v1's own fallback when its preview read has not answered
// (PullRequestLinkPreview.tsx:113 `card = preview ?? summary`). The timeline port supplies linked subjects;
// the summary has no creation time. When the card cannot be read the URL shows
// in a tooltip, as v1 does.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useEffect, useState, type ComponentPropsWithoutRef, type ReactElement, type ReactNode } from "react";
import type { EnvironmentId } from "@goat2/contracts";
import { parsePullRequestAnchor, pullRequestLinkCommit } from "@goat2/client/pull-request-anchor";
import { useOptionalHostClient } from "../../host/HostProvider";
import { PreviewCard, PreviewCardPopup, PreviewCardTrigger } from "../ui/preview-card";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { cn } from "../../lib/utils";
import { normalizePullRequestInput, resolveForgeCwd, useSharedPullRequestSummary } from "../../state/pullRequests";
import { useForgePort } from "../../forge/forgePort";
import { pullRequestLinkSubject, type PullRequestLinkSubject } from "./pullRequestLinkSubject";
import { resolvePullRequestState } from "./pullRequestPresentation";
import { useWebLocale, useWebT } from "../../i18n/index";
import { uiTimeLocale } from "../../timestampFormat";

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
  const t = useWebT();
  const locale = useWebLocale();
  const [open, setOpen] = useState(false);
  const client = useOptionalHostClient();
  const { port, enabled, version } = useForgePort(client);
  const normalized = target ? normalizePullRequestInput(target.input) : null;
  const cwd = normalized ? resolveForgeCwd(normalized, client) : null;
  const host = normalized?.host, repository = normalized?.repository, number = normalized?.number;
  const namesSubject = parsePullRequestAnchor(originalUrl)?.kind === "timeline" || pullRequestLinkCommit(originalUrl) !== null;
  const scopeKey = JSON.stringify([originalUrl, cwd, host, repository, number, version]);
  const [loaded, setLoaded] = useState<{ key: string; subject: PullRequestLinkSubject | null } | null>(null);
  // ratchet-allow react-effect-hooks -- load the linked timeline only while its preview is open.
  useEffect(() => {
    let cancelled = false;
    if (open && namesSubject && originalUrl && enabled && cwd && host && repository && number && port.supportsPullRequestTimeline?.() && port.getPullRequestTimeline) {
      void port.getPullRequestTimeline({ cwd, pullRequest: { host, repository, number } }).then((activity) => {
        if (!cancelled) setLoaded({ key: scopeKey, subject: pullRequestLinkSubject(originalUrl, activity) });
      }).catch(() => { if (!cancelled) setLoaded({ key: scopeKey, subject: null }); });
    }
    return () => { cancelled = true; };
  }, [open, namesSubject, originalUrl, enabled, cwd, host, repository, number, port, scopeKey]);
  const subject = open && loaded !== null && loaded.key === scopeKey ? loaded.subject : null;
  const card = useSharedPullRequestSummary(
    open && target ? target.environmentId : null,
    open && target ? target.input : null,
  );
  if (!target || !originalUrl) return <>{link}</>;
  const showCard = card !== null || (open && fallback !== undefined);
  const state = card === null ? null : resolvePullRequestState({ state: card.state, isDraft: card.isDraft ?? false });
  const author = card?.author;
  const subjectAuthor = subject?.kind === "comment" ? subject.author : subject?.commit.authors?.[0] ?? null;
  const subjectAuthorLabel = subjectAuthor?.login ?? "ghost";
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
          delay={120}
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
                      {t(state.labelKey)}
                    </span>
                  )}
                </div>
                <p className="mt-1 text-sm font-medium leading-snug text-foreground text-pretty">{subject?.kind === "comment" ? subject.excerpt : subject?.kind === "commit" ? subject.commit.messageHeadline : card.title}</p>
                {subject ? <div className="mt-2 flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
                  <PullRequestActorAvatar actor={subjectAuthor} />
                  <span>{subjectAuthorLabel}</span>
                  <time dateTime={subject.kind === "comment" ? subject.createdAt : subject.commit.committedDate}>{new Date(subject.kind === "comment" ? subject.createdAt : subject.commit.committedDate).toLocaleDateString(uiTimeLocale(locale))}</time>
                </div> : author === undefined ? null : (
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
