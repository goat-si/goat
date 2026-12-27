import { useTimelineThreadId } from "~/state/queries";
// GOAT 2 adaptation (P3-F, owner decision 2026-11-30 "keep GOAT 2's tree", scripts/v1-lift.d/files.txt): the optional
// hideExplorerBesideFile prop keeps the explorer beside an open file and its toolbar toggle off where the host surface
// draws its own tree (the Files tab). It also supplies the root switcher and a single header for workspace previews.
import { createPortal } from "react-dom";
import { Button } from "~/components/ui/button";
import { DownloadIcon, CopyIcon, CheckIcon } from "~/components/solar";
import { CodeIcon, EyeIcon, TableIcon } from "~/components/solar";
import { useCopyToClipboard } from "~/hooks/useCopyToClipboard";
import { Spinner } from "~/components/ui/spinner";
import {
  AuthPreviewOperateScope,
  type EditorId,
  type EnvironmentId,
  type ResolvedKeybindingsConfig,
  type ScopedThreadRef,
} from "@goat2/contracts";
import { filePreviewDelimiter } from "@goat2/client/delimited-preview";
import { AuthFilesystemWriteScope } from "@goat2/contracts";
import {
  isWorkspaceAudioPreviewPath,
  isWorkspaceImagePreviewPath,
  isWorkspaceFontPreviewPath,
  isWorkspaceVideoPreviewPath,
  officePreviewKind,
  binaryPreviewKind,
} from "@goat2/client/file-preview";
import { useAtomMount, useAtomValue } from "@effect/atom-react";
import { Atom } from "effect/reactivity";
import {
  DEFAULT_TOKENIZE_MAX_LENGTH,
  VirtualizedFile,
  getFiletypeFromFileName,
  type File as FileInstance,
  type FileContents,
  type PostRenderPhase,
  type SelectedLineRange,
} from "@pierre/diffs";
import {
  Editor,
  type EditorChangeEvent,
  type EditorFactory,
  type EditorOptions,
} from "@pierre/diffs/edit";
import type { WorkerPoolManager } from "@pierre/diffs/worker";
import { EditProvider, File, Virtualizer, useWorkerPool } from "@pierre/diffs/react";
import { DiffWorkerPoolProvider } from "../DiffWorkerPoolProvider";
import { useFilesystemReadAccess } from "~/state/filesystem";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "~/lib/atomCommands.ts";
import { mediaFileReference } from "@goat2/client/runtime/mediaReference";
import {
  FolderTreeIcon as FolderTree,
  GlobeIcon as Globe2,
  TextWrapIcon as WrapTextIcon,
} from "~/components/solar";
import * as Schema from "effect/Schema";
import { type ReactNode, lazy, Suspense, useEffect, useRef, useState } from "react";

import { isBrowserPreviewFile, openFileInPreview } from "~/browser/openFileInPreview";
import { useAssetUrlRefresh, useAssetUrlState } from "~/assets/assetUrls";
import { useFileOpenInTarget } from "~/components/chat/OpenInPicker.logic";
import { OpenInPicker } from "~/components/chat/OpenInPicker";
import { MediaVideoPlayer } from "~/components/media/MediaVideoPlayer";
import { MediaImagePreview } from "~/components/media/MediaImagePreview";
import { MediaActions, type MediaActionSource } from "~/components/media/MediaActions.tsx";
import { useClientSettings } from "~/hooks/useSettings";
import { useTheme } from "~/hooks/useTheme";
import { getLocalStorageItem, setLocalStorageItem, useLocalStorage } from "~/hooks/useLocalStorage";
import { revisionedQuery } from "~/state/revisionedQuery";
import { resolveDiffThemeName } from "~/lib/diffRendering";
import { PREFERRED_HIGHLIGHTER } from "~/lib/syntaxHighlighting";
import { cn } from "~/lib/utils";
import type { ChatFileAttachment } from "~/types";
import { isHostPath } from "@goat2/client/path";
import { resolvePathLinkTarget } from "@goat2/client/file-links";
import { ScrollArea } from "~/components/ui/scroll-area";
import { stackedThreadToast, toastManager } from "~/components/ui/toast";
import { type DraftId, useComposerDraftStore } from "~/composerDraftStore";
import { buildFileReviewComment } from "~/reviewCommentContext";
import { assetEnvironment } from "~/state/assets";
import { usePreviewAvailable } from "~/browser/previewRuntime";
import { useEnvironmentHttpBaseUrl, usePrimaryEnvironmentId } from "~/state/environments";
import { previewEnvironment } from "~/state/preview";
import { projectEnvironment } from "~/state/projects";
import { useEnvironmentQuery } from "~/state/query";
import { serverEnvironment } from "~/state/server";
import { useEnvironmentScope, usePreparedConnection } from "~/state/session";
import { useAtomCommand } from "~/state/use-atom-command";
import { useAtomQueryRunner } from "~/state/use-atom-query-runner";

import { AttachmentFilePreview } from "./AttachmentFilePreview";
import { WorkspaceDocumentPreview } from "./WorkspaceDocumentPreview";
import { selectRenderedContentOnSelectAll } from "./selectRenderedContent";
import { AudioPreview } from "./AudioPreview";
import { isPdfPreviewFile } from "./BrowserDocumentFrame";
import { DelimitedTablePreview } from "./DelimitedTablePreview";
import FileBrowserPanel from "./FileBrowserPanel";
import { FileBreadcrumbs, type FileBreadcrumbOptions } from "./FileBreadcrumbs";
import { FileViewMenu } from "./FileViewMenu";
import { claimAwaitedEditorFocus } from "./sourceEditorContent";
import { WorkspaceBrowserPreview } from "./WorkspaceBrowserPreview";
import { breadcrumbPathOf, retainedBreadcrumbTrail, trailChildOf } from "./filePath";
import { FileMarkdownPreview } from "./FileMarkdownPreview";
import {
  FileMarkdownModeSwitcher,
  type MarkdownViewMode,
} from "../../files/FileMarkdownModeSwitcher";
import {
  type FileCommentAnnotationEntry,
  type FileCommentAnnotationGroup,
  type FileCommentLineAnnotation,
  formatFileCommentRange,
  nextFileCommentId,
  normalizeFileCommentRange,
  remapFileCommentAnnotations,
} from "./fileCommentAnnotations";
import { installFileEditorDismissal } from "./fileEditorDismissal";
import {
  FILE_LINK_REVEAL_UNSAFE_CSS,
  FileSurfaceAction,
  FileSurfaceFailure,
  FileSurfaceLoading,
} from "./fileSurfaceChrome";
const SourceFilePreview = lazy(() => import("./ReadOnlySourcePreview"));
import { clampFileLine, resolveCenteredFileLineScrollTop } from "./fileLineReveal";
import { updateFileLinkReveal } from "./fileLinkReveal";
import { DiffCommentAnnotation } from "../diffs/DiffCommentAnnotation";
import { projectFileCacheKey } from "./fileContentRevision";
import {
  filePreviewReadErrorMessage,
  isMarkdownPreviewFile,
  renderedToggleLabel,
  resolveFilePreviewPath,
  setMarkdownTaskChecked,
  shouldShowFileExplorer,
  workspaceAssetResource,
  refreshedRevision,
  workspaceMediaPreviewUrl,
  workspacePreviewAssetResource,
} from "./filePreviewMode";
import { useFileSaveCoordinator } from "./useFileSaveCoordinator";
import {
  getOptimisticProjectFileQueryData,
  getProjectFileContents,
  getProjectFileQueryAtom,
  setProjectFileQueryData,
  useProjectFileQuery,
} from "./projectFilesQueryState";
import "../../i18n/groups/mediaView.ts";
import "../../i18n/groups/fileView.ts";
import { useWebLocale, useWebT, webT } from "../../i18n/index.ts";
import { webRich } from "../../i18n/webRich.tsx";

const NO_FILE_REVISION_ATOM = Atom.make(null);

interface FilePreviewPanelProps extends FileBreadcrumbOptions {
  leadingControl?: ReactNode;
  trailingControl?: ReactNode;
  environmentId: EnvironmentId;
  cwd: string;
  projectName: string;
  relativePath: string | null;
  attachment?: ChatFileAttachment;
  threadRef: ScopedThreadRef;
  composerDraftTarget: ScopedThreadRef | DraftId;
  keybindings: ResolvedKeybindingsConfig;
  availableEditors: ReadonlyArray<EditorId>;
  openInShortcutEnabled: boolean;
  revealLine: number | null;
  revealRequestId: number;
  onOpenFile: (relativePath: string) => void;
  onNavigateFolder: (relativePath: string, folderTrail: string, keepSource: boolean) => void;
  /** Retained descendant breadcrumb path after navigating up; see navigateFolder. */
  folderTrail: string | undefined;
  onPendingChange: (relativePath: string, pending: boolean) => void;
  selectedFilePending: boolean;
  workspaceMutationId: string | null;
  /** GOAT 2 adaptation: the host surface draws its own file tree, so the explorer beside a file and its toggle stay
   * off (a folder opened from the breadcrumbs still lists in it). */
  hideExplorerBesideFile?: boolean;
}

