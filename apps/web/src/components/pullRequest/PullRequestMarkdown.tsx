import { ExternalLinkIcon, PaperclipIcon } from "~/components/solar";
import { markdownImageSourceFragment } from "@goat2/client/markdown-images";
import { sourceControlClients } from "@goat2/client/runtime/sourceControlClients";
import {
  SOURCE_CONTROL_MEDIA_ASSET,
  type AssetResource,
  type EnvironmentId,
  type ScopedThreadRef,
} from "@goat2/contracts";
import { createContext, type ReactNode, useContext } from "react";
import type { PluggableList } from "unified";
import { fromMarkdown } from "mdast-util-from-markdown";
import { useWebT } from "~/forge/webI18n";
import "~/i18n/groups/prDetail";

import { useAssetUrlRefresh, useAssetUrlState } from "~/assets/assetUrls";
import { cn } from "~/lib/utils";
import { PanelThreadContext } from "~/rightPanel/panelThreadContext";
import { rightPanelThreadRef } from "~/rightPanel/rightPanelControls";
import { PULL_REQUESTS_PANEL_REF } from "~/rightPanelStore";

import ChatMarkdown from "../ChatMarkdown";
import { MediaVideoPlayer } from "../media/MediaVideoPlayer";
import { splitPullRequestBody, type PullRequestBodySegment } from "./pullRequestMarkdown.logic";

export const PullRequestMarkdownContext = createContext<{
  /** Stable per repository, so comments share one renderer and its parse cache. */
  remarkPlugins: PluggableList;
  lineBreaks: boolean;
  threadRef: ScopedThreadRef | null;
  /** The change request's `owner/name`, which can differ from the checkout the body renders in. */
  repository: string | null;
} | null>(null);

function PullRequestHostVideo({
  environmentId,
  cwd,
  url,
  fetchUrl,
  repository,
}: {
  environmentId: EnvironmentId;
  cwd: string;
  url: string;
  fetchUrl: string;
  repository: string | undefined;
}) {
  const t = useWebT();
  const resource: AssetResource = {
    _tag: SOURCE_CONTROL_MEDIA_ASSET,
    cwd,
    url: fetchUrl,
    ...(repository ? { repository } : {}),
  };
  const assetUrl = useAssetUrlState(environmentId, resource);
  const refreshAssetUrl = useAssetUrlRefresh(environmentId, resource);
  const src =
    assetUrl._tag === "Success" ? assetUrl.url : assetUrl._tag === "Failure" ? fetchUrl : null;
  return (
    <MediaVideoPlayer
      src={src === null ? null : src + markdownImageSourceFragment(url)}
      originalUrl={url}
      label={t("prDetail.video")}
      className="w-full"
      videoClassName="rounded-lg border border-border/60"
      onRetry={refreshAssetUrl}
    />
  );
}

function PullRequestBodySegmentView({
  segment,
  cwd,
  environmentId,
  threadRef,
  lineBreaks,
  onTaskListChange,
}: {
  segment: PullRequestBodySegment;
  cwd: string;
  environmentId: EnvironmentId;
  threadRef: ScopedThreadRef | undefined;
  lineBreaks: boolean;
  onTaskListChange: ((input: { markerOffset: number; checked: boolean }) => void) | undefined;
}) {
  const t = useWebT();
  const context = useContext(PullRequestMarkdownContext);
  const mountedPanelId = useContext(PanelThreadContext);
  const repository = context?.repository ?? undefined;
  if (segment.kind === "table") {
    return (
      <div className="space-y-3">
        {segment.rows.map((cells, rowIndex) => (
          <div
            // oxlint-disable-next-line react/no-array-index-key -- rows have no identity besides position
            key={rowIndex}
            className="grid gap-3"
            style={{ gridTemplateColumns: `repeat(${cells.length}, minmax(0, 1fr))` }}
          >
            {cells.map((cell, cellIndex) => (
              <div
                // oxlint-disable-next-line react/no-array-index-key -- cells have no identity besides position
                key={cellIndex}
                className={cn("min-w-0 space-y-3", cell.header && "font-medium")}
              >
                {cell.segments.map((cellSegment) => (
                  <PullRequestBodySegmentView
                    key={cellSegment.id}
                    segment={cellSegment}
                    cwd={cwd}
                    environmentId={environmentId}
                    threadRef={threadRef}
                    lineBreaks={lineBreaks}
                    onTaskListChange={onTaskListChange}
                  />
                ))}
              </div>
            ))}
          </div>
        ))}
      </div>
    );
  }
  if (segment.kind === "markdown" || segment.media === "image") {
    return (
      <ChatMarkdown
        text={segment.kind === "markdown" ? segment.text : `![](<${segment.url}>)`}
        cwd={cwd}
        threadRef={threadRef}
        pullRequestPanelRef={threadRef ?? (mountedPanelId === null ? PULL_REQUESTS_PANEL_REF : rightPanelThreadRef(mountedPanelId))}
        environmentId={environmentId}
        {...(context ? { extraRemarkPlugins: context.remarkPlugins } : {})}
        lineBreaks={lineBreaks}
        sourceControlMedia
        sourceControlMediaRepository={repository}
        onTaskListChange={
          onTaskListChange && segment.kind === "markdown"
            ? ({ markerOffset, checked }) =>
                onTaskListChange({
                  markerOffset: segment.sourceOffset + markerOffset,
                  checked,
                })
            : undefined
        }
      />
    );
  }
  const hostMedia = sourceControlClients.mediaUrl(segment.url);
  if (segment.media === "video" && hostMedia !== null) {
    return (
      <PullRequestHostVideo
        key={`${segment.id}:${segment.url}`}
        environmentId={environmentId}
        cwd={cwd}
        url={segment.url}
        fetchUrl={hostMedia.fetchUrl}
        repository={repository}
      />
    );
  }
  if (segment.media === "video") {
    return (
      <MediaVideoPlayer
        key={`${segment.id}:${segment.url}`}
        src={segment.url}
        originalUrl={segment.url}
        label={t("prDetail.video")}
        className="w-full"
        videoClassName="rounded-lg border border-border/60"
      />
    );
  }
  return (
    // Desktop converts blocked _blank navigation to openExternal.
    <a
      href={segment.url}
      rel="noreferrer noopener"
      target="_blank"
      className="flex items-center gap-2 rounded-lg border border-border/60 bg-muted/30 px-3 py-2 text-sm hover:bg-muted/60"
    >
      <PaperclipIcon aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
      <span className="min-w-0 flex-1 truncate">
        {t("prDetail.openAttachment", { host: hostMedia?.definition.label ?? new URL(segment.url).hostname })}
      </span>
      <ExternalLinkIcon aria-hidden className="size-3 shrink-0 text-muted-foreground" />
    </a>
  );
}

