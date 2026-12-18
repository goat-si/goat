import { settlePromise } from "@goat2/client-runtime/state/runtime";
import { useAtomValue } from "@effect/atom-react";
import { LegendList, type LegendListRef } from "@legendapp/list/react-native";
import { AsyncResult } from "effect/reactivity";
import type { ComponentType } from "react";
import { memo, useLayoutEffect, useRef, useState } from "react";
import {
  Platform,
  Pressable,
  RefreshControl,
  ScrollView,
  Text as NativeText,
  useWindowDimensions,
  View,
} from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { AppText as Text } from "../../components/ui/AppText";
import { LoadingStrip } from "../../components/ui/LoadingStrip";
import { NativeScrollView } from "../../native/NativeScrollViewMarker";
import { useNativeColumnLayoutMetrics } from "../../native/native-layout-metrics";
import {
  type NativeReviewDiffViewProps,
  resolveNativeReviewDiffView,
} from "../diffs/nativeReviewDiffSurface";
import { createNativeReviewDiffTheme } from "../review/nativeReviewDiffAdapter";
import { REVIEW_MONO_FONT_FAMILY, renderVisibleWhitespace } from "../review/reviewDiffRendering";
import type { HighlightedToken } from "../../lib/highlights";
import { cn } from "../../lib/cn";
import type { ResolvedMobileCodeSurface } from "../../lib/appearancePreferences";
import { useAppearanceCodeSurface } from "../settings/appearance/useAppearanceCodeSurface";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { useUniwindTheme } from "../../lib/useUniwindTheme";
import {
  buildNativeSourceTokens,
  NATIVE_SOURCE_CONTENT_WIDTH,
  nativeSourceRowId,
} from "./nativeSourceFileAdapter";
import { SourceText } from "@goat/mobile-source-text";

import {
  boundedSelectableSourceTokens,
  prepareSourceFileDocument,
  selectableSourceHtml,
} from "./source-file-document";
import { sourceHighlightAtom } from "./sourceHighlightingState";
import { createSourceLineScroll, sourceLineListWidth } from "./source-file-scroll";

// Only Android's selectable mode uses a WebView, so every other source view skips evaluating
// react-native-webview. The literal require keeps the module in Metro's static graph.
function loadSelectableSourceWebView(): typeof import("react-native-webview").WebView {
  return (require("react-native-webview") as typeof import("react-native-webview")).WebView;
}

interface SourceFileSurfaceProps {
  readonly contents: string;
  readonly path: string;
  readonly embedded?: boolean;
  readonly initialLine?: number | null;
  readonly headerInsetTop?: number;
  readonly selectable?: boolean;
  readonly onLongPressLine?: (line: number) => void;
  readonly onRefresh?: () => Promise<void> | void;
}

type SourceHighlightStatus = "highlighting" | "ready" | "error";

// Recycled rows get the same callback and their index, so moving the highlight re-renders
// only the two rows it leaves and reaches.
const HighlightedSourceLine = memo(function HighlightedSourceLine(props: {
  readonly codeSurface: ResolvedMobileCodeSurface;
  readonly index: number;
  readonly line: string;
  readonly tokens: ReadonlyArray<HighlightedToken> | null;
  readonly highlighted: boolean;
  readonly wordBreak: boolean;
  readonly onLongPressLine?: (line: number) => void;
}) {
  const { onLongPressLine, index } = props;
  const onLongPress = onLongPressLine ? () => onLongPressLine(index + 1) : undefined;
  const selectable = onLongPress === undefined;
  const row = (
    <View
      className={cn("flex-row", props.highlighted && "bg-primary/10")}
      style={{ minHeight: props.codeSurface.rowHeight }}
    >
      <NativeText
        className="select-none pr-3 text-right text-foreground-tertiary"
        style={{
          width: props.codeSurface.gutterWidth,
          fontFamily: REVIEW_MONO_FONT_FAMILY,
          fontSize: props.codeSurface.lineNumberFontSize,
          lineHeight: props.codeSurface.rowHeight,
        }}
      >
        {props.index + 1}
      </NativeText>
      <NativeText
        selectable={selectable}
        selectionColorClassName={Platform.OS === "android" ? "accent-focus/32" : undefined}
        numberOfLines={props.wordBreak ? undefined : 1}
        className="flex-1 font-normal text-foreground"
        style={{
          fontFamily: REVIEW_MONO_FONT_FAMILY,
          fontSize: props.codeSurface.fontSize,
          lineHeight: props.codeSurface.rowHeight,
          minWidth: props.wordBreak ? undefined : 320,
        }}
      >
        {props.tokens && props.tokens.length > 0
          ? (() => {
              let offset = 0;
              return props.tokens.map((token) => {
                const start = offset;
                offset += token.content.length;

                const fontWeight =
                  token.fontStyle !== null && (token.fontStyle & 2) === 2
                    ? ("700" as const)
                    : ("400" as const);
                const fontStyle =
                  token.fontStyle !== null && (token.fontStyle & 1) === 1
                    ? ("italic" as const)
                    : ("normal" as const);

                return (
                  <NativeText
                    key={`${start}:${token.content.length}:${token.color ?? ""}`}
                    selectable={selectable}
                    selectionColorClassName={
                      Platform.OS === "android" ? "accent-focus/32" : undefined
                    }
                    style={{
                      color: token.color ?? undefined,
                      fontFamily: REVIEW_MONO_FONT_FAMILY,
                      fontWeight,
                      fontStyle,
                    }}
                  >
                    {token.content.length > 0 ? renderVisibleWhitespace(token.content) : " "}
                  </NativeText>
                );
              });
            })()
          : renderVisibleWhitespace(props.line || " ")}
      </NativeText>
    </View>
  );
  return onLongPress ? (
    <Pressable
      onLongPress={onLongPress}
      accessibilityActions={[{ name: "longpress", label: "Select text" }]}
      onAccessibilityAction={(event) => {
        if (event.nativeEvent.actionName === "longpress") onLongPress();
      }}
    >
      {row}
    </Pressable>
  ) : (
    row
  );
});

