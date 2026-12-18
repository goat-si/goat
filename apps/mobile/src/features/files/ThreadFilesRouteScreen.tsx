import { formatWorkspaceFileReadError } from "@goat2/client-runtime/file-preview";
import { formatFilePathForClipboard } from "@goat2/client-runtime/media-actions";
import { resolvePathLinkTarget } from "@goat2/client/file-links";
import { resolveFilesystemReadAccess } from "@goat2/client-runtime/state/filesystem";
import { environmentSession } from "../../state/session";
import { StackActions, useNavigation, type StaticScreenProps } from "@react-navigation/native";
import { useEffect, useId, useRef, useState } from "react";
import { Platform, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import Svg, { Defs, LinearGradient, Rect, Stop } from "react-native-svg";
import {
  EnvironmentId,
  ProjectReadFileError,
  type ProjectReadFileResult,
  ThreadId,
} from "@goat2/contracts";
import { videoMimeType } from "@goat2/client/video-mime";
import {
  isWorkspaceBrowserPreviewPath,
  isWorkspaceImagePreviewPath,
  mediaMimeTypeFromExtension,
} from "@goat2/client/file-preview";
import { mediaFileReference } from "@goat2/client-runtime/media-reference";

import { ScreenContent } from "../../components/ui/ScreenContent";
import { filePreviewDelimiter, parseDelimitedPreview } from "@goat2/client/delimited-preview";
import { DelimitedFilePreview } from "./DelimitedFilePreview";
import { AudioFilePreview } from "./AudioFilePreview";
import { EmptyState } from "../../components/ui/EmptyState";
import { FilePreviewModal, type FilePreviewSource } from "../../components/FilePreviewModal";
import { LoadingScreen } from "../../components/LoadingScreen";
import { copyTextWithHaptic } from "../../lib/copyTextWithHaptic";
import { isPdfFile } from "../../lib/filePreview";
import { tryOpenExternalUrl } from "../../lib/openExternalUrl";
import { useUniwindTheme } from "../../lib/useUniwindTheme";
import type { MediaVideoPreviewSource } from "../../lib/videoPreviewSource";
import { useMediaActions } from "../../state/mediaActions";
import { type MediaActionsSource } from "../../lib/mediaActionsSource";
import { useThreadSelection } from "../../state/use-thread-selection";
import { useSelectedThreadWorktree } from "../../state/use-selected-thread-worktree";
import { resolveThreadFilesCwd } from "./threadFilesCwd";
import { useProjects } from "../../state/entities";
import { useEnvironmentQuery } from "../../state/query";
import { useEnvironmentPresentation } from "../../state/presentation";
import { projectEnvironment } from "../../state/projects";
import type { AssetUrlFailureReason } from "../../state/asset-url-state";
import {
  useAdaptiveWorkspaceLayout,
  useAdaptiveWorkspacePaneRole,
  useRegisterWorkspaceInspector,
} from "../layout/AdaptiveWorkspaceLayout";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { ThreadRouteScreen } from "../threads/ThreadRouteScreen";
import { FilePreviewLoading, FilePreviewNotice } from "./FilePreviewFeedback";
import { FileMarkdownPreview } from "./FileMarkdownPreview";
import { ThreadInspectorContentStack } from "../threads/thread-inspector-content-stack";
import { FileTreeBrowser } from "./FileTreeBrowser";
import { useFileTreeEntries } from "./useFileTreeEntries";
import { useWorkspaceNewFolder } from "./useWorkspaceNewFolder";
import { preloadWorkspaceFileContents } from "./preload-workspace-file";
import { FileSourceSurface } from "./FileSourceSurface";
import { NativeHeaderTopInset } from "../../native/NativeHeaderTopInset";
import { ThreadFileNavigatorPane } from "./thread-file-navigator-pane";
import { FileHeader, FilesBrowserHeader } from "./ThreadFilesHeaders";
import { FilesUnavailable } from "./FilesUnavailable";
import { WorkspaceFileImagePreview } from "./WorkspaceFileImagePreview";
import { WorkspaceFilePreviewError } from "./WorkspaceFilePreviewError";
import { WorkspaceFileVideoPreview } from "./WorkspaceFileVideoPreview";
import { WorkspaceFileWebPreview } from "./WorkspaceFileWebPreview";
import {
  basename,
  fileHeaderSubtitle,
  fileRoutePathSegments,
  resolveWorkspaceFilePath,
  resolveWorkspaceRelativeFilePath,
  isAudioPreviewFile,
  isMarkdownPreviewFile,
  isSvgImagePreviewFile,
  isVideoPreviewFile,
  needsWorkspaceFileContents,
} from "./filePath";
import { useWorkspaceFileAssetUrlState } from "./workspaceFileAssetUrl";
import { useSafeGT } from "../../i18n/safeGT";

type FileViewMode = "preview" | "source";

function firstRouteParam(value: string | string[] | undefined): string | null {
  const first = Array.isArray(value) ? value[0] : value;
  return first === undefined || first.trim().length === 0 ? null : first;
}

function normalizeRoutePath(value: string | string[] | undefined): string | null {
  const path = Array.isArray(value) ? value.join("/") : value;
  if (path === undefined || path.trim().length === 0) {
    return null;
  }
  return path;
}

function normalizeRouteLine(value: string | null): number | null {
  if (value === null) {
    return null;
  }
  const parsed = Number(value);
  return Number.isInteger(parsed) && parsed > 0 ? parsed : null;
}

function defaultViewMode(path: string | null): FileViewMode {
  return path !== null &&
    (isMarkdownPreviewFile(path) ||
      isWorkspaceBrowserPreviewPath(path) ||
      isWorkspaceImagePreviewPath(path) ||
      isVideoPreviewFile(path) ||
      isAudioPreviewFile(path) ||
      filePreviewDelimiter({ name: path }) !== null)
    ? "preview"
    : "source";
}

function FileContent(props: {
  readonly activeMode: FileViewMode;
  readonly hasModeSwitch: boolean;
  readonly cwd: string;
  readonly environmentId: EnvironmentId;
  readonly previewUri: string | null;
  readonly previewFailure: AssetUrlFailureReason | null;
  readonly onRetryPreview: () => void;
  readonly videoSource: MediaVideoPreviewSource | null;
  readonly mediaSource?: MediaActionsSource;
  readonly resolveVideoUri: () => Promise<string | null>;
  readonly fileContents: string | null;
  readonly fileError: string | null;
  readonly relativePath: string;
  readonly threadId: ThreadId | null;
  readonly initialLine: number | null;
  readonly truncated: boolean;
  readonly selectable: boolean;
  readonly onRefresh?: () => Promise<void> | void;
}) {
  // Reopening a mutable host file must not reuse a poster from an earlier visit.
  const gt = useSafeGT();
  const thumbnailInstanceId = useId();

  const isMarkdown = isMarkdownPreviewFile(props.relativePath);
  const delimiter = filePreviewDelimiter({ name: props.relativePath });
  const isBrowserFile = isWorkspaceBrowserPreviewPath(props.relativePath);
  const modeSwitchHandledTop = Platform.OS === "ios" && props.hasModeSwitch;
  const wrapTruncatedTop = props.truncated && !props.hasModeSwitch;
  const innerTopHandled = modeSwitchHandledTop || (Platform.OS === "ios" && props.truncated);
  const isImageFile = isWorkspaceImagePreviewPath(props.relativePath);
  const isVideoFile = isVideoPreviewFile(props.relativePath);
  const isAudioFile = isAudioPreviewFile(props.relativePath);
  const needsAssetUrl =
    isVideoFile ||
    isAudioFile ||
    (props.activeMode === "preview" && (isImageFile || isBrowserFile));

  if (needsAssetUrl && props.previewFailure !== null) {
    return (
      <WorkspaceFilePreviewError
        environmentId={props.environmentId}
        reason={props.previewFailure}
        onRetry={props.onRetryPreview}
      />
    );
  }

  if (isVideoFile) {
    return (
      <WorkspaceFileVideoPreview
        name={basename(props.relativePath)}
        thumbnailKey={`workspace-video:${thumbnailInstanceId}`}
        uri={props.previewUri}
        source={props.videoSource}
        resolvePlaybackUri={props.resolveVideoUri}
      />
    );
  }

  if (isAudioFile) {
    return props.previewUri === null ? (
      <FilePreviewLoading message={gt("Loading file...")} />
    ) : (
      <AudioFilePreview uri={props.previewUri} onRetry={props.onRetryPreview} />
    );
  }

  if (props.activeMode === "preview" && (isBrowserFile || (isImageFile && isSvgImagePreviewFile(props.relativePath)))) {
    return <WorkspaceFileWebPreview uri={props.previewUri} topInsetHandled={modeSwitchHandledTop} />;
  }

  if (props.activeMode === "preview" && isImageFile) {
    return (
      <WorkspaceFileImagePreview
        accessibilityLabel={basename(props.relativePath)}
        uri={props.previewUri}
        actionsSource={props.mediaSource}
        onRetry={props.onRetryPreview}
      />
    );
  }

  if (props.fileError && props.fileContents === null) {
    return (
      <View className="flex-1 items-center justify-center bg-sheet px-6">
        <EmptyState title={gt("File unavailable")} detail={props.fileError} />
      </View>
    );
  }

  if (props.fileContents === null) {
    return <FilePreviewLoading message={gt("Loading file...")} />;
  }

  return (
    <NativeHeaderTopInset
      enabled={wrapTruncatedTop}
      className="flex-1 bg-sheet"
      style={wrapTruncatedTop ? undefined : { paddingTop: 0 }}
    >
      {props.truncated ? (
        <FilePreviewNotice title={gt("Partial file")}>
          {gt("Preview limited to the first 1 MB of a truncated file.")}
        </FilePreviewNotice>
      ) : null}
      {props.activeMode === "preview" && delimiter ? (
        <DelimitedFilePreview
          table={parseDelimitedPreview(props.fileContents, delimiter)}
          topInsetHandled={innerTopHandled}
        />
      ) : props.activeMode === "preview" && isMarkdown ? (
        <FileMarkdownPreview
          cwd={props.cwd}
          environmentId={props.environmentId}
          markdown={props.fileContents}
          relativePath={props.relativePath}
          threadId={props.threadId}
          topInsetHandled={innerTopHandled}
          onRefresh={props.onRefresh}
        />
      ) : (
        <FileSourceSurface
          key={`${props.relativePath}:${props.initialLine ?? ""}`}
          contents={props.fileContents}
          path={props.relativePath}
          initialLine={props.initialLine}
          headerInsetTop={props.truncated || props.hasModeSwitch ? 0 : undefined}
          selectable={props.selectable}
          onRefresh={props.onRefresh}
        />
      )}
    </NativeHeaderTopInset>
  );
}

type ThreadFilesRouteScreenProps = StaticScreenProps<{
  readonly environmentId: string;
  readonly machineId?: string;
  readonly projectId?: string;
  readonly threadId?: string;
  readonly cwd?: string;
  readonly projectName?: string;
}>;

type ThreadFileRouteScreenProps = StaticScreenProps<{
  readonly environmentId: string;
  readonly machineId?: string;
  readonly projectId?: string;
  readonly threadId?: string;
  readonly path: string[];
  readonly line?: string;
  readonly cwd?: string;
  readonly projectName?: string;
}>;

function useThreadFilesWorkspace(params: {
  readonly environmentId?: string | string[];
  readonly machineId?: string | string[];
  readonly projectId?: string | string[];
  readonly threadId?: string | string[];
  readonly cwd?: string | string[];
  readonly projectName?: string | string[];
}) {
  const gt = useSafeGT();
  const routeEnvironmentId = firstRouteParam(params.environmentId) ?? firstRouteParam(params.machineId);
  const routeProjectId = firstRouteParam(params.projectId);
  const routeThreadId = firstRouteParam(params.threadId);
  const routeCwd = firstRouteParam(params.cwd);
  const routeProjectName = firstRouteParam(params.projectName);
  const { selectedThread, selectedThreadProject } = useThreadSelection();
  const { selectedThreadCwd } = useSelectedThreadWorktree();
  const projects = useProjects();
  const environmentId =
    routeEnvironmentId !== null
      ? EnvironmentId.make(routeEnvironmentId)
      : (selectedThread?.environmentId ?? null);
  const threadId = routeThreadId !== null ? ThreadId.make(routeThreadId) : null;
  const matchedProject =
    routeProjectId !== null && environmentId !== null
      ? (projects.find(
          (candidate) =>
            candidate.environmentId === environmentId && String(candidate.id) === routeProjectId,
        ) ?? null)
      : null;
  const project = selectedThreadProject as {
    readonly title?: string;
    readonly workspaceRoot?: string;
  } | null;

  return {
    cwd: resolveThreadFilesCwd({
      routeCwd,
      routeProjectRoot: matchedProject?.workspaceRoot,
      threadId,
      selectedThreadCwd,
    }),
    environmentId,
    projectName:
      routeProjectName ??
      matchedProject?.title ??
      (threadId !== null ? project?.title : null) ??
      gt("Files"),
    selectedThread,
    threadId,
  };
}

function FilesToolbarBottomFade() {
  const sheetColor = String(useUniwindTheme()["--color-sheet"]);

  if (process.env.EXPO_OS !== "ios") {
    return null;
  }

  return (
    <View
      pointerEvents="none"
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
      className="absolute inset-x-0 bottom-0 z-[1] h-28"
    >
      <Svg width="100%" height="100%">
        <Defs>
          <LinearGradient id="files-toolbar-bottom-fade" x1="0%" x2="0%" y1="0%" y2="100%">
            <Stop offset="0%" stopColor={sheetColor} stopOpacity={0} />
            <Stop offset="58%" stopColor={sheetColor} stopOpacity={0.72} />
            <Stop offset="100%" stopColor={sheetColor} stopOpacity={0.96} />
          </LinearGradient>
        </Defs>
        <Rect width="100%" height="100%" fill="url(#files-toolbar-bottom-fade)" />
      </Svg>
    </View>
  );
}

export function ThreadFilesTreeScreen(props: ThreadFilesRouteScreenProps) {
  const gt = useSafeGT();
  useAdaptiveWorkspacePaneRole("inspector");
  const navigation = useNavigation();
  const { fileInspector, layout, showAuxiliaryPane } = useAdaptiveWorkspaceLayout();
  const [searchQuery, setSearchQuery] = useState("");
  const { themeAppearance: highlightTheme } = useAppearancePreferences();
  const { cwd, environmentId, projectName, selectedThread, threadId } = useThreadFilesWorkspace(
    props.route.params,
  );
  const hasFileInspector = fileInspector.supported && threadId !== null;
  const revealedInspectorRef = useRef(false);
  const fileAccessSession = useEnvironmentQuery(
    environmentId !== null ? environmentSession.sessionStateAtom(environmentId) : null,
  );
  const fileEnvironment = useEnvironmentPresentation(environmentId);
  const fileAccess = resolveFilesystemReadAccess({
    isCatalogReady: fileEnvironment.isReady,
    connection: fileEnvironment.presentation?.connection ?? null,
    session: fileAccessSession.data,
    sessionError: fileAccessSession.error,
  });
  const { canReadFiles } = fileAccess;
  const entriesQuery = useFileTreeEntries({
    environmentId,
    cwd: !canReadFiles || hasFileInspector ? null : cwd,
    searchQuery,
    threadId,
  });
  // The tablet file navigator (hasFileInspector) offers its own New folder.
  const newFolder = useWorkspaceNewFolder({
    environmentId,
    cwd: !canReadFiles || hasFileInspector ? null : cwd,
    threadId,
    location: projectName,
    tree: entriesQuery,
  });
  const handleReturnToThread = () => {
    if (navigation.canGoBack()) {
      navigation.goBack();
      return;
    }
    if (environmentId !== null && threadId !== null) {
      navigation.dispatch(
        StackActions.replace("Thread", {
          environmentId: String(environmentId),
          threadId: String(threadId),
        }),
      );
      return;
    }
    navigation.dispatch(StackActions.replace("Home"));
  };

  const handleSelectFile = (path: string) => {
    if (environmentId === null || cwd === null) {
      return;
    }
    const params = {
      environmentId: String(environmentId),
      ...(threadId === null ? { cwd, projectName } : { threadId: String(threadId) }),
      path: path.split("/").filter((segment) => segment.length > 0),
    };
    if (threadId === null) {
      navigation.navigate("NewTaskFile", params);
      return;
    }
    if (hasFileInspector) {
      navigation.dispatch(StackActions.replace("ThreadFile", params));
      return;
    }
    navigation.navigate("ThreadFile", params);
  };
  const renderInspector = (headerInset: number) =>
    environmentId !== null && cwd !== null ? (
      <ThreadFileNavigatorPane
        cwd={cwd}
        threadId={threadId}
        environmentId={environmentId}
        headerInset={headerInset}
        projectName={projectName}
        selectedPath={null}
        onSelectFile={handleSelectFile}
      />
    ) : null;
  const handlePreviewFile = (relativePath: string) => {
    if (environmentId === null || cwd === null) {
      return;
    }
    preloadWorkspaceFileContents({
      cwd,
      environmentId,
      threadId,
      relativePath,
      theme: highlightTheme,
    });
  };
  useEffect(() => {
    if (hasFileInspector && cwd !== null && !revealedInspectorRef.current) {
      revealedInspectorRef.current = true;
      showAuxiliaryPane("inspector");
    }
  }, [cwd, hasFileInspector, showAuxiliaryPane]);

  if (environmentId === null || (threadId !== null && selectedThread === null)) {
    if (hasFileInspector) {
      return (
        <ThreadRouteScreen
          onReturnToThread={handleReturnToThread}
          renderInspector={renderInspector}
          route={props.route}
        />
      );
    }
    return <LoadingScreen message={gt("Opening files...")} messagePlacement="above-spinner" />;
  }

  if (!canReadFiles) {
    if (fileAccess.isPending) {
      return <LoadingScreen message={gt("Checking file access...")} messagePlacement="above-spinner" />;
    }
    return (
      <FilesUnavailable
        detail={fileAccess.error ?? gt("This connection cannot read host files.")}
        onBack={handleReturnToThread}
      />
    );
  }
  if (cwd === null) {
    return <FilesUnavailable onBack={handleReturnToThread} />;
  }

  if (hasFileInspector) {
    return (
      <ThreadRouteScreen
        onReturnToThread={handleReturnToThread}
        renderInspector={renderInspector}
        route={props.route}
      />
    );
  }

  const content = (
    <>
      <FilesBrowserHeader
        projectName={projectName}
        searchQuery={searchQuery}
        onSearchQueryChange={setSearchQuery}
        onRefresh={entriesQuery.refresh}
        onBack={handleReturnToThread}
        onNewFolder={newFolder.open ?? undefined}
      />
      <ScreenContent insetHorizontal={layout.usesSplitView}>
        <FileTreeBrowser
          key={JSON.stringify([environmentId, cwd])}
          {...entriesQuery}
          onLoadDirectory={entriesQuery.loadDirectory}
          searchQuery={searchQuery}
          onPreviewFile={handlePreviewFile}
          onRefresh={entriesQuery.refresh}
          onSelectFile={(path) => {
            entriesQuery.selectPath(path);
            handleSelectFile(path);
          }}
        />
        <FilesToolbarBottomFade />
      </ScreenContent>
      {newFolder.sheet}
    </>
  );

  return Platform.OS === "android" ? <View className="flex-1 bg-header">{content}</View> : content;
}

export function ThreadFileScreen(props: ThreadFileRouteScreenProps) {
  const gt = useSafeGT();
  useAdaptiveWorkspacePaneRole("inspector");
  const navigation = useNavigation();
  const { fileInspector } = useAdaptiveWorkspaceLayout();
  const { appearance, setCodeWordBreak } = useAppearancePreferences();
  const iconColor = useUniwindTheme()["--color-icon"];
  const params = props.route.params;
  const relativePath = normalizeRoutePath(params.path);
  const targetLine = normalizeRouteLine(firstRouteParam(params.line));
  const { cwd, environmentId, projectName, selectedThread, threadId } = useThreadFilesWorkspace(
    props.route.params,
  );
  const fileAccessSession = useEnvironmentQuery(
    environmentId !== null ? environmentSession.sessionStateAtom(environmentId) : null,
  );
  const fileEnvironment = useEnvironmentPresentation(environmentId);
  const fileAccess = resolveFilesystemReadAccess({
    isCatalogReady: fileEnvironment.isReady,
    connection: fileEnvironment.presentation?.connection ?? null,
    session: fileAccessSession.data,
    sessionError: fileAccessSession.error,
  });
  const { canReadFiles } = fileAccess;
  const isRemoteThread = threadId?.startsWith("goat2-remote:") === true;
  const targetPath =
    cwd !== null && relativePath !== null ? resolveWorkspaceFilePath(cwd, relativePath) : null;
  const metadata = useEnvironmentQuery(
    canReadFiles && !isRemoteThread && environmentId !== null && targetPath !== null
      ? projectEnvironment.fileMetadata({ environmentId, input: { path: targetPath } })
      : null,
  );
  const metadataPending = !isRemoteThread && !metadata.isSuccess && metadata.error === null;
  const [searchQuery, setSearchQuery] = useState("");
  const [modeOverride, setModeOverride] = useState<{
    readonly target: string;
    readonly mode: FileViewMode;
  } | null>(null);
  const [textSelectionPath, setTextSelectionPath] = useState<string | null>(null);
  const [previewRevision, setPreviewRevision] = useState(0);
  const previewKey = JSON.stringify([environmentId, cwd, relativePath, previewRevision]);
  const [fullScreenPreview, setFullScreenPreview] = useState<FilePreviewSource | null>(null);
  const isVideoFile = relativePath !== null && isVideoPreviewFile(relativePath);
  const isAudioFile = relativePath !== null && !isVideoFile && isAudioPreviewFile(relativePath);
  const isBrowserFile =
    relativePath !== null && !isVideoFile && isWorkspaceBrowserPreviewPath(relativePath);
  const isImageFile =
    relativePath !== null && !isVideoFile && isWorkspaceImagePreviewPath(relativePath);
  const canPreview =
    relativePath !== null &&
    (isMarkdownPreviewFile(relativePath) ||
      isBrowserFile ||
      isImageFile ||
      isVideoFile ||
      isAudioFile ||
      filePreviewDelimiter({ name: relativePath }) !== null);
  const modeTarget = JSON.stringify([environmentId, cwd, relativePath, targetLine]);
  const activeMode =
    modeOverride?.target === modeTarget
      ? modeOverride.mode
      : targetLine !== null && relativePath !== null &&
          (isMarkdownPreviewFile(relativePath) || filePreviewDelimiter({ name: relativePath }) !== null)
        ? "source"
        : defaultViewMode(relativePath);
  const resolvedActiveMode =
    isVideoFile || isAudioFile ? "preview" : canPreview ? activeMode : "source";
  // Metadata is needed only to distinguish directories; file contents can load concurrently and
  // also identify directories on GOAT 2 hosts (where `projects.fileMetadata` is absent) via `path_not_file`.
  const needsFileContents = needsWorkspaceFileContents({
    relativePath,
    metadataKind: metadata.data?.kind,
    activeMode: resolvedActiveMode,
  });
  const fileQuery = useEnvironmentQuery(
    canReadFiles &&
      environmentId !== null &&
      cwd !== null &&
      relativePath !== null &&
      needsFileContents
      ? projectEnvironment.readFile({
          environmentId,
          input: { cwd, relativePath, ...(isRemoteThread && threadId !== null ? { threadId } : {}) },
        })
      : null,
  );
  const fileData = fileQuery.data as ProjectReadFileResult | null;
  const isPathNotFile =
    fileQuery.cause instanceof ProjectReadFileError && fileQuery.cause.failure === "path_not_file";
  const directoryPath =
    metadata.data?.kind === "directory" || isPathNotFile ? targetPath : null;
  const directoryInsideWorkspace =
    directoryPath !== null ? resolveWorkspaceRelativeFilePath(cwd, directoryPath) : null;
  // Local folders (including outside-repo host folders) list with `cwd: directoryPath` and no
  // `threadId` so worktree threads are not blocked by `check_thread_read_cwd`. Remote threads
  // keep the thread's workspace `cwd` + `threadId` and pass the folder in `rootDirectoryPath`
  // so the host routes the listing to the owning machine.
  const entriesQuery = useFileTreeEntries({
    environmentId,
    cwd: canReadFiles && directoryPath !== null ? (isRemoteThread ? cwd : directoryPath) : null,
    rootDirectoryPath:
      directoryPath !== null && isRemoteThread
        ? (directoryInsideWorkspace ?? directoryPath)
        : "",
    searchQuery,
    threadId: isRemoteThread ? threadId : null,
  });
  const assetPreviewPath =
    !metadataPending &&
    directoryPath === null &&
    (isBrowserFile || isImageFile || isVideoFile || isAudioFile)
      ? relativePath
      : null;
  const assetPreview = useWorkspaceFileAssetUrlState({
    cwd,
    environmentId,
    relativePath: assetPreviewPath,
    threadId,
    draftCwd: threadId === null ? cwd : null,
  });
  const assetPreviewUri = assetPreview._tag === "Success" ? assetPreview.url : null;
  const mediaSource: MediaActionsSource | undefined =
    environmentId !== null &&
    relativePath !== null &&
    assetPreview.resource !== null &&
    "path" in assetPreview.resource &&
    typeof assetPreview.resource.path === "string" &&
    (isImageFile || isVideoFile)
      ? {
          reference: mediaFileReference(assetPreview.resource.path, cwd),
          name: basename(relativePath),
          mimeType:
            mediaMimeTypeFromExtension(relativePath.slice(relativePath.lastIndexOf("."))) ??
            "application/octet-stream",
          environmentId,
          ...(threadId === null ? {} : { threadId }),
          resource: assetPreview.resource,
        }
      : undefined;
  const mediaActions = useMediaActions(mediaSource);
  const videoSource: MediaVideoPreviewSource | null =
    environmentId !== null &&
    relativePath !== null &&
    (assetPreview.resource?._tag === "media-file" ||
      assetPreview.resource?._tag === "draft-workspace-file")
      ? {
          type: "media",
          environmentId,
          resource: assetPreview.resource,
          name: basename(relativePath),
          mimeType: videoMimeType({ name: relativePath, mimeType: "" }) ?? "video/mp4",
          actionsSource: mediaSource,
        }
      : null;
  const previewUri =
    assetPreviewUri === null || previewRevision === 0
      ? assetPreviewUri
      : `${assetPreviewUri}${assetPreviewUri.includes("?") ? "&" : "?"}revision=${previewRevision}`;
  // Remounting the preview after a re-mint is what makes a failed asset URL retryable.
  const handleRetryPreview = () => {
    void assetPreview.refresh().finally(() => setPreviewRevision((current) => current + 1));
  };
  // iOS uses GoatSourceText; Android uses selectable WebView so whole-file selection never stalls.
  const canSelectText = resolvedActiveMode === "source" && fileData?.contents != null;
  const selectingText = canSelectText && textSelectionPath === relativePath;

  const handleSelectFile = (path: string) => {
    const targetPath =
      directoryPath === null ? path : resolveWorkspaceFilePath(directoryPath, path);
    const segments = fileRoutePathSegments(
      resolveWorkspaceRelativeFilePath(cwd, targetPath) ?? targetPath,
    );
    // A draft has no thread. `ThreadFile` would stringify null and then wait forever for a
    // thread to resolve, so a draft stays on its own route and carries its workspace along.
    if (threadId === null) {
      navigation.dispatch(
        StackActions.push("NewTaskFile", {
          environmentId: String(environmentId),
          ...(cwd === null ? {} : { cwd }),
          projectName,
          path: segments,
        }),
      );
      return;
    }
    const destination = {
      environmentId: String(environmentId),
      threadId: String(threadId),
      path: segments,
    };
    if (directoryPath !== null) navigation.dispatch(StackActions.push("ThreadFile", destination));
    else navigation.navigate("ThreadFile", destination);
  };
  const renderInspector = (headerInset: number) =>
    fileInspector.supported && environmentId !== null && cwd !== null ? (
      <ThreadFileNavigatorPane
        cwd={directoryPath === null || isRemoteThread ? cwd : directoryPath}
        {...(directoryPath !== null && isRemoteThread
          ? { rootDirectoryPath: directoryInsideWorkspace ?? directoryPath }
          : {})}
        threadId={directoryPath !== null && !isRemoteThread ? null : threadId}
        environmentId={environmentId}
        headerInset={headerInset}
        projectName={directoryPath ?? projectName}
        selectedPath={directoryPath === null ? relativePath : null}
        onSelectFile={(path) => {
          if (directoryPath !== null) entriesQuery.selectPath(path);
          handleSelectFile(path);
        }}
      />
    ) : undefined;
  const safeAreaInsets = useSafeAreaInsets();
  const inspectorHeaderInset = Platform.OS === "ios" ? 0 : safeAreaInsets.top;
  const renderWorkspaceInspector = () => (
    <ThreadInspectorContentStack
      mode="files"
      resetKeys={[threadId, cwd]}
      renderFiles={() => renderInspector(inspectorHeaderInset)}
    />
  );
  useRegisterWorkspaceInspector(fileInspector.supported ? renderWorkspaceInspector : undefined);

  const fileMenuActions = (() => {
    if (relativePath === null) return [];
    const canToggleMode = canPreview && !isImageFile && !isVideoFile && !isAudioFile;
    return [
      canToggleMode
        ? ({
            id: "preview",
            title: filePreviewDelimiter({ name: relativePath }) ? gt("Table") : gt("Preview", { $context: "File viewer" }),
            icon: filePreviewDelimiter({ name: relativePath }) ? "tablecells" : "eye",
            inline: true,
            onPress: () => setModeOverride({ target: modeTarget, mode: "preview" }),
          } as const)
        : null,
      canToggleMode
        ? ({
            id: "source",
            title: gt("Source", { $context: "File viewer" }),
            icon: "doc.text",
            inline: true,
            onPress: () => setModeOverride({ target: modeTarget, mode: "source" }),
          } as const)
        : null,
      resolvedActiveMode === "source"
        ? ({
            id: "word-wrap",
            title: appearance.codeWordBreak ? gt("Disable word wrap") : gt("Enable word wrap"),
            icon: "text.alignleft",
            inline: false,
            onPress: () => setCodeWordBreak(!appearance.codeWordBreak),
          } as const)
        : null,
      canSelectText
        ? ({
            id: "select-text",
            title: selectingText ? gt("Done selecting") : gt("Select text"),
            icon: "character.cursor.ibeam",
            inline: false,
            onPress: () => setTextSelectionPath(selectingText ? null : relativePath),
          } as const)
        : null,
      ...(mediaSource
        ? mediaActions.actions
            .filter(({ id }) => id !== "open-file")
            .map((action) => ({
              id: action.id,
              title: action.title,
              icon:
                action.id === "save" ? ("square.and.arrow.up" as const) : ("doc.on.doc" as const),
              inline: false,
              onPress: action.run,
            }))
        : [
            {
              id: "copy-path",
              title: gt("Copy path"),
              icon: "doc.on.doc",
              inline: false,
              onPress: () =>
                copyTextWithHaptic(
                  formatFilePathForClipboard(
                    relativePath,
                    resolvePathLinkTarget(relativePath, cwd ?? ""),
                  ),
                ),
            } as const,
          ]),
      fileData?.contents != null
        ? ({
            id: "copy-contents",
            title: fileData.truncated ? gt("Copy preview") : gt("Copy contents"),
            icon: "doc.on.doc",
            inline: false,
            onPress: () => copyTextWithHaptic(fileData.contents),
          } as const)
        : null,
      isPdfFile({ name: relativePath }) && previewUri !== null
        ? ({
            id: "open-pdf",
            title: gt("Open PDF"),
            icon: "arrow.up.left.and.arrow.down.right",
            inline: false,
            onPress: () =>
              setFullScreenPreview({
                kind: "pdf",
                ...(environmentId !== null && assetPreview.resource !== null
                  ? { environmentId, resource: assetPreview.resource }
                  : { uri: previewUri }),
                name: basename(relativePath),
              }),
          } as const)
        : null,
      isBrowserFile && typeof assetPreviewUri === "string"
        ? ({
            id: "open-browser",
            title: Platform.OS === "ios" ? gt("Open in Safari") : gt("Open in browser"),
            icon: "safari",
            inline: false,
            onPress: () => tryOpenExternalUrl(assetPreviewUri, "file-preview"),
          } as const)
        : null,
      resolvedActiveMode === "preview" &&
      (isBrowserFile || isImageFile || isVideoFile || isAudioFile)
        ? ({
            id: "refresh",
            title: gt("Refresh"),
            icon: "arrow.clockwise",
            inline: false,
            onPress: async () => {
              if (isImageFile || isVideoFile || isAudioFile) await assetPreview.refresh();
              setPreviewRevision((current) => current + 1);
            },
          } as const)
        : null,
    ].filter((action) => action !== null);
  })();

  const handleReturnToThread = () => {
    if (environmentId !== null && threadId !== null) {
      navigation.dispatch(
        StackActions.replace("Thread", {
          environmentId: String(environmentId),
          threadId: String(threadId),
        }),
      );
      return;
    }
    navigation.dispatch(StackActions.replace("Home"));
  };
  const handleBack = () => {
    if (navigation.canGoBack()) {
      navigation.goBack();
      return;
    }
    handleReturnToThread();
  };

  if (environmentId === null || (threadId !== null && selectedThread === null)) {
    return <LoadingScreen message={gt("Opening file...")} messagePlacement="above-spinner" />;
  }

  if (!canReadFiles) {
    if (fileAccess.isPending) {
      return <LoadingScreen message={gt("Checking file access...")} messagePlacement="above-spinner" />;
    }
    return (
      <FilesUnavailable
        detail={fileAccess.error ?? gt("This connection cannot read host files.")}
        onBack={handleBack}
      />
    );
  }
  if (cwd === null) {
    return <FilesUnavailable onBack={handleBack} />;
  }

  if (relativePath === null) {
    return (
      <FilesUnavailable
        title={gt("File unavailable")}
        detail={gt("This file path is invalid.")}
        onBack={handleBack}
      />
    );
  }

  if (metadataPending) {
    return <LoadingScreen message={gt("Opening file...")} messagePlacement="above-spinner" />;
  }
  if (directoryPath !== null) {
    return (
      <View className={Platform.OS === "android" ? "flex-1 bg-header" : "flex-1 bg-sheet"}>
        <FilesBrowserHeader
          projectName={directoryPath}
          searchQuery={searchQuery}
          onSearchQueryChange={setSearchQuery}
          onRefresh={entriesQuery.refresh}
          onBack={handleBack}
        />
        <ScreenContent>
          <FileTreeBrowser
            key={JSON.stringify([environmentId, directoryPath])}
            {...entriesQuery}
            onLoadDirectory={entriesQuery.loadDirectory}
            searchQuery={searchQuery}
            onRefresh={entriesQuery.refresh}
            onSelectFile={(path) => {
              entriesQuery.selectPath(path);
              handleSelectFile(path);
            }}
          />
          <FilesToolbarBottomFade />
        </ScreenContent>
      </View>
    );
  }

  const headerSubtitle = fileHeaderSubtitle(projectName, relativePath);
  const hasModeSwitch = isMarkdownPreviewFile(relativePath) || (isBrowserFile && !isPdfFile({ name: relativePath }));

  return (
    <View className="flex-1 bg-sheet">
      <FileHeader
        title={basename(relativePath)}
        subtitle={headerSubtitle}
        iconColor={iconColor}
        activeMode={resolvedActiveMode}
        showModeSwitch={hasModeSwitch}
        fileInspectorSupported={fileInspector.supported}
        onBack={handleBack}
        onReturnToThread={handleReturnToThread}
        actions={fileMenuActions}
      />
      <ScreenContent>
        <FileContent
          key={previewKey}
          hasModeSwitch={hasModeSwitch}
          activeMode={resolvedActiveMode}
          cwd={cwd}
          environmentId={environmentId}
          previewUri={previewUri}
          previewFailure={assetPreview._tag === "Failure" ? assetPreview.reason : null}
          onRetryPreview={handleRetryPreview}
          videoSource={videoSource}
          mediaSource={mediaSource}
          resolveVideoUri={assetPreview.refresh}
          fileContents={fileData?.contents ?? null}
          fileError={
            fileQuery.error !== null
              ? formatWorkspaceFileReadError(fileQuery.cause ?? fileQuery.error)
              : null
          }
          initialLine={targetLine}
          relativePath={relativePath}
          threadId={threadId}
          truncated={fileData?.truncated ?? false}
          selectable={selectingText}
          onRefresh={() => fileQuery.refresh()}
        />
      </ScreenContent>
      <FilePreviewModal
        source={fullScreenPreview}
        onRequestClose={() => setFullScreenPreview(null)}
      />
    </View>
  );
}