export function PullRequestMarkdown({
  text,
  cwd,
  environmentId,
  threadRef,
  lineBreaks,
  className,
  onTaskListChange,
  suggestions = false,
  suggestionBefore,
}: {
  text: string;
  cwd: string;
  environmentId: EnvironmentId;
  threadRef?: ScopedThreadRef | null | undefined;
  lineBreaks?: boolean | undefined;
  className?: string;
  /** `markerOffset` is into `text`. Checkboxes stay read-only without it. */
  onTaskListChange?: ((input: { markerOffset: number; checked: boolean }) => void) | undefined;
  suggestions?: boolean;
  suggestionBefore?: string | undefined;
}) {
  const t = useWebT();
  const blocks = suggestions ? fromMarkdown(text).children.filter((node) => node.type === "code" && node.lang === "suggestion" && node.position?.start.offset !== undefined && node.position.end.offset !== undefined) : [];
  const segments = splitPullRequestBody(text);
  const context = useContext(PullRequestMarkdownContext);
  const resolvedThreadRef = threadRef ?? context?.threadRef ?? undefined;
  if (blocks.length > 0) {
    let offset = 0;
    // A loop, not flatMap: React Compiler cannot compile a callback that reassigns offset.
    const parts: ReactNode[] = [];
    for (const block of blocks) {
      if (block.type !== "code" || block.position?.start.offset === undefined || block.position.end.offset === undefined) continue;
      const start = block.position.start.offset, end = block.position.end.offset;
      const preceding = text.slice(offset, start), precedingOffset = offset;
      offset = end;
      parts.push(<PullRequestMarkdown key={`text-${start}`} text={preceding} cwd={cwd} environmentId={environmentId} threadRef={threadRef} lineBreaks={lineBreaks} onTaskListChange={onTaskListChange ? (value) => onTaskListChange({ ...value, markerOffset: value.markerOffset + precedingOffset }) : undefined} />, <div key={`suggestion-${start}`} data-suggestion className="overflow-hidden rounded-md border border-border text-xs"><div className="bg-muted px-3 py-2 text-muted-foreground">{t("pullRequestPanel.suggestedChange")}</div>{suggestionBefore !== undefined && blocks.length === 1 ? <pre data-suggestion-before className="overflow-x-auto bg-diff-deletion/10 px-3 py-2 font-mono text-diff-deletion"><code>{suggestionBefore}</code></pre> : null}<pre className="overflow-x-auto bg-diff-addition/10 px-3 py-2 font-mono text-diff-addition-foreground"><code>{block.value}</code></pre></div>);
    }
    const restOffset = offset;
    return <div className={cn("space-y-3", className)}>{parts}<PullRequestMarkdown text={text.slice(restOffset)} cwd={cwd} environmentId={environmentId} threadRef={threadRef} lineBreaks={lineBreaks} onTaskListChange={onTaskListChange ? (value) => onTaskListChange({ ...value, markerOffset: value.markerOffset + restOffset }) : undefined} /></div>;
  }
  return (
    <div
      className={cn(
        "space-y-3 [&_[data-markdown-details]]:border-0 [&_[data-markdown-details-summary]]:text-foreground/80 [&_[data-markdown-details-summary]>svg]:text-muted-foreground/60",
        className,
      )}
      data-image-gallery
    >
      {segments.map((segment) => (
        <PullRequestBodySegmentView
          key={segment.id}
          segment={segment}
          cwd={cwd}
          environmentId={environmentId}
          threadRef={resolvedThreadRef}
          lineBreaks={lineBreaks ?? context?.lineBreaks ?? false}
          onTaskListChange={onTaskListChange}
        />
      ))}
    </div>
  );
}
