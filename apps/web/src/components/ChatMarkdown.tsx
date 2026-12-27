import { markMotionDelta, StreamingWordReveal } from "~/motion/index";
import { selectInlineCode } from "./chat/selectInlineCode";
import { isElectronRenderer } from "../electronEnv";
import { resolveWorkspaceFilePath } from "@goat2/client/path";
import { GITHUB_ALERT_PRESENTATIONS } from "./chat/markdownAlertPresentations";
import "./chat/recessedPrecisionChat.css";
import { orderedListGutterStyle } from "./chat/orderedListGutterStyle";
import { buildFileLinkParentSuffixByPath, fileLinkLabel } from "@goat2/client/file-links";
import {
  isWindowsDrivePathHref,
  normalizeMarkdownLinkDestination,
  extractInlineCodeSpans,
  extractMarkdownLinkHrefs,
  inlineCodeFilePathCandidate,
} from "@goat2/client/markdown-links";
import { taskListMarkerOffset } from "@goat2/shared/markdownTaskList";
import { isHostPath, workspaceRelativeFilePath } from "@goat2/client/path";
import { usePullRequestLinking } from "~/hooks/usePullRequestLinking";
import {
  AuthFilesystemReadScope,
  AuthOrchestrationOperateScope,
  SOURCE_CONTROL_MEDIA_ASSET,
} from "@goat2/contracts";
import {
  CHAT_MARKDOWN_REMARK_PLUGINS,
  CHAT_MARKDOWN_REMARK_PLUGINS_WITH_BREAKS,
  CHAT_MARKDOWN_REHYPE_PLUGINS,
  decodeMarkdownLinkEscapes,
  remarkAssistantInsights,
} from "~/lib/markdownPipeline.ts";
import { useAtomValue } from "@effect/atom-react";
import {
  COMPOSER_CONTEXT_CLIPBOARD_MIME,
  encodeComposerContextClipboardHtml,
} from "@goat2/shared/composerContextClipboard";
import {
  AssetWorkspaceAssetNotFoundError,
  AuthPreviewOperateScope,
  type EnvironmentId,
  type ScopedThreadRef,
  type ServerProviderSkill,
  type ThreadPullRequestKey,
} from "@goat2/contracts";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "~/lib/atomCommands.ts";
import type { CodexArtifactTemplate } from "@goat2/client/codex-artifact-templates";
import { mediaKindFromPath, mediaMimeTypeFromExtension } from "@goat2/client/media-preview";
import { InlineAudioPreview } from "./files/InlineAudioPreview";
import * as Cause from "effect/Cause";
import * as Schema from "effect/Schema";
import { AsyncResult } from "effect/reactivity";
import React, {
  Suspense,
  type ComponentProps,
  type ClipboardEvent as ReactClipboardEvent,
  use,
  memo,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import type {
  Components,
  ExtraProps as ReactMarkdownExtraProps,
  Options as ReactMarkdownOptions,
} from "react-markdown";
import { createIncrementalMarkdownPlugin } from "../markdown-incremental";
import type { Pluggable, PluggableList } from "unified";
import { defaultUrlTransform } from "react-markdown";
import { CodexArtifactTemplateCard } from "./chat/CodexArtifactTemplateCard";
import { parseAssistantCitationHref } from "@goat2/client/runtime/shared/assistantCitations";
import { parseComposerContextHref } from "../lib/composerContext/composerContextReferences.ts";
import { parseThreadLinkHref } from "~/lib/threadLinks.ts";
import { AssistantCitationEmbed } from "./chat/AssistantCitationChip";
import { MarkdownThreadLink } from "./chat/MarkdownThreadLink";
import { MarkdownArtifactLink } from "../artifacts/MarkdownArtifactLink";
import { parseArtifactLinkHref } from "@goat2/client/runtime/shared/artifactLinks";
import { mathKind } from "@goat2/shared/markdownMath";
import remarkMath from "remark-math";
import {
  artifactTemplateFromHastProperties,
  renderCodexInlineDirectivesAsMarkdown,
} from "../lib/markdown/codexMarkdownDirectives.ts";
import { renderSkillInlineMarkdownChildren } from "./chat/SkillInlineText";
import { MarkdownMath } from "./chat/MarkdownMath";
import {
  resolveMarkdownMediaPreview,
  type ExpandedImagePreview,
} from "./chat/ExpandedImagePreview";
import { ExpandedImageDialog } from "../deferredExpandedImageDialog.ts";
import { deferredSurface } from "../deferredSurface.ts";
import { markdownImageGallery } from "./chat/markdownImageGallery";
import { resolveProtocolRelativeMediaUrl } from "./media/mediaContent";
import {
  resolveExternalWebLinkHost,
  showExternalLinkContextMenu,
} from "./chat/externalLinkContextMenu";
import { Tooltip, TooltipPopup, TooltipTrigger } from "./ui/tooltip";
import { stackedThreadToast, toastManager } from "./ui/toast";
import { recordVisitForThread } from "../browserHistoryStore";
import {
  isRemoteThreadKey,
  PreferredEditorEnvironmentRequiredError,
  useOpenInPreferredEditor,
  usePreferredEditor,
} from "../editorPreferences";
import { openInEditorMenuLabel } from "../editorLabels";
import { useWebT, webT } from "../i18n/index.ts";
import { resolveDiffThemeName } from "../lib/diffRendering";
import { RenderErrorBoundary } from "./RenderErrorBoundary";
import { useRenderedAppearance } from "../hooks/useTheme";
import { getClientSettings, useClientSettings } from "../hooks/useSettings";
import { chatMarkdownClipboardPayload } from "../markdown-clipboard";
import {
  resolveInlineCodeFileLinkMeta,
  resolveMarkdownFileLinkMeta,
  rewriteMarkdownFileUriHref,
  type MarkdownFileLinkMeta,
} from "../markdown-links";
import { markdownFileEditorTarget, resolveMarkdownFileHostPath } from "../markdownFileHostPath";
import { normalizeMarkdownLinkHrefKey } from "./chatMarkdownLinkHref";
import { isMarkdownFileLinkLabel } from "@goat2/client/markdown-links";
import { contextMenuForEvent, openContextMenuFromKeyboard } from "../contextMenuSource";
import { cn } from "../lib/utils";
import { resolveRemoteOpenState, useRemoteOpenResolution } from "../remoteOpen";
import { PULL_REQUESTS_PANEL_REF } from "../rightPanelStore";
import { readThreadShell, useProjects } from "../state/entities";
import { markdownServerConfigFieldsAtom } from "./chatMarkdownServerConfig";
import { shellEnvironment } from "../state/shell";
import { assetEnvironment } from "../state/assets";
import {
  readEnvironmentScope,
  readPreparedConnection,
  useEnvironmentScope,
} from "../state/session";
import { previewEnvironment } from "../state/preview";
import { useAtomCommand } from "../state/use-atom-command";
import { useAtomQueryRunner } from "../state/use-atom-query-runner";
import { projectEnvironment } from "../state/projects";
import { filesystemEnvironment } from "../state/filesystem";
import {
  claimWorkspaceBasenameLookup,
  workspaceLinkLookupQuery,
} from "@goat2/client/workspace-basename-lookup";
import { findChatFileLinkMatch, resolveCrossProjectLocalMediaCwd } from "./chatMarkdownFileLinks";
import { openFileAfterLookup } from "../rightPanel/openFileAfterLookup";
import { usePanelThreadRef } from "../rightPanel/panelThreadContext";
import { canShowRightPanel } from "../rightPanel/panelHost";
import { openFileTab } from "../rightPanel/openPanelTab";
import { resolvePullRequestPreviewTarget } from "@goat2/client/runtime/changeRequestLinks";
import { sourceControlClients } from "@goat2/client/runtime/sourceControlClients";
import { useOpenChangeRequestLink } from "~/forge/openPullRequestLink";
import { useOpenLink } from "../browser/useOpenLink";
import { writeTextToClipboard } from "../hooks/useCopyToClipboard";
import { isPreviewAvailableFor } from "../browser/previewRuntime";
import {
  readEnvironmentMediaConnection,
  readEnvironmentMediaRoute,
} from "../browser/openEnvironmentUrl";
import {
  isBrowserPreviewFile,
  openFileInPreview,
  openUrlInPreview,
  BrowserPreviewUnavailableError,
  BrowserSettingsReadError,
} from "../browser/openFileInPreview";
import { resolveLinkTarget } from "../browser/browserLinkTarget";
import { PullRequestLinkPreview } from "./pullRequest/PullRequestLinkPreview";
import { IssueLinkPreview, resolveIssuePreviewTarget } from "./issue/IssueLinkPreview";
import { MarkdownCodeBlock, SuspenseShikiCodeBlock } from "./chat/MarkdownCodeBlock";
import { loadMarkdownHtmlParser } from "../lib/markdown/markdownHtmlParser.ts";
import { createMarkdownRenderer } from "./chat/markdownRenderer";
import { renderMarkdownWithParser, useMarkdownHtmlParserState } from "../timeline/markdownHtmlParserState";
import {
  EMPTY_FINISHED_MARKDOWN_BLOCKS,
  splitStreamingMarkdownBlocks,
} from "./chat/markdownStreamBlocks";
import {
  sameMarkdownSource,
  withExtraPlugins,
  type MarkdownSourceProps,
} from "./chat/markdownSourceProps";
import { parseLiveVisualFenceMeta } from "@goat2/client";
import { MarkdownMermaidCodeBlock } from "./chat/MarkdownMermaidCodeBlock";
import type {
  LiveVisualFixRequest,
  LiveVisualFollowUpRequest,
} from "./chat/LiveVisualFrame";
const LazyGenUiCardHost = React.lazy(() =>
  import("../genui/GenUiCardHost.tsx").then((mod) => ({ default: mod.GenUiCardHost })),
);
import { ChatMarkdownVisualScopeContext } from "./chat/chatMarkdownVisualScope";

const DeferredChartJsonCard = deferredSurface<
  ComponentProps<typeof import("./chat/ChartJsonCard").ChartJsonCard>
>(
  () => import("./chat/ChartJsonCard").then((m) => m.ChartJsonCard),
  { failed: (props) => <>{props.fallback ?? null}</> },
);
const DeferredLiveVisualFrame = deferredSurface<
  ComponentProps<typeof import("./chat/LiveVisualFrame").LiveVisualFrame>
>(
  () => import("./chat/LiveVisualFrame").then((m) => m.LiveVisualFrame),
  { failed: () => null },
);
import { MarkdownTable } from "./chat/MarkdownTable";
import { MarkdownDetails } from "./chat/MarkdownDetails";
import {
  authoredImageSizeStyle,
  ChatMarkdownAssetImage,
  ChatMarkdownDirectMedia,
  ChatMarkdownImageFallback,
  classifyMarkdownImageSource,
  MarkdownLinkContext,
  MarkdownEnvironmentContext,
  MarkdownTableCellContext,
  markdownImageCopy,
  markdownImageSourceFragment,
  withLinkedImagePage,
} from "./chat/ChatMarkdownMedia";
import { MarkdownExternalLinkContent } from "./chat/MarkdownExternalLink";
import { MarkdownFileLink } from "./chat/MarkdownFileLink";
import { canUseMarkdownFileShellActions } from "./chat/MarkdownFileLink.logic";
import { handleMarkdownFragmentClick, rehypeHeadingIds } from "./chat/markdownFragments";
import { startMarkTheme } from "../appearance/markTheme.ts";
import { rehypeMarkBlocks } from "../appearance/markBlocks.ts";
import { holdBackIncompleteMark } from "../lib/markdown/inlineMarks.ts";
import { rehypeInProgressTaskList, rehypeTextDirection } from "./chat/markdownTextDirection";
import {
  hastHasImage,
  hastHasText,
  hastPlainTextDeep,
  plainHastText,
} from "./chat/markdownHast.logic";
import {
  extractCodeBlock,
  extractFenceLanguage,
  extractFenceTitle,
  extractPreCodeMeta,
  isClosedCodeFence,
  nodeToPlainText,
} from "./chat/MarkdownCodeBlock.logic";
import { reportMarkdownActionFailure } from "./chat/markdownActionFailure";
import { isSelectionClick } from "./chat/selectionClick";
import { streamedThisSession, useShouldFadeStreaming } from "./chat/useStreamingReveal";
import { getSyntaxHighlighterPromise } from "../lib/syntaxHighlighting";
import {
  handleMarkdownLinkAuxClick,
  markdownLinkNeedsExternalBridge,
  openMarkdownLinkExternally,
  openMarkdownLinkInSystemBrowser,
  reportMarkdownExternalOpenFailure,
} from "./chat/markdownSystemBrowserLink";
import "../i18n/groups/threadView.ts";
const isAssetNotFoundError = Schema.is(AssetWorkspaceAssetNotFoundError);
interface ChatMarkdownProps {
  renderInsights?: boolean;
  /** Compact markdown transforms remove blocks before rendering inside a label. */
  inline?: boolean;
  text: string;
  cwd: string | undefined;
  threadRef?: ScopedThreadRef | undefined;
  /** Thread owning the mounted right panel (parent thread for Side Chats). Defaults to threadRef. */
  panelThreadRef?: ScopedThreadRef | undefined;
  pullRequestPanelRef?: ScopedThreadRef | undefined;
  environmentId?: EnvironmentId | undefined;
  onTaskListChange?: ((input: { markerOffset: number; checked: boolean }) => void) | undefined;
  isStreaming?: boolean;
  revealStreamingTail?: boolean;
  /** Identifies a streaming reply across remounts, so text already shown does not fade in again. */
  streamingId?: string | undefined;
  skills?: ReadonlyArray<ServerProviderSkill>;
  className?: string;
  lineBreaks?: boolean;
  parseRawHtml?: boolean;
  onUseArtifactTemplate?: ((template: CodexArtifactTemplate) => void) | undefined;
  onRunShellCommand?: ((command: string) => void) | undefined;
  onFixVisual?: ((request: LiveVisualFixRequest) => void) | undefined;
  onVisualFollowUp?: ((request: LiveVisualFollowUpRequest) => void) | undefined;
  imageBaseDir?: string | undefined;
  workspaceMutationId?: string | null | undefined;
  onImageExpand?: ((preview: ExpandedImagePreview) => void) | undefined;
  /** Keep one list per configuration (a module constant): it keys the shared parse cache. */
  extraRemarkPlugins?: NonNullable<ReactMarkdownOptions["remarkPlugins"]>;
  renderContextReference?: ((reference: ChatMarkdownContextReference) => ReactNode) | undefined;
  /** Loads media a source control host keeps behind a credential through the server, which holds
      `cwd`'s; without it a private repository's uploads load unauthenticated and 404. */
  sourceControlMedia?: boolean | undefined;
  /** The change request's repository, when it can differ from the checkout at `cwd`. */
  sourceControlMediaRepository?: string | undefined;
  headingLevelOffset?: number | undefined;
  /** Off for text with no workspace behind it, so file links never open or reveal a host path. */
  fileActions?: boolean | undefined;
  /** GOAT 2: names this document for its live-html visuals when it has no streamingId (chatMarkdownVisualScope.ts). */
  visualScopeKey?: string | undefined;
}
export interface ChatMarkdownContextReference {
  kind: string;
  contextId: string;
  label: string;
  /** Whether it starts or ends its block, for a reference that renders as a block. */
  leading?: boolean;
  trailing?: boolean;
}
const EMPTY_MARKDOWN_SKILLS: ReadonlyArray<ServerProviderSkill> = [];
const EMPTY_REMARK_PLUGINS: NonNullable<ReactMarkdownOptions["remarkPlugins"]> = [];
// Heading ids are added after sanitizing, which would prefix them a second time.
type LiveHtmlHastNode = {
  type?: string;
  tagName?: string;
  properties?: Record<string, unknown>;
  children?: LiveHtmlHastNode[];
};

function isLiveHtmlPreNode(node: LiveHtmlHastNode): boolean {
  if (node.tagName !== "pre") return false;
  const code = node.children?.find((child) => child.type === "element" && child.tagName === "code");
  const className = code?.properties?.className;
  const classes = Array.isArray(className) ? className : typeof className === "string" ? [className] : [];
  return classes.some((cls) => typeof cls === "string" && extractFenceLanguage(cls).toLowerCase() === "live-html");
}

// GOAT 2: a live-html visual's id keys its height slot in the shared WidgetViewportLru. Timeline rows key it by their
// message (streamingId). A document with a visual scope (ChatMarkdownVisualScopeContext: a file preview, a PR
// description, a plan card) keys it by that scope and the parsed AST ordinal among actual live-html <pre><code>
// blocks (single O(N) HAST pass, immune to fence-like prose or other code blocks), so edits keep the id and iframe.
function rehypeLiveHtmlOrdinals() {
  return (tree: LiveHtmlHastNode) => {
    let ordinal = 0;
    const visit = (node: LiveHtmlHastNode): void => {
      if (isLiveHtmlPreNode(node)) {
        node.properties = { ...node.properties, "data-live-html-ordinal": String(ordinal++) };
        return;
      }
      node.children?.forEach(visit);
    };
    visit(tree);
  };
}

startMarkTheme();

const CHAT_MARKDOWN_RENDER_REHYPE_PLUGINS = [
  ...CHAT_MARKDOWN_REHYPE_PLUGINS,
  rehypeInProgressTaskList,
  rehypeHeadingIds,
  rehypeTextDirection,
  rehypeLiveHtmlOrdinals,
  rehypeMarkBlocks,
] satisfies NonNullable<ReactMarkdownOptions["rehypePlugins"]>;
const CHAT_MARKDOWN_LITERAL_HTML_REHYPE_PLUGINS = [
  rehypeInProgressTaskList,
  rehypeHeadingIds,
  rehypeTextDirection,
  rehypeLiveHtmlOrdinals,
  rehypeMarkBlocks,
] satisfies NonNullable<ReactMarkdownOptions["rehypePlugins"]>;

function markdownUrlTransform(href: string) {
  if (parseAssistantCitationHref(href)) return href;
  if (parseComposerContextHref(href)) return href;
  if (parseThreadLinkHref(href)) return href;
  if (parseArtifactLinkHref(href)) return href;
  if (isWindowsDrivePathHref(href)) return href;
  return rewriteMarkdownFileUriHref(href) ?? defaultUrlTransform(href);
}
function fileLinkSourcesKey(
  text: string,
  cwd: string | undefined,
  imageBaseDir: string | undefined,
): string {
  const hrefs = extractMarkdownLinkHrefs(renderCodexInlineDirectivesAsMarkdown(text))
    .filter((href) => !parseComposerContextHref(href))
    .map(decodeMarkdownLinkEscapes)
    .map(normalizeMarkdownLinkHrefKey)
    .filter((href) => resolveMarkdownFileLinkMeta(href, cwd, imageBaseDir ?? cwd));
  const spans = extractInlineCodeSpans(text).filter((span) =>
    resolveInlineCodeFileLinkMeta(span, cwd, imageBaseDir ?? cwd),
  );
  return JSON.stringify([[...new Set(hrefs)], [...new Set(spans)]]);
}
function resolveFileLinkSources(
  key: string,
  cwd: string | undefined,
  imageBaseDir: string | undefined,
) {
  const [hrefs, spans] = JSON.parse(key) as [string[], string[]];
  const markdownFileLinkMetaByHref = new Map<string, MarkdownFileLinkMeta>();
  for (const href of hrefs) {
    const meta = resolveMarkdownFileLinkMeta(href, cwd, imageBaseDir ?? cwd);
    if (meta) markdownFileLinkMetaByHref.set(href, meta);
  }
  const inlineCodeFileLinkMetaByText = new Map<string, MarkdownFileLinkMeta>();
  for (const span of spans) {
    const meta = resolveInlineCodeFileLinkMeta(span, cwd, imageBaseDir ?? cwd);
    if (meta) inlineCodeFileLinkMetaByText.set(span, meta);
  }
  const fileLinkParentSuffixByPath = buildFileLinkParentSuffixByPath([
    ...[...markdownFileLinkMetaByHref.values()].map((meta) => meta.filePath),
    ...[...inlineCodeFileLinkMetaByText.values()].map((meta) => meta.filePath),
  ]);
  return { markdownFileLinkMetaByHref, inlineCodeFileLinkMetaByText, fileLinkParentSuffixByPath };
}
function useChatMarkdownState({
  text,
  inline = false,
  cwd,
  threadRef,
  panelThreadRef,
  pullRequestPanelRef,
  environmentId: explicitEnvironmentId,
  onTaskListChange,
  isStreaming = false,
  skills = EMPTY_MARKDOWN_SKILLS,
  onUseArtifactTemplate,
  onRunShellCommand,
  onFixVisual,
  onVisualFollowUp,
  streamingId,
  imageBaseDir,
  workspaceMutationId,
  onImageExpand,
  renderContextReference,
  headingLevelOffset = 0,
  sourceControlMedia = false,
  fileActions = true,
  sourceControlMediaRepository,
}: ChatMarkdownProps) {
  const resolvedTheme = useRenderedAppearance();
  const markdownRef = useRef<HTMLElement>(null);
  const mediaRequestId = useRef(0);
  const mediaScopeKey = [
    threadRef?.environmentId,
    threadRef?.threadId,
    explicitEnvironmentId,
    cwd,
    imageBaseDir,
  ].join("\u0000");
  // Hide requests from an old scope even if they resolve before effect cleanup.
  const [localMedia, setLocalMedia] = useState<{
    scope: string;
    preview: ExpandedImagePreview;
  } | null>(null);
  const localMediaPreview = localMedia?.scope === mediaScopeKey ? localMedia.preview : null;
  const closeLocalMediaPreview = () => setLocalMedia(null);
  const expandMedia =
    onImageExpand ??
    ((preview: ExpandedImagePreview) => setLocalMedia({ scope: mediaScopeKey, preview }));
  const [mediaScope, setMediaScope] = useState(mediaScopeKey);
  if (mediaScope !== mediaScopeKey) {
    setMediaScope(mediaScopeKey);
    setLocalMedia(null);
  }
  // Layout cleanup blocks stale requests from reaching onImageExpand before paint.
  useLayoutEffect(
    () => () => {
      mediaRequestId.current += 1;
    },
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Leaving the scope invalidates media requests still loading for it.
    [mediaScopeKey],
  );
  const createAssetUrl = useAtomQueryRunner(assetEnvironment.createUrl, {
    reportFailure: false,
    refresh: true,
  });
  const searchProjectEntries = useAtomQueryRunner(projectEnvironment.searchEntries, {
    reportFailure: false,
  });
  const getFilesystemMetadata = useAtomQueryRunner(filesystemEnvironment.getMetadata, {
    reportFailure: false,
    refresh: true,
  });
  const openPreview = useAtomCommand(previewEnvironment.open, {
    reportFailure: false,
  });
  const mountedPanelRef = usePanelThreadRef(threadRef);
  const rightPanelRef = panelThreadRef ?? mountedPanelRef;
  // A pull request's text names no thread; its files open in the panel around it.
  const filePanelRef = rightPanelRef ?? (pullRequestPanelRef === PULL_REQUESTS_PANEL_REF ? undefined : pullRequestPanelRef);
  // Beside a Side Chat the panel is on screen, so its media links open as tabs there; elsewhere they open the lightbox.
  const chatIsInPanel = threadRef !== undefined && rightPanelRef !== undefined && rightPanelRef.threadId !== threadRef.threadId;
  const pullRequestLinking = usePullRequestLinking(threadRef?.environmentId);
  const environmentId = threadRef?.environmentId ?? explicitEnvironmentId ?? null;
  const canOperateHost = useEnvironmentScope(environmentId, AuthOrchestrationOperateScope);
  const canOperatePreview = useEnvironmentScope(environmentId, AuthPreviewOperateScope);
  const remoteOpen = useRemoteOpenResolution(environmentId);
  const canUseShellActions =
    fileActions &&
    canOperateHost &&
    !isRemoteThreadKey(threadRef?.threadId) &&
    canUseMarkdownFileShellActions(environmentId, remoteOpen.state.mode, remoteOpen.isResolved);
  const openMarkdownMedia = (
    source: string,
    resolvedFilePath?: string,
    clickedImage?: HTMLImageElement | null,
  ) => {
    const requestId = ++mediaRequestId.current;
    // BD-217: When clicking a local image/media link whose absolute path belongs to another registered
    // local project on the same environment, validate containment safely (never raw startsWith).
    const remoteThread = isRemoteThreadKey(threadRef?.threadId);
    const effectiveMediaCwd = remoteThread ? cwd : resolveCrossProjectLocalMediaCwd({
      resolvedFilePath,
      cwd,
      mode: remoteOpen.state.mode,
      environmentId,
      projects,
    });
    void resolveMarkdownMediaPreview({
      source,
      resolvedFilePath,
      cwd: effectiveMediaCwd,
      threadRef,
      // Read the connection on click; reconnect replaces it, and subscriptions would refresh every markdown
      // context.
      httpBaseUrl:
        environmentId === null ? undefined : readPreparedConnection(environmentId)?.httpBaseUrl,
      environmentConnection:
        environmentId === null ? undefined : readEnvironmentMediaConnection(environmentId),
      createAssetUrl,
      onOpenFile: rightPanelRef
        ? (path) => openFileTab(rightPanelRef, path)
        : undefined,
    }).then(
      (preview) => {
        if (preview && mediaRequestId.current === requestId) {
          const selected = preview.images[preview.index];
          expandMedia(
            selected && selected.type !== "video" && markdownRef.current
              ? markdownImageGallery(clickedImage ?? markdownRef.current, selected, (url) =>
                  readEnvironmentMediaRoute(environmentId, url),
                )
              : preview,
          );
        }
      },
      (error: unknown) => {
        if (mediaRequestId.current !== requestId) return;
        const isLocalExec = remoteOpen.state.mode === "local-exec";
        const localFallbackPath =
          resolvedFilePath ??
          (isAssetNotFoundError(error) && error.resource._tag === "media-file"
            ? (error.checkedPath ?? error.resource.path)
            : undefined);
        const outsideWorkspace =
          localFallbackPath !== undefined &&
          isHostPath(localFallbackPath) &&
          (!effectiveMediaCwd || !workspaceRelativeFilePath(localFallbackPath, effectiveMediaCwd));
        if (isLocalExec && outsideWorkspace && canUseShellActions && localFallbackPath) {
          void revealFileInFileManager(localFallbackPath).then((result) => {
            if (result._tag === "Success") {
              toastManager.add(
                stackedThreadToast({
                  type: "info",
                  title: webT("threadView.outsideOpened"),
                  description: webT("threadView.outsideOpenedDetail", { path: localFallbackPath, label: String(revealInFileManagerLabel) }),
                }),
              );
            } else {
              toastManager.add(
                stackedThreadToast({
                  type: "error",
                  title: webT("threadView.mediaUnavailable"),
                  description: webT("threadView.outsideNotOpened", { path: localFallbackPath, label: String(revealInFileManagerLabel) }),
                }),
              );
            }
          });
          return;
        }
        let description =
          error instanceof Error
            ? error.message
            : webT("threadView.mediaLoadFailed");
        if (!remoteThread && outsideWorkspace && localFallbackPath) {
          description = effectiveMediaCwd
            ? webT("threadView.outsideNotPreviewedIn", { path: localFallbackPath, workspace: effectiveMediaCwd })
            : webT("threadView.outsideNotPreviewed", { path: localFallbackPath });
        } else if (
          isAssetNotFoundError(error) &&
          error.resource._tag === "media-file" &&
          environmentId !== null
        ) {
          // The connection may resolve while the media lookup is pending.
          const target = readPreparedConnection(environmentId)?.target ?? null;
          if (
            target !== null &&
            resolveRemoteOpenState({
              target,
              routes: [],
              remoteOpenTargets: undefined,
              isDesktopRenderer: isElectronRenderer(),
            }).mode !== "local-exec"
          ) {
            description = webT("threadView.fileNotFoundOn", { machine: target.label, path: error.checkedPath ?? error.resource.path });
          }
        }
        toastManager.add(
          stackedThreadToast({
            type: "error",
            title: webT("threadView.mediaUnavailable"),
            description,
          }),
        );
      },
    );
  };
  const { pullRequestsEnabled, availableEditors, revealInFileManagerLabel, isMacOS } = useAtomValue(
    markdownServerConfigFieldsAtom(environmentId),
  );
  const projects = useProjects();
  const [preferredEditor] = usePreferredEditor(availableEditors);
  const t = useWebT();
  const preferredEditorMenuLabel = openInEditorMenuLabel(preferredEditor, t);
  const openInPreferredEditor = useOpenInPreferredEditor(
    environmentId,
    availableEditors,
    cwd,
    threadRef?.threadId,
  );
  const openInEditor = useAtomCommand(shellEnvironment.openInEditor, {
    reportFailure: false,
  });
  const revealFileInFileManager = (filePath: string) => {
    if (isRemoteThreadKey(threadRef?.threadId)) {
      return Promise.resolve(
        AsyncResult.failure<void, Error>(
          Cause.fail(new Error("Cannot reveal files from a remote machine in the local file manager.")),
        ),
      );
    }
    if (environmentId === null) {
      return Promise.resolve(
        AsyncResult.failure<void, PreferredEditorEnvironmentRequiredError>(
          Cause.fail(new PreferredEditorEnvironmentRequiredError({ targetPath: filePath })),
        ),
      );
    }
    if (!readEnvironmentScope(environmentId, AuthOrchestrationOperateScope)) {
      return Promise.resolve(
        AsyncResult.failure<void, Error>(
          Cause.fail(new Error("This connection cannot reveal files on this environment.")),
        ),
      );
    }
    return openInEditor({
      environmentId,
      input: { cwd: filePath, editor: "file-manager", reveal: true },
    });
  };
  const diffThemeName = resolveDiffThemeName(resolvedTheme);
  const handleCopy = (event: ReactClipboardEvent<HTMLElement>) => {
    const selection = window.getSelection();
    if (!selection || selection.isCollapsed || !event.clipboardData) return;
    const payload = chatMarkdownClipboardPayload(selection);
    if (!payload) return;
    event.preventDefault();
    event.clipboardData.setData("text/plain", payload.text);
    const fragment = event.clipboardData.getData(COMPOSER_CONTEXT_CLIPBOARD_MIME);
    event.clipboardData.setData(
      "text/html",
      fragment
        ? encodeComposerContextClipboardHtml(payload.text, fragment, payload.html)
        : payload.html,
    );
  };
  const openChangeRequestLink = useOpenChangeRequestLink(threadRef, pullRequestPanelRef ?? rightPanelRef);
  const openDeferredMarkdownLink = useOpenLink(rightPanelRef);
  // Subscribe so hydrated settings apply before the anchor synchronously decides whether to intercept _blank.
  const linkTargetPreference = useClientSettings((settings) => settings.browserLinkTarget);
  const mathEnabled = useClientSettings((settings) => settings.mathRenderingEnabled);
  // Keyed by the file links found, not the text, so streamed text that adds none keeps the
  // renderer context, and every block reading it, unchanged.
  // A template literal marks the key as a string, so the compiler memoizes the maps on its value.
  const fileLinksKey = `${fileLinkSourcesKey(text, cwd, imageBaseDir)}`;
  const { markdownFileLinkMetaByHref, inlineCodeFileLinkMetaByText, fileLinkParentSuffixByPath } =
    resolveFileLinkSources(fileLinksKey, cwd, imageBaseDir);
  const resolveThreadPullRequest = (
    href: string,
  ): (ThreadPullRequestKey & { readonly url: string }) | null => {
    if (
      threadRef === undefined ||
      readThreadShell(threadRef) === null ||
      !pullRequestLinking.canLink(href)
    )
      return null;
    const parsed = sourceControlClients.parseChangeRequestUrl(href)?.link;
    return parsed === undefined ? null : { ...parsed, url: href };
  };
  const linkedThreadPullRequestFor = (href: string) => {
    if (threadRef === undefined || !pullRequestLinking.isLinked(readThreadShell(threadRef), href))
      return null;
    const parsed = sourceControlClients.parseChangeRequestUrl(href)?.link;
    return parsed === undefined ? null : { ...parsed, url: href };
  };
  const updateThreadPullRequestLink = async (href: string, linked: boolean) => {
    if (threadRef === undefined || (!linked && linkedThreadPullRequestFor(href) === null)) return;
    if (!readEnvironmentScope(threadRef.environmentId, AuthOrchestrationOperateScope)) return;
    await pullRequestLinking.changeLink(threadRef, href, linked);
  };
  const openExternalLinkInPreview = (url: string) => {
    if (!rightPanelRef || !canOperatePreview) {
      return Promise.resolve(
        AsyncResult.failure<void, BrowserPreviewUnavailableError>(
          Cause.fail(
            new BrowserPreviewUnavailableError({
              message: t("threadView.previewUnavailable"),
            }),
          ),
        ),
      );
    }
    return openUrlInPreview({ threadRef: rightPanelRef, url, openPreview }).then((result) => {
      if (result._tag === "Success") recordVisitForThread(rightPanelRef, url);
      else if (!isAtomCommandInterrupted(result)) {
        const error = squashAtomCommandFailure(result);
        if (error instanceof BrowserSettingsReadError) {
          toastManager.add(
            stackedThreadToast({
              type: "error",
              title: t("threadView.browserLinkFailed"),
              description: error.message,
            }),
          );
        }
      }
      return result;
    });
  };
  const openMarkdownFileInPreview = (path: string) => {
    const preparedConnection = rightPanelRef ? readPreparedConnection(rightPanelRef.environmentId) : null;
    if (!rightPanelRef || !canOperatePreview || preparedConnection === null) {
      return Promise.resolve(
        AsyncResult.failure<void, BrowserPreviewUnavailableError>(
          Cause.fail(
            new BrowserPreviewUnavailableError({
              message: t("threadView.environmentOffline"),
            }),
          ),
        ),
      );
    }
    return openFileInPreview({
      threadRef: rightPanelRef,
      filePath: path,
      workspaceRoot: cwd,
      httpBaseUrl: preparedConnection.httpBaseUrl,
      createAssetUrl,
      openPreview,
    });
  };
  const findWorkspaceFileMatch = async (fileLinkMeta: MarkdownFileLinkMeta) => {
    const workspaceRelativePath = fileLinkMeta.workspaceLookupPath;
    if (
      !workspaceRelativePath ||
      !cwd ||
      environmentId === null ||
      !readEnvironmentScope(environmentId, AuthFilesystemReadScope)
    ) {
      return null;
    }
    return findChatFileLinkMatch({
      workspaceRelativePath,
      cwd,
      environmentId,
      threadId: threadRef?.threadId,
      threadProjectId: threadRef ? readThreadShell(threadRef)?.projectId : undefined,
      projects,
      searchProjectEntries,
      getFilesystemMetadata,
    });
  };
  const openFileInPanel = (fileLinkMeta: MarkdownFileLinkMeta, panelPath: string) => {
    if (!filePanelRef) return;
    // Every open supersedes pending lookups, including synchronous opens.
    const isLatestLookup = claimWorkspaceBasenameLookup();
    // The panel reads relative paths from the thread's folder. A pull request body's `cwd` is the
    // checkout of its repository, which can be another folder.
    const shell = readThreadShell(filePanelRef);
    const panelRoot =
      shell?.worktreePath ??
      projects.find(
        (project) => project.environmentId === environmentId && project.id === shell?.projectId,
      )?.workspaceRoot;
    const inPanel = (path: string) =>
      cwd && panelRoot !== undefined && cwd !== panelRoot ? resolveWorkspaceFilePath(path, cwd) : path;
    if (
      fileLinkMeta.workspaceLookupPath === null ||
      !cwd ||
      workspaceLinkLookupQuery(panelPath, cwd) === null
    ) {
      openFileTab(filePanelRef, inPanel(panelPath), fileLinkMeta.line);
      return;
    }
    void openFileAfterLookup({
      panelRef: filePanelRef,
      written: inPanel(panelPath),
      line: fileLinkMeta.line,
      lookup: findWorkspaceFileMatch(fileLinkMeta).then((match) => (match === null ? null : inPanel(match))),
      isLatest: isLatestLookup,
    });
  };
  const fileLinkChip = (
    fileLinkMeta: MarkdownFileLinkMeta,
    copyMarkdown: string,
    mediaSource?: string,
  ) => {
    const resolveHostPath = () =>
      resolveMarkdownFileHostPath({
        meta: fileLinkMeta,
        cwd,
        findWorkspaceMatch: () => findWorkspaceFileMatch(fileLinkMeta),
      });
    const appBundle = isMacOS && fileLinkMeta.filePath.endsWith(".app");
    const canOpenApp =
      appBundle &&
      canUseShellActions &&
      environmentId !== null &&
      remoteOpen.state.mode === "local-exec" &&
      availableEditors.includes("file-manager");
    const appPath =
      appBundle && cwd
        ? resolveWorkspaceFilePath(fileLinkMeta.filePath, cwd)
        : fileLinkMeta.filePath;
    const mediaPath = mediaSource ?? fileLinkMeta.filePath;
    const canPreviewMedia =
      mediaMimeTypeFromExtension(
        fileLinkMeta.basename.slice(fileLinkMeta.basename.lastIndexOf(".")),
      ) !== null;
    const panelPath =
      fileLinkMeta.workspaceRelativePath ??
      (isHostPath(fileLinkMeta.filePath) ? fileLinkMeta.filePath : null);
    return (
      <MarkdownFileLink
        environmentId={environmentId}
        fileActions={fileActions}
        href={fileLinkMeta.targetPath}
        targetPath={fileLinkMeta.targetPath}
        iconPath={fileLinkMeta.filePath}
        appIconPath={appBundle ? appPath : undefined}
        workspaceRelativePath={fileLinkMeta.workspaceRelativePath}
        panelPath={appBundle ? null : panelPath}
        line={fileLinkMeta.line}
        label={fileLinkLabel(
          { ...fileLinkMeta, path: fileLinkMeta.filePath },
          fileLinkParentSuffixByPath,
        )}
        copyMarkdown={copyMarkdown}
        theme={resolvedTheme}
        threadRef={threadRef}
        onOpen={
          canOpenApp
            ? () =>
                openInEditor({
                  environmentId,
                  input: { cwd: appPath, editor: "file-manager" },
                })
            : canUseShellActions && !appBundle
              ? async () =>
                  openInPreferredEditor(
                    markdownFileEditorTarget(fileLinkMeta, await resolveHostPath()),
                  )
              : undefined
        }
        resolveCopyPaths={async () => {
          const hostPath = await resolveHostPath();
          return {
            fullPath: hostPath.absolutePath,
            relativePath:
              workspaceRelativeFilePath(hostPath.absolutePath, cwd) ?? fileLinkMeta.filePath,
          };
        }}
        // Without a panel to open in, the chip is a link only where it can open in an editor.
        onOpenInPanel={filePanelRef ? (path) => openFileInPanel(fileLinkMeta, path) : undefined}
        onOpenMedia={
          threadRef && canPreviewMedia && !(chatIsInPanel && panelPath !== null)
            ? () => openMarkdownMedia(mediaPath, fileLinkMeta.filePath)
            : undefined
        }
        openInEditorMenuLabel={canOpenApp ? t("threadView.openApp") : preferredEditorMenuLabel}
        onReveal={
          canUseShellActions && revealInFileManagerLabel !== undefined
            ? async () => revealFileInFileManager((await resolveHostPath()).absolutePath)
            : undefined
        }
        revealLabel={revealInFileManagerLabel}
        onOpenInBrowser={
          rightPanelRef &&
          canOperatePreview &&
          isPreviewAvailableFor(rightPanelRef.environmentId) &&
          isBrowserPreviewFile(fileLinkMeta.filePath)
            ? () => openMarkdownFileInPreview(fileLinkMeta.filePath)
            : undefined
        }
      />
    );
  };
  const componentState = {
    canOperateHost,
    canOperatePreview,
    cwd,
    diffThemeName,
    environmentId,
    expandMedia,
    fileActions,
    fileLinkChip,
    sourceControlMedia,
    sourceControlMediaRepository,
    renderContextReference,
    headingLevelOffset,
    imageBaseDir,
    workspaceMutationId,
    inlineCodeFileLinkMetaByText,
    inline,
    mathEnabled,
    isStreaming,
    linkTargetPreference,
    markdownFileLinkMetaByHref,
    onTaskListChange,
    onUseArtifactTemplate,
    onRunShellCommand,
    onFixVisual,
    onVisualFollowUp,
    streamingId,
    openChangeRequestLink,
    openDeferredMarkdownLink,
    openExternalLinkInPreview,
    openMarkdownMedia,
    projects,
    linkedThreadPullRequestFor,
    resolveThreadPullRequest,
    resolvedTheme,
    pullRequestsEnabled,
    skills,
    threadRef,
    panelThreadRef: rightPanelRef,
    updateThreadPullRequestLink,
  };
  return {
    componentState,
    handleCopy,
    markdownRef,
    localMediaPreview,
    closeLocalMediaPreview,
  };
}
const ChatMarkdownRendererContext = React.createContext<
  ReturnType<typeof useChatMarkdownState>["componentState"]
>(null!);
// Isolate streamed source text from the renderer context; only offset-based renderers need it.
const ChatMarkdownTextContext = React.createContext("");
const StreamingTailContext = React.createContext(false);
const ChatMarkdownBlockIndexContext = React.createContext(0);
// Where the block starts in the whole message: ids built from offsets stay the same whether the message renders
// whole or split into blocks (a saved live-html visual is found again after a reload).
const ChatMarkdownBlockOffsetContext = React.createContext(0);
// H2-#10: the incomplete-fence check per parsed code node. A finalized message's element tree is cached
// (markdownRenderer.ts) and keeps its HAST nodes, so a remount (thread switch, a row scrolled back) reads the answer
// instead of scanning the fence again; a streamed tail is parsed again per chunk, with new nodes.
const closedFenceByNode = new WeakMap<object, boolean>();
function closedCodeFence(
  node: Parameters<typeof isClosedCodeFence>[0],
  text: string,
  code: string,
): boolean {
  if (node === undefined) return isClosedCodeFence(node, text, code);
  const known = closedFenceByNode.get(node);
  if (known !== undefined) return known;
  const closed = isClosedCodeFence(node, text, code);
  closedFenceByNode.set(node, closed);
  return closed;
}
// A quote card is a block. These say nothing else shares its paragraph or list item on that side.
const LIST_MARKER = String.raw`(?:[-*+]|\d+[.)])[ \t]+`;
const CITATION_LEADS_BLOCK = new RegExp(
  String.raw`(?:(?:^|\n[ \t]*\n)[ \t>]*(?:${LIST_MARKER})?|\n[ \t>]*${LIST_MARKER})$`,
);
const CITATION_ENDS_BLOCK = new RegExp(
  String.raw`^[ \t]*(?:$|\n[ \t]*(?:\n|$)|\n[ \t>]*${LIST_MARKER})`,
);
function markdownHeadingRenderer(level: 1 | 2 | 3 | 4 | 5 | 6) {
  const Tag = `h${level}` as const;
  return function MarkdownHeading({
    node: _node,
    ...props
  }: ComponentProps<typeof Tag> & ReactMarkdownExtraProps) {
    const { headingLevelOffset } = use(ChatMarkdownRendererContext);
    return (
      <Tag
        {...props}
        aria-level={headingLevelOffset > 0 ? Math.min(level + headingLevelOffset, 6) : undefined}
      />
    );
  };
}
const CHAT_MARKDOWN_COMPONENTS = {
  h1: markdownHeadingRenderer(1),
  h2: markdownHeadingRenderer(2),
  h3: markdownHeadingRenderer(3),
  h4: markdownHeadingRenderer(4),
  h5: markdownHeadingRenderer(5),
  h6: markdownHeadingRenderer(6),
  div: function MarkdownDiv({ node, children, ...props }) {
    const { onUseArtifactTemplate } = use(ChatMarkdownRendererContext);
    const artifactTemplate = artifactTemplateFromHastProperties(node?.properties);
    if (artifactTemplate) {
      return (
        <CodexArtifactTemplateCard template={artifactTemplate} onUse={onUseArtifactTemplate} />
      );
    }
    return <div {...props}>{children}</div>;
  },
  p: function MarkdownParagraph({ node, children, ...props }) {
    const { skills, panelThreadRef } = use(ChatMarkdownRendererContext);
    const source = use(ChatMarkdownTextContext);
    const reveal = use(StreamingTailContext);
    const [selectionHeld, setSelectionHeld] = React.useState(false);
    const rendered = renderSkillInlineMarkdownChildren(children, skills, panelThreadRef);
    // Only the streaming tail (or a selection it still holds) can fade words; a finalized paragraph skips the check.
    const plain = (reveal || selectionHeld) && node?.children.length === 1 && node.children[0]?.type === "text" &&
      typeof children === "string" && rendered === children && source.trim() === children;
    return <p {...props}>{plain ? <StreamingWordReveal text={children} active={reveal} onSelectionHoldChange={setSelectionHeld} /> : rendered}</p>;
  },
  blockquote: function MarkdownBlockquote({ node: _node, children, ...props }) {
    const t = useWebT();
    const alertKind = String((props as Record<string, unknown>)["data-alert"] ?? "");
    const alert = GITHUB_ALERT_PRESENTATIONS[alertKind];
    if (!alert) {
      return <blockquote {...props}>{children}</blockquote>;
    }
    return (
      <div
        role="note"
        data-markdown-alert={alertKind}
        dir={props.dir}
        className={cn(
          "my-2 rounded-lg border-[length:var(--hairline-width,1px)] px-3.5 py-2.5",
          alert.surfaceClassName,
        )}
      >
        <p
          data-thread-find-ignore="true"
          data-markdown-alert-label=""
          className={cn("mb-1 flex items-center gap-1.5 font-semibold", alert.titleClassName)}
        >
          <alert.Icon aria-hidden className="size-3.5 shrink-0" />
          {t(alert.labelKey)}
        </p>
        {children}
      </div>
    );
  },
  ol: function MarkdownOrderedList({ node, start, style, ...props }) {
    const itemValues =
      node?.children?.flatMap((child) =>
        child.type === "element" && child.tagName === "li" ? [child.properties.value] : [],
      ) ?? [];
    const gutterStyle = orderedListGutterStyle(itemValues, start);
    return (
      <ol {...props} start={start} style={gutterStyle ? { ...style, ...gutterStyle } : style} />
    );
  },
  li: function MarkdownListItem({ node, children, ...props }) {
    const { skills, panelThreadRef } = use(ChatMarkdownRendererContext);
    // Resolve checkbox markers by offset to avoid rerendering list items on every streamed token.
    const isTaskItem = String(props.className ?? "").includes("task-list-item");
    return (
      <li {...props} data-list-item-offset={isTaskItem ? node?.position?.start.offset : undefined}>
        {renderSkillInlineMarkdownChildren(children, skills, panelThreadRef)}
      </li>
    );
  },
  input: function MarkdownInput({ node: _node, type, checked, disabled: _disabled, ...props }) {
    const t = useWebT();
    const taskState = (props as Record<string, unknown>)["data-task-state"];
    if (type === "checkbox" && taskState === "in-progress") {
      return (
        <span
          role="checkbox"
          aria-checked="mixed"
          aria-disabled="true"
          aria-label={t("threadView.taskInProgress")}
          data-markdown-task-in-progress=""
          className="chat-markdown-task-in-progress"
        >
          <svg
            aria-hidden="true"
            viewBox="0 0 14 14"
            fill="none"
            className="size-3.5"
          >
            <path
              d="M3.5 7h7"
              stroke="currentColor"
              strokeWidth="1.75"
              strokeLinecap="round"
            />
          </svg>
        </span>
      );
    }
    const { onTaskListChange } = use(ChatMarkdownRendererContext);
    const text = use(ChatMarkdownTextContext);
    const blockIndex = use(ChatMarkdownBlockIndexContext);
    if (type !== "checkbox" || !onTaskListChange) {
      return (
        <input
          {...props}
          type={type}
          checked={type === "checkbox" ? checked === true : checked}
          disabled={_disabled}
          readOnly={type === "checkbox"}
        />
      );
    }
    return (
      <input
        {...props}
        type="checkbox"
        name="markdown-task"
        aria-label={t("threadView.toggleTask")}
        checked={checked === true}
        onChange={(event) => {
          const listItemStart = Number(event.currentTarget.closest("li")?.dataset.listItemOffset);
          if (!Number.isSafeInteger(listItemStart)) return;
          const markerOffset = taskListMarkerOffset(text, listItemStart);
          if (markerOffset === null) return;
          onTaskListChange({ markerOffset, checked: event.currentTarget.checked });
        }}
      />
    );
  },
  a: function MarkdownAnchor({ node, href, children, title: _title, ...props }) {
    const {
      canOperateHost,
      canOperatePreview,
      cwd,
      environmentId,
      imageBaseDir,
      markdownFileLinkMetaByHref,
      threadRef,
      panelThreadRef,
      openMarkdownMedia,
      openChangeRequestLink,
      openDeferredMarkdownLink,
      linkTargetPreference,
      openExternalLinkInPreview,
      projects,
      linkedThreadPullRequestFor,
      resolveThreadPullRequest,
      pullRequestsEnabled,
      updateThreadPullRequestLink,
      fileLinkChip,
      renderContextReference,
    } = use(ChatMarkdownRendererContext);
    const text = use(ChatMarkdownTextContext);
    const blockIndex = use(ChatMarkdownBlockIndexContext);
    const citation = href ? parseAssistantCitationHref(href) : null;
    const before = node?.position?.start.offset;
    const after = node?.position?.end.offset;
    const leading = before !== undefined && CITATION_LEADS_BLOCK.test(text.slice(0, before));
    const trailing = after !== undefined && CITATION_ENDS_BLOCK.test(text.slice(after));
    if (citation) {
      return <AssistantCitationEmbed citation={citation} leading={leading} trailing={trailing} />;
    }
    const linkedThreadId = href ? parseThreadLinkHref(href) : null;
    if (linkedThreadId) {
      const label = hastPlainTextDeep(node) || linkedThreadId;
      return environmentId ? (
        <MarkdownThreadLink
          environmentId={environmentId}
          threadId={linkedThreadId}
          label={label}
          markdown={text}
        />
      ) : (
        <span>{label}</span>
      );
    }
    const contextReference = href ? parseComposerContextHref(href) : null;
    const artifactLink = href ? parseArtifactLinkHref(href) : null;
    if (artifactLink) return <MarkdownArtifactLink link={artifactLink} label={hastPlainTextDeep(node)} threadRef={threadRef} />;
    if (contextReference) {
      const label = hastPlainTextDeep(node) || contextReference.contextId;
      return renderContextReference ? (
        renderContextReference({ ...contextReference, label, leading, trailing })
      ) : (
        <span>{label}</span>
      );
    }
    const normalizedHref = href ? normalizeMarkdownLinkHrefKey(href) : "";
    const fileLinkMeta = normalizedHref
      ? (markdownFileLinkMetaByHref.get(normalizedHref) ??
        resolveMarkdownFileLinkMeta(normalizedHref, cwd, imageBaseDir ?? cwd))
      : null;
    if (!fileLinkMeta) {
      const faviconHost = resolveExternalWebLinkHost(href);
      const hasText = hastHasText(node);
      const pullRequestAutolink = String(
        (props as Record<string, unknown>)["data-pull-request-autolink"] ?? "",
      );
      const pullRequestCopy =
        pullRequestAutolink === "commit"
          ? /\/commit\/([0-9a-f]{7,40})$/iu.exec(href ?? "")?.[1]
          : pullRequestAutolink === "reference" || pullRequestAutolink === "mention"
            ? plainHastText(node)
            : undefined;
      const isPullRequestAutolink = pullRequestCopy !== undefined;
      const confirmBeforeOpen = pullRequestAutolink === "reference";
      const pullRequestCandidateUrl =
        confirmBeforeOpen && href
          ? sourceControlClients.changeRequestUrlFromReferenceAutolink(href)
          : href;
      const pullRequestPreviewTarget = pullRequestCandidateUrl
        ? resolvePullRequestPreviewTarget({
            environmentId,
            projects,
            pullRequestsEnabled,
            url: pullRequestCandidateUrl,
          })
        : null;
      const issuePreviewTarget = href && pullRequestsEnabled
        ? resolveIssuePreviewTarget(href, projects, environmentId)
        : null;
      const isSameDocumentLink = href?.startsWith("#") ?? false;
      const onClick = props.onClick;
      const hasPreview =
        canOperatePreview && Boolean(threadRef && isPreviewAvailableFor(threadRef.environmentId));
      // Asked on the click: a window without this thread's panel has no browser tab to show the page in.
      const canOpenInPreview = () =>
        hasPreview && threadRef !== undefined && canShowRightPanel(panelThreadRef ?? threadRef);
      const linkChildren = <MarkdownLinkContext value>{children}</MarkdownLinkContext>;
      const link = (
        <a
          {...props}
          className={cn(props.className, pullRequestAutolink === "commit" && "font-mono")}
          data-markdown-copy={pullRequestCopy}
          data-markdown-image-link={!hasText || undefined}
          draggable={false}
          href={href}
          target={isSameDocumentLink ? undefined : "_blank"}
          rel={isSameDocumentLink ? undefined : "noopener noreferrer"}
          onClick={(event) => {
            onClick?.(event);
            if (isSelectionClick(event)) {
              event.preventDefault();
              event.stopPropagation();
              return;
            }
            if (isSameDocumentLink && href) {
              handleMarkdownFragmentClick(event, href);
              return;
            }
            if (
              href &&
              faviconHost !== null &&
              mediaKindFromPath(href) !== null &&
              mediaKindFromPath(href) !== "audio" &&
              !event.defaultPrevented &&
              !event.metaKey &&
              !event.ctrlKey &&
              !event.shiftKey &&
              !event.altKey
            ) {
              event.preventDefault();
              event.stopPropagation();
              openMarkdownMedia(
                href,
                undefined,
                event.target instanceof HTMLImageElement
                  ? event.target
                  : event.currentTarget.querySelector("img"),
              );
              return;
            }
            if (
              !href ||
              openChangeRequestLink(event, href, undefined, environmentId ?? undefined)
            ) {
              return;
            }
            if (event.defaultPrevented) return;
            if (
              resolveLinkTarget({
                url: href,
                event,
                preference: linkTargetPreference,
                canOpenInApp: canOpenInPreview(),
              }) !== "app"
            ) {
              // Open desktop Alt-clicks, editor links, and remote loopback links over the bridge.
              if (markdownLinkNeedsExternalBridge(environmentId, href, event.altKey)) {
                event.preventDefault();
                event.stopPropagation();
                openMarkdownLinkInSystemBrowser(environmentId, href);
              }
              return;
            }
            event.preventDefault();
            event.stopPropagation();
            void openExternalLinkInPreview(href).then((result) => {
              if (result._tag === "Success" || isAtomCommandInterrupted(result)) return;
              reportMarkdownActionFailure(
                { operation: "open-link-in-preview", target: href },
                result.cause,
              );
              if (squashAtomCommandFailure(result) instanceof BrowserSettingsReadError) return;
              openMarkdownLinkInSystemBrowser(environmentId, href);
            });
          }}
          onAuxClick={(event) => {
            props.onAuxClick?.(event);
            handleMarkdownLinkAuxClick(event, environmentId, href);
          }}
          onKeyDown={(event) => {
            if (href && faviconHost) openContextMenuFromKeyboard(event);
          }}
          onContextMenu={(event) => {
            if (!href || !faviconHost) return;
            const showContextMenu = contextMenuForEvent(event);
            if (!showContextMenu) return;
            event.preventDefault();
            event.stopPropagation();
            const threadLinkAction = !canOperateHost
              ? undefined
              : linkedThreadPullRequestFor(href) !== null
                ? "unlink-from-thread"
                : resolveThreadPullRequest(href) === null
                  ? undefined
                  : "link-to-thread";
            void showExternalLinkContextMenu({
              href,
              canOpenInPreview: canOpenInPreview(),
              threadLinkAction,
              position: { x: event.clientX, y: event.clientY },
              showContextMenu,
              openInPreview: async (target) => {
                const result = await openExternalLinkInPreview(target);
                if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
                  reportMarkdownActionFailure(
                    { operation: "open-link-in-preview", target },
                    result.cause,
                  );
                }
              },
              openExternal: (target) => openMarkdownLinkExternally(environmentId, target),
              copyLink: (target) => writeTextToClipboard(target, "link"),
              updateThreadLink: updateThreadPullRequestLink,
              reportFailure: (operation, cause) => {
                if (operation === "open-link-external")
                  reportMarkdownExternalOpenFailure(href, cause);
                else reportMarkdownActionFailure({ operation, target: href }, cause);
                if (
                  operation === "link-pull-request-to-thread" ||
                  operation === "unlink-pull-request-from-thread"
                ) {
                  toastManager.add(
                    stackedThreadToast({
                      type: "error",
                      title:
                        operation === "link-pull-request-to-thread"
                          ? webT("threadView.linkPrFailed")
                          : webT("threadView.unlinkPrFailed"),
                      description: cause instanceof Error ? cause.message : webT("threadView.requestFailed"),
                    }),
                  );
                }
              },
            });
          }}
        >
          {faviconHost && hasText && !isPullRequestAutolink ? (
            <MarkdownExternalLinkContent host={faviconHost} plainText={plainHastText(node)}>
              {linkChildren}
            </MarkdownExternalLinkContent>
          ) : (
            linkChildren
          )}
        </a>
      );
      const openInPreview = hasPreview ? openExternalLinkInPreview : undefined;
      const withPage = (element: ReactNode) =>
        withLinkedImagePage(element, { node, environmentId, openInPreview });
      if (!faviconHost || !href) {
        return withPage(link);
      }
      if (issuePreviewTarget !== null) {
        return withPage(<IssueLinkPreview link={link} originalUrl={href} target={issuePreviewTarget} cwd={cwd} threadId={threadRef?.threadId} />);
      }
      if (pullRequestPreviewTarget !== null) {
        return withPage(
          <PullRequestLinkPreview
            link={link}
            originalUrl={href}
            target={pullRequestPreviewTarget}
            confirmBeforeOpen={confirmBeforeOpen}
            onOpenPullRequest={(targetUrl) =>
              openChangeRequestLink(
                {
                  metaKey: false,
                  ctrlKey: false,
                  preventDefault: () => undefined,
                  stopPropagation: () => undefined,
                },
                targetUrl,
                undefined,
                environmentId ?? undefined,
              )
            }
            onOpenFallback={openDeferredMarkdownLink}
          />,
        );
      }
      return withPage(
        <Tooltip>
          <TooltipTrigger render={link} />
          <TooltipPopup side="top">{href}</TooltipPopup>
        </Tooltip>,
      );
    }
    const label = nodeToPlainText(children);
    const start = node?.position?.start.offset;
    const end = node?.position?.end.offset;
    const source = start !== undefined && end !== undefined ? text.slice(start, end) : "";
    const copyMarkdown =
      source.startsWith("[") && source.includes("](")
        ? source
        : `[${(label || fileLinkMeta.basename).replace(/[\\[\]]/g, "\\$&")}](${normalizedHref})`;
    const chip = fileLinkChip(fileLinkMeta, copyMarkdown, normalizedHref);
    const hasImage = hastHasImage(node);
    return isMarkdownFileLinkLabel(label, normalizedHref) && !hasImage ? (
      chip
    ) : (
      <span data-markdown-copy={copyMarkdown}>
        {children} {chip}
      </span>
    );
  },
  code: function MarkdownCode({ node, children, className, ...props }) {
    const { cwd, imageBaseDir, inlineCodeFileLinkMetaByText, fileLinkChip, mathEnabled, inline } =
      use(ChatMarkdownRendererContext);
    const math = mathEnabled ? mathKind(className) : null;
    if (math) {
      return (
        <MarkdownMath
          tex={nodeToPlainText(children)}
          display={math === "display"}
          focusable={!inline}
        />
      );
    }
    if (node?.properties?.dataInlineCode != null) {
      const codeText = nodeToPlainText(children);
      const fileLinkMeta =
        inlineCodeFileLinkMetaByText.get(codeText.trim()) ??
        resolveInlineCodeFileLinkMeta(codeText, cwd, imageBaseDir ?? cwd);
      if (fileLinkMeta) {
        return fileLinkChip(
          fileLinkMeta,
          `\`${codeText}\``,
          inlineCodeFilePathCandidate(codeText) ?? codeText.trim(),
        );
      }
      return (
        <code {...props} className={className} onDoubleClick={selectInlineCode}>
          {children}
        </code>
      );
    }
    return (
      <code {...props} className={className}>
        {children}
      </code>
    );
  },
  img: function MarkdownImage({ node, title, src, alt, ...props }) {
    const t = useWebT();
    const {
      expandMedia,
      canOperatePreview,
      cwd,
      environmentId,
      openExternalLinkInPreview,
      sourceControlMedia,
      sourceControlMediaRepository,
      imageBaseDir,
      threadRef,
      panelThreadRef,
      workspaceMutationId,
      renderContextReference,
      fileLinkChip,
      resolvedTheme,
    } = use(ChatMarkdownRendererContext);
    const imageExpand = use(MarkdownLinkContext) ? undefined : expandMedia;
    const inTableCell = use(MarkdownTableCellContext);
    const contextReference = typeof src === "string" ? parseComposerContextHref(src) : null;
    if (contextReference) {
      const label = alt || contextReference.contextId;
      return renderContextReference ? (
        renderContextReference({ ...contextReference, label })
      ) : (
        <span>{label}</span>
      );
    }
    // A `<picture>`'s source for this theme, resolved like any other image.
    const themeSrc = node?.properties?.[resolvedTheme === "dark" ? "dataDarkSrc" : "dataLightSrc"];
    const localSrc = typeof themeSrc === "string" ? undefined : node?.properties?.dataLocalSrc;
    const markdownTitle = node?.properties?.dataMarkdownTitle;
    const standalone = node?.properties?.dataStandalone === true && !inTableCell;
    const authoredSrc =
      typeof themeSrc === "string" ? themeSrc : typeof localSrc === "string" ? localSrc : src;
    const authoredTitle = typeof markdownTitle === "string" ? markdownTitle : title;
    const srcString =
      typeof authoredSrc === "string" ? normalizeMarkdownLinkDestination(authoredSrc) : "";
    const classifiedSrc =
      typeof localSrc === "string" ? srcString.replaceAll("\\", "/") : srcString;
    const altText = alt ?? "";
    const copyMarkdown = markdownImageCopy(altText, srcString, authoredTitle);
    const { className, style: _style, width, height, ...imageProps } = props;
    const authoredSizeStyle = authoredImageSizeStyle(width, height);
    const imageSource = classifyMarkdownImageSource(classifiedSrc, imageBaseDir ?? cwd);
    const mediaKind = mediaKindFromPath(classifiedSrc);
    if (mediaKind === "audio") {
      const filePath = imageSource._tag === "WorkspaceFile" ? imageSource.path : null;
      const name =
        (filePath ?? classifiedSrc.split(/[?#]/, 1)[0] ?? "").split(/[\\/]/).at(-1) ||
        altText ||
        t("threadView.audio");
      if (imageSource._tag !== "Direct" && !(filePath && threadRef)) {
        return <ChatMarkdownImageFallback alt={altText} copyMarkdown={copyMarkdown} kind="audio" />;
      }
      return (
        <InlineAudioPreview
          key={classifiedSrc}
          name={name}
          copyMarkdown={copyMarkdown}
          {...(filePath && threadRef
            ? {
                environmentId: threadRef.environmentId,
                resource: {
                  _tag: "media-file" as const,
                  threadId: threadRef.threadId,
                  path: filePath,
                  ...(imageSource._tag === "WorkspaceFile" &&
                  imageSource.relative &&
                  workspaceRelativeFilePath(filePath, cwd) !== null
                    ? { hostOnly: true as const }
                    : {}),
                },
                onOpen: () => openFileTab(panelThreadRef ?? threadRef, filePath),
              }
            : imageSource._tag === "Direct"
              ? { src: resolveProtocolRelativeMediaUrl(imageSource.uri) }
              : {})}
        />
      );
    }
    if (mediaKind === null && imageSource._tag === "WorkspaceFile") {
      const fileLinkMeta = resolveMarkdownFileLinkMeta(srcString, cwd, imageBaseDir ?? cwd);
      if (fileLinkMeta) return fileLinkChip(fileLinkMeta, copyMarkdown, srcString);
    }
    const kind = mediaKind ?? "image";
    const directUri = imageSource._tag === "Direct" ? imageSource.uri : null;
    const hostMediaUrl =
      directUri === null
        ? null
        : (sourceControlClients.mediaUrl(resolveProtocolRelativeMediaUrl(directUri))?.fetchUrl ??
          null);
    if (
      sourceControlMedia &&
      cwd !== undefined &&
      environmentId !== null &&
      directUri !== null &&
      hostMediaUrl !== null
    ) {
      return (
        <ChatMarkdownAssetImage
          environmentId={environmentId}
          resource={{
            _tag: SOURCE_CONTROL_MEDIA_ASSET,
            cwd,
            url: hostMediaUrl,
            ...(sourceControlMediaRepository ? { repository: sourceControlMediaRepository } : {}),
          }}
          alt={altText}
          kind={kind}
          copyMarkdown={copyMarkdown}
          standalone={standalone}
          inTableCell={inTableCell}
          className={className}
          style={authoredSizeStyle}
          imageProps={imageProps}
          srcFragment={markdownImageSourceFragment(classifiedSrc)}
          originalUrl={resolveProtocolRelativeMediaUrl(directUri)}
          framed={false}
          fallbackSrc={hostMediaUrl}
          onImageExpand={imageExpand}
        />
      );
    }
    if (imageSource._tag === "Direct") {
      const canPreview =
        canOperatePreview && threadRef && isPreviewAvailableFor(threadRef.environmentId);
      return (
        <ChatMarkdownDirectMedia
          environmentId={environmentId}
          uri={imageSource.uri}
          kind={kind}
          alt={altText}
          copyMarkdown={copyMarkdown}
          standalone={standalone}
          inTableCell={inTableCell}
          className={className}
          style={authoredSizeStyle}
          imageProps={imageProps}
          onImageExpand={imageExpand}
          openInPreview={canPreview ? openExternalLinkInPreview : undefined}
        />
      );
    }
    if (imageSource._tag === "WorkspaceFile" && threadRef) {
      return (
        <ChatMarkdownAssetImage
          environmentId={threadRef.environmentId}
          resource={{
            _tag: "media-file",
            threadId: threadRef.threadId,
            path: imageSource.path,
            ...(imageSource.relative && workspaceRelativeFilePath(imageSource.path, cwd) !== null
              ? { hostOnly: true as const }
              : {}),
          }}
          alt={altText}
          kind={kind}
          copyMarkdown={copyMarkdown}
          srcFragment={markdownImageSourceFragment(classifiedSrc)}
          standalone={standalone}
          inTableCell={inTableCell}
          style={authoredSizeStyle}
          workspaceRoot={cwd}
          workspaceMutationId={workspaceMutationId}
          onImageExpand={imageExpand}
        />
      );
    }
    return (
      <ChatMarkdownImageFallback
        alt={altText}
        copyMarkdown={copyMarkdown}
        kind={kind}
        inTableCell={inTableCell}
      />
    );
  },
  table: function MarkdownTableRenderer({ node: _node, ...props }) {
    return <MarkdownTable {...props} />;
  },
  td: function MarkdownTableCell({ node: _node, children, ...props }) {
    return (
      <td {...props}>
        <MarkdownTableCellContext value={true}>{children}</MarkdownTableCellContext>
      </td>
    );
  },
  th: function MarkdownTableHeaderCell({ node: _node, children, ...props }) {
    return (
      <th {...props}>
        <MarkdownTableCellContext value={true}>{children}</MarkdownTableCellContext>
      </th>
    );
  },
  details: function MarkdownDetailsRenderer({ node: _node, children, open: detailsOpen, dir }) {
    return (
      <MarkdownDetails open={detailsOpen} dir={dir}>
        {children}
      </MarkdownDetails>
    );
  },
  pre: function MarkdownPre({ node, children, ...props }) {
    const {
      canOperateHost,
      fileActions,
      resolvedTheme,
      diffThemeName,
      expandMedia,
      isStreaming,
      onRunShellCommand,
      onFixVisual,
      onVisualFollowUp,
      streamingId,
      threadRef,
      panelThreadRef,
      inline,
      mathEnabled,
    } = use(ChatMarkdownRendererContext);
    const text = use(ChatMarkdownTextContext);
    const blockIndex = use(ChatMarkdownBlockIndexContext);
    const blockOffset = use(ChatMarkdownBlockOffsetContext);
    const visualScopeFromContext = use(ChatMarkdownVisualScopeContext);
    const codeBlock = extractCodeBlock(children);
    if (!codeBlock) {
      return <pre {...props}>{children}</pre>;
    }
    const language = extractFenceLanguage(codeBlock.className);
    if (
      mathEnabled &&
      language === "math" &&
      (!isStreaming ||
        mathKind(codeBlock.className) === "display" ||
        closedCodeFence(node, text, codeBlock.code))
    ) {
      return <MarkdownMath tex={codeBlock.code} display focusable={!inline} />;
    }
    const fenceMeta = extractPreCodeMeta(node);
    const fenceTitle = extractFenceTitle(fenceMeta);
    const highlightedCode = (
      <RenderErrorBoundary
        resetKeys={[codeBlock.code, language, diffThemeName, isStreaming]}
        fallback={<pre {...props}>{children}</pre>}
      >
        <Suspense
          fallback={
            <pre {...props} className="invisible" aria-hidden>
              {children}
            </pre>
          }
        >
          <SuspenseShikiCodeBlock
            className={codeBlock.className}
            code={codeBlock.code}
            themeName={diffThemeName}
            isStreaming={isStreaming}
          />
        </Suspense>
      </RenderErrorBoundary>
    );
    const languageLower = language.toLowerCase();
    if (languageLower === "chart-json" && !inline) {
      const isFinal = !isStreaming || closedCodeFence(node, text, codeBlock.code);
      return (
        <RenderErrorBoundary resetKeys={[codeBlock.code, isFinal]} fallback={highlightedCode}>
          <DeferredChartJsonCard
            code={codeBlock.code}
            isFinal={isFinal}
            title={fenceTitle ?? undefined}
            fallback={highlightedCode}
          />
        </RenderErrorBoundary>
      );
    }
    if ((languageLower === "genui" || languageLower === "interactive-card") && !inline) {
      const isFinal = !isStreaming || closedCodeFence(node, text, codeBlock.code);
      return (
        <RenderErrorBoundary resetKeys={[codeBlock.code, isFinal]} fallback={highlightedCode}>
          <Suspense fallback={highlightedCode}>
            <LazyGenUiCardHost
              code={codeBlock.code}
              isFinal={isFinal}
              title={fenceTitle ?? undefined}
              canOperateHost={canOperateHost}
              canOpenFiles={fileActions !== false && panelThreadRef !== undefined}
              onFollowUp={
                onVisualFollowUp
                  ? (prompt) => onVisualFollowUp({ prompt, title: fenceTitle ?? undefined })
                  : undefined
              }
              onOpenFile={(relativePath, line) => {
                if (!panelThreadRef) return;
                openFileTab(panelThreadRef, relativePath, line);
              }}
              fallback={highlightedCode}
            />
          </Suspense>
        </RenderErrorBoundary>
      );
    }
    if (languageLower === "live-html" && !inline) {
      const { mode, title, compact } = parseLiveVisualFenceMeta(fenceMeta);
      const isFinal = !isStreaming || closedCodeFence(node, text, codeBlock.code);
      // Offsets in the whole message, so a split message (streaming) and a whole one give a visual the same id.
      const offset = blockOffset + (node?.position?.start.offset ?? 0);
      const parsedOrdinal = node?.properties?.["data-live-html-ordinal"];
      const visualOrdinal = typeof parsedOrdinal === "string" ? parsedOrdinal : String(offset);
      const visualScope = streamingId === undefined ? visualScopeFromContext : undefined;
      const visualId =
        streamingId !== undefined
          ? `live-html:${streamingId}:0:${offset}`
          : visualScope !== undefined
            ? `live-html:${visualScope}:${blockIndex}:f${visualOrdinal}`
            : `live-html:${threadRef?.threadId ?? "inline"}:0:${offset}`;
      return (
        <RenderErrorBoundary
          resetKeys={[visualId, isFinal]}
          fallback={highlightedCode}
        >
          <DeferredLiveVisualFrame
            id={visualId}
            html={codeBlock.code}
            isFinal={isFinal}
            mode={mode}
            compact={compact}
            title={title ?? fenceTitle ?? undefined}
            threadRef={threadRef}
            onFixVisual={onFixVisual}
            onFollowUp={onVisualFollowUp}
          />
        </RenderErrorBoundary>
      );
    }
    if (language === "mermaid") {
      return (
        <MarkdownMermaidCodeBlock
          code={codeBlock.code}
          fenceTitle={fenceTitle}
          theme={resolvedTheme}
          isStreaming={isStreaming && !closedCodeFence(node, text, codeBlock.code)}
          onExpand={(src) => expandMedia({ images: [{ src, name: webT("artifacts.kind.mermaid") }], index: 0 })}
        >
          {highlightedCode}
        </MarkdownMermaidCodeBlock>
      );
    }
    return (
      <MarkdownCodeBlock
        code={codeBlock.code}
        language={language}
        fenceTitle={fenceTitle}
        theme={resolvedTheme}
        onRunShellCommand={
          onRunShellCommand && !isStreaming && closedCodeFence(node, text, codeBlock.code)
            ? onRunShellCommand
            : undefined
        }
        isStreaming={isStreaming}
      >
        {highlightedCode}
      </MarkdownCodeBlock>
    );
  },
} satisfies Components;
const REMARK_MATH: Pluggable = [remarkMath, { singleDollarTextMath: true }];
// Shared lists, so every message with the same options shares a processor and its cache.
const CHAT_MARKDOWN_REMARK_PLUGIN_SETS = {
  plain: CHAT_MARKDOWN_REMARK_PLUGINS,
  breaks: CHAT_MARKDOWN_REMARK_PLUGINS_WITH_BREAKS,
  math: [REMARK_MATH, ...CHAT_MARKDOWN_REMARK_PLUGINS],
  mathBreaks: [REMARK_MATH, ...CHAT_MARKDOWN_REMARK_PLUGINS_WITH_BREAKS],
} satisfies Record<string, PluggableList>;
// One combined list per pair, so a stable extra list shares a renderer and its parse cache.
const INSIGHT_REMARK_PLUGINS: PluggableList = [remarkAssistantInsights];
const markdownRenderers = new WeakMap<
  PluggableList,
  WeakMap<PluggableList, ReturnType<typeof createMarkdownRenderer>>
>();
function markdownRenderer(remarkPlugins: PluggableList, rehypePlugins: PluggableList) {
  let byRehype = markdownRenderers.get(remarkPlugins);
  if (!byRehype) markdownRenderers.set(remarkPlugins, (byRehype = new WeakMap()));
  let renderer = byRehype.get(rehypePlugins);
  if (!renderer) {
    renderer = createMarkdownRenderer({
      remarkPlugins,
      rehypePlugins,
      components: CHAT_MARKDOWN_COMPONENTS,
      urlTransform: markdownUrlTransform,
    });
    byRehype.set(rehypePlugins, renderer);
  }
  return renderer;
}
const PREWARM_MARKDOWN = [
  "## Prewarm",
  "A **short** answer with `inline code`, a [link](https://example.com) and a list:",
  "- one\n- two",
  "```ts\nconst prewarm = 1;\n```",
].join("\n\n");
/**
 * PRD Part 5-02 §2.6 (H2-#10): parses a small answer with the plugin set an assistant answer uses (line breaks, and
 * math when it is on) through the shared renderer, and creates the shared syntax highlighter, once, in idle time after
 * the first frame (markdownPrewarm.ts), so the first thread opened does not pay their start-up. The sample's element is
 * not cached. The highlighter holds no lease: the P14-6 reclaim still frees it when nothing uses it for 30 s.
 */
export async function prewarmChatMarkdown(): Promise<void> {
  const plugins = CHAT_MARKDOWN_REMARK_PLUGIN_SETS[getClientSettings().mathRenderingEnabled ? "mathBreaks" : "breaks"];
  markdownRenderer(plugins, CHAT_MARKDOWN_RENDER_REHYPE_PLUGINS)(PREWARM_MARKDOWN);
  // A chunk that did not load is asked for again by the first message that needs it.
  await loadMarkdownHtmlParser().catch(() => undefined);
  const highlighter = await getSyntaxHighlighterPromise("typescript");
  highlighter.codeToHtml("const prewarm = 1;", { lang: "typescript", theme: resolveDiffThemeName("dark") });
}
const MarkdownSource = memo(function MarkdownSource({
  text,
  remarkPlugins,
  rehypePlugins,
  shared,
  cache,
}: MarkdownSourceProps) {
  // Per-instance plugins, such as the incremental parser, set up their state on every render.
  const render = shared
    ? markdownRenderer(remarkPlugins, rehypePlugins)
    : createMarkdownRenderer({
        remarkPlugins,
        rehypePlugins,
        components: CHAT_MARKDOWN_COMPONENTS,
        urlTransform: markdownUrlTransform,
      });
  const parser = useMarkdownHtmlParserState();
  const element = renderMarkdownWithParser(render, text, parser);
  // oxlint-disable-next-line goat/react-effect-budget -- Cache only after React commits the render.
  useEffect(() => {
    if (shared && cache) return render.retain(text, element);
    // The streaming tail changed on screen: a motion delta, so ambient motion does not rest mid-answer.
    markMotionDelta();
    return undefined;
  }, [render, text, element, shared, cache]);
  return <ChatMarkdownTextContext value={text}>{element}</ChatMarkdownTextContext>;
}, sameMarkdownSource);
function ChatMarkdown({
  text: sourceText,
  className,
  inline = false,
  lineBreaks = false,
  parseRawHtml = true,
  extraRemarkPlugins = EMPTY_REMARK_PLUGINS,
  renderInsights = false,
  revealStreamingTail = false,
  visualScopeKey,
  ...props
}: ChatMarkdownProps) {
  // A mark still being written shows its label; its syntax never flickers through.
  const text = props.isStreaming === true ? holdBackIncompleteMark(sourceText) : sourceText;
  const { componentState, handleCopy, markdownRef, localMediaPreview, closeLocalMediaPreview } =
    useChatMarkdownState({ text, inline, ...props });
  const hasInsights = renderInsights && text.includes("★ Insight");
  const shouldFadeStreaming = useShouldFadeStreaming(text, props.isStreaming, props.streamingId);
  // RENDER-STABILITY-01: keep split MarkdownSource blocks mounted with stable keys across
  // stream completion (isStreaming true -> false) and non-retroactive tail syntax so messages
  // never collapse N -> 1 and flash/remount.
  const [streamSession, setStreamSession] = useState<{
    readonly streamingId: string | undefined;
    readonly active: boolean;
    readonly finishedBlocks: readonly string[];
  }>(() => ({
    streamingId: props.streamingId,
    // H2-#10: a reply that streamed earlier in this session mounts again (thread switch, scroll back) with the
    // blocks its stream parsed and cached, instead of parsing its whole text again.
    active: props.isStreaming === true || streamedThisSession(props.streamingId),
    finishedBlocks: EMPTY_FINISHED_MARKDOWN_BLOCKS,
  }));
  const sameStreamSession = streamSession.streamingId === props.streamingId;
  const keepSplitBlocks = props.isStreaming === true || (sameStreamSession && streamSession.active);
  const priorFinishedBlocks = sameStreamSession
    ? streamSession.finishedBlocks
    : EMPTY_FINISHED_MARKDOWN_BLOCKS;
  // Streaming re-renders only the last block; offsets for task edits need the whole text.
  const splitResult =
    keepSplitBlocks &&
    !inline &&
    extraRemarkPlugins.length === 0 &&
    !props.onTaskListChange
      ? splitStreamingMarkdownBlocks(text, priorFinishedBlocks)
      : null;
  const streamingBlocks = splitResult?.blocks ?? null;
  const nextFinishedBlocks = splitResult?.finishedBlocks ?? EMPTY_FINISHED_MARKDOWN_BLOCKS;
  const nextSessionActive = sameStreamSession
    ? streamSession.active || props.isStreaming === true
    : props.isStreaming === true || streamedThisSession(props.streamingId);
  if (
    !sameStreamSession ||
    streamSession.active !== nextSessionActive ||
    streamSession.finishedBlocks !== nextFinishedBlocks
  ) {
    setStreamSession({
      streamingId: props.streamingId,
      active: nextSessionActive,
      finishedBlocks: nextFinishedBlocks,
    });
  }
  const incrementalParsing =
    props.isStreaming === true &&
    !hasInsights &&
    streamingBlocks === null &&
    extraRemarkPlugins.length === 0;
  const Root = inline ? "span" : "div";
  const bindMarkdownRef = (node: HTMLElement | null) => {
    markdownRef.current = node;
  };
  const sharedRemarkPlugins =
    CHAT_MARKDOWN_REMARK_PLUGIN_SETS[
      componentState.mathEnabled
        ? lineBreaks
          ? "mathBreaks"
          : "math"
        : lineBreaks
          ? "breaks"
          : "plain"
    ];
  // The incremental parser keeps per-instance state, so its output is not shared.
  // Keep the plugin array reference stable across streaming ticks so MarkdownSource memoization
  // and the incremental parser's prefix state are preserved.
  const uncachedPlugins = incrementalParsing;
  const [incrementalPluginState, setIncrementalPluginState] = useState<{
    readonly shared: PluggableList;
    readonly extra: PluggableList;
    readonly streamingId: string | undefined;
    readonly plugins: PluggableList;
  } | null>(() =>
    incrementalParsing
      ? {
          shared: sharedRemarkPlugins,
          extra: extraRemarkPlugins,
          streamingId: props.streamingId,
          plugins: [...sharedRemarkPlugins, ...extraRemarkPlugins, createIncrementalMarkdownPlugin()],
        }
      : null,
  );
  let activeIncrementalPlugins: PluggableList | null = null;
  if (incrementalParsing) {
    if (
      incrementalPluginState !== null &&
      incrementalPluginState.shared === sharedRemarkPlugins &&
      incrementalPluginState.extra === extraRemarkPlugins &&
      incrementalPluginState.streamingId === props.streamingId
    ) {
      activeIncrementalPlugins = incrementalPluginState.plugins;
    } else {
      activeIncrementalPlugins = [
        ...sharedRemarkPlugins,
        ...extraRemarkPlugins,
        createIncrementalMarkdownPlugin(),
      ];
      setIncrementalPluginState({
        shared: sharedRemarkPlugins,
        extra: extraRemarkPlugins,
        streamingId: props.streamingId,
        plugins: activeIncrementalPlugins,
      });
    }
  } else if (incrementalPluginState !== null) {
    setIncrementalPluginState(null);
  }
  const remarkPlugins = activeIncrementalPlugins
    ?? withExtraPlugins(
        hasInsights
          ? withExtraPlugins(INSIGHT_REMARK_PLUGINS, sharedRemarkPlugins)
          : sharedRemarkPlugins,
        extraRemarkPlugins,
      );
  const blocks = streamingBlocks ?? [text];
  // Blocks are consecutive slices of the text: each starts where the ones before it end.
  const blockStarts: number[] = [];
  for (let index = 0, start = 0; index < blocks.length; index += 1) {
    blockStarts.push(start);
    start += (blocks[index] ?? "").length;
  }
  const content = (
    <ChatMarkdownRendererContext value={componentState}>
      <MarkdownEnvironmentContext value={componentState.environmentId}>
        {blocks.map((source, index) => (
          // oxlint-disable-next-line react/no-array-index-key -- streamed blocks only change at the end
          <ChatMarkdownBlockIndexContext key={index} value={index}>
            <ChatMarkdownBlockOffsetContext value={blockStarts[index] ?? 0}>
            <StreamingTailContext value={revealStreamingTail && props.isStreaming === true && streamingBlocks !== null && index === blocks.length - 1}>
            <MarkdownSource
              text={source}
              remarkPlugins={remarkPlugins}
              rehypePlugins={
                parseRawHtml
                  ? CHAT_MARKDOWN_RENDER_REHYPE_PLUGINS
                  : CHAT_MARKDOWN_LITERAL_HTML_REHYPE_PLUGINS
              }
              shared={!uncachedPlugins}
              // Every block before the last is finished, so its parse can be reused.
              cache={!props.isStreaming || index < blocks.length - 1}
            />
            </StreamingTailContext>
            </ChatMarkdownBlockOffsetContext>
          </ChatMarkdownBlockIndexContext>
        ))}
      </MarkdownEnvironmentContext>
    </ChatMarkdownRendererContext>
  );
  return (
    <Root
      ref={bindMarkdownRef}
      className={cn(
        "chat-markdown w-full min-w-0 [overflow-wrap:anywhere] [word-break:break-word]",
        !inline &&
          "text-sm leading-relaxed text-foreground/[calc(92%+var(--appearance-contrast-boost)/12.5)]",
        className,
      )}
      data-streaming={componentState.isStreaming && shouldFadeStreaming ? "" : undefined}
      onCopy={handleCopy}
    >
      {visualScopeKey === undefined ? (
        content
      ) : (
        <ChatMarkdownVisualScopeContext value={visualScopeKey}>{content}</ChatMarkdownVisualScopeContext>
      )}
      {localMediaPreview ? (
        <ExpandedImageDialog preview={localMediaPreview} onClose={closeLocalMediaPreview} />
      ) : null}
    </Root>
  );
}
export default Object.assign(memo(ChatMarkdown), {
  preloadVisuals: (): Promise<void> =>
    Promise.all([DeferredChartJsonCard.preload(), DeferredLiveVisualFrame.preload()]).then(() => undefined, () => undefined),
});
