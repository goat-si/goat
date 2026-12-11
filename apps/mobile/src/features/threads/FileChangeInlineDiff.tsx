import { useMemo, useState } from "react";
import { Pressable, View } from "react-native";
import { useAtomValue } from "@effect/atom-react";
import { useNavigation } from "@react-navigation/native";
import { Atom } from "effect/reactivity";
import type { FileDiffMetadata } from "@pierre/diffs";
import { parsePatchFiles } from "@pierre/diffs/utils/parsePatchFiles";
import {
  fileChangeTargetPaths,
  findPatchFile,
  INLINE_DIFF_MAX_LINES,
  inlineDiffLineCount,
  resolveFileDiffPath,
} from "@goat2/client/work-log";
import { extractFilePatch } from "@goat2/client-runtime/work-log/file-change-diff";
import type { ThreadCheckpointSummary } from "@goat2/client-runtime/state/thread-checkpoints";
import type { EnvironmentId, OrchestrationV2ProjectedTurnItem } from "@goat2/contracts";
import { workspaceRelativeFilePath } from "@goat2/client/path";

import { AppText as Text } from "../../components/ui/AppText";
import { SymbolView } from "../../components/ui/AppSymbol";
import { useCheckpointDiff, useTurnItemDetail } from "../../state/queries";
import { environmentThreadDetails } from "../../state/threads";
import { useSelectedThreadWorktree } from "../../state/use-selected-thread-worktree";
import { resolveNativeReviewDiffView } from "../diffs/nativeReviewDiffSurface";
import { buildNativeReviewDiffData } from "../review/nativeReviewDiffAdapter";
import { buildReviewParsedDiff } from "../review/reviewModel";
import { useNativeReviewDiffBridge } from "../review/useNativeReviewDiffBridge";
import { useAppearanceCodeSurface } from "../settings/appearance/useAppearanceCodeSurface";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { PullRequestDiffStats } from "../pull-requests/PullRequestPresentation";
import { CopyTextButton } from "./CopyTextButton";

const EMPTY_IDS: readonly string[] = [];
const MAX_CARD_HEIGHT = 288;
const EMPTY_CHECKPOINT_SUMMARIES_ATOM = Atom.make<ReadonlyArray<ThreadCheckpointSummary>>(
  Object.freeze([]),
).pipe(Atom.withLabel("mobile-inline-diff-checkpoints:empty"));

function InlineDiffNote(props: { readonly children: string }) {
  return <Text className="ml-7 py-1 text-xs text-foreground-muted">{props.children}</Text>;
}

function patchFiles(patch: string, scope: string): ReadonlyArray<FileDiffMetadata> {
  try {
    return parsePatchFiles(patch, { cacheKeyPrefix: scope }).flatMap((parsed) => parsed.files);
  } catch {
    return [];
  }
}

function nonEmptyPatch(value: unknown): string | undefined {
  return typeof value === "string" && value.trim().length > 0 ? value : undefined;
}

/**
 * What one edit changed, as on web: the edit's own inline patch (or diffStr) when the server sends
 * one, fetched via getTurnItem when withheld (`patchOmitted`), otherwise the turn's checkpoint diff.
 */
