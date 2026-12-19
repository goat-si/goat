import type { GoatBotReplyRepository } from "@goat2/client-runtime/goatBot";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { ThreadId, type EnvironmentId } from "@goat2/contracts";
import { lazy, memo, Suspense, useCallback, useMemo } from "react";
import { Platform, View } from "react-native";

import { FilePreviewGallery } from "../../components/FilePreviewGallery";
import type { FilePreviewSource } from "../../components/FilePreviewModal.types";
import { createMarkdownMediaRenderer } from "../../components/markdown/markdownMediaRenderer";
import { SymbolView } from "../../components/ui/AppSymbol";
import { readMobileMediaConnection } from "../../lib/environmentMediaUri";
import { markdownLinkIcon } from "../../lib/markdownLinkIcons";
import { resolveMarkdownLinkPresentation } from "../../lib/markdownLinks";
import { markdownFileEmbedLabel, resolveMarkdownMediaPreview } from "../../lib/markdownMedia";
import { messageImageGallery } from "../../lib/messageImageGallery";
import { tryOpenExternalUrl } from "../../lib/openExternalUrl";
import { useUniwindTheme } from "../../lib/useUniwindTheme";
import {
  type MarkdownLinkCustomization,
  SelectableMarkdownText,
} from "../../native/SelectableMarkdownText";
import { useMarkdownImageSource } from "../../native/useMarkdownImageSource";
import { appAtomRegistry } from "../../state/atom-registry";
import { environmentThreadShells } from "../../state/threads";
import { useMarkdownPreviewStyles } from "../files/FileMarkdownPreview";
import { useScaledTextRole } from "../settings/appearance/useScaledTextRole";
import { fencedCodeBlock, splitLiveVisualBlocks } from "../threads/liveVisualBlocks";
import { showGoatBotLinkActions } from "./goatBotLinkActions";
import { openGoatBotFileLink } from "./goatBotFileLinks";
import { hasGoatBotInlineMedia } from "./goatBotLiveVisuals";
import { splitGoatBotMediaSegments } from "./goatBotMediaSegments";
import { goatBotMarkdownLinkTarget } from "./goatBotMarkdownLinks";
import { goatBotChangeRequestLinks } from "./goatBotChangeRequestText";

// The thread view's own visual renderers (AssistantMarkdownBlocks.tsx), loaded only when a reply holds a visual.
const LazyLiveVisualWebView = lazy(() =>
  import("../threads/LiveVisualWebView").then((module) => ({ default: module.LiveVisualWebView })),
);
const LazyNativeChartCard = lazy(() =>
  import("../threads/NativeChartCard").then((module) => ({ default: module.NativeChartCard })),
);
const LazyGenUiCardHost = lazy(() =>
  import("../genui").then((module) => ({ default: module.GenUiCardHost })),
);
const CHART_CARD_SUSPENSE_HEIGHT = 240;

interface GoatBotMarkdownProps {
  readonly text: string;
  /** The whole reply's repository when this is one card of it; absent, the text is the reply. */
  readonly repository?: GoatBotReplyRepository | null | undefined;
  readonly failed?: boolean;
  readonly environmentId: EnvironmentId | null;
  /** The shown conversation's thread: a file link opens in its machine's file viewer. */
  readonly threadId?: string | null | undefined;
  /** The shown conversation's workspace root, for workspace-relative and `~/` inline media paths. */
  readonly workspaceRoot?: string | null | undefined;
  readonly onSelectThread: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => void;
  readonly onPressMediaPreview?: ((source: FilePreviewSource) => void) | undefined;
  /** The reply is still arriving: an unclosed visual keeps drawing as its fence fills. */
  readonly streaming?: boolean | undefined;
  /** Names this reply's visuals, so each keeps its web view and measured height while the chat scrolls. */
  readonly visualScopeId?: string | undefined;
  /** A live-html visual's follow-up button (goat-viz `followUp`): sends its prompt to the bot as a message. */
  readonly onVisualFollowUp?: ((prompt: string) => void) | undefined;
  /** A GenUI command proposal replaces the composer draft through its monotonic native revision. */
  readonly onComposerPrefill?: ((command: string) => void) | undefined;
  /**
   * Native text selection under a long press; off where the bubble's long press opens the message
   * menu instead. Defaults to on.
   */
  readonly selectable?: boolean | undefined;
}

/**
 * Bot text that holds Markdown, rendered by the chat's native renderer in the transcript's type and
 * colour. Thread links open where the shown history lives, file links in its file viewer, and web
 * links leave the app. Live visuals
 * (`live-html` pages and `chart-json` charts) draw in place at the bubble's full width, as in the thread view.
 */