const MermaidFilePreview = lazy(() =>
  import("./MermaidFilePreview").then((module) => ({ default: module.MermaidFilePreview })),
);
const FileMarkdownWysiwyg = lazy(() =>
  import("../../files/FileMarkdownWysiwyg").then((module) => ({
    default: module.FileMarkdownWysiwyg,
  })),
);

const FILE_EXPLORER_STORAGE_KEY = "goat.fileExplorerOpen";
const MARKDOWN_VIEW_MODE_STORAGE_KEY = "goat.markdownViewMode";
const MarkdownViewModeSchema = Schema.Literals(["wysiwyg", "preview", "source"]);
const RENDER_BROWSER_FILE_STORAGE_KEY = "goat.renderBrowserFile";
const RENDER_TABLE_STORAGE_KEY = "goat.renderTable";
type FilePostRender = <LAnnotation>(
  fileContainer: HTMLElement,
  instance: FileInstance<LAnnotation, undefined>,
  phase: PostRenderPhase,
) => void;

function WorkspaceImagePreview(props: {
  readonly environmentId: EnvironmentId;
  readonly threadRef: ScopedThreadRef;
  readonly draft: boolean;
  readonly absolutePath: string;
  readonly workspaceRoot: string;
  readonly alt: string;
  readonly workspaceMutationId: string | null;
  readonly refreshRequestId: number;
}) {
  const resource = workspacePreviewAssetResource({
    threadRef: props.threadRef,
    draft: props.draft,
    workspaceRoot: props.workspaceRoot,
    absolutePath: props.absolutePath,
  });
  const assetUrl = useAssetUrlState(
    props.environmentId,
    resource,
    refreshedRevision(props.workspaceMutationId, props.refreshRequestId),
  );
  const refreshAssetUrl = useAssetUrlRefresh(props.environmentId, resource);
  const connection = usePreparedConnection(props.environmentId);
  const wasDisconnected = useRef(false);
  const [retryId, setRetryId] = useState(0);
  useEffect(() => {
    if (connection._tag === "None") {
      wasDisconnected.current = true;
    } else if (wasDisconnected.current) {
      wasDisconnected.current = false;
      void refreshAssetUrl()
        .then(() => {
          setRetryId((current) => current + 1);
        })
        .catch(() => undefined);
    }
  }, [connection._tag, refreshAssetUrl]);
  const imageUrl =
    assetUrl._tag === "Success"
      ? workspaceMediaPreviewUrl(
          assetUrl.url,
          props.workspaceMutationId,
          `${props.refreshRequestId}-${retryId}`,
        )
      : null;
  const actionsSource: MediaActionSource = {
    kind: "image",
    name: props.alt,
    src: imageUrl,
    reference: mediaFileReference(props.absolutePath, props.workspaceRoot),
    asset: { environmentId: props.environmentId, resource },
  };

  return (
    <MediaActions source={actionsSource}>
      <div className="flex min-h-0 flex-1">
        <MediaImagePreview
          src={imageUrl}
          name={props.alt}
          sourceFailed={assetUrl._tag === "Failure"}
          onRetry={async () => {
            await refreshAssetUrl();
            setRetryId((current) => current + 1);
          }}
        />
      </div>
    </MediaActions>
  );
}

function WorkspaceVideoPreview(props: {
  readonly environmentId: EnvironmentId;
  readonly threadRef: ScopedThreadRef;
  readonly draft: boolean;
  readonly absolutePath: string;
  readonly workspaceRoot: string;
  readonly name: string;
  readonly workspaceMutationId: string | null;
  readonly refreshRequestId: number;
}) {
  const resource = workspaceAssetResource({
    kind: "media-file",
    threadRef: props.threadRef,
    draft: props.draft,
    workspaceRoot: props.workspaceRoot,
    absolutePath: props.absolutePath,
  });
  const assetUrl = useAssetUrlState(
    props.environmentId,
    resource,
    refreshedRevision(props.workspaceMutationId, props.refreshRequestId),
  );
  const refreshAssetUrl = useAssetUrlRefresh(props.environmentId, resource);
  // Servers that report the file's revision let an unchanged file stay loaded; older ones
  // only offer the workspace mutation, which changes after every command.
  const fileRevision = assetUrl._tag === "Success" ? assetUrl.fileRevision : undefined;
  const revision = fileRevision ?? props.workspaceMutationId;
  const latestUrl =
    assetUrl._tag === "Success"
      ? workspaceMediaPreviewUrl(assetUrl.url, revision, props.refreshRequestId)
      : null;

  return (
    <div className="flex min-h-0 flex-1 items-center justify-center overflow-hidden p-4">
      <MediaVideoPlayer
        src={latestUrl}
        sourceFailed={assetUrl._tag === "Failure"}
        label={props.name}
        revision={refreshedRevision(revision, props.refreshRequestId)}
        preload="metadata"
        className="flex h-full min-h-0 w-full max-w-5xl items-center justify-center"
        onRetry={refreshAssetUrl}
        actionsSource={{
          kind: "video",
          name: props.name,
          src: latestUrl,
          reference: mediaFileReference(props.absolutePath, props.workspaceRoot),
          asset: { environmentId: props.environmentId, resource },
        }}
      />
    </div>
  );
}

function WorkspaceAudioPreview(props: {
  readonly environmentId: EnvironmentId;
  readonly threadRef: ScopedThreadRef;
  readonly draft: boolean;
  readonly absolutePath: string;
  readonly workspaceRoot: string;
  readonly name: string;
  readonly workspaceMutationId: string | null;
  readonly refreshRequestId: number;
}) {
  const t = useWebT();
  const resource = workspaceAssetResource({
    kind: "media-file",
    threadRef: props.threadRef,
    draft: props.draft,
    workspaceRoot: props.workspaceRoot,
    absolutePath: props.absolutePath,
  });
  const assetUrl = useAssetUrlState(
    props.environmentId,
    resource,
    refreshedRevision(props.workspaceMutationId, props.refreshRequestId),
  );
  const refreshAssetUrl = useAssetUrlRefresh(props.environmentId, resource);
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  // Servers that report the file's revision let an unchanged file stay loaded; older ones
  // only offer the workspace mutation, which changes after every command.
  const fileRevision = assetUrl._tag === "Success" ? assetUrl.fileRevision : undefined;
  const revision = fileRevision ?? props.workspaceMutationId;
  const url =
    assetUrl._tag === "Success"
      ? workspaceMediaPreviewUrl(assetUrl.url, revision, props.refreshRequestId)
      : null;
  if (assetUrl._tag === "Failure" || (url !== null && failedUrl === url)) {
    return (
      <FileSurfaceFailure
        message={t("files.preview.audioFailed")}
        onRetry={() => {
          setFailedUrl(null);
          void refreshAssetUrl().catch(() => undefined);
        }}
      />
    );
  }
  if (url === null) return <FileSurfaceLoading />;
  return (
    <AudioPreview
      src={url}
      name={props.name}
      revision={revision}
      onError={() => setFailedUrl(url)}
    />
  );
}

const REVEAL_MAX_ATTEMPTS = 30;
/** Hold the reveal target against late focus/restoration scroll resets. */
const REVEAL_GUARD_FRAMES = 20;
const REVEAL_GUARD_TOLERANCE_PX = 2;

interface FileRevealState {
  frameId: number | null;
  cancelGuard: (() => void) | null;
  handledRequestId: number | null;
  latestRequestId: number | null;
}

