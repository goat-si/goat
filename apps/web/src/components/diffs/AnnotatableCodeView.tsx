import type {
  AnnotationSide,
  CodeViewDiffItem,
  CodeViewItem,
  DiffLineAnnotation,
  FileDiffMetadata,
  SelectedLineRange,
} from "@pierre/diffs";
import type { CodeViewHandle, CodeViewProps } from "@pierre/diffs/react";
import type { EnvironmentId, ScopedThreadRef } from "@goat2/contracts";
import { useEffect, useState, type KeyboardEvent, type ReactNode, type Ref } from "react";

import { type DraftId, useComposerDraftStore } from "~/composerDraftStore";
import { fnv1a32, resolveFileDiffPath, resolveFileDiffPreviousPath } from "~/lib/diffRendering";
import {
  buildDiffReviewComment,
  restoreDiffReviewCommentRange,
  type ReviewCommentContext,
} from "~/reviewCommentContext";
import { keptPlace, useKeptText } from "~/ui-state/keptText";

import { nextFileCommentId } from "../files/fileCommentAnnotations";
import { PullRequestStaleInlineDraft } from "../pullRequest/PullRequestStaleInlineDraft";
import { DiffCommentAnnotation } from "./DiffCommentAnnotation";
import { StyledDiffCodeView, type StyledDiffCodeViewOptions } from "./StyledDiffCodeView";

interface DiffCommentAnnotationEntry {
  id: string;
  kind: "draft" | "comment";
  range: SelectedLineRange;
  rangeLabel: string;
  text: string;
}

interface DiffCommentAnnotationGroup {
  entries: DiffCommentAnnotationEntry[];
}

/** A line comment being written. It is kept per thread and section, so closing the panel or a reload does not drop it. */
interface DiffCommentDraft {
  readonly id: string;
  readonly fileKey: string;
  readonly filePath: string;
  readonly previousFilePath: string;
  readonly range: SelectedLineRange;
  readonly rangeLabel: string;
  /** The commented lines as they were, to notice when a newer diff has other lines at this place. */
  readonly lines: string;
  readonly text: string;
}

type DiffCommentLineAnnotation = DiffLineAnnotation<DiffCommentAnnotationGroup>;
export type AnnotatableCodeViewHandle = CodeViewHandle<DiffCommentAnnotationGroup, undefined>;
const EMPTY_REVIEW_COMMENTS: ReadonlyArray<ReviewCommentContext> = [];

function annotationSide(range: SelectedLineRange): AnnotationSide {
  return (range.endSide ?? range.side) === "deletions" ? "deletions" : "additions";
}

function appendAnnotationEntry(
  annotations: ReadonlyArray<DiffCommentLineAnnotation>,
  range: SelectedLineRange,
  entry: DiffCommentAnnotationEntry,
): DiffCommentLineAnnotation[] {
  const side = annotationSide(range);
  const annotationIndex = annotations.findIndex(
    (annotation) => annotation.side === side && annotation.lineNumber === range.end,
  );
  if (annotationIndex < 0) {
    return [
      ...annotations,
      {
        side,
        lineNumber: range.end,
        metadata: { entries: [entry] },
      },
    ];
  }
  return annotations.map((annotation, index) =>
    index === annotationIndex
      ? {
          ...annotation,
          metadata: { entries: [...annotation.metadata.entries, entry] },
        }
      : annotation,
  );
}

interface AnnotatableCodeViewProps {
  environmentId?: EnvironmentId | undefined;
  codeViewKey: string;
  files: ReadonlyArray<{
    fileDiff: FileDiffMetadata;
    filePath: string;
    fileKey: string;
    fileVersion: number;
    collapsed: boolean;
  }>;
  pendingFiles: ReadonlyArray<FileDiffMetadata>;
  sectionId: string;
  sectionTitle: string;
  composerDraftTarget: ScopedThreadRef | DraftId;
  options: StyledDiffCodeViewOptions<DiffCommentAnnotationGroup>;
  viewerRef?: Ref<AnnotatableCodeViewHandle>;
  onScroll?: CodeViewProps<DiffCommentAnnotationGroup, undefined>["onScroll"];
  className?: string;
  renderCodeViewFooter?: () => ReactNode;
  unsafeCSSExtra?: string;
  renderHeaderMetadata?: (fileDiff: FileDiffMetadata) => ReactNode;
  renderHeaderFilenameSuffix: (fileDiff: FileDiffMetadata) => ReactNode;
  renderHeaderPrefix: (
    fileDiff: FileDiffMetadata,
    fileKey: string,
    collapsed: boolean,
  ) => ReactNode;
  onRevealSearchMatch: (fileKey: string) => void;
}

interface DiffSelectionContext {
  item: CodeViewItem<DiffCommentAnnotationGroup>;
}