function useSourceFileModel(props: SourceFileSurfaceProps) {
  const { themeAppearance: theme } = useAppearancePreferences();
  const document = prepareSourceFileDocument(props.contents);
  const { contents: normalizedContents, lines, rowsJson } = document;
  const targetIndex =
    props.initialLine !== null && props.initialLine !== undefined && props.initialLine > 0
      ? Math.min(Math.floor(props.initialLine) - 1, Math.max(0, lines.length - 1))
      : null;
  const highlightAtom = sourceHighlightAtom({
    path: props.path,
    contents: normalizedContents,
    theme,
  });
  const highlightResult = useAtomValue(highlightAtom);
  const tokens = AsyncResult.isSuccess(highlightResult) ? highlightResult.value : null;
  const status: SourceHighlightStatus = AsyncResult.isFailure(highlightResult)
    ? "error"
    : AsyncResult.isSuccess(highlightResult)
      ? "ready"
      : "highlighting";

  return { normalizedContents, lines, rowsJson, status, targetIndex, theme, tokens };
}

function SourceHighlightStatusView(props: { readonly status: SourceHighlightStatus }) {
  if (props.status === "highlighting") {
    return <LoadingStrip />;
  }
  if (props.status === "error") {
    return (
      <View className="border-b border-border bg-card px-4 py-2">
        <Text className="text-2xs font-goat-medium uppercase text-foreground-muted">
          Plain text
        </Text>
      </View>
    );
  }
  return null;
}

function useSourceFileRefresh(onRefresh: SourceFileSurfaceProps["onRefresh"]) {
  const [isPullRefreshing, setIsPullRefreshing] = useState(false);
  const handlePullToRefresh = async () => {
    if (!onRefresh) {
      return;
    }
    setIsPullRefreshing(true);
    // RefreshControl only needs the spinner cleared; the caller surfaces its own errors.
    await settlePromise(async () => onRefresh());
    setIsPullRefreshing(false);
  };
  return { isPullRefreshing, handlePullToRefresh };
}