export const GoatBotMarkdown = memo(function GoatBotMarkdown(props: GoatBotMarkdownProps) {
  const streaming = props.streaming === true;
  const segments = useMemo(() => splitLiveVisualBlocks(props.text, streaming), [props.text, streaming]);
  if (segments.every((segment) => segment.kind === "markdown")) return <GoatBotMarkdownProse {...props} />;
  const scope = props.visualScopeId ?? "goat-bot";
  return (
    <View className="gap-2 self-stretch">
      {segments.map((segment) => {
        const key = `${segment.kind}:${segment.sourceOffset}`;
        if (segment.kind === "live-html") {
          return (
            <Suspense key={key} fallback={null}>
              <LazyLiveVisualWebView
                id={`${scope}:live-html:${segment.sourceOffset}`}
                html={segment.html}
                isFinal={segment.isFinal}
                mode={segment.mode}
                title={segment.title}
                onFollowUp={props.onVisualFollowUp ? (prompt) => props.onVisualFollowUp?.(prompt) : undefined}
              />
            </Suspense>
          );
        }
        if (segment.kind === "chart-json") {
          return (
            <Suspense
              key={key}
              fallback={
                <View
                  style={{ height: CHART_CARD_SUSPENSE_HEIGHT }}
                  className="w-full rounded-xl border border-border bg-card"
                />
              }
            >
              <LazyNativeChartCard
                rawJson={segment.rawJson}
                isFinal={segment.isFinal}
                title={segment.title}
                renderFallback={(code) => (
                  <GoatBotMarkdownProse {...props} text={`\`\`\`json\n${code}\n\`\`\``} />
                )}
              />
            </Suspense>
          );
        }
        if (segment.kind === "genui") {
          const fallback = (
            <GoatBotMarkdownProse
              {...props}
              text={fencedCodeBlock(segment.language, segment.code)}
            />
          );
          return (
            <Suspense key={key} fallback={fallback}>
              <LazyGenUiCardHost
                code={segment.code}
                isFinal={segment.isFinal}
                title={segment.title}
                onFollowUp={props.onVisualFollowUp}
                onComposerPrefill={props.onComposerPrefill}
                onOpenFile={
                  props.environmentId !== null && props.threadId
                    ? (relativePath, line) => {
                        void openGoatBotFileLink({
                          kind: "file",
                          environmentId: props.environmentId as EnvironmentId,
                          threadId: props.threadId as string,
                          path: relativePath,
                          ...(line === undefined ? {} : { line }),
                        });
                      }
                    : undefined
                }
                fallback={fallback}
              />
            </Suspense>
          );
        }
        if (segment.markdown.trim().length === 0) return null;
        return <GoatBotMarkdownProse key={key} {...props} text={segment.markdown} />;
      })}
    </View>
  );
});

