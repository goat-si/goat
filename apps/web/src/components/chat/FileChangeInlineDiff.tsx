import { useWebT } from "../../i18n/index.ts";
// Seam (lane F / Wave 2C): replaces v1 apps/web/src/components/chat/FileChangeInlineDiff.tsx @916b5cc.
// Renders inline unified diffs for expanded file_change timeline rows: first from the item's own patch
// (via get_turn_item / useTurnItemDetail), falling back to GOAT 2's host vcs_diff / vcs_patch for the turn.
// Clicking "Open diff" opens the right-panel Diff surface focused on that turn and file via onOpenTurnDiff.
// Lazy-loads @pierre/diffs + DiffWorkerPoolProvider so Node unit tests never eagerly evaluate the Web Worker.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { OrchestrationV2ProjectedTurnItem, RunId, ScopedThreadRef } from "@goat2/contracts";
import { extractFilePatch } from "~/lib/fileChangeDiff.ts";
import {
  fileChangeTargetPaths,
  INLINE_DIFF_MAX_LINES,
  inlineDiffLineCount,
} from "@goat2/client/work-log";
import { turnItemDetailRevision } from "@goat2/client/runtime/work-log/itemDetail";
import { workspaceRelativeFilePath } from "@goat2/client/path";
import type { FileDiffMetadata } from "@pierre/diffs";
import { Component, lazy, memo, Suspense, useEffect, useState, type ErrorInfo, type ReactNode } from "react";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import type { DiffPanelSourceItem, OpenTurnDiff } from "./diffPanelTypes.ts";
import {
  findPatchFile,
  getDiffLineStat,
  getRenderablePatch,
  resolveFileDiffPath,
} from "../../lib/diffRendering.ts";
import { useClientSettings } from "../../hooks/useSettings.ts";
import { useTurnItemDetail } from "../../state/queries.ts";
import { InlineButton } from "../ui/button.tsx";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip.tsx";
import { DiffStatLabel } from "./DiffStatLabel.tsx";
import { MessageCopyButton } from "./MessageCopyButton.tsx";
import { HintTooltip } from "../../HintTooltip.tsx";
import "../../i18n/groups/threadView.ts";
import "../../i18n/groups/mediaView.ts";

const LazyFileDiffCode = lazy(() => import("./FileChangeInlineDiffCode.tsx"));

function InlineDiffNote({ children }: { readonly children: ReactNode }) {
  return <p className="ms-7 py-1 text-xs text-muted-foreground">{children}</p>;
}

const parsedPatchCache = new Map<string, ReadonlyArray<FileDiffMetadata>>();
const PARSED_PATCH_CACHE_SIZE = 16;

function parsePatch(patch: string, scope: string): ReadonlyArray<FileDiffMetadata> {
  const key = `${scope}\u0000${patch}`;
  const cached = parsedPatchCache.get(key);
  if (cached !== undefined) return cached;
  const renderable = getRenderablePatch(patch, scope);
  const files = renderable?.kind === "files" ? renderable.files : [];
  parsedPatchCache.set(key, files);
  const oldest = parsedPatchCache.keys().next().value;
  if (parsedPatchCache.size > PARSED_PATCH_CACHE_SIZE && oldest !== undefined) {
    parsedPatchCache.delete(oldest);
  }
  return files;
}

function matchPatchFiles(
  files: ReadonlyArray<FileDiffMetadata>,
  paths: ReadonlyArray<string>,
  workspaceRoot: string | undefined,
): ReadonlyArray<FileDiffMetadata> {
  const matched = paths.flatMap((path) => {
    const file = findPatchFile(files, path, workspaceRoot);
    return file === null ? [] : [file];
  });
  return [...new Set(matched)];
}

type TurnPatchState =
  | { readonly kind: "idle" }
  | { readonly kind: "loading" }
  | { readonly kind: "waiting" }
  | { readonly kind: "ready"; readonly patch: string }
  | { readonly kind: "empty" }
  | { readonly kind: "error"; readonly message: string };