function NativeSourceFileSurface(
  props: SourceFileSurfaceProps & {
    readonly NativeView: ComponentType<NativeReviewDiffViewProps>;
  },
) {
  const { NativeView, onLongPressLine, onRefresh } = props;
  const insets = useSafeAreaInsets();
  const columnMetrics = useNativeColumnLayoutMetrics();
  const safeArea = columnMetrics?.safeArea ?? insets;
  const { codeSurface, codeWordBreak, nativeSourceStyle } = useAppearanceCodeSurface();
  const { themeAppearance, themeId } = useAppearancePreferences();
  const appTheme = useUniwindTheme();
  const { width: viewportWidth } = useWindowDimensions();
  const { rowsJson, status, targetIndex, tokens } = useSourceFileModel(props);
  const { isPullRefreshing, handlePullToRefresh } = useSourceFileRefresh(onRefresh);
  const tokensJson = JSON.stringify(buildNativeSourceTokens(tokens));
  const selectedRowIdsJson = JSON.stringify(
    targetIndex === null ? [] : [nativeSourceRowId(targetIndex)],
  );
  const themeJson = JSON.stringify(createNativeReviewDiffTheme(themeAppearance, themeId, appTheme));
  const styleJson = JSON.stringify(nativeSourceStyle);
  const contentWidth = codeWordBreak
    ? Math.max(240, viewportWidth - codeSurface.gutterWidth - 24)
    : NATIVE_SOURCE_CONTENT_WIDTH;

  return (
    <View className="relative flex-1 bg-sheet">
      <SourceHighlightStatusView status={status} />
      <NativeView
        collapsable={false}
        testID="source-native-code-view"
        style={{ flex: 1 }}
        appearanceScheme={themeAppearance}
        contentResetKey={props.path}
        contentWidth={contentWidth}
        contentInsetTop={
          props.embedded || Platform.OS !== "ios" ? 0 : (props.headerInsetTop ?? safeArea.top)
        }
        contentInsetBottom={props.embedded ? 0 : safeArea.bottom + 8}
        initialRowIndex={targetIndex ?? -1}
        rowHeight={nativeSourceStyle.rowHeight ?? codeSurface.rowHeight}
        rowsJson={rowsJson}
        selectedRowIdsJson={selectedRowIdsJson}
        styleJson={styleJson}
        themeJson={themeJson}
        tokensJson={tokensJson}
        onPressLine={({ nativeEvent }) => {
          if (nativeEvent.gesture === "longPress" && nativeEvent.newLineNumber !== undefined)
            onLongPressLine?.(nativeEvent.newLineNumber);
        }}
        {...(onRefresh
          ? {
              refreshing: isPullRefreshing,
              onPullToRefresh: () => void handlePullToRefresh(),
            }
          : {})}
      />
    </View>
  );
}