function useFileLineReveal(
  relativePath: string | null,
  revealLine: number | null,
  revealRequestId: number,
): FilePostRender {
  const [revealStatesByPath] = useState(() => new Map<string, FileRevealState>());

  return (fileContainer, instance, phase) => {
    if (relativePath === null) return;

    const existingState = revealStatesByPath.get(relativePath);
    const state: FileRevealState = existingState ?? {
      frameId: null,
      cancelGuard: null,
      handledRequestId: null,
      latestRequestId: null,
    };
    if (!existingState) revealStatesByPath.set(relativePath, state);

    const cancelPendingReveal = () => {
      if (state.frameId !== null) {
        cancelAnimationFrame(state.frameId);
        state.frameId = null;
      }
      state.cancelGuard?.();
    };

    if (phase === "unmount") {
      cancelPendingReveal();
      return;
    }

    const contents = instance.file?.contents;
    const targetLine =
      revealLine === null || contents === undefined ? null : clampFileLine(contents, revealLine);
    updateFileLinkReveal(fileContainer, targetLine);

    if (!(instance instanceof VirtualizedFile)) return;

    if (state.latestRequestId !== revealRequestId) {
      cancelPendingReveal();
      state.latestRequestId = revealRequestId;
      state.handledRequestId = null;
    }

    if (revealLine === null) {
      fileContainer.style.minHeight = "";
      return;
    }

    const scrollContainer = fileContainer.closest<HTMLElement>(".file-preview-virtualizer");
    if (!scrollContainer) return;
    fileContainer.style.minHeight = `${Math.ceil(
      Math.max(instance.height, scrollContainer.clientHeight),
    )}px`;

    if (state.handledRequestId === revealRequestId || state.frameId !== null) {
      return;
    }

    const resolveScrollTarget = (line: number): number | null => {
      const linePosition = instance.getLinePosition(line);
      if (!linePosition) return null;

      const scrollContainerRect = scrollContainer.getBoundingClientRect();
      const fileTop =
        scrollContainer.scrollTop +
        fileContainer.getBoundingClientRect().top -
        scrollContainerRect.top;
      const root = fileContainer.shadowRoot ?? fileContainer;
      const renderedLineElement = root.querySelector<HTMLElement>(`[data-line="${line}"]`);
      const renderedLineRect = renderedLineElement?.getBoundingClientRect();

      return resolveCenteredFileLineScrollTop({
        scrollTop: scrollContainer.scrollTop,
        scrollHeight: scrollContainer.scrollHeight,
        viewportTop: scrollContainerRect.top,
        viewportHeight: scrollContainer.clientHeight,
        fileTop,
        estimatedLine: linePosition,
        ...(renderedLineRect && renderedLineRect.height > 0
          ? {
              renderedLine: {
                top: renderedLineRect.top,
                height: renderedLineRect.height,
              },
            }
          : {}),
      });
    };

    const guardScrollTarget = (line: number) => {
      let framesLeft = REVEAL_GUARD_FRAMES;
      let guardFrameId: number | null = null;
      const cancelGuard = () => {
        if (guardFrameId !== null) {
          cancelAnimationFrame(guardFrameId);
          guardFrameId = null;
        }
        scrollContainer.removeEventListener("wheel", cancelGuard);
        scrollContainer.removeEventListener("touchstart", cancelGuard);
        scrollContainer.removeEventListener("pointerdown", cancelGuard, true);
        window.removeEventListener("keydown", cancelGuard, true);
        if (state.cancelGuard === cancelGuard) state.cancelGuard = null;
      };
      scrollContainer.addEventListener("wheel", cancelGuard, { passive: true });
      scrollContainer.addEventListener("touchstart", cancelGuard, { passive: true });
      // Capture gutter pointer events before Pierre stops propagation so comments can cancel the reveal
      // guard.
      scrollContainer.addEventListener("pointerdown", cancelGuard, {
        passive: true,
        capture: true,
      });
      window.addEventListener("keydown", cancelGuard, true);
      const holdTarget = () => {
        guardFrameId = null;
        framesLeft -= 1;
        if (framesLeft <= 0 || !scrollContainer.isConnected) {
          cancelGuard();
          return;
        }
        const targetTop = resolveScrollTarget(line);
        if (
          targetTop !== null &&
          Math.abs(scrollContainer.scrollTop - targetTop) > REVEAL_GUARD_TOLERANCE_PX
        ) {
          scrollContainer.scrollTop = targetTop;
        }
        guardFrameId = requestAnimationFrame(holdTarget);
      };
      guardFrameId = requestAnimationFrame(holdTarget);
      state.cancelGuard = cancelGuard;
    };

    const scheduleReveal = (attempt: number) => {
      state.frameId = requestAnimationFrame(() => {
        state.frameId = null;
        if (state.latestRequestId !== revealRequestId || !fileContainer.isConnected) {
          return;
        }

        // Wait for contents and metrics; missing data would clamp fresh-mount reveals to line 1 and mark them
        // handled.
        const currentContents = instance.file?.contents;
        const line =
          currentContents === undefined ? null : clampFileLine(currentContents, revealLine);
        const targetTop = line === null ? null : resolveScrollTarget(line);
        if (line === null || targetTop === null) {
          if (attempt < REVEAL_MAX_ATTEMPTS) scheduleReveal(attempt + 1);
          return;
        }
        updateFileLinkReveal(fileContainer, line);

        scrollContainer.scrollTop = targetTop;
        state.handledRequestId = revealRequestId;
        guardScrollTarget(line);
      });
    };

    scheduleReveal(0);
  };
}

const createFileEditor: EditorFactory<FileCommentAnnotationGroup, undefined> = (
  editorType,
  options,
  editStateKey,
) => new Editor(editorType, options, editStateKey);

function editableFileContents(
  environmentId: EnvironmentId,
  cwd: string,
  relativePath: string,
  contents: string,
): FileContents {
  return {
    name: relativePath,
    contents,
    cacheKey: `editor:${environmentId}:${projectFileCacheKey(cwd, relativePath, contents)}`,
  };
}

function needsWorkerHighlight(workerPool: WorkerPoolManager | undefined, file: FileContents) {
  if (workerPool?.isWorkingPool() !== true) return false;
  if ((file.lang ?? getFiletypeFromFileName(file.name)) === "text") return false;
  let lines = 1;
  for (
    let index = file.contents.indexOf("\n");
    index !== -1;
    index = file.contents.indexOf("\n", index + 1)
  ) {
    lines += 1;
  }
  return lines <= DEFAULT_TOKENIZE_MAX_LENGTH;
}

/** Enable editing only after worker highlighting renders; active edit sessions highlight on the main
 * thread. */
function useEditableAfterHighlight(file: FileContents) {
  const workerPool = useWorkerPool();
  const [highlightedFile, setHighlightedFile] = useState<FileContents | null>(null);
  const needsHighlight = needsWorkerHighlight(workerPool, file);
  const ready = !needsHighlight || highlightedFile === file;

  useEffect(() => {
    if (ready || workerPool === undefined) return;
    workerPool.primeFileHighlightCache(file).catch(() => setHighlightedFile(file));
  }, [file, ready, workerPool]);
  const onPostRender = (renderedFile: FileContents | undefined, phase: PostRenderPhase) => {
    if (ready || phase === "unmount" || renderedFile?.cacheKey !== file.cacheKey) return;
    // Cache results arrive just before instance rendering; seeing the cache during render means rows are
    // highlighted.
    if (workerPool?.getFileResultCache(file) !== undefined) setHighlightedFile(file);
  };
  return { ready, onPostRender };
}

function FileSaveStatus({
  coordinator,
}: {
  coordinator: ReturnType<typeof useFileSaveCoordinator>;
}) {
  const t = useWebT();
  const { status, canWriteFiles } = coordinator;
  const conflict = status === "changed" || status === "deleted" || status === "reloadFailed";
  // Routine autosave states stay quiet (the file tab already marks unsaved
  // edits); only states the user must act on, or is waiting on, take a row.
  if (!conflict && status !== "failed" && status !== "reloading") return null;
  return (
    <div
      role={conflict || status === "failed" ? "alert" : "status"}
      className="flex shrink-0 flex-wrap items-center gap-x-2 gap-y-1.5 border-b border-border/60 px-3 py-2 text-xs text-muted-foreground"
    >
      <span className="min-w-48 flex-1">
        {status === "changed"
          ? t("fileView.save.changed")
          : status === "deleted"
            ? t("fileView.save.deleted")
            : status === "reloadFailed"
              ? t("fileView.save.reloadFailed")
              : status === "failed"
                ? t("fileView.save.failed")
                : t("fileView.save.reloading")}
      </span>
      {conflict ? (
        <>
          <Button size="xs" variant="outline" onClick={() => void coordinator.reload()}>
            {t("fileView.save.reload")}
          </Button>
          <Button
            size="xs"
            variant="outline"
            disabled={!canWriteFiles}
            onClick={coordinator.overwrite}
          >
            {t("artifacts.actions.overwrite")}
          </Button>
        </>
      ) : status === "failed" ? (
        <Button size="xs" variant="outline" disabled={!canWriteFiles} onClick={coordinator.retry}>
          {t("status.action.retry")}
        </Button>
      ) : null}
    </div>
  );
}

interface EditableFileSurfaceProps {
  environmentId: EnvironmentId;
  threadRef: ScopedThreadRef;
  cwd: string;
  relativePath: string;
  composerDraftTarget: ScopedThreadRef | DraftId;
  contents: string;
  resolvedTheme: "light" | "dark";
  revealRequestId: number;
  wordWrap: boolean;
  onPostRender: FilePostRender;
  onPendingChange: (relativePath: string, pending: boolean) => void;
}

interface FileSelectionOverride {
  revealRequestId: number;
  range: SelectedLineRange | null;
}