export function FileChangeInlineDiff(props: {
  readonly environmentId: EnvironmentId;
  readonly row: OrchestrationV2ProjectedTurnItem;
}) {
  const { environmentId, row } = props;
  const item = row.item;
  const hasOwnPatch = item.type === "file_change" && item.patchOmitted === true;
  const inlineWirePatch =
    item.type === "file_change"
      ? (nonEmptyPatch(item.patch) ?? (!hasOwnPatch ? nonEmptyPatch(item.diffStr) : undefined))
      : undefined;
  const detail = useTurnItemDetail(
    hasOwnPatch && inlineWirePatch === undefined ? { environmentId, row } : null,
  );
  const fetched = detail.data?.item;
  const fetchedPatch =
    fetched?.type === "file_change"
      ? (nonEmptyPatch(fetched.patch) ?? nonEmptyPatch(fetched.diffStr))
      : undefined;
  const ownPatch = inlineWirePatch ?? fetchedPatch;
  const awaitingOwnPatch =
    hasOwnPatch && inlineWirePatch === undefined && detail.isPending && !detail.error;
  const usesCheckpoint = ownPatch === undefined && !awaitingOwnPatch;

  // Only the checkpoint list, and only when it is needed: the whole thread changes on every token.
  const summaries = useAtomValue(
    usesCheckpoint
      ? environmentThreadDetails.checkpointSummariesAtom({
          environmentId,
          threadId: row.sourceThreadId,
        })
      : EMPTY_CHECKPOINT_SUMMARIES_ATOM,
  );
  const summary = summaries.find((candidate) => candidate.runId === item.runId);
  const checkpoint = useCheckpointDiff({
    environmentId: summary ? environmentId : null,
    threadId: summary ? row.sourceThreadId : null,
    fromTurnCount: summary ? Math.max(0, summary.checkpointTurnCount - 1) : null,
    toTurnCount: summary?.checkpointTurnCount ?? null,
    ignoreWhitespace: false,
  });
  const { selectedThreadCwd } = useSelectedThreadWorktree();
  const workspaceRoot = selectedThreadCwd ?? undefined;

  const patch = ownPatch ?? (usesCheckpoint ? checkpoint.data?.diff : undefined);
  const targetPathsKey =
    item.type === "file_change" ? fileChangeTargetPaths(item).join("\0") : null;
  const files = useMemo(() => {
    if (patch === undefined || targetPathsKey === null) return [];
    const parsed = patchFiles(patch, `inline:${row.sourceItemId}`);
    const targetPaths = targetPathsKey.length > 0 ? targetPathsKey.split("\0") : [];
    const matched = [
      ...new Set(
        targetPaths.flatMap((path) => findPatchFile(parsed, path, workspaceRoot) ?? []),
      ),
    ];
    // An edit's own patch holds only its files, so show them even if a path is reported oddly.
    return matched.length > 0 || ownPatch === undefined ? matched : parsed;
  }, [patch, ownPatch, targetPathsKey, row.sourceItemId, workspaceRoot]);

  if (patch === undefined) {
    if (awaitingOwnPatch) return <InlineDiffNote>Loading diff…</InlineDiffNote>;
    if (summary === undefined) {
      return <InlineDiffNote>The diff appears when this turn finishes.</InlineDiffNote>;
    }
    return <InlineDiffNote>{checkpoint.error ? checkpoint.error : "Loading diff…"}</InlineDiffNote>;
  }
  if (files.length === 0) {
    if (ownPatch !== undefined && item.type === "file_change") {
      const targetPath = fileChangeTargetPaths(item)[0] ?? item.fileName;
      const displayPath = workspaceRelativeFilePath(targetPath, workspaceRoot) ?? targetPath;
      const lines = ownPatch.split("\n");
      const truncated = lines.length > INLINE_DIFF_MAX_LINES;
      const boundedPatch = truncated
        ? `${lines.slice(0, INLINE_DIFF_MAX_LINES).join("\n")}\n… (${lines.length - INLINE_DIFF_MAX_LINES} more lines)`
        : ownPatch;
      return (
        <View className="ml-7 overflow-hidden rounded-lg border border-border-subtle">
          <View className="min-h-9 flex-row items-center gap-2 border-b border-border-subtle pl-3 pr-1.5">
            <Text
              className="min-w-0 flex-1 font-mono text-xs text-foreground-secondary"
              numberOfLines={1}
              ellipsizeMode="middle"
            >
              {displayPath}
            </Text>
            <CopyTextButton accessibilityLabel="Copy diff" text={ownPatch} iconSize={13} />
          </View>
          <Text selectable className="p-3 font-mono text-xs leading-5 text-foreground-muted">
            {boundedPatch}
          </Text>
        </View>
      );
    }
    return <InlineDiffNote>No net change to this file by the end of the turn.</InlineDiffNote>;
  }
  return (
    <View className="gap-2 pb-1">
      {files.map((file) => (
        <InlineFileDiff
          key={resolveFileDiffPath(file)}
          environmentId={environmentId}
          threadId={row.sourceThreadId}
          file={file}
          patch={extractFilePatch(patch, file)}
          workspaceRoot={workspaceRoot}
          showStats={files.length > 1}
        />
      ))}
    </View>
  );
}