function InlineDiffErrorRow(props: {
  readonly message: string;
  readonly hasOwnPatch: boolean;
  readonly inlineWirePatch: string | undefined;
  readonly detailError: unknown;
  readonly onRefreshDetail: () => void;
  readonly onBumpRetry: () => void;
  readonly onOpenDiff: () => void;
}) {
  const t = useWebT();
  return (
    <div
      role="alert"
      data-inline-diff-error=""
      className="ms-7 flex flex-wrap items-center gap-2 py-1 text-xs text-muted-foreground"
    >
      <span className="text-destructive">{props.message}</span>
      <InlineButton
        onClick={() => {
          if (props.hasOwnPatch && props.inlineWirePatch === undefined && props.detailError) props.onRefreshDetail();
          props.onBumpRetry();
        }}
      >
        {t("status.action.retry")}
      </InlineButton>
      <InlineButton onClick={props.onOpenDiff}>{t("changedFiles.openDiff")}</InlineButton>
    </div>
  );
}

export const FileChangeInlineDiff = memo(function FileChangeInlineDiff(props: {
  readonly threadRef: ScopedThreadRef;
  readonly projectedItem: OrchestrationV2ProjectedTurnItem;
  readonly runId: RunId;
  readonly workspaceRoot: string | undefined;
  readonly resolvedTheme: "light" | "dark";
  readonly onOpenTurnDiff: OpenTurnDiff;
}) {
  const t = useWebT();
  const { threadRef, projectedItem, runId, workspaceRoot, resolvedTheme, onOpenTurnDiff } = props;
  const client = useOptionalHostClient();
  const wireItem = projectedItem.item;
  const paths = wireItem.type === "file_change" ? fileChangeTargetPaths(wireItem) : [];
  const pathsKey = paths.join("\u0000");
  const hasOwnPatch = wireItem.type === "file_change" && wireItem.patchOmitted === true;
  const inlineWirePatch =
    wireItem.type === "file_change"
      ? typeof wireItem.patch === "string" && wireItem.patch.trim().length > 0
        ? wireItem.patch
        : !hasOwnPatch && typeof wireItem.diffStr === "string" && wireItem.diffStr.trim().length > 0
          ? wireItem.diffStr
          : undefined
      : undefined;

  const sourceItem: DiffPanelSourceItem = {
    threadId: projectedItem.sourceThreadId,
    itemId: projectedItem.sourceItemId,
    revision: turnItemDetailRevision(wireItem),
  };

  const detail = useTurnItemDetail(
    hasOwnPatch && inlineWirePatch === undefined
      ? { environmentId: threadRef.environmentId, ...sourceItem }
      : null,
  );
  const fetched = detail.data?.item;
  const ownPatch =
    inlineWirePatch ??
    (fetched?.type === "file_change"
      ? typeof fetched.patch === "string" && fetched.patch.trim().length > 0
        ? fetched.patch
        : fetched.status !== "failed" && typeof fetched.diffStr === "string" && fetched.diffStr.trim().length > 0
          ? fetched.diffStr
          : undefined
      : undefined);
  const awaitingOwnPatch = hasOwnPatch && inlineWirePatch === undefined && detail.isPending && !detail.error;
  const needsTurnPatch = ownPatch === undefined && !awaitingOwnPatch;

  const ignoreWhitespace = useClientSettings((settings) => settings.diffIgnoreWhitespace);
  const [turnPatch, setTurnPatch] = useState<TurnPatchState>({ kind: "idle" });
  const [retryNonce, setRetryNonce] = useState(0);

  useEffect(() => {
    if (!needsTurnPatch || !client) {
      setTurnPatch({ kind: "idle" });
      return;
    }
    let cancelled = false;
    setTurnPatch({ kind: "loading" });

    void (async () => {
      try {
        const list = await client.vcsDiff({
          threadId: threadRef.threadId,
          scope: "turn",
          runId,
          ignoreWhitespace,
        });
        if (cancelled) return;
        if (list.state === "waiting_for_checkpoint") {
          setTurnPatch({ kind: "waiting" });
          return;
        }
        if (list.state !== "ready" || !list.from || !list.to) {
          setTurnPatch({ kind: "empty" });
          return;
        }
        const normalizedTargets = paths.map(
          (p) => (workspaceRoot ? workspaceRelativeFilePath(p, workspaceRoot) : null) ?? p.replaceAll("\\", "/"),
        );
        const matchingStats =
          normalizedTargets.length > 0
            ? list.files.filter((file) =>
                normalizedTargets.some(
                  (target) =>
                    file.path === target ||
                    file.previousPath === target ||
                    file.path.endsWith(`/${target}`) ||
                    target.endsWith(`/${file.path}`),
                ),
              )
            : list.files;
        if (matchingStats.length === 0) {
          setTurnPatch({ kind: "empty" });
          return;
        }
        const requestPaths = [
          ...new Set(matchingStats.flatMap((file) => (file.previousPath ? [file.previousPath, file.path] : [file.path]))),
        ];
        const result = await client.vcsPatch({
          threadId: threadRef.threadId,
          from: list.from,
          to: list.to,
          paths: requestPaths,
          ignoreWhitespace,
        });
        if (cancelled) return;
        if (!result.patch.trim()) {
          setTurnPatch({ kind: "empty" });
          return;
        }
        setTurnPatch({ kind: "ready", patch: result.patch });
      } catch (error) {
        if (!cancelled) {
          setTurnPatch({
            kind: "error",
            message: error instanceof Error ? error.message : t("chat.diffLoadFailed"),
          });
        }
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [needsTurnPatch, client, threadRef.threadId, runId, ignoreWhitespace, workspaceRoot, pathsKey, retryNonce]);

  const scope = `diff-panel:${resolvedTheme}`;
  if (ownPatch !== undefined) {
    const files = parsePatch(ownPatch, scope);
    const matched = matchPatchFiles(files, paths, workspaceRoot);
    const rendered = matched.length > 0 ? matched : files;
    if (rendered.length === 0) {
      return (
        <PlainUnifiedPatchCard
          patch={ownPatch}
          filePath={paths[0]}
          runId={runId}
          sourceItem={sourceItem}
          workspaceRoot={workspaceRoot}
          onOpenTurnDiff={onOpenTurnDiff}
        />
      );
    }
    return (
      <FileDiffCards
        files={rendered}
        patch={ownPatch}
        runId={runId}
        sourceItem={sourceItem}
        workspaceRoot={workspaceRoot}
        resolvedTheme={resolvedTheme}
        onOpenTurnDiff={onOpenTurnDiff}
      />
    );
  }
  if (awaitingOwnPatch || turnPatch.kind === "loading") {
    return <InlineDiffNote>{t("chat.diffLoading")}</InlineDiffNote>;
  }
  if (turnPatch.kind === "waiting") {
    return <InlineDiffNote>{t("chat.diffWhenFinished")}</InlineDiffNote>;
  }
  if (turnPatch.kind === "error") {
    return <InlineDiffErrorRow message={turnPatch.message} hasOwnPatch={hasOwnPatch} inlineWirePatch={inlineWirePatch} detailError={detail.error} onRefreshDetail={detail.refresh} onBumpRetry={() => setRetryNonce((value) => value + 1)} onOpenDiff={() => onOpenTurnDiff(runId, paths[0], sourceItem)} />;
  }
  if (turnPatch.kind !== "ready") {
    return (
      <div className="ms-7 flex items-center gap-2 py-1 text-xs text-muted-foreground">
        <span>{t("chat.diffNoChange")}</span>
        <InlineButton onClick={() => onOpenTurnDiff(runId, paths[0])}>{t("changedFiles.openDiff")}</InlineButton>
      </div>
    );
  }

  const parsed = parsePatch(turnPatch.patch, scope);
  const matched = matchPatchFiles(parsed, paths, workspaceRoot);
  const rendered = matched.length > 0 ? matched : parsed;
  if (rendered.length === 0) {
    return (
      <PlainUnifiedPatchCard
        patch={turnPatch.patch}
        filePath={paths[0]}
        runId={runId}
        workspaceRoot={workspaceRoot}
        onOpenTurnDiff={onOpenTurnDiff}
      />
    );
  }
  return (
    <FileDiffCards
      files={rendered}
      patch={turnPatch.patch}
      runId={runId}
      workspaceRoot={workspaceRoot}
      resolvedTheme={resolvedTheme}
      onOpenTurnDiff={onOpenTurnDiff}
    />
  );
});

export function PlainUnifiedPatch({ patch }: { readonly patch: string }) {
  return (
    <pre
      data-plain-unified-patch=""
      className="m-0 overflow-auto px-2.5 py-2 font-mono text-xs leading-5 text-foreground/90 whitespace-pre"
    >
      {patch}
    </pre>
  );
}

interface InlineDiffErrorBoundaryProps {
  readonly resetKey: string;
  readonly fallback: ReactNode;
  readonly children: ReactNode;
}

interface InlineDiffErrorBoundaryState {
  readonly hasError: boolean;
  readonly resetKey: string;
}

/** Local ErrorBoundary so dynamic-import or runtime failures in @pierre/diffs degrade cleanly to plain unified text. */
export class InlineDiffErrorBoundary extends Component<
  InlineDiffErrorBoundaryProps,
  InlineDiffErrorBoundaryState
> {
  override state: InlineDiffErrorBoundaryState = {
    hasError: false,
    resetKey: this.props.resetKey,
  };

  static getDerivedStateFromError(): Pick<InlineDiffErrorBoundaryState, "hasError"> {
    return { hasError: true };
  }

  static getDerivedStateFromProps(
    props: InlineDiffErrorBoundaryProps,
    state: InlineDiffErrorBoundaryState,
  ): InlineDiffErrorBoundaryState | null {
    if (props.resetKey !== state.resetKey) {
      return { hasError: false, resetKey: props.resetKey };
    }
    return null;
  }

  override componentDidCatch(_error: Error, _info: ErrorInfo): void {
    // Degraded cleanly to PlainUnifiedPatch fallback.
  }

  override render(): ReactNode {
    if (this.state.hasError) {
      return this.props.fallback;
    }
    return this.props.children;
  }
}

function PlainUnifiedPatchCard(props: {
  readonly patch: string;
  readonly filePath: string | undefined;
  readonly runId: RunId;
  readonly sourceItem?: DiffPanelSourceItem;
  readonly workspaceRoot: string | undefined;
  readonly onOpenTurnDiff: OpenTurnDiff;
}) {
  const t = useWebT();
  const { patch, filePath, runId, sourceItem, workspaceRoot, onOpenTurnDiff } = props;
  const displayPath = filePath
    ? (workspaceRelativeFilePath(filePath, workspaceRoot) ?? filePath)
    : t("threadView.patch");
  return (
    <div
      className="overflow-hidden rounded-lg border border-border/70 bg-(--code-background)"
      data-file-change-inline-diff={filePath ?? "patch"}
      onKeyDown={(event) => event.stopPropagation()}
    >
      <div className="flex min-w-0 items-center gap-2 border-b border-border/60 bg-muted/40 px-2.5 py-1 text-xs">
        <HintTooltip label={filePath ?? displayPath}>
          <span className="min-w-0 truncate font-mono text-foreground/80">
            {displayPath}
          </span>
        </HintTooltip>
        <span className="flex-1" />
        <InlineButton onClick={() => onOpenTurnDiff(runId, filePath, sourceItem)}>
          {t("changedFiles.openDiff")}
        </InlineButton>
        {patch.length > 0 ? (
          <MessageCopyButton
            text={patch}
            label={t("chat.diffCopy")}
            size="icon-xs"
            variant="ghost"
          />
        ) : null}
      </div>
      <div className="max-h-72 overflow-auto">
        <PlainUnifiedPatch patch={patch} />
      </div>
    </div>
  );
}

function FileDiffCards(props: {
  readonly files: ReadonlyArray<FileDiffMetadata>;
  readonly patch: string;
  readonly runId: RunId;
  readonly sourceItem?: DiffPanelSourceItem;
  readonly workspaceRoot: string | undefined;
  readonly resolvedTheme: "light" | "dark";
  readonly onOpenTurnDiff: OpenTurnDiff;
}) {
  const t = useWebT();
  const { files, patch, runId, sourceItem, workspaceRoot, resolvedTheme, onOpenTurnDiff } = props;
  const supportsWorkers = typeof Worker !== "undefined";
  return (
    <div className="flex flex-col gap-2" onKeyDown={(event) => event.stopPropagation()}>
      {files.map((file) => {
        const filePath = resolveFileDiffPath(file);
        const displayPath = workspaceRelativeFilePath(filePath, workspaceRoot) ?? filePath;
        const stat = getDiffLineStat([file]);
        const filePatch = extractFilePatch(patch, file);
        const lineCount = inlineDiffLineCount(file);
        const tooLarge = lineCount > INLINE_DIFF_MAX_LINES;
        return (
          <div
            key={filePath}
            className="overflow-hidden rounded-lg border border-border/70 bg-(--code-background)"
            data-file-change-inline-diff={filePath}
          >
            <div className="flex min-w-0 items-center gap-2 border-b border-border/60 bg-muted/40 px-2.5 py-1 text-xs">
              <Tooltip>
                <TooltipTrigger
                  render={<span className="min-w-0 truncate font-mono text-foreground/80" />}
                >
                  {displayPath}
                </TooltipTrigger>
                <TooltipPopup>{filePath}</TooltipPopup>
              </Tooltip>
              <DiffStatLabel
                additions={stat.additions}
                deletions={stat.deletions}
                layout="inline"
                className="shrink-0"
              />
              <span className="flex-1" />
              <InlineButton onClick={() => onOpenTurnDiff(runId, filePath, sourceItem)}>
                {t("changedFiles.openDiff")}
              </InlineButton>
              {filePatch.length > 0 ? (
                <MessageCopyButton
                  text={filePatch}
                  label={t("chat.diffCopy")}
                  size="icon-xs"
                  variant="ghost"
                />
              ) : null}
            </div>
            {tooLarge ? (
              <div className="flex items-center gap-2 px-2.5 py-2 text-xs text-muted-foreground">
                <span>{t(lineCount === 1 ? "chat.diffTooLongOne" : "chat.diffTooLongOther", { count: lineCount.toLocaleString() })}</span>
                <InlineButton onClick={() => onOpenTurnDiff(runId, filePath, sourceItem)}>
                  {t("chat.diffShowPanel")}
                </InlineButton>
              </div>
            ) : (
              <div className="max-h-72 overflow-auto">
                {supportsWorkers ? (
                  <InlineDiffErrorBoundary
                    resetKey={`${filePath}:${resolvedTheme}:${(filePatch || patch).length}`}
                    fallback={<PlainUnifiedPatch patch={filePatch || patch} />}
                  >
                    <Suspense fallback={<PlainUnifiedPatch patch={filePatch || patch} />}>
                      <LazyFileDiffCode file={file} resolvedTheme={resolvedTheme} />
                    </Suspense>
                  </InlineDiffErrorBoundary>
                ) : (
                  <PlainUnifiedPatch patch={filePatch || patch} />
                )}
              </div>
            )}
          </div>
        );
      })}
    </div>
  );
}