function EditableFileSurface({
  environmentId,
  threadRef,
  cwd,
  relativePath,
  composerDraftTarget,
  contents,
  resolvedTheme,
  revealRequestId,
  wordWrap,
  onPostRender,
  onPendingChange,
}: EditableFileSurfaceProps) {
  const t = useWebT();
  const filesThreadId = useTimelineThreadId();
  const addReviewComment = useComposerDraftStore((store) => store.addReviewComment);
  const removeReviewComment = useComposerDraftStore((store) => store.removeReviewComment);
  const [lineAnnotations, setLineAnnotations] = useState<FileCommentLineAnnotation[]>([]);
  const [selectionOverride, setSelectionOverride] = useState<FileSelectionOverride | null>(null);
  const selectedRange =
    selectionOverride?.revealRequestId === revealRequestId ? selectionOverride.range : null;
  const setSelectedRange = (range: SelectedLineRange | null) => {
    setSelectionOverride({ revealRequestId, range });
  };
  const surfaceRef = useRef<HTMLDivElement>(null);
  const selectionFrameRef = useRef<number | null>(null);
  const saveCoordinator = useFileSaveCoordinator({
    environmentId,
    threadRef,
    cwd,
    relativePath,
    onPendingChange,
  });
  // Retain file identity for echoed editor changes; only external changes replace the editor's draft.
  const [externalFile, setExternalFile] = useState(() =>
    editableFileContents(environmentId, cwd, relativePath, contents),
  );
  const [editedContents, setEditedContents] = useState<string | null>(null);
  if (contents !== (editedContents ?? externalFile.contents)) {
    setExternalFile(editableFileContents(environmentId, cwd, relativePath, contents));
    setEditedContents(null);
  }
  const { ready: editable, onPostRender: onEditablePostRender } =
    useEditableAfterHighlight(externalFile);
  const editorRef = useRef<Editor<"file", FileCommentAnnotationGroup, undefined> | null>(null);
  const editorOptions: EditorOptions<"file", FileCommentAnnotationGroup, undefined> = {
    onAttach: (editor) => {
      editorRef.current = editor;
      claimAwaitedEditorFocus(surfaceRef.current);
    },
    onComplete: () => {
      editorRef.current = null;
    },
  };

  const handleEditChange = ({
    file,
    lineAnnotations: nextLineAnnotations,
  }: EditorChangeEvent<"file", FileCommentAnnotationGroup, undefined>) => {
    if (file.contents === getProjectFileContents(environmentId, cwd, relativePath, filesThreadId)) return;
    setEditedContents(file.contents);
    setProjectFileQueryData(environmentId, cwd, relativePath, file.contents, filesThreadId);
    saveCoordinator.change(file.contents);
    if (!nextLineAnnotations) return;
    const remapped = remapFileCommentAnnotations(nextLineAnnotations);
    // The editor hands back the array it was given until an edit moves an annotation.
    setLineAnnotations((current) => (current === nextLineAnnotations ? current : remapped));
    for (const annotation of remapped) {
      for (const entry of annotation.metadata.entries) {
        if (entry.kind !== "comment") continue;
        addReviewComment(
          composerDraftTarget,
          buildFileReviewComment({
            id: entry.id,
            filePath: relativePath,
            startLine: entry.startLine,
            endLine: entry.endLine,
            text: entry.text,
            contents: file.contents,
          }),
        );
      }
    }
  };

  const removeAnnotationEntry = (entryId: string) => {
    setSelectedRange(null);
    removeReviewComment(composerDraftTarget, entryId);
    setLineAnnotations((current) => {
      return current.flatMap((annotation) => {
        const entries = annotation.metadata.entries.filter((entry) => entry.id !== entryId);
        return entries.length > 0 ? [{ ...annotation, metadata: { entries } }] : [];
      });
    });
  };

  const submitAnnotationEntry = (entryId: string, text: string) => {
    setSelectedRange(null);
    const entry = lineAnnotations
      .flatMap((annotation) => annotation.metadata.entries)
      .find((candidate) => candidate.id === entryId);
    if (entry) {
      addReviewComment(
        composerDraftTarget,
        buildFileReviewComment({
          id: entry.id,
          filePath: relativePath,
          startLine: entry.startLine,
          endLine: entry.endLine,
          text,
          contents,
        }),
      );
    }
    setLineAnnotations((current) =>
      current.map((annotation) => ({
        ...annotation,
        metadata: {
          entries: annotation.metadata.entries.map((annotationEntry) =>
            annotationEntry.id === entryId
              ? { ...annotationEntry, kind: "comment", text }
              : annotationEntry,
          ),
        },
      })),
    );
  };

  const beginComment = (range: SelectedLineRange) => {
    editorRef.current?.setSelections([]);
    editorRef.current?.blur();
    const { startLine, endLine } = normalizeFileCommentRange(range);
    const draftEntry: FileCommentAnnotationEntry = {
      id: nextFileCommentId(),
      kind: "draft",
      startLine,
      endLine,
      text: "",
    };
    setLineAnnotations((current) => {
      const withoutDraft = current.flatMap((annotation) => {
        const entries = annotation.metadata.entries.filter((entry) => entry.kind !== "draft");
        return entries.length > 0 ? [{ ...annotation, metadata: { entries } }] : [];
      });
      const existingIndex = withoutDraft.findIndex(
        (annotation) => annotation.lineNumber === endLine,
      );
      if (existingIndex < 0) {
        return [
          ...withoutDraft,
          {
            lineNumber: endLine,
            metadata: { entries: [draftEntry] },
          },
        ];
      }
      return withoutDraft.map((annotation, index) =>
        index === existingIndex
          ? {
              ...annotation,
              metadata: { entries: [...annotation.metadata.entries, draftEntry] },
            }
          : annotation,
      );
    });
  };
  const hasOpenCommentForm = lineAnnotations.some((annotation) =>
    annotation.metadata.entries.some((entry) => entry.kind === "draft"),
  );
  useEffect(() => {
    const root = surfaceRef.current;
    if (!root) return;
    return installFileEditorDismissal({
      root,
      editor: { setSelections: (selections) => editorRef.current?.setSelections(selections) },
      isBlocked: () => hasOpenCommentForm,
      onDismiss: () => setSelectedRange(null),
    });
  }, [hasOpenCommentForm, setSelectedRange]);
  const handleLineSelectionEnd = (range: SelectedLineRange | null) => {
    setSelectedRange(range);
    if (range) {
      beginComment(range);
    }
  };

  const handlePostRender: FilePostRender = (fileContainer, instance, phase) => {
    onPostRender(fileContainer, instance, phase);
    onEditablePostRender(instance.file, phase);

    if (selectionFrameRef.current !== null) {
      cancelAnimationFrame(selectionFrameRef.current);
      selectionFrameRef.current = null;
    }
    if (phase === "unmount") return;

    selectionFrameRef.current = requestAnimationFrame(() => {
      selectionFrameRef.current = null;
      if (!fileContainer.isConnected) return;
      instance.setSelectedLines(selectedRange, { notify: false });
    });
  };

  return (
    <EditProvider createEditor={createFileEditor}>
      <div className="flex min-h-0 flex-1 flex-col">
        <FileSaveStatus coordinator={saveCoordinator} />
        <div ref={surfaceRef} className="flex min-h-0 flex-1">
          <Virtualizer
            className="file-preview-virtualizer min-h-0 flex-1 overflow-auto"
            config={{
              overscrollSize: 600,
              intersectionObserverMargin: 1200,
            }}
          >
            <File<FileCommentAnnotationGroup>
              file={externalFile}
              edit={editable && saveCoordinator.status !== "reloading"}
              editorOptions={editorOptions}
              onEditChange={handleEditChange}
              options={{
                disableFileHeader: true,
                enableGutterUtility: !hasOpenCommentForm,
                enableLineSelection: !hasOpenCommentForm,
                onGutterUtilityClick: setSelectedRange,
                onLineSelectionChange: setSelectedRange,
                onLineSelectionEnd: handleLineSelectionEnd,
                overflow: wordWrap ? "wrap" : "scroll",
                theme: resolveDiffThemeName(resolvedTheme),
                preferredHighlighter: PREFERRED_HIGHLIGHTER,
                themeType: resolvedTheme,
                unsafeCSS: FILE_LINK_REVEAL_UNSAFE_CSS,
                onPostRender: handlePostRender,
              }}
              selectedLines={selectedRange}
              lineAnnotations={lineAnnotations}
              renderAnnotation={(annotation) => (
                <div className="py-1">
                  {annotation.metadata.entries.map((entry) => (
                    <DiffCommentAnnotation
                      environmentId={environmentId}
                      key={entry.id}
                      kind={entry.kind}
                      rangeLabel={formatFileCommentRange(entry.startLine, entry.endLine, t)}
                      text={entry.text}
                      onCancel={() => removeAnnotationEntry(entry.id)}
                      onComment={(text) => submitAnnotationEntry(entry.id, text)}
                      onDelete={() => removeAnnotationEntry(entry.id)}
                    />
                  ))}
                </div>
              )}
              className="min-h-full"
            />
          </Virtualizer>
        </div>
      </div>
    </EditProvider>
  );
}