function InlineFileDiff(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: OrchestrationV2ProjectedTurnItem["sourceThreadId"];
  readonly file: FileDiffMetadata;
  readonly patch: string;
  readonly workspaceRoot: string | undefined;
  /** The work row already shows the totals; per-file counts only help with several files. */
  readonly showStats: boolean;
}) {
  const { file, patch } = props;
  const navigation = useNavigation();
  const { nativeReviewDiffStyle, codeWordBreak } = useAppearanceCodeSurface();
  const { themeAppearance } = useAppearancePreferences();
  const filePath = resolveFileDiffPath(file);
  // An edit's patch is repo-relative inside the workspace, and absolute outside it.
  const displayPath = workspaceRelativeFilePath(filePath, props.workspaceRoot) ?? filePath;
  const sectionId = `inline:${filePath}`;
  const lineCount = inlineDiffLineCount(file);
  const tooLarge = lineCount > INLINE_DIFF_MAX_LINES;
  const data = useMemo(() => {
    const parsed = buildNativeReviewDiffData(
      buildReviewParsedDiff(tooLarge ? "" : patch, sectionId),
    );
    return { ...parsed, rows: parsed.rows.filter((row) => row.kind !== "file") };
  }, [patch, sectionId, tooLarge]);
  const stats = useMemo(() => {
    let additions = 0;
    let deletions = 0;
    for (const hunk of file.hunks) {
      additions += hunk.additionLines;
      deletions += hunk.deletionLines;
    }
    return { additions, deletions };
  }, [file]);
  const bridge = useNativeReviewDiffBridge({
    threadKey: null,
    sectionId,
    diff: patch,
    data,
    collapsedFileIds: EMPTY_IDS,
    viewedFileIds: EMPTY_IDS,
    selectedRowIds: EMPTY_IDS,
    canHighlight: true,
  });
  const [measured, setMeasured] = useState<{ key: string; height: number } | null>(null);
  const measurementKey = `${patch}:${codeWordBreak}:${nativeReviewDiffStyle.rowHeight}`;
  const [NativeDiff] = useState(() => resolveNativeReviewDiffView());
  const contentHeight =
    measured?.key === measurementKey
      ? measured.height
      : data.rows.length * nativeReviewDiffStyle.rowHeight;
  const openReview = () =>
    navigation.navigate("ThreadReview", {
      environmentId: props.environmentId,
      threadId: props.threadId,
    });

  return (
    <View className="ml-7 overflow-hidden rounded-lg border border-border-subtle">
      <View className="min-h-9 flex-row items-center gap-2 border-b border-border-subtle pl-3 pr-1.5">
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={`Review changes to ${displayPath}`}
          onPress={openReview}
          className="min-h-[44px] min-w-0 flex-1 flex-row items-center gap-2 py-2 active:opacity-60"
        >
          <Text
            className="min-w-0 shrink font-mono text-xs text-foreground-secondary"
            numberOfLines={1}
            ellipsizeMode="middle"
          >
            {displayPath}
          </Text>
          {props.showStats ? (
            <PullRequestDiffStats additions={stats.additions} deletions={stats.deletions} compact />
          ) : null}
          <SymbolView name="arrow.up.right" size={12} tintColorClassName="accent-icon-muted" />
        </Pressable>
        {patch.length > 0 ? (
          <CopyTextButton accessibilityLabel="Copy diff" text={patch} iconSize={13} />
        ) : null}
      </View>
      {tooLarge ? (
        <Text className="p-3 text-xs text-foreground-muted">
          {`${lineCount.toLocaleString()} lines is too long to show here.`}
        </Text>
      ) : file.hunks.length === 0 ? (
        <Text className="p-3 text-xs text-foreground-muted">
          {file.type === "rename-pure" ? "Renamed without changes." : "No line changes."}
        </Text>
      ) : NativeDiff && data.rows.length > 0 ? (
        <View style={{ height: Math.min(contentHeight, MAX_CARD_HEIGHT) }}>
          <NativeDiff
            scrollEnabled={contentHeight > MAX_CARD_HEIGHT}
            bounces={false}
            appearanceScheme={themeAppearance}
            rowHeight={nativeReviewDiffStyle.rowHeight}
            contentWidth={2800}
            style={{ flex: 1 }}
            rowsJson={bridge.rowsJson}
            themeJson={bridge.themeJson}
            styleJson={bridge.styleJson}
            tokensPatchJson={bridge.tokensPatchJson}
            tokensResetKey={bridge.tokensResetKey}
            onDebug={(event) => {
              bridge.onDebug(event);
              const { message, contentHeight: height } = event.nativeEvent;
              if (message === "metrics" && typeof height === "number") {
                setMeasured((current) =>
                  current?.key === measurementKey && current.height === height
                    ? current
                    : { key: measurementKey, height },
                );
              }
            }}
            onPressLine={openReview}
          />
        </View>
      ) : (
        <Text selectable className="p-3 font-mono text-xs leading-5 text-foreground-muted">
          {patch}
        </Text>
      )}
    </View>
  );
}
