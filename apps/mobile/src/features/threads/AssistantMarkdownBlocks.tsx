import * as Haptics from "expo-haptics";
import { lazy, Suspense, useMemo, useState, type ReactNode } from "react";
import { Pressable, View } from "react-native";
import {
  codexArtifactTemplatePresentationLabel,
  type CodexArtifactTemplate,
} from "@goat/shared/codexArtifactTemplates";
import { textDirection } from "@goat/shared/textDirection";
import {
  renderCodexInlineDirectivesAsMarkdown,
  splitCodexArtifactTemplateMarkdown,
} from "@goat/shared/codexMarkdownDirectives";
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
import type { LiveVisualMode } from "./LiveVisualWebView";
import { ThreadDisclosureChevron } from "./thread-work-log";

const LazyLiveVisualWebView = lazy(() =>
  import("./LiveVisualWebView").then((module) => ({ default: module.LiveVisualWebView })),
);

const LazyNativeChartCard = lazy(() =>
  import("./NativeChartCard").then((module) => ({ default: module.NativeChartCard })),
);

const CHART_CARD_SUSPENSE_HEIGHT = 240;

export type LiveVisualBlockSegment =
  | {
      readonly kind: "markdown";
      readonly markdown: string;
      readonly sourceOffset: number;
    }
  | {
      readonly kind: "live-html";
      readonly html: string;
      readonly mode: LiveVisualMode;
      readonly cdn?: boolean | undefined;
      readonly compact?: boolean | undefined;
      readonly title?: string | undefined;
      readonly closed: boolean;
      readonly isFinal: boolean;
      readonly sourceOffset: number;
    }
  | {
      readonly kind: "chart-json";
      readonly rawJson: string;
      readonly title?: string | undefined;
      readonly closed: boolean;
      readonly isFinal: boolean;
      readonly sourceOffset: number;
    };