function JavaScriptSourceFileSurface(props: SourceFileSurfaceProps) {
  const usesAutomaticInsets =
    Platform.OS === "ios" && !props.embedded && props.headerInsetTop !== 0;
  const appTheme = useUniwindTheme();
  const foreground = appTheme["--color-foreground"];
  const { codeSurface, codeWordBreak } = useAppearanceCodeSurface();
  const { width: viewportWidth, fontScale } = useWindowDimensions();
  const { normalizedContents, lines, status, targetIndex, theme, tokens } = useSourceFileModel(props);
  const selectableTokens = props.selectable ? boundedSelectableSourceTokens(tokens) : null;
  const listRef = useRef<LegendListRef>(null);
  const [lineScroll] = useState(createSourceLineScroll);
  const { isPullRefreshing, handlePullToRefresh } = useSourceFileRefresh(props.onRefresh);
  const refreshControl = props.onRefresh ? (
    <RefreshControl refreshing={isPullRefreshing} onRefresh={() => void handlePullToRefresh()} />
  ) : undefined;
  const usesLineList = !props.selectable;
  const usesWebSelection = props.selectable === true && Platform.OS === "android";

  // Layout effect so a pending jump is cancelled in the commit that swaps the file.
  useLayoutEffect(() => {
    if (targetIndex === null || !usesLineList) {
      return;
    }
    lineScroll.scrollToLine(listRef.current, targetIndex);
    return lineScroll.cancel;
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- The list remounts for another file or row height (its key), and the new list scrolls to the same line.
  }, [codeSurface.rowHeight, lineScroll, props.path, targetIndex, usesLineList]);

  const onLongPressLine = props.onLongPressLine;
  const renderLine = ({ item, index }: { item: string; index: number }) => (
    <HighlightedSourceLine
      codeSurface={codeSurface}
      index={index}
      line={item}
      tokens={tokens?.[index] ?? null}
      highlighted={index === targetIndex}
      wordBreak={codeWordBreak}
      onLongPressLine={onLongPressLine}
    />
  );
  // Recycled containers re-render a row only when its data or extraData changes.
  const extraData = { codeSurface, codeWordBreak, onLongPressLine, targetIndex, tokens };

  // One native text view permits document-wide selection; virtualized rows cannot.
  const selectableBlock =
    props.selectable && !usesWebSelection ? (
      <SourceText
        selectable
        selectionColorClassName={Platform.OS === "android" ? "accent-focus/32" : undefined}
        style={{
          color: foreground,
          fontFamily: REVIEW_MONO_FONT_FAMILY,
          fontSize: codeSurface.fontSize,
          lineHeight: codeSurface.rowHeight,
        }}
      >
        {selectableTokens
          ? lines.map(
              (
                line,
                index,
              ) => /* oxlint-disable react/no-array-index-key -- Source lines and highlight tokens are stateless positions within the loaded file. */ {
                  const lineTokens = selectableTokens[index] ?? null;
                  const body =
                    lineTokens && lineTokens.length > 0
                      ? lineTokens.map((token, tokenIndex) => (
                          <SourceText
                            key={`${index}:${tokenIndex}`}
                            style={{
                              color: token.color ?? foreground,
                              fontWeight:
                                token.fontStyle !== null && (token.fontStyle & 2) === 2
                                  ? "700"
                                  : "400",
                              fontStyle:
                                token.fontStyle !== null && (token.fontStyle & 1) === 1
                                  ? "italic"
                                  : "normal",
                            }}
                          >
                            {token.content}
                          </SourceText>
                        ))
                      : line;
                  return (
                    <SourceText key={index}>
                      {body}
                      {index < lines.length - 1 ? "\n" : ""}
                    </SourceText>
                  );
                } /* oxlint-enable react/no-array-index-key */,
            )
          : normalizedContents}
      </SourceText>
    ) : null;

  const list = (
    <LegendList
      // Fixed sizes are cached per line index, so another file or row height starts fresh.
      key={`${props.path}:${codeSurface.rowHeight}`}
      ref={listRef}
      renderScrollComponent={usesAutomaticInsets ? NativeScrollView : undefined}
      contentInsetAdjustmentBehavior={usesAutomaticInsets ? "automatic" : "never"}
      automaticallyAdjustsScrollIndicatorInsets={usesAutomaticInsets}
      refreshControl={refreshControl}
      data={lines}
      extraData={extraData}
      keyExtractor={(_line, index) => String(index)}
      recycleItems
      estimatedItemSize={codeSurface.rowHeight}
      getFixedItemSize={!codeWordBreak ? () => codeSurface.rowHeight : undefined}
      contentContainerStyle={{
        paddingBottom: codeSurface.rowHeight,
        paddingTop: 8,
      }}
      renderItem={renderLine}
      onScrollBeginDrag={lineScroll.cancel}
    />
  );
  const unwrappedListWidth = codeWordBreak
    ? 0
    : sourceLineListWidth({
        lines,
        // Line text follows the system text size.
        fontSize: codeSurface.fontSize * fontScale,
        gutterWidth: codeSurface.gutterWidth,
        viewportWidth,
        maxWidth: NATIVE_SOURCE_CONTENT_WIDTH,
      });

  const SelectableSourceWebView = usesWebSelection ? loadSelectableSourceWebView() : null;
  const webSelection = SelectableSourceWebView ? (
    <SelectableSourceWebView
      source={{
        html: selectableSourceHtml(normalizedContents, {
          foreground,
          selection: appTheme["--color-focus"],
          fontSize: codeSurface.fontSize,
          rowHeight: codeSurface.rowHeight,
          wordBreak: codeWordBreak,
          colorScheme: theme,
          tokens: selectableTokens,
        }),
      }}
      originWhitelist={["*"]}
      injectedJavaScript={`addEventListener("copy",(event)=>{event.clipboardData.setData("text/plain",getSelection().toString());event.preventDefault();});${targetIndex === null ? "" : `const line=document.getElementById("L${targetIndex + 1}");const reveal=()=>line?.scrollIntoView({block:"center"});reveal();addEventListener("resize",reveal,{once:true});`}true;`}
      domStorageEnabled={false}
      cacheEnabled={false}
      setSupportMultipleWindows={false}
      onShouldStartLoadWithRequest={(request) => request.url === "about:blank"}
      style={{ flex: 1, backgroundColor: "transparent" }}
    />
  ) : null;
  const padded = (
    <ScrollView
      refreshControl={refreshControl}
      className="flex-1"
      contentInsetAdjustmentBehavior={usesAutomaticInsets ? "automatic" : "never"}
      automaticallyAdjustsScrollIndicatorInsets={usesAutomaticInsets}
      contentContainerStyle={{
        paddingBottom: codeSurface.rowHeight,
        paddingHorizontal: 12,
        paddingTop: 8,
      }}
    >
      {selectableBlock}
    </ScrollView>
  );

  return (
    <View className="relative flex-1 bg-sheet">
      {usesWebSelection ? null : <SourceHighlightStatusView status={status} />}
      {usesLineList ? (
        codeWordBreak ? (
          list
        ) : (
          <ScrollView horizontal bounces={false} className="flex-1">
            <View style={{ width: unwrappedListWidth }}>{list}</View>
          </ScrollView>
        )
      ) : usesWebSelection ? (
        webSelection
      ) : codeWordBreak ? (
        padded
      ) : (
        <ScrollView horizontal bounces={false} className="flex-1">
          {padded}
        </ScrollView>
      )}
    </View>
  );
}

export function SourceFileSurface(props: SourceFileSurfaceProps) {
  const NativeView = resolveNativeReviewDiffView();
  const { codeWordBreak } = useAppearanceCodeSurface();
  const surface =
    NativeView && !codeWordBreak && !props.selectable ? (
      <NativeSourceFileSurface {...props} NativeView={NativeView} />
    ) : (
      <JavaScriptSourceFileSurface {...props} />
    );
  return surface;
}