export function AnnotatableCodeView({
  environmentId,
  codeViewKey,
  files,
  pendingFiles,
  sectionId,
  sectionTitle,
  composerDraftTarget,
  options,
  viewerRef,
  onScroll,
  className,
  renderCodeViewFooter,
  unsafeCSSExtra,
  renderHeaderMetadata,
  renderHeaderFilenameSuffix,
  renderHeaderPrefix,
  onRevealSearchMatch,
}: AnnotatableCodeViewProps) {
  const addReviewComment = useComposerDraftStore((store) => store.addReviewComment);
  const removeReviewComment = useComposerDraftStore((store) => store.removeReviewComment);
  const reviewComments = useComposerDraftStore(
    (store) => store.getComposerDraft(composerDraftTarget)?.reviewComments ?? EMPTY_REVIEW_COMMENTS,
  );
  const [selectedLines, setSelectedLines] = useState<{
    id: string;
    range: SelectedLineRange;
  } | null>(null);
  const [keptDraft, setDraft] = useKeptText<DiffCommentDraft>(
    typeof composerDraftTarget === "string"
      ? keptPlace("diff-comment", composerDraftTarget, sectionId)
      : keptPlace("diff-comment", composerDraftTarget.environmentId, composerDraftTarget.threadId, sectionId),
  );
  // The comment begun in this view takes the focus; one that was waiting here leaves it where it is.
  const [begunId, setBegunId] = useState<string | null>(null);

  const filesByKey = new Map(files.map((file) => [file.fileKey, file]));
  const isDraftFile = (file: FileDiffMetadata) =>
    resolveFileDiffPath(file) === keptDraft?.filePath &&
    resolveFileDiffPreviousPath(file) === keptDraft.previousFilePath;
  const draftFile = keptDraft
    ? (filesByKey.get(keptDraft.fileKey) ?? files.find((file) => isDraftFile(file.fileDiff)))
    : undefined;
  // While the panel loads again the list is empty, or the file is still a placeholder (its change type is provisional,
  // so both paths are matched). Neither says anything about the draft.
  const draftWaits =
    keptDraft !== undefined &&
    draftFile === undefined &&
    (files.length + pendingFiles.length === 0 || pendingFiles.some(isDraftFile));
  const draftHolds =
    keptDraft !== undefined &&
    draftFile !== undefined &&
    buildDiffReviewComment({
      id: keptDraft.id,
      sectionId,
      sectionTitle,
      filePath: draftFile.filePath,
      fileDiff: draftFile.fileDiff,
      range: keptDraft.range,
      text: "",
    })?.diff === keptDraft.lines;
  // The lines it was written for are gone: the text is shown above the diff and moves to the next line chosen.
  const looseDraft =
    keptDraft !== undefined && !draftWaits && !draftHolds && keptDraft.text.trim().length > 0
      ? keptDraft
      : null;
  const draft = keptDraft !== undefined && (draftWaits || draftHolds) ? keptDraft : null;
  const draftFileKey = draft ? (draftFile?.fileKey ?? null) : null;
  const draftAnnotation: DiffCommentLineAnnotation | null = draft
    ? {
        side: annotationSide(draft.range),
        lineNumber: draft.range.end,
        metadata: {
          entries: [{ id: draft.id, kind: "draft", range: draft.range, rangeLabel: draft.rangeLabel, text: "" }],
        },
      }
    : null;

  // ratchet-allow react-effect-hooks -- unfolds the file of a draft that was waiting here, once, when the file arrives
  useEffect(() => {
    if (draftFileKey !== null) onRevealSearchMatch(draftFileKey);
  }, [draftFileKey]);

  const items: CodeViewDiffItem<DiffCommentAnnotationGroup>[] = files.map(
    ({ fileDiff, filePath, fileKey, fileVersion, collapsed }) => {
      const persisted = reviewComments
        .filter(
          (comment) =>
            comment.sectionId === sectionId &&
            comment.filePath === filePath &&
            (comment.fenceLanguage ?? "diff") === "diff",
        )
        .reduce<DiffCommentLineAnnotation[]>((annotations, comment) => {
          const range = restoreDiffReviewCommentRange(fileDiff, comment);
          if (!range) return annotations;
          return appendAnnotationEntry(annotations, range, {
            id: comment.id,
            kind: "comment",
            range,
            rangeLabel: comment.rangeLabel,
            text: comment.text,
          });
        }, []);
      const annotations = draftAnnotation && draftFileKey === fileKey ? [...persisted, draftAnnotation] : persisted;
      return {
        id: fileKey,
        type: "diff",
        fileDiff,
        annotations,
        collapsed,
        version: fnv1a32(
          `${fileVersion}:${collapsed ? "1" : "0"}:${annotations
            .flatMap((annotation) =>
              annotation.metadata.entries.map(
                (entry) => `${entry.id}:${entry.rangeLabel}:${entry.text}`,
              ),
            )
            .join(":")}`,
        ),
      };
    },
  );

  const removeEntry = (entryId: string) => {
    setSelectedLines(null);
    if (draft?.id === entryId) {
      setDraft(undefined);
    } else {
      removeReviewComment(composerDraftTarget, entryId);
    }
  };

  const submitEntry = (entryId: string, text: string) => {
    if (draft?.id !== entryId || !draftFile) return;
    const comment = buildDiffReviewComment({
      id: draft.id,
      sectionId,
      sectionTitle,
      filePath: draftFile.filePath,
      fileDiff: draftFile.fileDiff,
      range: draft.range,
      text,
    });
    if (comment) addReviewComment(composerDraftTarget, comment);
    setSelectedLines(null);
    setDraft(undefined);
  };

  const beginComment = (range: SelectedLineRange | null, context: DiffSelectionContext) => {
    if (!range) return;
    const item = context.item;
    if (item.type !== "diff") return;
    const id = nextFileCommentId();
    const filePath = resolveFileDiffPath(item.fileDiff);
    const comment = buildDiffReviewComment({
      id,
      sectionId,
      sectionTitle,
      filePath,
      fileDiff: item.fileDiff,
      range,
      text: "",
    });
    if (!comment) return;
    setBegunId(id);
    setDraft({
      id,
      fileKey: item.id,
      filePath,
      previousFilePath: resolveFileDiffPreviousPath(item.fileDiff),
      range,
      rangeLabel: comment.rangeLabel,
      lines: comment.diff,
      text: looseDraft?.text ?? "",
    });
  };

  const handleDiffKeyDownCapture = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    if (draft !== null || selectedLines === null) return;
    if (!(event.metaKey || event.ctrlKey) || event.shiftKey || event.altKey) return;
    if (event.key.toLowerCase() !== "k") return;
    // Cmd+K inline Diff: open inline comment/ask composer directly at the selected diff lines
    // without stealing global Cmd+K when no diff lines are selected.
    const targetItem = items.find((entry) => entry.id === selectedLines.id);
    if (!targetItem) return;
    event.preventDefault();
    event.stopPropagation();
    beginComment(selectedLines.range, { item: targetItem });
  };

  return (
    <div
      data-diff-annotatable-surface=""
      onKeyDownCapture={handleDiffKeyDownCapture}
      style={looseDraft ? { display: "flex", flexDirection: "column", height: "100%", minHeight: 0 } : { display: "contents" }}
    >
    {looseDraft ? (
      <PullRequestStaleInlineDraft
        text={looseDraft.text}
        reanchoring
        canReanchor={false}
        onReanchor={() => {}}
        onDiscard={() => setDraft(undefined)}
      />
    ) : null}
    <StyledDiffCodeView<DiffCommentAnnotationGroup>
      key={codeViewKey}
      {...(viewerRef ? { viewerRef } : {})}
      {...(onScroll ? { onScroll } : {})}
      {...(className ? { className } : {})}
      {...(unsafeCSSExtra ? { unsafeCSSExtra } : {})}
      {...(renderHeaderMetadata
        ? {
            renderHeaderMetadata: (item: CodeViewItem<DiffCommentAnnotationGroup>) =>
              item.type === "diff" ? renderHeaderMetadata(item.fileDiff) : null,
          }
        : {})}
      {...(renderCodeViewFooter ? { renderCodeViewFooter } : {})}
      items={items}
      selectedLines={selectedLines}
      onSelectedLinesChange={setSelectedLines}
      options={{
        ...options,
        enableGutterUtility: draft === null,
        enableLineSelection: draft === null,
        onGutterUtilityClick: beginComment,
        onRevealSearchMatch: (item) => onRevealSearchMatch(item.id),
      }}
      renderHeaderFilenameSuffix={(item) =>
        item.type === "diff" ? renderHeaderFilenameSuffix(item.fileDiff) : null
      }
      renderHeaderPrefix={(item) =>
        item.type === "diff"
          ? renderHeaderPrefix(item.fileDiff, item.id, item.collapsed === true)
          : null
      }
      renderAnnotation={(...[annotation]) => {
        const hasDraft = annotation.metadata.entries.some((entry) => entry.kind === "draft");
        return (
          <div
            className={hasDraft ? "py-1" : "divide-y divide-border/30 border-y border-border/30"}
          >
            {annotation.metadata.entries.map((entry) => (
              <DiffCommentAnnotation
                environmentId={environmentId}
                key={entry.id}
                kind={entry.kind}
                rangeLabel={entry.rangeLabel}
                text={entry.kind === "draft" ? (draft?.text ?? "") : entry.text}
                onTextChange={(text) => setDraft((current) => (current?.id === entry.id ? { ...current, text } : current))}
                focusOnMount={entry.id === begunId}
                onCancel={() => removeEntry(entry.id)}
                onComment={(text) => submitEntry(entry.id, text)}
                onDelete={() => removeEntry(entry.id)}
              />
            ))}
          </div>
        );
      }}
    />
    </div>
  );
}