const LIVE_VISUAL_QUICK_CHECK = /live-html|chart-json/i;
const FENCE_OPEN_RE = /^ {0,3}(`{3,}|~{3,})([^\r\n]*)$/;

function parseLiveVisualMeta(meta: string): {
  readonly mode: LiveVisualMode;
  readonly cdn: boolean;
  readonly compact: boolean;
  readonly title?: string | undefined;
} {
  const mode: LiveVisualMode = /(?:^|\s)(?:wide|mode=wide)(?=\s|$)/i.test(meta)
    ? "wide"
    : "inline";
  const cdn = /(?:^|\s)cdn(?=\s|$)/i.test(meta);
  const compact = /(?:^|\s)(?:density=)?compact(?=\s|$)/i.test(meta);
  const titleMatch = /(?:^|\s)title=(?:"([^"]+)"|'([^']+)')/i.exec(meta);
  const title = (titleMatch?.[1] ?? titleMatch?.[2])?.trim();
  return title ? { mode, cdn, compact, title } : { mode, cdn, compact };
}

/**
 * Extracts fenced `live-html` and `chart-json` blocks (both streaming/unclosed and closed)
 * ahead of `SelectableMarkdownText` while respecting outer code fences and preserving exact
 * `sourceOffset`s so native text selection and streaming React keys remain stable.
 */
export function splitLiveVisualBlocks(
  markdown: string,
  streaming = false,
): ReadonlyArray<LiveVisualBlockSegment> {
  if (!LIVE_VISUAL_QUICK_CHECK.test(markdown)) {
    return [{ kind: "markdown", markdown, sourceOffset: 0 }];
  }

  const segments: LiveVisualBlockSegment[] = [];
  let cursor = 0;
  let markdownStart = 0;
  let outerFenceChar: "`" | "~" | null = null;
  let outerFenceLen = 0;

  while (cursor < markdown.length) {
    const lineStart = cursor;
    const newlineIdx = markdown.indexOf("\n", cursor);
    const lineEnd = newlineIdx === -1 ? markdown.length : newlineIdx;
    const nextCursor = newlineIdx === -1 ? markdown.length : newlineIdx + 1;
    const rawLine = markdown.slice(lineStart, lineEnd);
    const line = rawLine.endsWith("\r") ? rawLine.slice(0, -1) : rawLine;

    if (outerFenceChar !== null) {
      const trimmed = line.replace(/^ {0,3}/, "");
      if (
        trimmed.length >= outerFenceLen &&
        trimmed.startsWith(outerFenceChar.repeat(outerFenceLen)) &&
        new RegExp(`^${outerFenceChar}{${outerFenceLen},}[ \\t]*$`).test(trimmed)
      ) {
        outerFenceChar = null;
        outerFenceLen = 0;
      }
      cursor = nextCursor;
      continue;
    }

    const openMatch = FENCE_OPEN_RE.exec(line);
    if (!openMatch) {
      cursor = nextCursor;
      continue;
    }

    const fence = openMatch[1]!;
    const fenceChar = fence[0] as "`" | "~";
    const info = (openMatch[2] ?? "").trim();
    // CommonMark forbids backticks in a backtick fence's info string.
    if (fenceChar === "`" && info.includes("`")) {
      cursor = nextCursor;
      continue;
    }

    const firstSpace = info.search(/\s/);
    const lang = (firstSpace === -1 ? info : info.slice(0, firstSpace)).toLowerCase();
    if (lang !== "live-html" && lang !== "chart-json") {
      outerFenceChar = fenceChar;
      outerFenceLen = fence.length;
      cursor = nextCursor;
      continue;
    }

    const meta = firstSpace === -1 ? "" : info.slice(firstSpace + 1).trim();
    const { mode, cdn, compact, title } = parseLiveVisualMeta(meta);
    const bodyStart = nextCursor;
    let bodyEnd = markdown.length;
    let closed = false;
    let scan = bodyStart;
    const closePattern = new RegExp(`^ {0,3}${fenceChar}{${fence.length},}[ \\t]*$`);

    while (scan < markdown.length) {
      const scanLineStart = scan;
      const scanNewline = markdown.indexOf("\n", scan);
      const scanLineEnd = scanNewline === -1 ? markdown.length : scanNewline;
      const scanNext = scanNewline === -1 ? markdown.length : scanNewline + 1;
      const scanRaw = markdown.slice(scanLineStart, scanLineEnd);
      const scanLine = scanRaw.endsWith("\r") ? scanRaw.slice(0, -1) : scanRaw;
      if (closePattern.test(scanLine)) {
        bodyEnd = scanLineStart;
        closed = true;
        scan = scanNext;
        break;
      }
      scan = scanNext;
    }

    if (lineStart > markdownStart) {
      segments.push({
        kind: "markdown",
        markdown: markdown.slice(markdownStart, lineStart),
        sourceOffset: markdownStart,
      });
    }

    const body = markdown.slice(bodyStart, bodyEnd).replace(/\r?\n$/, "");
    if (lang === "chart-json") {
      segments.push({
        kind: "chart-json",
        rawJson: body,
        ...(title ? { title } : {}),
        closed,
        isFinal: closed || !streaming,
        sourceOffset: lineStart,
      });
    } else {
      segments.push({
        kind: "live-html",
        html: body,
        mode,
        ...(cdn ? { cdn: true } : {}),
        ...(compact ? { compact: true } : {}),
        ...(title ? { title } : {}),
        closed,
        isFinal: closed || !streaming,
        sourceOffset: lineStart,
      });
    }

    markdownStart = scan;
    cursor = scan;
  }

  if (segments.length === 0) {
    return [{ kind: "markdown", markdown, sourceOffset: 0 }];
  }

  if (markdownStart < markdown.length) {
    segments.push({
      kind: "markdown",
      markdown: markdown.slice(markdownStart),
      sourceOffset: markdownStart,
    });
  }

  return segments;
}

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
  readonly allowVisualCdn?: boolean | undefined;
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
          <AssistantMarkdownBlocks {...props} markdown={block.body} definitions={definitions} />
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
              cdn={segment.cdn}
              compact={segment.compact}
              allowCdn={props.allowVisualCdn}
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
