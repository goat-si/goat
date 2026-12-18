import { nativeDisplayMarkdown } from "./nativeDisplayMarkdown";
import {
  GOAT_CONTEXT_CLIPBOARD_ATTRIBUTE,
  GOAT_CONTEXT_CLIPBOARD_UTI,
} from "@goat2/contracts/legacyT3Names";
import { decodeComposerContextFragment } from "@goat2/shared/composerContextClipboard";
import {
  collectComposerContextReferences,
  formatComposerContextHref,
  formatComposerContextReference,
} from "@goat2/shared/composerContextReferences";
import {
  markdownDocumentImageSources,
  markdownForNativeRendering,
  markdownForNativeRenderingWithFileEmbeds,
} from "../lib/markdownDocument";
import {
  isValidElement,
  useCallback,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactElement,
  type ReactNode,
} from "react";
import { Platform, Share, View } from "react-native";
import {
  EnrichedMarkdownText,
  type MarkdownCodeBlock,
  type MarkdownImageBlock,
  type MarkdownLinkOccurrence,
  type MarkdownStyle,
  type TextSelectionMenuConfig,
} from "react-native-enriched-markdown";
import { useGT } from "../i18n/I18nProvider";
import { codeFenceRenderer, streamingFenceCode } from "./codeBlockMarkdown";
import { HighlightedCodeBlock, OpenFenceCodeContext } from "./HighlightedCodeBlock";
import { MermaidCodeBlock } from "./MermaidCodeBlock";
import type { SelectableMarkdownTextProps } from "./SelectableMarkdownText.types";

import { useAppearancePreferences } from "../features/settings/appearance/AppearancePreferencesProvider";
import { Menu } from "../components/ui/Menu";
import { useEnrichedLinkVariants } from "./useEnrichedLinkVariants";
import { useRetryingImageSource } from "./useRetryingImageSource";
import { enrichedStyle } from "./enrichedMarkdownStyle";
import { copyTextWithHaptic } from "../lib/copyTextWithHaptic";
import type { HighlightScheme } from "../lib/highlights";
import {
  ENRICHED_INLINE_FILE_LINK_REGEX,
  enrichedSkillLinkRegex,
  enrichedLinkVariantPattern,
} from "../lib/enrichedLinkPresentation";

const MARKDOWN_CONTAINER_STYLE = { flexShrink: 1, minWidth: 0 } as const;
const MATH_MD4C_FLAGS = { latexMath: true } as const;

/**
 * Diagram and math fences, as web draws them, and code enriched-markdown cannot colour.
 * Diagrams and math stay native until the library reports them complete; fallback code keeps one block throughout.
 */
function codeBlockElement(
  block: MarkdownCodeBlock,
  textStyle: SelectableMarkdownTextProps["textStyle"],
  markdownStyle: MarkdownStyle,
  mathRenderingEnabled: boolean,
  scheme: HighlightScheme,
  selectionMenuConfig: TextSelectionMenuConfig,
): ReactElement | undefined {
  const renderer = codeFenceRenderer(block.language, mathRenderingEnabled);
  if (renderer.kind === "mermaid") {
    return block.isComplete ? (
      <MermaidCodeBlock code={block.code} textStyle={textStyle} />
    ) : undefined;
  }
  if (renderer.kind === "math") {
    return block.isComplete ? (
      <EnrichedMarkdownText
        // A blank line would end the paragraph, and so the math, early.
        markdown={`$$\n${block.code.replace(/\n\s*\n/g, "\n").trim()}\n$$`}
        markdownStyle={markdownStyle}
        md4cFlags={MATH_MD4C_FLAGS}
        containerStyle={MARKDOWN_CONTAINER_STYLE}
        flavor="github"
        selectable
        selectionColor={textStyle.selectionColor}
        selectionHandleColor={textStyle.selectionHandleColor}
        selectionMenuConfig={selectionMenuConfig}
      />
    ) : undefined;
  }
  if (renderer.kind === "highlight" && markdownStyle.codeBlock) {
    return (
      <HighlightedCodeBlock
        code={block.code}
        fence={block.language}
        language={renderer.language}
        complete={block.isComplete}
        scheme={scheme}
        textStyle={textStyle}
        codeStyle={markdownStyle.codeBlock}
      />
    );
  }
  return undefined;
}