function WysiwygMarkdownSurface({
  environmentId,
  cwd,
  relativePath,
  contents,
  threadRef,
  composerDraftTarget,
  workspaceMutationId,
  readOnly,
  onPendingChange,
  onSwitchToSource,
}: Omit<
  EditableFileSurfaceProps,
  "resolvedTheme" | "revealLine" | "revealRequestId" | "wordWrap" | "onPostRender"
> & {
  threadRef: ScopedThreadRef;
  readOnly: boolean;
  workspaceMutationId: string | null;
  onSwitchToSource: () => void;
}) {
  const filesThreadId = useTimelineThreadId();
  const saveCoordinator = useFileSaveCoordinator({
    environmentId,
    threadRef,
    cwd,
    relativePath,
    onPendingChange,
  });

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {!readOnly ? <FileSaveStatus coordinator={saveCoordinator} /> : null}
      <Suspense fallback={<FileSurfaceLoading />}>
        <FileMarkdownWysiwyg
          contents={contents}
          cwd={cwd}
          relativePath={relativePath}
          threadRef={threadRef}
          composerDraftTarget={composerDraftTarget}
          workspaceMutationId={workspaceMutationId}
          readOnly={readOnly || saveCoordinator.status === "reloading"}
          isDirty={saveCoordinator.status !== "saved" && saveCoordinator.status !== "reloading"}
          onChange={(nextContents) => {
            setProjectFileQueryData(environmentId, cwd, relativePath, nextContents, filesThreadId);
            saveCoordinator.change(nextContents);
          }}
          onSaveNow={() => {
            saveCoordinator.retry();
          }}
          onSwitchToSource={onSwitchToSource}
        />
      </Suspense>
    </div>
  );
}

function RenderedMarkdownSurface({
  environmentId,
  cwd,
  relativePath,
  contents,
  threadRef,
  composerDraftTarget,
  workspaceMutationId,
  readOnly,
  onPendingChange,
}: Omit<
  EditableFileSurfaceProps,
  "resolvedTheme" | "revealLine" | "revealRequestId" | "wordWrap" | "onPostRender"
> & {
  threadRef: ScopedThreadRef;
  readOnly: boolean;
  workspaceMutationId: string | null;
}) {
  const filesThreadId = useTimelineThreadId();
  const saveCoordinator = useFileSaveCoordinator({
    environmentId,
    threadRef,
    cwd,
    relativePath,
    onPendingChange,
  });

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {!readOnly ? <FileSaveStatus coordinator={saveCoordinator} /> : null}
      <ScrollArea className="min-h-0 flex-1" onKeyDown={selectRenderedContentOnSelectAll}>
        <FileMarkdownPreview
          text={contents}
          cwd={cwd}
          relativePath={relativePath}
          threadRef={threadRef}
          composerDraftTarget={composerDraftTarget}
          workspaceMutationId={workspaceMutationId}
          onTaskListChange={
            readOnly || saveCoordinator.status === "reloading"
              ? undefined
              : ({ markerOffset, checked }) => {
                  const currentContents =
                    getOptimisticProjectFileQueryData(environmentId, cwd, relativePath, filesThreadId)?.contents ??
                    contents;
                  const nextContents = setMarkdownTaskChecked(
                    currentContents,
                    markerOffset,
                    checked,
                  );
                  if (nextContents === currentContents) return;
                  setProjectFileQueryData(environmentId, cwd, relativePath, nextContents, filesThreadId);
                  saveCoordinator.change(nextContents);
                }
          }
        />
      </ScrollArea>
    </div>
  );
}

function initialExplorerOpen(): boolean {
  try {
    return getLocalStorageItem(FILE_EXPLORER_STORAGE_KEY, Schema.Boolean) ?? true;
  } catch (error) {
    console.error(error);
    return true;
  }
}

