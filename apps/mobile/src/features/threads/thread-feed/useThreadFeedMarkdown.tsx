import { useMarkdownStyles } from "../threadMarkdownStyles";
import type { MarkdownLinkHandlers } from "../AssistantMarkdownBlocks";
import { AssistantMarkdownContent } from "../AssistantMarkdownContent";
import * as Dialog from "../../../components/ui/Dialog";
import { useOpenPullRequest } from "../../../native/useOpenPullRequest";
import { ThreadMarkdownVideo } from "../ThreadMarkdownVideo";
import { useMarkdownImageSource } from "../../../native/useMarkdownImageSource";
import { enrichedThreadLinkCustomization } from "../../../native/useEnrichedLinkVariants";
import {
  enrichedSkillDisplayName,
  enrichedSkillInstructionsPath,
  enrichedSkillReference,
} from "../../../lib/enrichedLinkPresentation";
import * as Haptics from "expo-haptics";
import { AuthFilesystemReadScope } from "@goat2/contracts";
import { parseThreadLinkHref } from "@goat2/shared/threadLinks";
import { getMobileFleetSnapshots } from "@goat2/client/fleet-interest";
import {
  resolveMobileThreadLink,
  THREAD_LINK_AMBIGUOUS,
  THREAD_LINK_UNPLACED,
} from "../../../lib/mobileThreadLinks";
import { executeAtomQuery } from "@goat2/client-runtime/state/runtime";
import { classifyMarkdownImageSource } from "@goat2/client";
import {
  resolveViewedImageAsset,
  viewedImageMarkdownSource,
} from "@goat2/client-runtime/work-log/presentation";
import { type NavigationProp, useFocusEffect } from "@react-navigation/native";
import { useCallback, useLayoutEffect, useRef, useState, useId } from "react";
import { View } from "react-native";
import { readMobileMediaConnection, routeMobileMediaUrl } from "../../../lib/environmentMediaUri";
import type { FilePreviewSource } from "../../../components/FilePreviewModal";
import { isPdfFile } from "../../../lib/filePreview";
import { ThreadInlineFilePreview } from "../ThreadInlineFilePreview";
import { useUniwindTheme } from "../../../lib/useUniwindTheme";
import { copyTextWithHaptic } from "../../../lib/copyTextWithHaptic";
import type { MarkdownImageRenderer } from "../../../native/SelectableMarkdownText";
import { AppText as Text } from "../../../components/ui/AppText";
import type { VideoPreviewSource } from "../../../components/VideoPreviewModal";
import { markdownFileEmbedLabel, resolveMarkdownMediaPreview } from "../../../lib/markdownMedia";
import {
  collectFeedTurnThreadTargets,
  knownMachinesOf,
  placeFeedTurnThread,
} from "../turnThreadCards.logic";
import { resolveMarkdownLinkPresentation } from "../../../lib/markdownLinks";
import { readEnvironmentScope } from "../../../state/session";
import { projectEnvironment } from "../../../state/projects";
import { findFileLinkTarget } from "../fileLinkTarget";
import { appAtomRegistry } from "../../../state/atom-registry";
import { environmentThreadShells } from "../../../state/threads";
import {
  fileRoutePathSegments,
  isAbsolutePath,
  resolveFileLinkPath,
  resolveWorkspaceFilePath,
  resolveWorkspaceRelativeFilePath,
} from "../../files/filePath";
import { fileChipClipboardPath, fileChipMenu, resolveFileChipTarget } from "../fileChipMenu";
import { useFileChipShare } from "../useFileChipShare";
import { useOpenLinkedThread } from "../useOpenLinkedThread";
import {
  ThreadMarkdownImage,
  ThreadMarkdownImageUnavailable,
  ThreadMarkdownDirectImage,
} from "../ThreadMarkdownImage";
import type { ThreadFeedProps } from "./types";
import { decodeRemoteMachineThreadId } from "@goat2/client";

/**
 * Links, media and previews inside feed rows: what a tapped link opens, how inline images and
 * reasoning render, and the file/video preview a row opened. Called from ThreadFeed in place of
 * the code it holds, so hook and effect order is unchanged.
 */