const EMPTY_FILE_HREFS: ReadonlySet<string> = new Set();

export function MobileEnrichedMarkdownText(props: SelectableMarkdownTextProps) {
  const gt = useGT();
  const selectionMenuConfig = useMemo<TextSelectionMenuConfig>(
    () => ({
      copy: { label: gt("Copy", { $context: "verb" }) },
      copyAsMarkdown: { label: gt("Copy as Markdown") },
      copyImageUrl: {
        label: gt("Copy Image URL"),
        pluralLabels: { other: gt("Copy {count} Image URLs", { count: "{count}" }) },
      },
    }),
    [gt],
  );
  const { renderImage, resolveImageSource, fileEmbedLabel } = props;
  const { themeAppearance, mathRenderingEnabled } = useAppearancePreferences();
  const { markdown, fileHrefs } = useMemo(() => {
    if (props.preserveMarkdownSource) {
      return { markdown: props.markdown, fileHrefs: EMPTY_FILE_HREFS };
    }
    if (!fileEmbedLabel) {
      return {
        markdown: markdownForNativeRendering(
          props.markdown,
          ENRICHED_INLINE_FILE_LINK_REGEX,
          props.preserveLeadingWhitespace,
        ),
        fileHrefs: EMPTY_FILE_HREFS,
      };
    }
    return markdownForNativeRenderingWithFileEmbeds(
      props.markdown,
      ENRICHED_INLINE_FILE_LINK_REGEX,
      fileEmbedLabel,
    );
  }, [
    props.markdown,
    props.preserveMarkdownSource,
    props.preserveLeadingWhitespace,
    fileEmbedLabel,
  ]);
  const displayMarkdown = useMemo(
    () =>
      nativeDisplayMarkdown(markdown, mathRenderingEnabled, props.preserveMarkdownSource === true),
    [markdown, mathRenderingEnabled, props.preserveMarkdownSource],
  );
  const [parsedLinkUrls, setParsedLinkUrls] = useState<ReadonlyArray<string>>([]);
  const onLinksChange = useCallback((links: MarkdownLinkOccurrence[]) => {
    const urls = [...new Set(links.map((link) => link.url))];
    setParsedLinkUrls((previous) =>
      previous.length === urls.length && previous.every((url, index) => url === urls[index])
        ? previous
        : urls,
    );
  }, []);
  const skillRegex = useMemo(() => enrichedSkillLinkRegex(props.skills), [props.skills]);
  const globalSkillRegex = useMemo(
    () => (skillRegex ? new RegExp(skillRegex.source, "gu") : null),
    [skillRegex],
  );
  // Skill links come from linkRecognition, which runs as the text is drawn, so
  // onLinksChange never reports them. Joined so a streaming tick keeps the value.
  const skillLinkKey = useMemo(
    () => (globalSkillRegex ? [...new Set(markdown.match(globalSkillRegex) ?? [])].join("\n") : ""),
    [markdown, globalSkillRegex],
  );
  const linkUrls = useMemo(
    () =>
      skillLinkKey
        ? [...new Set([...parsedLinkUrls, ...skillLinkKey.split("\n")])]
        : parsedLinkUrls,
    [parsedLinkUrls, skillLinkKey],
  );
  const { linkVariants, linkPillContent } = useEnrichedLinkVariants(linkUrls, props, fileHrefs);
  const linkRecognition = useMemo(() => ({ text: skillRegex ?? undefined }), [skillRegex]);
  const [activeMenu, setActiveMenu] = useState<{
    url: string;
    menu: NonNullable<ReturnType<NonNullable<typeof props.fileContextMenu>>>;
  } | null>(null);
  const { fileContextMenu, onFileContextMenuAction } = props;
  const onLinkPress = useCallback(
    (url: string) =>
      (fileHrefs.has(url) ? (props.onImagePress ?? props.onLinkPress) : props.onLinkPress)?.(url),
    [fileHrefs, props.onImagePress, props.onLinkPress],
  );
  const performMenuAction = useCallback(
    (url: string, actionId: string) => {
      if (actionId === "enriched-open-link") onLinkPress(url);
      else if (actionId === "enriched-copy-link") copyTextWithHaptic(url);
      else if (actionId === "enriched-share-link") void Share.share({ message: url });
      else onFileContextMenuAction?.(url, actionId);
    },
    [onLinkPress, onFileContextMenuAction],
  );
  const linkContextMenuItems = useMemo(
    () =>
      Platform.OS === "ios" && (fileContextMenu || props.onLinkPress || props.onImagePress)
        ? Object.fromEntries(
            linkUrls.map((url) => {
              const menu = fileContextMenu?.(url) ?? {
                title: url,
                actions: [
                  { id: "enriched-open-link", title: "Open link" },
                  { id: "enriched-copy-link", title: "Copy link" },
                  { id: "enriched-share-link", title: "Share link" },
                ],
              };
              return [
                enrichedLinkVariantPattern(url),
                menu.actions.map((action) => ({
                  text: action.title,
                  disabled: "disabled" in action && action.disabled,
                  onPress: () => performMenuAction(url, action.id),
                })),
              ];
            }),
          )
        : undefined,
    [linkUrls, fileContextMenu, props.onLinkPress, props.onImagePress, performMenuAction],
  );
  const selectionClipboard = useMemo(() => {
    const fragment = decodeComposerContextFragment(props.contextClipboardFragment);
    if (!fragment) return undefined;
    const references = collectComposerContextReferences(props.markdown);
    const linkTextByUrl = Object.fromEntries(
      references.flatMap((reference) => {
        const record = fragment.records.find((entry) => entry.contextId === reference.contextId);
        return record
          ? [
              [
                formatComposerContextHref(reference.kind, reference.contextId),
                formatComposerContextReference({ ...reference, label: record.label }),
              ],
            ]
          : [];
      }),
    );
    return {
      linkTextByUrl,
      htmlAttributes: {
        [GOAT_CONTEXT_CLIPBOARD_ATTRIBUTE]: encodeURIComponent(props.contextClipboardFragment!),
      },
      mimeTypes: { [GOAT_CONTEXT_CLIPBOARD_UTI]: props.contextClipboardFragment! },
    };
  }, [props.contextClipboardFragment, props.markdown]);
  const baseMarkdownStyle = useMemo(() => {
    const style = enrichedStyle(props.textStyle, themeAppearance === "dark");
    return {
      ...style,
      paragraph: props.textAlign
        ? { ...style.paragraph, textAlign: props.textAlign }
        : style.paragraph,
    };
  }, [props.textStyle, props.textAlign, themeAppearance]);
  // Link variants change as a message streams. The code renderer reads only the base style, so
  // it stays the same function and the library keeps its rendered blocks.
  const markdownStyle = useMemo(
    () => ({ ...baseMarkdownStyle, linkVariants }),
    [baseMarkdownStyle, linkVariants],
  );
  const renderers = useMemo(
    () => ({
      image: renderImage
        ? (block: MarkdownImageBlock) => {
            const element = renderImage({
              href: block.url,
              alt: block.altText || null,
              title: block.title || null,
            });
            return isValidElement(element) ? element : undefined;
          }
        : undefined,
      code: (block: MarkdownCodeBlock) =>
        codeBlockElement(
          block,
          props.textStyle,
          baseMarkdownStyle,
          mathRenderingEnabled,
          themeAppearance,
          selectionMenuConfig,
        ),
    }),
    [
      renderImage,
      props.textStyle,
      baseMarkdownStyle,
      mathRenderingEnabled,
      themeAppearance,
      selectionMenuConfig,
    ],
  );
  const resolveNativeImageSource = useRetryingImageSource(resolveImageSource);
  // Enriched asks about each image once, so a moved loopback address needs a fresh native view.
  const imageRouteKey = useMemo(() => {
    const routeKey = resolveImageSource?.routeKey;
    if (!routeKey) return "";
    return (
      markdownDocumentImageSources(props.markdown)
        .map(routeKey)
        .find((key) => key !== null) ?? ""
    );
  }, [props.markdown, resolveImageSource]);
  const streaming = props.streaming === true;
  const openCode = useMemo(() => streamingFenceCode(markdown, streaming), [markdown, streaming]);
  const hardSoftBreaks = !!(props.preserveSoftBreaks || props.preserveLeadingWhitespace);
  const md4cFlags = useMemo(
    () => ({
      latexMath: mathRenderingEnabled,
      hardSoftBreaks,
      admonitions: true,
      preserveWindowsPaths: true,
    }),
    [mathRenderingEnabled, hardSoftBreaks],
  );
  const wrapperStyle = useMemo(
    () =>
      props.marginTop === undefined && props.marginBottom === undefined
        ? MARKDOWN_CONTAINER_STYLE
        : {
            flexShrink: 1,
            minWidth: 0,
            marginTop: props.marginTop,
            marginBottom: props.marginBottom,
          },
    [props.marginTop, props.marginBottom],
  );
  const imagePressTarget = props.onImagePress ?? props.onLinkPress;
  const handleImagePress = useMemo(
    () => (imagePressTarget ? ({ url }: { url: string }) => imagePressTarget(url) : undefined),
    [imagePressTarget],
  );
  const hasLinkPress = Boolean(props.onLinkPress || props.onImagePress);
  const handleLinkPress = useMemo(
    () => (hasLinkPress ? ({ url }: { url: string }) => onLinkPress(url) : undefined),
    [hasLinkPress, onLinkPress],
  );
  const openAndroidMenuRef = useRef<(() => void) | undefined>(undefined);
  const onLinkLongPressProp = props.onLinkLongPress;
  const handleLinkLongPress = useMemo(() => {
    if (Platform.OS !== "android") return undefined;
    if (fileContextMenu) {
      return ({ url }: { url: string }) => {
        const menu = fileContextMenu(url) ?? {
          title: url,
          actions: [
            { id: "enriched-open-link", title: "Open link" },
            { id: "enriched-copy-link", title: "Copy link" },
          ],
        };
        setActiveMenu({ url, menu });
        openAndroidMenuRef.current?.();
      };
    }
    return onLinkLongPressProp
      ? ({ url }: { url: string }) => onLinkLongPressProp(url)
      : undefined;
  }, [fileContextMenu, onLinkLongPressProp]);

  const markdownElement = (
    <View style={wrapperStyle}>
      <OpenFenceCodeContext value={openCode}>
        <EnrichedMarkdownText
          key={imageRouteKey}
          markdown={displayMarkdown}
          markdownStyle={markdownStyle}
          writingDirection={props.writingDirection}
          onLinksChange={onLinksChange}
          renderers={renderers}
          resolveImageSource={resolveNativeImageSource}
          onImagePress={handleImagePress}
          linkRecognition={linkRecognition}
          containerStyle={MARKDOWN_CONTAINER_STYLE}
          flavor="github"
          selectable={props.selectable ?? true}
          selectionClipboard={selectionClipboard}
          selectionMenuConfig={selectionMenuConfig}
          selectionColor={props.textStyle.selectionColor}
          selectionHandleColor={props.textStyle.selectionHandleColor}
          md4cFlags={md4cFlags}
          enableTaskListItemToggle={props.onTaskListItemPress !== undefined}
          onTaskListItemPress={props.onTaskListItemPress}
          enableCodeBlockWrapToggle
          spoilerOverlay="solid"
          onLinkPress={handleLinkPress}
          onLinkLongPress={handleLinkLongPress}
          linkContextMenuItems={linkContextMenuItems}
          linkPillContent={linkPillContent}
        />
      </OpenFenceCodeContext>
    </View>
  );

  return Platform.OS === "android" && fileContextMenu ? (
    <Menu
      shouldOpenOnLongPress
      title={activeMenu?.menu.title}
      actions={
        activeMenu?.menu.actions.map((action) => ({
          id: action.id,
          title: action.title,
          attributes: { disabled: action.disabled },
        })) ?? []
      }
      onPressAction={({ nativeEvent }) => {
        if (activeMenu) performMenuAction(activeMenu.url, nativeEvent.event);
      }}
      style={MARKDOWN_CONTAINER_STYLE}
    >
      <MarkdownMenuAnchor openMenuRef={openAndroidMenuRef}>{markdownElement}</MarkdownMenuAnchor>
    </Menu>
  ) : (
    markdownElement
  );
}

function MarkdownMenuAnchor(props: {
  readonly openMenuRef: { current: (() => void) | undefined };
  readonly onLongPress?: () => void;
  readonly children: ReactNode;
}) {
  const { openMenuRef, onLongPress } = props;
  useLayoutEffect(() => {
    openMenuRef.current = onLongPress;
    return () => {
      if (openMenuRef.current === onLongPress) openMenuRef.current = undefined;
    };
  }, [openMenuRef, onLongPress]);
  return props.children;
}