export default function FilePreviewPanel({
  leadingControl,
  trailingControl,
  breadcrumbRoot,
  selectedFileDragProps,
  environmentId,
  cwd,
  projectName,
  relativePath: requestedPath,
  attachment,
  threadRef,
  composerDraftTarget,
  keybindings,
  availableEditors,
  openInShortcutEnabled,
  revealLine,
  revealRequestId,
  onOpenFile,
  onNavigateFolder,
  folderTrail,
  onPendingChange,
  selectedFilePending,
  workspaceMutationId,
  hideExplorerBesideFile = false,
}: FilePreviewPanelProps) {
  const t = useWebT();
  const locale = useWebLocale();
  const filesThreadId = useTimelineThreadId();
  const relativePath =
    attachment === undefined ? resolveFilePreviewPath(requestedPath, cwd) : requestedPath;
  const draft = typeof composerDraftTarget === "string";
  const { resolvedTheme } = useTheme();
  const defaultWordWrap = useClientSettings((settings) => settings.wordWrap);
  const [wordWrapOverride, setWordWrapOverride] = useState<boolean | null>(null);
  const wordWrap = wordWrapOverride ?? defaultWordWrap;
  const canOperatePreview = useEnvironmentScope(environmentId, AuthPreviewOperateScope);
  const primaryEnvironmentId = usePrimaryEnvironmentId();
  const canOpenIn = useFileOpenInTarget(environmentId, primaryEnvironmentId);
  const environmentAvailableEditors = useAtomValue(
    serverEnvironment.availableEditorsAtom(environmentId),
  );
  const shellRevealInFileManager = useAtomValue(
    serverEnvironment.shellRevealInFileManagerAtom(environmentId),
  );
  const environmentHttpBaseUrl = useEnvironmentHttpBaseUrl(environmentId);
  const previewAvailable = usePreviewAvailable(environmentId);
  const createAssetUrl = useAtomQueryRunner(assetEnvironment.createUrl, {
    reportFailure: false,
    refresh: true,
  });
  const openPreview = useAtomCommand(previewEnvironment.open, {
    reportFailure: false,
  });
  const isVideo = relativePath !== null && isWorkspaceVideoPreviewPath(relativePath);
  const isAudio = relativePath !== null && !isVideo && isWorkspaceAudioPreviewPath(relativePath);
  const isImage = relativePath !== null && !isVideo && isWorkspaceImagePreviewPath(relativePath);
  const isMedia = isImage || isVideo || isAudio;
  const [mediaRefreshRequestId, setMediaRefreshRequestId] = useState(0);
  // PDFs have no text to show; HTML has, and can toggle between page and source.
  const isPdf = relativePath !== null && isPdfPreviewFile(relativePath);
  const isDocument =
    relativePath !== null &&
    (binaryPreviewKind({ name: relativePath }) !== null ||
      officePreviewKind({ name: relativePath }) !== null ||
      isWorkspaceFontPreviewPath(relativePath));
  const isHtml = relativePath !== null && !isPdf && isBrowserPreviewFile(relativePath);
  const isHostFile =
    attachment !== undefined || (relativePath !== null && isHostPath(relativePath));
  const fileAccess = useFilesystemReadAccess(environmentId);
  const { canReadFiles } = fileAccess;
  const canWriteFiles = useEnvironmentScope(environmentId, AuthFilesystemWriteScope);
  const file = useProjectFileQuery(
    environmentId,
    cwd,
    relativePath,
    attachment === undefined && relativePath !== null,
  );
  const [fileRefreshRevision, setFileRefreshRevision] = useState(0);
  const attemptedPath = file.readError?.resolvedPath ?? file.readError?.operationPath;
  // Folder links fail file reads; retain mutation refresh to detect conversion to files. Host folders own
  // roots; folderTrail keeps descendants.
  const breadcrumbPath =
    attachment !== undefined ? null : (relativePath ?? (folderTrail === undefined ? null : ""));
  // Reset crumbs when a host trail reaches the workspace root and no longer passes through the current path.
  const breadcrumbTrail =
    breadcrumbPath === null ? null : retainedBreadcrumbTrail(folderTrail, breadcrumbPath);
  // A trail implies a folder before reads settle, preventing file-preview flashes while navigating up.
  const hostMetadata = useEnvironmentQuery(
    canReadFiles &&
      isHostFile &&
      attachment === undefined &&
      relativePath !== null &&
      file.readError !== null
      ? projectEnvironment.fileMetadata({ environmentId, input: { path: relativePath } })
      : null,
  );
  const isFolder =
    attachment === undefined &&
    (file.isNotFile ||
      (hostMetadata.error === null && hostMetadata.data?.kind === "directory") ||
      (folderTrail !== undefined && file.data === null && file.error === null));
  const hostFolderPath = isFolder && isHostFile ? relativePath : null;
  // A chat-linked folder reads as a file until its read settles, and revealing a
  // folder selects it in its parent instead of opening it, so reveal waits.
  const revealsInFileManager =
    !isFolder && (file.data !== null || file.error !== null) && shellRevealInFileManager;
  // Everything preview-related keys off previewPath; a folder has no preview.
  const previewPath = isFolder ? null : relativePath;
  const [explorerOpen, setExplorerOpen] = useState(initialExplorerOpen);
  const showExplorer = shouldShowFileExplorer({
    relativePath: previewPath,
    explorerOpen: explorerOpen && !hideExplorerBesideFile,
    attachmentOpen: attachment !== undefined,
  });
  const [markdownViewModePreferred, setMarkdownViewModePreferred] = useLocalStorage(
    MARKDOWN_VIEW_MODE_STORAGE_KEY,
    "wysiwyg" as MarkdownViewMode,
    MarkdownViewModeSchema,
  );
  const [renderBrowserFilePreferred, setRenderBrowserFilePreferred] = useLocalStorage(
    RENDER_BROWSER_FILE_STORAGE_KEY,
    true,
    Schema.Boolean,
  );
  const [renderTablePreferred, setRenderTablePreferred] = useLocalStorage(
    RENDER_TABLE_STORAGE_KEY,
    true,
    Schema.Boolean,
  );
  // Reveal ids restart at one per file; pair with the path so dismissal cannot swallow another file's reveal.
  const [handledReveal, setHandledReveal] = useState<{ path: string; requestId: number } | null>(
    null,
  );
  const [documentActions, setDocumentActions] = useState<HTMLDivElement | null>(null);
  const breadcrumbRef = useRef<HTMLDivElement>(null);
  const isMarkdown = previewPath ? isMarkdownPreviewFile(previewPath) : false;
  const isMermaid = previewPath !== null && /\.(mmd|mermaid)$/i.test(previewPath);
  const [renderMermaidPreferred, setRenderMermaidPreferred] = useLocalStorage(
    "goat.renderMermaid",
    true,
    Schema.Boolean,
  );
  const tableDelimiter =
    previewPath && attachment === undefined ? filePreviewDelimiter({ name: previewPath }) : null;
  const revealHandled =
    revealLine === null ||
    (handledReveal?.path === relativePath && handledReveal.requestId === revealRequestId);
  const markdownReadOnly =
    isHostFile ||
    !canWriteFiles ||
    file.data?.truncated === true ||
    file.data?.textFormat?.encoding === "unsupported" ||
    file.data?.textFormat?.lineEnding === "mixed";
  const effectiveMarkdownMode: MarkdownViewMode = !revealHandled
    ? "source"
    : markdownViewModePreferred === "wysiwyg" && markdownReadOnly
      ? "preview"
      : markdownViewModePreferred;
  const renderMarkdownWysiwyg = isMarkdown && effectiveMarkdownMode === "wysiwyg";
  const renderMarkdownPreview = isMarkdown && effectiveMarkdownMode === "preview";
  const renderMarkdown = renderMarkdownWysiwyg || renderMarkdownPreview;
  const renderMermaid = isMermaid && renderMermaidPreferred && revealHandled;
  // External host HTML files are never served as unauthenticated asset URLs; show read-only source instead.
  const renderBrowserFile =
    isPdf || (isHtml && !isHostFile && renderBrowserFilePreferred && revealHandled);
  // Rendered documents and media reload through their URL; text views re-read the file.
  const refreshOpenFile = () => {
    setFileRefreshRevision((value) => value + 1);
    if (isMedia || renderBrowserFile) setMediaRefreshRequestId((current) => current + 1);
    if (!isMedia && !isPdf) file.refresh();
  };
  const renderTable = tableDelimiter !== null && renderTablePreferred && revealHandled;
  const renderedMode = isMermaid
    ? ("mermaid" as const)
    : isMarkdown
      ? ("markdown" as const)
      : tableDelimiter
        ? ("table" as const)
        : isHtml && !isHostFile
          ? ("html" as const)
          : null;
  const canToggleRendered =
    previewPath !== null && attachment === undefined && renderedMode !== null;
  const showsRawText =
    previewPath !== null &&
    file.data !== null &&
    !(isMarkdown && renderMarkdown) &&
    !renderMermaid &&
    !(tableDelimiter && renderTable) &&
    !renderBrowserFile &&
    !isDocument;
  const rendered = isMermaid
    ? renderMermaid
    : isMarkdown
      ? renderMarkdown
      : tableDelimiter
        ? renderTable
        : renderBrowserFile;
  const setRenderedPreferred = isMermaid
    ? setRenderMermaidPreferred
    : isMarkdown
      ? (next: boolean) => setMarkdownViewModePreferred(next ? "wysiwyg" : "source")
      : tableDelimiter
        ? setRenderTablePreferred
        : setRenderBrowserFilePreferred;
  const canOpenInBrowser =
    canOperatePreview &&
    previewPath !== null &&
    attachment === undefined &&
    !isVideo &&
    previewAvailable &&
    isBrowserPreviewFile(previewPath);
  // Navigating up preserves the file tab; retain the trail's path spelling to find its folder tab.
  const navigateToFolder = (crumbPath: string) => {
    const path =
      breadcrumbTrail !== null && breadcrumbPathOf(breadcrumbTrail) === crumbPath
        ? breadcrumbTrail
        : crumbPath;
    onNavigateFolder(path, retainedBreadcrumbTrail(breadcrumbTrail ?? undefined, path), !isFolder);
  };
  const absolutePath =
    breadcrumbPath === ""
      ? cwd
      : relativePath && attachment === undefined
        ? resolvePathLinkTarget(relativePath, cwd)
        : null;
  const onFilePostRender = useFileLineReveal(relativePath, revealLine, revealRequestId);
  useAtomMount(
    canReadFiles &&
      attachment === undefined &&
      relativePath !== null &&
      // Skip mutation reads for media and documents; folders still detect conversion to files.
      (isFolder || (!isMedia && !isPdf && !isDocument)) &&
      !selectedFilePending
      ? revisionedQuery(
          getProjectFileQueryAtom(environmentId, cwd, relativePath, filesThreadId),
          workspaceMutationId,
        )
      : NO_FILE_REVISION_ATOM,
  );

  useEffect(() => {
    const crumbs = breadcrumbRef.current?.querySelectorAll<HTMLElement>("[data-file-crumb]");
    // Show the deepest crumb when it fits, but never at the cost of the current one.
    crumbs?.[crumbs.length - 1]?.scrollIntoView({ block: "nearest", inline: "end" });
    breadcrumbRef.current
      ?.querySelector<HTMLElement>("[data-current-file-crumb='true']")
      ?.scrollIntoView({ block: "nearest", inline: "nearest" });
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Keep the current crumb visible after a root, path or trail change.
  }, [breadcrumbPath, breadcrumbTrail, breadcrumbRoot]);

  const toggleExplorer = () => {
    setExplorerOpen((current) => {
      const next = !current;
      try {
        setLocalStorageItem(FILE_EXPLORER_STORAGE_KEY, next, Schema.Boolean);
      } catch (error) {
        console.error(error);
      }
      return next;
    });
  };

  const handleOpenInBrowser = () => {
    if (!canReadFiles || !canOperatePreview || !absolutePath || !environmentHttpBaseUrl) return;
    void (async () => {
      const result = await openFileInPreview({
        threadRef,
        filePath: absolutePath,
        workspaceRoot: cwd,
        httpBaseUrl: environmentHttpBaseUrl,
        createAssetUrl,
        openPreview,
      });
      if (result._tag === "Success" || isAtomCommandInterrupted(result)) {
        return;
      }
      const error = squashAtomCommandFailure(result);
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: webT("fileView.browser.openFailed"),
          description: error instanceof Error ? error.message : webT("forge.publish.errorFallback"),
        }),
      );
    })();
  };

  if (attachment === undefined && !canReadFiles) {
    return (
      <>
        {leadingControl && (
          <div className="flex h-9.5 shrink-0 items-center justify-between px-2">
            {leadingControl}
            {trailingControl}
          </div>
        )}
        <div className="flex min-h-0 flex-1 items-center justify-center gap-2 p-4 text-sm text-muted-foreground">
          {fileAccess.isPending ? <><Spinner className="size-4" />{t("fileView.access.checking")}</> :
            (fileAccess.error ?? t("mediaView.access.denied"))}
        </div>
      </>
    );
  }
  return (
    <div
      className="flex min-h-0 flex-1 flex-col overflow-hidden bg-background"
      data-file-view
      data-glass-layer
      // Clicking read-only content focuses the view, so the path copy shortcuts follow it.
      tabIndex={-1}
    >
      {breadcrumbPath !== null && breadcrumbTrail !== null ? (
        <div className="@container/file-header flex h-9.5 min-h-9.5 shrink-0 items-center gap-0.5 overflow-x-auto border-b border-border/60 bg-background px-1.5 [scrollbar-width:none]" data-surface-subheader data-file-header>
          {leadingControl}
          <ScrollArea
            radius="none"
            ref={breadcrumbRef}
            hideScrollbars
            scrollFade
            className="min-w-12 flex-1"
            data-file-breadcrumbs
          >
            <div className="flex h-full w-max min-w-full items-center text-xs">
              <FileBreadcrumbs
                breadcrumbRoot={breadcrumbRoot}
                selectedFileDragProps={selectedFileDragProps}
                cwd={cwd}
                environmentId={environmentId}
                onNavigateFolder={navigateToFolder}
                onOpenFile={onOpenFile}
                projectName={projectName}
                relativePath={breadcrumbPath}
                trail={breadcrumbTrail}
                workspaceMutationId={workspaceMutationId}
              />
            </div>
          </ScrollArea>
          {canToggleRendered && renderedMode === "markdown" ? (
            <FileMarkdownModeSwitcher
              mode={effectiveMarkdownMode}
              readOnly={markdownReadOnly}
              onChange={(nextMode) => {
                setMarkdownViewModePreferred(nextMode);
                setHandledReveal(
                  nextMode !== "source" && relativePath !== null
                    ? { path: relativePath, requestId: revealRequestId }
                    : null,
                );
              }}
            />
          ) : canToggleRendered && renderedMode ? (
            <FileSurfaceAction
              label={renderedToggleLabel(t, renderedMode, rendered)}
              pressed={rendered}
              onPress={() => {
                const pressed = !rendered;
                setRenderedPreferred(pressed);
                setHandledReveal(
                  pressed && relativePath !== null
                    ? { path: relativePath, requestId: revealRequestId }
                    : null,
                );
              }}
            >
              {rendered ? (
                <CodeIcon className="size-3.5" />
              ) : renderedMode === "table" ? (
                <TableIcon className="size-3.5" />
              ) : (
                <EyeIcon className="size-3.5" />
              )}
            </FileSurfaceAction>
          ) : null}
          {showsRawText ? (
            <FileSurfaceAction
              label={wordWrap ? t("files.preview.wrapOff") : t("files.preview.wrapOn")}
              pressed={wordWrap}
              onPress={() => setWordWrapOverride(!wordWrap)}
            >
              <WrapTextIcon className="size-3.5" />
            </FileSurfaceAction>
          ) : null}
          <div ref={setDocumentActions} className="flex shrink-0 items-center empty:hidden" />
          <FileViewMenu
            filePath={breadcrumbPath}
            workspaceRoot={cwd}
            environmentId={environmentId}
            threadRef={threadRef}
            readResult={isMedia || isPdf || isDocument ? null : file.data}
            onRefresh={refreshOpenFile}
          >
            {absolutePath && canOpenIn ? (
              <OpenInPicker
                environmentId={environmentId}
                keybindings={keybindings}
                availableEditors={
                  environmentAvailableEditors && environmentAvailableEditors.length > 0
                    ? environmentAvailableEditors
                    : availableEditors
                }
                enableShortcut={openInShortcutEnabled}
                openInCwd={absolutePath}
                openInCwdIsFile={file.isFile}
                compact
                revealFileManager={revealsInFileManager}
              />
            ) : null}
            {canOpenInBrowser ? (
              <FileSurfaceAction label={t("fileView.browser.openPreview")} onPress={handleOpenInBrowser}>
                <Globe2 className="size-3.5" />
              </FileSurfaceAction>
            ) : null}
          </FileViewMenu>
          {!isHostFile && previewPath !== null && !hideExplorerBesideFile ? (
            <FileSurfaceAction
              label={explorerOpen ? t("fileView.explorer.hide") : t("fileView.explorer.show")}
              pressed={explorerOpen}
              onPress={toggleExplorer}
            >
              <FolderTree className="size-3.5" />
            </FileSurfaceAction>
          ) : null}
          {trailingControl}
        </div>
      ) : null}
      {relativePath && !attachment && !isHostFile && !canWriteFiles && !fileAccess.isPending ? (
        <div className="shrink-0 border-b px-3 py-1.5 text-[length:max(12px,0.75rem)] text-muted-foreground">
          {t("fileView.access.readOnly")}
        </div>
      ) : null}
      {previewPath &&
      attachment === undefined &&
      !isMedia &&
      !renderBrowserFile &&
      file.data?.truncated &&
      (draft || isMarkdown || isMermaid || isHtml) ? (
        <div className="shrink-0 border-b border-warning/20 bg-warning-surface px-3 py-1.5 text-[length:max(12px,0.75rem)] text-warning-foreground">
          {t("fileView.preview.truncated", { size: file.data.byteLength.toLocaleString(locale) })}
        </div>
      ) : null}
      <div className="flex min-h-0 flex-1 overflow-hidden">
        <div
          className={cn("min-w-0 flex-1 flex-col overflow-hidden", previewPath ? "flex" : "hidden")}
        >
          {isFolder ? null : relativePath && attachment ? (
            <AttachmentFilePreview
              key={`${environmentId}:${attachment.id}`}
              name={attachment.name}
              mimeType={attachment.mimeType}
              sizeBytes={attachment.sizeBytes}
              asset={{ environmentId, attachmentId: attachment.id }}
              htmlRender={attachment.htmlRender === true}
              threadRef={threadRef}
            />
          ) : relativePath && isVideo && absolutePath ? (
            <WorkspaceVideoPreview
              key={`${environmentId}:${threadRef.threadId}:${absolutePath}`}
              environmentId={environmentId}
              threadRef={threadRef}
              draft={draft}
              absolutePath={absolutePath}
              workspaceRoot={cwd}
              name={relativePath}
              workspaceMutationId={workspaceMutationId}
              refreshRequestId={mediaRefreshRequestId}
            />
          ) : relativePath && isAudio && absolutePath ? (
            <WorkspaceAudioPreview
              key={`${environmentId}:${threadRef.threadId}:${absolutePath}`}
              environmentId={environmentId}
              threadRef={threadRef}
              draft={draft}
              absolutePath={absolutePath}
              workspaceRoot={cwd}
              name={relativePath}
              workspaceMutationId={workspaceMutationId}
              refreshRequestId={mediaRefreshRequestId}
            />
          ) : relativePath && isImage && absolutePath ? (
            <WorkspaceImagePreview
              key={absolutePath}
              environmentId={environmentId}
              threadRef={threadRef}
              draft={draft}
              absolutePath={absolutePath}
              workspaceRoot={cwd}
              alt={relativePath}
              workspaceMutationId={workspaceMutationId}
              refreshRequestId={mediaRefreshRequestId}
            />
          ) : relativePath && renderBrowserFile && absolutePath ? (
            <WorkspaceBrowserPreview
              key={absolutePath}
              environmentId={environmentId}
              threadRef={threadRef}
              draft={draft}
              absolutePath={absolutePath}
              workspaceRoot={cwd}
              title={relativePath}
              workspaceMutationId={workspaceMutationId}
              refreshRequestId={mediaRefreshRequestId}
            />
          ) : relativePath &&
            absolutePath &&
            file.data?.truncated &&
            !isDocument &&
            !draft &&
            !isMarkdown &&
            !isMermaid &&
            !isHtml ? (
            <WorkspaceLargeTextPreview
              actionsTarget={documentActions}
              key={`${absolutePath}:${renderTable}:${fileRefreshRevision}`}
              environmentId={environmentId}
              threadRef={threadRef}
              absolutePath={absolutePath}
              name={relativePath}
              delimiter={renderTable ? tableDelimiter : null}
              workspaceMutationId={workspaceMutationId}
              revealLine={revealLine}
              revealRequestId={revealRequestId}
              wordWrap={wordWrap}
            />
          ) : relativePath &&
            absolutePath &&
            (isDocument || file.readError?.failure === "binary_file") ? (
            <WorkspaceDocumentPreview
              actionsTarget={documentActions}
              key={`${environmentId}:${absolutePath}`}
              environmentId={environmentId}
              threadRef={threadRef}
              draft={draft}
              document={isDocument}
              absolutePath={absolutePath}
              workspaceRoot={cwd}
              name={relativePath.split(/[\\/]/).at(-1) || relativePath}
              workspaceMutationId={workspaceMutationId}
              refreshRevision={fileRefreshRevision}
            />
          ) : relativePath && file.error && file.data === null ? (
            <div
              role="alert"
              className="scrollbar-gutter-both flex min-h-0 flex-1 flex-col overflow-auto"
            >
              <div className="my-auto flex shrink-0 flex-col gap-3 px-6 py-6 text-center text-xs leading-relaxed">
                <p className="text-destructive">
                  {file.readError ? filePreviewReadErrorMessage(file.readError) : file.error}
                </p>
                {attemptedPath ? (
                  <p className="text-muted-foreground">
                    {t("fileView.missing.attemptedPath")}
                    <code className="block break-all font-mono text-foreground select-all">
                      {attemptedPath}
                    </code>
                  </p>
                ) : null}
                {!isHostFile ? (
                  <p className="text-muted-foreground">
                    {webRich(t("fileView.missing.workspaceFolder"), {
                      folder: (
                        <code className="break-all font-mono select-all">
                          {file.readError?.cwd ?? cwd}
                        </code>
                      ),
                    })}
                  </p>
                ) : null}
              </div>
            </div>
          ) : relativePath && file.data === null ? (
            <div className="flex min-h-0 flex-1 items-center justify-center text-muted-foreground">
              <Spinner size="lg" />
            </div>
          ) : relativePath && file.data ? (
            renderMermaid ? (
              <Suspense fallback={<FileSurfaceLoading />}>
                <MermaidFilePreview text={file.data.contents} />
              </Suspense>
            ) : renderMarkdownWysiwyg ? (
              <WysiwygMarkdownSurface
                key={relativePath}
                environmentId={environmentId}
                cwd={cwd}
                relativePath={relativePath}
                threadRef={threadRef}
                composerDraftTarget={composerDraftTarget}
                contents={file.data.contents}
                workspaceMutationId={workspaceMutationId}
                readOnly={markdownReadOnly}
                onPendingChange={onPendingChange}
                onSwitchToSource={() => {
                  setMarkdownViewModePreferred("source");
                  setHandledReveal(null);
                }}
              />
            ) : renderMarkdownPreview ? (
              <RenderedMarkdownSurface
                key={relativePath}
                environmentId={environmentId}
                cwd={cwd}
                relativePath={relativePath}
                threadRef={threadRef}
                composerDraftTarget={composerDraftTarget}
                contents={file.data.contents}
                workspaceMutationId={workspaceMutationId}
                readOnly={markdownReadOnly}
                onPendingChange={onPendingChange}
              />
            ) : tableDelimiter && renderTable ? (
              <DelimitedTablePreview
                key={relativePath}
                name={relativePath}
                text={file.data.contents}
                delimiter={tableDelimiter}
              />
            ) : file.data.truncated ||
              isHostFile ||
              !canWriteFiles ||
              file.data.textFormat?.encoding === "unsupported" ||
              file.data.textFormat?.lineEnding === "mixed" ? (
              <Suspense fallback={<FileSurfaceLoading />}>
                <SourceFilePreview
                  name={relativePath}
                  text={file.data.contents}
                  cacheKey={projectFileCacheKey(cwd, relativePath, file.data.contents)}
                  onPostRender={onFilePostRender}
                  wordWrap={wordWrap}
                />
              </Suspense>
            ) : (
              <DiffWorkerPoolProvider>
                <EditableFileSurface
                  key={`${relativePath}:${resolvedTheme}`}
                  environmentId={environmentId}
                  threadRef={threadRef}
                  cwd={cwd}
                  relativePath={relativePath}
                  composerDraftTarget={composerDraftTarget}
                  contents={file.data.contents}
                  resolvedTheme={resolvedTheme}
                  revealRequestId={revealRequestId}
                  wordWrap={wordWrap}
                  onPostRender={onFilePostRender}
                  onPendingChange={onPendingChange}
                />
              </DiffWorkerPoolProvider>
            )
          ) : null}
        </div>
        {showExplorer ? (
          <aside
            data-glass-layer
            className={cn(
              "flex min-h-0 shrink-0 bg-background",
              previewPath
                ? "w-[min(22rem,46%)] min-w-64 border-l border-border/60"
                : "min-w-0 flex-1",
            )}
          >
            <FileBrowserPanel
              key={`${environmentId}:${hostFolderPath ?? cwd}`}
              environmentId={environmentId}
              workspaceRoot={cwd}
              cwd={hostFolderPath ?? cwd}
              projectName={hostFolderPath ?? projectName}
              hostFolder={hostFolderPath !== null}
              selectedPath={
                hostFolderPath === null
                  ? relativePath
                  : trailChildOf(hostFolderPath, breadcrumbTrail ?? hostFolderPath)
              }
              selectedPathRevealId={revealRequestId}
              onOpenFile={onOpenFile}
              workspaceMutationId={workspaceMutationId}
              {...(previewPath ? { onRefreshSelectedFile: refreshOpenFile } : {})}
            />
          </aside>
        ) : null}
      </div>
    </div>
  );
}