function GoatBotMarkdownProse(props: GoatBotMarkdownProps) {
  const styles = useMarkdownPreviewStyles();
  const bodyText = useScaledTextRole("body");
  const theme = useUniwindTheme();
  const danger = theme["--color-danger-foreground"];
  const color = props.failed ? danger : theme["--color-foreground"];
  // Pull request links read as short references, as on web.
  const { markdown: text, labels } = useMemo(
    () => goatBotChangeRequestLinks(props.text, props.repository),
    [props.text, props.repository],
  );
  const linkColor = styles.nativeTextStyle.linkColor;
  // A short label drawn over an address the bot left bare, with the icon its host gets elsewhere.
  const linkCustomization = useCallback(
    (href: string): MarkdownLinkCustomization | undefined => {
      const label = labels.get(href);
      if (label === undefined) return undefined;
      const link = resolveMarkdownLinkPresentation(href);
      const icon = link.kind === "external" ? markdownLinkIcon(link.host) : null;
      return {
        label,
        color: linkColor,
        ...(icon ? { icon: icon.source, ...(icon.tints ? { iconTintColor: linkColor } : {}) } : {}),
      };
    },
    [labels, linkColor],
  );
  const { environmentId, onPressMediaPreview, onSelectThread } = props;
  const conversationThreadId = props.threadId ?? null;
  const typedThreadId = conversationThreadId ? ThreadId.make(conversationThreadId) : null;
  const workspaceRoot = props.workspaceRoot ?? null;
  const resolveImageSource = useMarkdownImageSource({
    environmentId,
    threadId: typedThreadId,
    workspaceRoot,
  });
  const openLink = useCallback(
    (href: string) => {
      const target = goatBotMarkdownLinkTarget(
        href,
        environmentId,
        appAtomRegistry.get(environmentThreadShells.threadRefsAtom),
        conversationThreadId,
      );
      if (target?.kind === "thread") {
        onSelectThread({
          environmentId: target.thread.environmentId,
          id: target.thread.threadId,
        });
      } else if (target?.kind === "external") {
        void tryOpenExternalUrl(target.href, "markdown-link");
      } else if (target?.kind === "file") {
        void openGoatBotFileLink(target);
      }
    },
    [conversationThreadId, environmentId, onSelectThread],
  );
  const handlePressPreview = useCallback(
    (source: FilePreviewSource) => {
      onPressMediaPreview?.(source);
    },
    [onPressMediaPreview],
  );
  const renderImage = useMemo(
    () =>
      createMarkdownMediaRenderer({
        environmentId,
        threadId: typedThreadId,
        workspaceRoot,
        linkTextStyle: {
          color: linkColor,
          fontSize: bodyText.fontSize,
          lineHeight: bodyText.lineHeight,
        },
        onOpenFileLink: openLink,
        onPressPreview: handlePressPreview,
      }),
    [
      bodyText.fontSize,
      bodyText.lineHeight,
      environmentId,
      handlePressPreview,
      linkColor,
      openLink,
      typedThreadId,
      workspaceRoot,
    ],
  );
  const fileEmbedLabel = useCallback(
    (href: string, standalone: boolean) =>
      environmentId === null
        ? null
        : markdownFileEmbedLabel(
            href,
            {
              environmentId,
              threadId: typedThreadId ?? undefined,
              workspaceRoot,
            },
            standalone,
          ),
    [environmentId, typedThreadId, workspaceRoot],
  );
  const onImagePress = useCallback(
    (href: string) => {
      if (environmentId !== null && onPressMediaPreview !== undefined) {
        const media = resolveMarkdownMediaPreview(href, {
          environmentId,
          threadId: typedThreadId ?? undefined,
          workspaceRoot,
          imageEmbed: true,
          environmentConnection: readMobileMediaConnection(environmentId),
        });
        if (media?.kind === "image") {
          onPressMediaPreview(media.source);
          return;
        }
      }
      openLink(href);
    },
    [environmentId, onPressMediaPreview, openLink, typedThreadId, workspaceRoot],
  );
  const galleryItems = useMemo(
    () =>
      environmentId !== null && hasGoatBotInlineMedia(text)
        ? messageImageGallery(
            { text },
            {
              environmentId,
              threadId: typedThreadId ?? undefined,
              workspaceRoot,
              environmentConnection: readMobileMediaConnection(environmentId),
            },
          )
        : [],
    [environmentId, text, typedThreadId, workspaceRoot],
  );
  const onLinkLongPress = useCallback(
    (href: string) => showGoatBotLinkActions(href, () => openLink(href)),
    [openLink],
  );
  const textStyle = useMemo(
    () => ({
      ...styles.nativeTextStyle,
      color,
      strongColor: color,
      mutedColor: color,
      fontSize: bodyText.fontSize,
      lineHeight: bodyText.lineHeight,
    }),
    [bodyText.fontSize, bodyText.lineHeight, color, styles.nativeTextStyle],
  );
  const mediaSegments = useMemo(
    () => splitGoatBotMediaSegments(text, workspaceRoot),
    [text, workspaceRoot],
  );
  const renderMarkdownBlock = (blockMarkdown: string) => (
    <SelectableMarkdownText
      markdown={blockMarkdown}
      preserveSoftBreaks
      selectable={props.selectable ?? true}
      textStyle={textStyle}
      fileEmbedLabel={fileEmbedLabel}
      renderImage={renderImage}
      resolveImageSource={resolveImageSource}
      onImagePress={onImagePress}
      onLinkPress={openLink}
      linkCustomization={linkCustomization}
      // iOS draws its own link menu, titled with the link's words: its first row names the address.
      fileContextMenu={Platform.OS === "ios" ? goatBotLinkMenu : undefined}
      onLinkLongPress={onLinkLongPress}
    />
  );
  const selectableMarkdown =
    mediaSegments.length === 1 && mediaSegments[0]?.kind === "markdown" ? (
      renderMarkdownBlock(mediaSegments[0].markdown)
    ) : (
      <View className="gap-2 self-stretch">
        {mediaSegments.map((segment) =>
          segment.kind === "media" ? (
            <View key={`media:${segment.sourceOffset}:${segment.href}`} className="self-stretch">
              {renderImage({
                href: segment.href,
                alt: segment.alt,
                title: segment.title,
              })}
            </View>
          ) : (
            <View key={`prose:${segment.sourceOffset}`} className="self-stretch">
              {renderMarkdownBlock(segment.markdown)}
            </View>
          ),
        )}
      </View>
    );
  const markdown =
    galleryItems.length > 0 ? (
      <FilePreviewGallery value={galleryItems}>{selectableMarkdown}</FilePreviewGallery>
    ) : (
      selectableMarkdown
    );
  if (!props.failed) return markdown;
  // The status sits beside the text, never around it, so its links stay reachable.
  return (
    <View className="flex-row gap-1">
      <View accessible accessibilityLabel="Failed" className="pt-1">
        <SymbolView name="exclamationmark.circle" size={14} tintColor={danger} />
      </View>
      <View className="min-w-0 flex-1">{markdown}</View>
    </View>
  );
}

function goatBotLinkMenu(href: string) {
  return {
    title: href,
    actions: [
      { id: "goat-bot-link-address", title: href, disabled: true },
      { id: "enriched-open-link", title: "Open link" },
      { id: "enriched-copy-link", title: "Copy link" },
      { id: "enriched-share-link", title: "Share link" },
    ],
  };
}
