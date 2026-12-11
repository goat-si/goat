import * as Haptics from "expo-haptics";
import { lazy, memo, Suspense, useMemo, useState, type ReactNode } from "react";
import { Pressable, View } from "react-native";
import {
  codexArtifactTemplatePresentationLabel,
  type CodexArtifactTemplate,
} from "@goat2/client/codex-artifact-templates";
import { textDirection } from "@goat2/client/text-direction";
import {
  renderCodexInlineDirectivesAsMarkdown,
  splitCodexArtifactTemplateMarkdown,
} from "@goat2/shared/codexMarkdownDirectives";
import { Button } from "../../components/ui/Button";
import { SymbolView, type AppSymbolName } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { splitMarkdownDetails } from "../../lib/markdownDetails";
import { markdownWithAssistantInsights } from "../../lib/markdownAssistantInsights";
import { markdownReferenceDefinitions, withReferenceDefinitions } from "../../lib/markdownDocument";
import {
  SelectableMarkdownText,
  type MarkdownFileContextMenu,
  type MarkdownImageRenderer,
  type MarkdownImageSourceResolver,
  type MarkdownLinkCustomization,
  type NativeMarkdownTextStyle,
  type SelectableMarkdownSkill,
} from "../../native/SelectableMarkdownText";
import { splitLiveVisualBlocks, type LiveVisualBlockSegment } from "./liveVisualBlocks";
import { ThreadDisclosureChevron } from "./thread-work-log";

const LazyLiveVisualWebView = lazy(() =>
  import("./LiveVisualWebView").then((module) => ({ default: module.LiveVisualWebView })),
);

const LazyNativeChartCard = lazy(() =>
  import("./NativeChartCard").then((module) => ({ default: module.NativeChartCard })),
);

const CHART_CARD_SUSPENSE_HEIGHT = 240;

export { splitLiveVisualBlocks, type LiveVisualBlockSegment };

export interface MarkdownLinkHandlers {
  readonly onLinkPress: (href: string) => void;
  readonly fileContextMenu: (href: string) => MarkdownFileContextMenu | undefined;
  readonly onFileContextMenuAction: (href: string, actionId: string) => void;
  readonly onImagePress?: (href: string) => void;
  readonly resolveImageSource?: MarkdownImageSourceResolver;
  readonly fileEmbedLabel?: (href: string, standalone: boolean) => string | null;
  readonly linkCustomization?: (href: string) => MarkdownLinkCustomization | undefined;
}

export interface MarkdownStyleSet {
  readonly nativeTextStyle: NativeMarkdownTextStyle;
}

const ARTIFACT_TEMPLATE_SYMBOL_BY_KIND: Record<
  CodexArtifactTemplate["artifactKind"],
  AppSymbolName
> = {
  document: "doc.text",
  presentation: "chart.bar.xaxis",
  spreadsheet: "chart.bar.xaxis",
  site: "safari",
  "google-docs": "doc.text",
  "google-slides": "chart.bar.xaxis",
  "google-sheets": "chart.bar.xaxis",
  image: "camera",
  email: "text.bubble",
  slack: "text.bubble",
};

function ArtifactTemplateCard(props: {
  readonly template: CodexArtifactTemplate;
  readonly onUse?: ((template: CodexArtifactTemplate) => void) | undefined;
}) {
  const direction = textDirection(props.template.displayName);
  return (
    <View
      className="my-2 min-w-0 flex-row items-center gap-3 rounded-2xl border border-border bg-card px-3 py-3"
      style={direction ? { direction } : undefined}
    >
      <View className="relative h-10 w-10 shrink-0 items-center justify-center rounded-xl border border-border bg-subtle">
        <SymbolView
          name={ARTIFACT_TEMPLATE_SYMBOL_BY_KIND[props.template.artifactKind]}
          size={20}
          tintColorClassName="accent-foreground-muted"
          type="monochrome"
        />
        <View className="absolute -right-1 -bottom-1 h-4 w-4 items-center justify-center rounded-full bg-primary">
          <SymbolView
            name={{ ios: "sparkles", android: "auto_awesome" }}
            size={9}
            tintColorClassName="accent-primary-foreground"
            type="monochrome"
          />
        </View>
      </View>
      <View className="min-w-0 flex-1">
        <Text className="font-goat-bold text-sm text-foreground" numberOfLines={1}>
          {props.template.displayName}
        </Text>
        <Text className="text-xs text-foreground-muted">
          {codexArtifactTemplatePresentationLabel(props.template.artifactKind)}
        </Text>
      </View>
      {props.onUse ? (
        <Button
          label="Use template"
          tone="secondary"
          accessibilityLabel={`Use ${props.template.displayName} template`}
          onPress={() => props.onUse?.(props.template)}
        />
      ) : null}
    </View>
  );
}

type AssistantMarkdownSegment =
  | Extract<
      ReturnType<typeof splitCodexArtifactTemplateMarkdown>[number],
      { readonly kind: "artifact-template" }
    >
  | LiveVisualBlockSegment;