const LargeTextViewer = lazy(() => import("./LargeTextViewer"));
export function WorkspaceLargeTextPreview(props: {
  actionsTarget: HTMLElement | null;
  environmentId: EnvironmentId;
  threadRef: ScopedThreadRef;
  absolutePath: string;
  name: string;
  delimiter: "," | "\t" | null;
  workspaceMutationId: string | null;
  revealLine: number | null;
  revealRequestId: number;
  wordWrap: boolean;
}) {
  const t = useWebT();
  const resource = {
    _tag: "media-file",
    threadId: props.threadRef.threadId,
    path: props.absolutePath,
    disposition: "attachment",
  } as const;
  const copyContents = useRef<(() => Promise<string>) | null>(null);
  const { copyToClipboard, isCopied } = useCopyToClipboard({ target: props.name });
  const [saving, setSaving] = useState(false);
  const [revision, setRevision] = useState(0);
  const showError = (cause: unknown) => {
    toastManager.add({
      type: "error",
      title: webT("fileView.preview.readFailed"),
      description: cause instanceof Error ? cause.message : webT("files.preview.tryAgainShort"),
    });
  };
  const assetUrl = useAssetUrlState(props.environmentId, resource, props.workspaceMutationId);
  const refreshAssetUrl = useAssetUrlRefresh(props.environmentId, resource);
  const contentRevision = JSON.stringify([
    props.environmentId,
    resource,
    assetUrl._tag === "Success" ? (assetUrl.fileRevision ?? props.workspaceMutationId) : null,
    revision,
  ]);
  const [loaded, setLoaded] = useState<{ revision: string; url: string } | null>(null);
  if (assetUrl._tag === "Success" && loaded?.revision !== contentRevision) {
    setLoaded({ revision: contentRevision, url: assetUrl.url });
  }
  if (assetUrl._tag === "Failure")
    return (
      <FileSurfaceFailure
        message={t("fileView.preview.loadFailed")}
        onRetry={() => {
          setRevision((value) => value + 1);
          void refreshAssetUrl().catch(showError);
        }}
      />
    );
  if (assetUrl._tag !== "Success" || loaded === null)
    return <div className="p-6 text-xs text-muted-foreground">{t("app.loading")}</div>;
  const src = `${loaded.url}${loaded.url.includes("?") ? "&" : "?"}revision=${encodeURIComponent(loaded.revision)}`;
  return (
    <>
      {props.actionsTarget ? createPortal(<>
        <span className="sr-only">{t("fileView.preview.fullFile")}</span>
        <FileSurfaceAction
          label={isCopied ? t("files.preview.copied") : t("files.preview.copyContents")}
          onPress={() => {
            const copy = copyContents.current;
            if (!copy) return;
            void copy()
              .then((text) => copyToClipboard(text, undefined))
              .catch(showError);
          }}
        >
          {isCopied ? <CheckIcon className="size-3.5" /> : <CopyIcon className="size-3.5" />}
        </FileSurfaceAction>
        <FileSurfaceAction
          label={saving ? t("files.preview.preparing") : t("files.preview.save")}
          disabled={saving}
          onPress={() => {
            setSaving(true);
            void (async () => {
              const url = await refreshAssetUrl();
              if (!url) throw new Error(webT("files.preview.reconnect"));
              const response = await fetch(url);
              if (!response.ok) throw new Error(webT("files.preview.fileLoadFailed"));
              const downloadUrl = URL.createObjectURL(await response.blob());
              setTimeout(() => URL.revokeObjectURL(downloadUrl), 30_000);
              const anchor = document.createElement("a");
              anchor.href = downloadUrl;
              anchor.download = props.name.split(/[\\/]/).at(-1) || props.name;
              anchor.click();
            })()
              .catch(showError)
              .finally(() => setSaving(false));
          }}
        >
          <DownloadIcon className="size-3.5" />
        </FileSurfaceAction>
      </>, props.actionsTarget) : null}
      <Suspense fallback={<div className="p-6 text-xs text-muted-foreground">{t("app.loading")}</div>}>
        <LargeTextViewer
          key={`${src}:${revision}`}
          name={props.name}
          copyContents={copyContents}
          onRetry={() => {
            void refreshAssetUrl()
              .then(() => setRevision((value) => value + 1))
              .catch(showError);
          }}
          src={src}
          delimiter={props.delimiter}
          revealLine={props.revealLine}
          revealRequestId={props.revealRequestId}
          wordWrap={props.wordWrap}
        />
      </Suspense>
    </>
  );
}