export function useThreadFeedMarkdown(
  props: ThreadFeedProps,
  deps: {
    readonly navigation: Pick<NavigationProp<ReactNavigation.RootParamList>, "navigate">;
    readonly openLinkedThread: ReturnType<typeof useOpenLinkedThread>;
    readonly openPullRequest: ReturnType<typeof useOpenPullRequest>;
    readonly theme: ReturnType<typeof useUniwindTheme>;
  },
) {
  const { navigation, openLinkedThread, openPullRequest, theme } = deps;
  const markdownLinkRequest = useRef<AbortController | null>(null);
  const onInlinePlaybackStart = () => {
    markdownLinkRequest.current?.abort();
  };
  useFocusEffect(useCallback(() => () => markdownLinkRequest.current?.abort(), []));
  // A preview belongs to the thread and presentation it was opened from: a change closes it and
  // aborts a pending lookup.
  const markdownLinkScope = JSON.stringify([
    props.environmentId,
    props.threadId,
    props.contentPresentation.kind,
  ]);
  // oxlint-disable-next-line react/exhaustive-effect-dependencies -- A scope change (thread or presentation) aborts the pending link lookup opened from the old scope.
  useLayoutEffect(() => () => markdownLinkRequest.current?.abort(), [markdownLinkScope]);
  const [preview, setPreview] = useState<{
    readonly scope: string;
    readonly file: FilePreviewSource | null;
    readonly video: VideoPreviewSource | null;
  } | null>(null);
  if (preview !== null && preview.scope !== markdownLinkScope) setPreview(null);
  const expandedFile = preview?.scope === markdownLinkScope ? preview.file : null;
  const expandedVideo = preview?.scope === markdownLinkScope ? preview.video : null;
  const openPreview = (
    scope: string,
    media: { file: FilePreviewSource } | { video: VideoPreviewSource },
  ) =>
    setPreview((current) => {
      const live = current?.scope === scope ? current : null;
      return {
        scope,
        file: "file" in media ? media.file : (live?.file ?? null),
        video: "video" in media ? media.video : (live?.video ?? null),
      };
    });
  const closeFilePreview = () =>
    setPreview((current) => (current === null ? null : { ...current, file: null }));
  const closeVideoPreview = () =>
    setPreview((current) => (current === null ? null : { ...current, video: null }));
  const fileShareSourceIdentifier = useId();
  const shareFileChip = useFileChipShare(
    props.environmentId,
    props.threadId,
    fileShareSourceIdentifier,
  );
  const openSkillInstructions = (path: string) => {
    void Haptics.selectionAsync();
    navigation.navigate("ThreadFile", {
      environmentId: String(props.environmentId),
      threadId: String(props.threadId),
      path: fileRoutePathSegments(path),
    });
  };
  const feedRef = useRef(props.feed);
  // oxlint-disable-next-line goat/react-effect-budget -- Keeps link resolution off props.feed so streaming/child-card updates never bust markdownLinkHandlers or streamRenderCache.
  useLayoutEffect(() => {
    feedRef.current = props.feed;
  }, [props.feed]);
  // A link names a thread by its own id; a thread another machine relays is held under a machine-scoped one.
  const resolveLinkedThread = (href: string) => {
    const linkedThreadId = parseThreadLinkHref(href);
    if (!linkedThreadId) return null;
    const contextNodeId = decodeRemoteMachineThreadId(props.threadId)?.nodeId ?? null;
    return resolveMobileThreadLink({
      environmentId: props.environmentId,
      threadId: linkedThreadId,
      contextThreadId: props.threadId,
      refs: appAtomRegistry.get(environmentThreadShells.threadRefsAtom),
      placeTurnThread: (threadId) =>
        placeFeedTurnThread(
          collectFeedTurnThreadTargets(feedRef.current),
          threadId,
          knownMachinesOf(getMobileFleetSnapshots(), String(props.environmentId)),
          contextNodeId,
        ),
    });
  };
  const onMarkdownLinkPress = (href: string, imageEmbed = false) => {
    markdownLinkRequest.current?.abort();
    const request = new AbortController();
    markdownLinkRequest.current = request;
    const skill = enrichedSkillReference(href, props.skills);
    if (skill) {
      const instructionsPath = enrichedSkillInstructionsPath(skill);
      if (instructionsPath) openSkillInstructions(instructionsPath);
      return;
    }
    const target = resolveLinkedThread(href);
    if (target?.kind === "ambiguous" || target?.kind === "unplaced") {
      Dialog.alert(
        "Thread unavailable",
        target.kind === "ambiguous" ? THREAD_LINK_AMBIGUOUS : THREAD_LINK_UNPLACED,
      );
      return;
    }
    if (target) {
      openLinkedThread({
        environmentId: String(target.ref.environmentId),
        threadId: String(target.ref.threadId),
      });
      return;
    }
    const media = resolveMarkdownMediaPreview(href, {
      environmentId: props.environmentId,
      threadId: props.threadId,
      workspaceRoot: props.workspaceRoot,
      imageEmbed,
      environmentConnection: readMobileMediaConnection(props.environmentId),
    });
    if (media && media.kind !== "file") {
      void Haptics.selectionAsync();
      const scope = markdownLinkScope;
      const openMediaPreview = () => {
        if (request.signal.aborted) return;
        openPreview(
          scope,
          media.kind === "video" ? { video: media.source } : { file: media.source },
        );
      };
      const resource = "resource" in media.source ? media.source.resource : null;
      const mediaPath = resource && "path" in resource ? resource.path : null;
      if (
        typeof mediaPath === "string" &&
        !props.threadId.startsWith("goat2-remote:") &&
        readEnvironmentScope(props.environmentId, AuthFilesystemReadScope)
      ) {
        void executeAtomQuery(
          appAtomRegistry,
          projectEnvironment.fileMetadata({
            environmentId: props.environmentId,
            input: { path: mediaPath },
          }),
          { signal: request.signal, reportFailure: false, reportDefect: false },
        ).then((result) => {
          if (request.signal.aborted) return;
          if (result._tag === "Success" && result.value?.kind === "directory") {
            navigation.navigate("ThreadFile", {
              environmentId: String(props.environmentId),
              threadId: String(props.threadId),
              path: fileRoutePathSegments(mediaPath),
            });
          } else openMediaPreview();
        }, openMediaPreview);
      } else openMediaPreview();
      return;
    }

    const presentation = resolveMarkdownLinkPresentation(href);
    if (presentation.kind === "file") {
      const path = resolveFileLinkPath(props.workspaceRoot, presentation.path);
      if (path === null) return;
      void findFileLinkTarget({
        environmentId: props.environmentId,
        threadId: props.threadId,
        workspaceRoot: props.workspaceRoot,
        linkPath: presentation.path,
        path,
        signal: request.signal,
      }).then((target) => {
        if (request.signal.aborted) return;
        void Haptics.selectionAsync();
        navigation.navigate("ThreadFile", {
          environmentId: String(props.environmentId),
          threadId: String(props.threadId),
          path: fileRoutePathSegments(target),
          ...(presentation.line ? { line: String(presentation.line) } : {}),
        });
      });
      return;
    }

    if (presentation.href) {
      if (/^https?:\/\//i.test(presentation.href) && isPdfFile({ name: presentation.href })) {
        const routed = routeMobileMediaUrl(props.environmentId, presentation.href);
        if (routed._tag === "Unreachable") {
          Dialog.alert("Unable to open link", routed.reason);
          return;
        }
        openPreview(markdownLinkScope, {
          file: { kind: "pdf", uri: routed.url, name: "Document.pdf" },
        });
        return;
      }
      void openPullRequest(presentation.href);
    }
  };
  const resolveImageSource = useMarkdownImageSource({
    environmentId: props.environmentId,
    threadId: props.threadId,
    workspaceRoot: props.workspaceRoot ?? null,
  });
  const markdownLinkHandlers: MarkdownLinkHandlers = {
    fileEmbedLabel: (href, standalone) =>
      markdownFileEmbedLabel(
        href,
        {
          environmentId: props.environmentId,
          threadId: props.threadId,
          workspaceRoot: props.workspaceRoot,
        },
        standalone,
      ),
    onLinkPress: onMarkdownLinkPress,
    linkCustomization: enrichedThreadLinkCustomization,
    onImagePress: (href) => onMarkdownLinkPress(href, true),
    resolveImageSource,
    fileContextMenu: (href) => {
      const skill = enrichedSkillReference(href, props.skills);
      if (skill) {
        return {
          title: enrichedSkillDisplayName(skill),
          actions: [
            {
              id: "open-skill",
              title: "View instructions",
              disabled: !enrichedSkillInstructionsPath(skill),
            },
            { id: "copy-skill", title: "Copy skill" },
          ],
        };
      }
      const thread = resolveLinkedThread(href);
      if (thread) {
        return {
          title:
            (thread.kind === "thread"
              ? appAtomRegistry.get(environmentThreadShells.threadShellAtom(thread.ref))?.title
              : undefined) ?? "Thread",
          actions: [
            { id: "open-thread", title: "Open thread" },
            { id: "copy-thread-link", title: "Copy link" },
          ],
        };
      }
      const target = resolveFileChipTarget(href, props.workspaceRoot);
      return target ? fileChipMenu(target) : undefined;
    },
    onFileContextMenuAction: (href, actionId) => {
      const skill = enrichedSkillReference(href, props.skills);
      if (skill) {
        const instructionsPath = enrichedSkillInstructionsPath(skill);
        if (actionId === "open-skill" && instructionsPath) openSkillInstructions(instructionsPath);
        else if (actionId === "copy-skill") copyTextWithHaptic(`$${skill.name}`);
        return;
      }
      if (resolveLinkedThread(href)) {
        if (actionId === "open-thread") onMarkdownLinkPress(href);
        else if (actionId === "copy-thread-link") copyTextWithHaptic(href);
        return;
      }
      const target = resolveFileChipTarget(href, props.workspaceRoot);
      if (!target) return;
      switch (actionId) {
        case "copy-full-path":
        case "copy-relative-path": {
          const presentation = resolveMarkdownLinkPresentation(href);
          const path =
            presentation.kind === "file"
              ? resolveFileLinkPath(props.workspaceRoot, presentation.path)
              : null;
          if (presentation.kind !== "file" || path === null) return;
          markdownLinkRequest.current?.abort();
          const request = new AbortController();
          markdownLinkRequest.current = request;
          void findFileLinkTarget({
            environmentId: props.environmentId,
            threadId: props.threadId,
            workspaceRoot: props.workspaceRoot,
            linkPath: presentation.path,
            path,
            signal: request.signal,
          }).then((found) => {
            if (request.signal.aborted) return;
            const fullPath =
              props.workspaceRoot && !isAbsolutePath(found)
                ? resolveWorkspaceFilePath(props.workspaceRoot, found)
                : found;
            const clipboardPath = fileChipClipboardPath(
              {
                ...target,
                ...(target.fullPath ? { fullPath } : {}),
                ...(target.relativePath
                  ? {
                      relativePath:
                        resolveWorkspaceRelativeFilePath(props.workspaceRoot, fullPath) ??
                        target.relativePath,
                    }
                  : {}),
              },
              actionId,
            );
            if (clipboardPath !== undefined) copyTextWithHaptic(clipboardPath);
          });
          return;
        }
        case "open-file":
          onMarkdownLinkPress(href);
          return;
        case "save":
          shareFileChip(target);
          return;
      }
    },
  };
  const markdownStyles = useMarkdownStyles(theme);
  const renderMarkdownImage: MarkdownImageRenderer = (image) => {
    const media = resolveMarkdownMediaPreview(image.href, {
      environmentId: props.environmentId,
      threadId: props.threadId,
      workspaceRoot: props.workspaceRoot,
      imageEmbed: true,
    });
    if (media?.kind === "video") {
      return (
        <ThreadMarkdownVideo
          key={image.href}
          source={{ ...media.source, name: image.alt ?? media.source.name }}
          environmentId={props.environmentId}
          onPlaybackStart={onInlinePlaybackStart}
        />
      );
    }
    if (media?.kind === "audio") {
      return (
        <ThreadInlineFilePreview
          key={image.href}
          source={media.source}
          onOpen={() => onMarkdownLinkPress(image.href, true)}
          onPlaybackStart={onInlinePlaybackStart}
        />
      );
    }
    const fileLink = resolveMarkdownLinkPresentation(image.href);
    if (
      (media && (media.kind === "pdf" || media.kind === "document" || media.kind === "file")) ||
      (fileLink.kind === "file" && fileLink.line !== undefined)
    ) {
      const name = media?.source.name ?? (fileLink.kind === "file" ? fileLink.label : "Open file");
      return (
        <Text
          accessibilityRole="link"
          accessibilityLabel={`Open ${name}`}
          onPress={() => onMarkdownLinkPress(image.href, true)}
          style={{
            color: markdownStyles.assistant.nativeTextStyle.linkColor,
            fontSize: markdownStyles.assistant.nativeTextStyle.fontSize,
            lineHeight: markdownStyles.assistant.nativeTextStyle.lineHeight,
          }}
        >
          {name}
        </Text>
      );
    }
    const imageSource = classifyMarkdownImageSource(image.href, props.workspaceRoot ?? null);
    if (imageSource._tag === "Direct") {
      return (
        <ThreadMarkdownDirectImage
          environmentId={props.environmentId}
          uri={imageSource.uri}
          alt={image.alt}
          actionsSource={media?.source.actionsSource}
          onPressPreview={onPressPreview}
        />
      );
    }
    if (
      media?.kind !== "image" ||
      !("resource" in media.source) ||
      media.source.resource._tag !== "media-file"
    ) {
      return <ThreadMarkdownImageUnavailable alt={image.alt} />;
    }
    return (
      <ThreadMarkdownImage
        environmentId={media.source.environmentId}
        resource={media.source.resource}
        alt={image.alt}
        srcFragment={media.source.srcFragment}
        actionsSource={media.source.actionsSource}
        onPressPreview={onPressPreview}
      />
    );
  };
  const renderViewedImage: MarkdownImageRenderer = (image) => {
    const viewedImage = resolveViewedImageAsset(image.href, {
      threadId: props.threadId,
      workspaceRoot: props.workspaceRoot,
    });
    const media = viewedImage
      ? resolveMarkdownMediaPreview(viewedImageMarkdownSource(image.href), {
          environmentId: props.environmentId,
          threadId: props.threadId,
          workspaceRoot: props.workspaceRoot,
          imageEmbed: true,
        })
      : null;
    const actionsSource = media?.source.actionsSource;
    return viewedImage ? (
      <ThreadMarkdownImage
        environmentId={props.environmentId}
        resource={viewedImage.resource}
        alt={viewedImage.alt}
        srcFragment={viewedImage.srcFragment}
        actionsSource={
          actionsSource && "resource" in actionsSource
            ? { ...actionsSource, resource: viewedImage.resource }
            : undefined
        }
        onPressPreview={onPressPreview}
      />
    ) : null;
  };
  const renderReasoning = (text: string) => (
    <AssistantMarkdownContent
      markdown={text}
      environmentId={props.environmentId}
      markdownStyles={markdownStyles.assistant}
      linkHandlers={markdownLinkHandlers}
      renderImage={renderMarkdownImage}
      skills={props.skills}
    />
  );
  const onPressPreview = (source: FilePreviewSource) => {
    markdownLinkRequest.current?.abort();
    openPreview(markdownLinkScope, { file: source });
  };
  return {
    onInlinePlaybackStart,
    expandedFile,
    expandedVideo,
    closeFilePreview,
    closeVideoPreview,
    fileShareSourceIdentifier,
    resolveImageSource,
    markdownLinkHandlers,
    markdownStyles,
    renderMarkdownImage,
    renderViewedImage,
    renderReasoning,
    onPressPreview,
  };
}