// Folds split first, so an artifact card inside a fold stays inside it.
export function AssistantMarkdownBlocks(props: {
  readonly markdown: string;
  readonly streaming?: boolean | undefined;
  /** The reply's reference definitions, passed down by the enclosing fold. */
  readonly definitions?: ReadonlyArray<string> | undefined;
  readonly iconSubtleColor: string;
  readonly markdownStyles: MarkdownStyleSet;
  readonly linkHandlers: MarkdownLinkHandlers;
  readonly onUseArtifactTemplate?: ((template: CodexArtifactTemplate) => void) | undefined;
  readonly onRequestVisualFix?: ((errorMessage: string) => void) | undefined;
  readonly visualScopeId?: string | undefined;
  readonly renderImage: MarkdownImageRenderer;
  readonly skills?: ReadonlyArray<SelectableMarkdownSkill> | undefined;
}) {
  const { blocks, definitions } = useMemo(() => {
    const blocks = splitMarkdownDetails(props.markdown).map((block) =>
      block.kind === "details"
        ? block
        : {
            ...block,
            segments: splitCodexArtifactTemplateMarkdown(block.markdown).flatMap<AssistantMarkdownSegment>(
              (segment) => {
                if (segment.kind === "artifact-template") {
                  return [segment];
                }
                return splitLiveVisualBlocks(segment.markdown, props.streaming === true).map(
                  (piece): LiveVisualBlockSegment => ({
                    ...piece,
                    sourceOffset: segment.sourceOffset + piece.sourceOffset,
                  }),
                );
              },
            ),
          },
    );
    const [first] = blocks;
    // A reply rendered as one document resolves its own references; skip the extra parse.
    const whole =
      blocks.length === 1 &&
      first?.kind === "markdown" &&
      first.segments.length === 1 &&
      first.segments[0]?.kind === "markdown";
    return {
      blocks,
      definitions: props.definitions ?? (whole ? [] : markdownReferenceDefinitions(props.markdown)),
    };
  }, [props.markdown, props.definitions, props.streaming]);
  return blocks.map((block) => {
    if (block.kind === "details") {
      return (
        <MarkdownDetailsFold
          key={`details:${block.sourceOffset}`}
          summary={block.summary}
          initiallyOpen={block.open}
          iconSubtleColor={props.iconSubtleColor}
        >
          <MemoizedFoldContent {...props} markdown={block.body} definitions={definitions} />
        </MarkdownDetailsFold>
      );
    }
    return block.segments.map((segment) => {
      const offset = block.sourceOffset + segment.sourceOffset;
      if (segment.kind === "artifact-template") {
        return (
          <ArtifactTemplateCard
            key={`artifact-template:${offset}`}
            template={segment.template}
            onUse={props.onUseArtifactTemplate}
          />
        );
      }
      if (segment.kind === "chart-json") {
        return (
          <Suspense
            key={`chart-json:${offset}`}
            fallback={
              <View
                style={{ height: CHART_CARD_SUSPENSE_HEIGHT }}
                className="my-2 w-full rounded-xl border border-border bg-card"
              />
            }
          >
            <LazyNativeChartCard
              rawJson={segment.rawJson}
              isFinal={segment.isFinal}
              title={segment.title}
              renderFallback={(code) => (
                <SelectableMarkdownText
                  markdown={`\`\`\`json\n${code}\n\`\`\``}
                  skills={props.skills}
                  textStyle={props.markdownStyles.nativeTextStyle}
                  streaming={false}
                  {...props.linkHandlers}
                  renderImage={props.renderImage}
                />
              )}
            />
          </Suspense>
        );
      }
      if (segment.kind === "live-html") {
        const visualId = props.visualScopeId
          ? `${props.visualScopeId}:live-html:${offset}`
          : `live-html:${offset}`;
        return (
          <Suspense key={`live-html:${offset}`} fallback={null}>
            <LazyLiveVisualWebView
              id={visualId}
              html={segment.html}
              isFinal={segment.isFinal}
              mode={segment.mode}
              compact={segment.compact}
              title={segment.title}
              onRequestFix={props.onRequestVisualFix}
            />
          </Suspense>
        );
      }
      if (segment.markdown.trim().length === 0) return null;
      return (
        <SelectableMarkdownText
          key={`markdown:${offset}`}
          markdown={markdownWithAssistantInsights(
            renderCodexInlineDirectivesAsMarkdown(
              withReferenceDefinitions(segment.markdown, definitions),
            ),
          )}
          skills={props.skills}
          textStyle={props.markdownStyles.nativeTextStyle}
          streaming={props.streaming}
          {...props.linkHandlers}
          renderImage={props.renderImage}
        />
      );
    });
  });
}

// Reparse the whole document above on every delta, but keep an unchanged fold quiet.
// Definitions remain part of the comparison: later reference definitions can change it.
const MemoizedFoldContent = memo(AssistantMarkdownBlocks, (previous, next) => {
  const keys = Object.keys(previous) as Array<keyof typeof previous>;
  return (
    keys.length === Object.keys(next).length &&
    keys.every((key) => {
      if (key !== "definitions") return Object.is(previous[key], next[key]);
      const a = previous.definitions;
      const b = next.definitions;
      return (
        a === b ||
        (a !== undefined &&
          b !== undefined &&
          a.length === b.length &&
          a.every((line, index) => line === b[index]))
      );
    })
  );
});

function MarkdownDetailsFold(props: {
  readonly summary: string;
  readonly initiallyOpen: boolean;
  readonly iconSubtleColor: string;
  readonly children: ReactNode;
}) {
  const [expanded, setExpanded] = useState(props.initiallyOpen);
  return (
    <View className="my-2 border-y border-border">
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={props.summary}
        accessibilityState={{ expanded }}
        hitSlop={4}
        className="min-h-10 flex-row items-center gap-2 py-2"
        onPress={() => {
          void Haptics.selectionAsync();
          setExpanded((value) => !value);
        }}
      >
        <ThreadDisclosureChevron
          expanded={expanded}
          collapsedDirection="right"
          size={12}
          tintColor={props.iconSubtleColor}
        />
        <Text className="min-w-0 shrink font-goat-medium text-sm text-foreground">
          {props.summary}
        </Text>
      </Pressable>
      {expanded ? <View className="pb-3 pl-5">{props.children}</View> : null}
    </View>
  );
}
