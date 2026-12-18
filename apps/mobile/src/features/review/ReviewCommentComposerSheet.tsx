import { useNavigation, type StaticScreenProps } from "@react-navigation/native";
import { TextInputWrapper } from "expo-paste-input";
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { LegendList } from "@legendapp/list/react-native";
import { sourceLineListWidth } from "../files/source-file-scroll";
import { Platform, Pressable, ScrollView, View, useWindowDimensions } from "react-native";
import { KeyboardAvoidingView, KeyboardStickyView } from "react-native-keyboard-controller";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import * as Dialog from "../../components/ui/Dialog";
import { FilePreviewModal, type FilePreviewSource } from "../../components/FilePreviewModal";

import { AppText as Text, AppTextInput as TextInput } from "../../components/ui/AppText";
import { SymbolView } from "../../components/ui/AppSymbol";
import { ComposerAttachmentStrip } from "../../components/ComposerAttachmentStrip";
import { ControlPill } from "../../components/ui/ControlPill";
import { cn } from "../../lib/cn";
import type { DraftComposerImageAttachment } from "../../lib/composerImages";
import { convertPastedImagesToAttachments, pickComposerDraftImages } from "../../lib/composerImages";
import { useNativePaste } from "../../lib/useNativePaste";
import { retainComposerAttachmentFile } from "../../lib/composerAttachmentFiles";
import { releaseUnusedComposerAttachmentFiles } from "../../state/use-composer-drafts";
import { setPendingConnectionError } from "../../state/use-remote-environment-registry";
import { appendReviewCommentToDraft } from "../../state/thread-draft-review";
import {
  clearReviewCommentTarget,
  formatReviewCommentContext,
  getReviewUnifiedLineNumber,
  getSelectedReviewCommentLines,
  useReviewCommentTarget,
} from "./reviewCommentSelection";
import { useAppearanceCodeSurface } from "../settings/appearance/useAppearanceCodeSurface";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { changeTone, DiffTokenText, ReviewChangeBar } from "./reviewDiffRendering";
import { highlightReviewSelectedLines } from "./highlightReviewSelectedLines";
import { useSafeGT } from "../../i18n/safeGT";

const REVIEW_COMMENT_PREVIEW_MAX_LINES = 5;
// The widest the native source view lays out a line list; the preview keeps to the same bound.
const REVIEW_COMMENT_PREVIEW_MAX_WIDTH = 32_000;
const NO_LINES: ReturnType<typeof getSelectedReviewCommentLines> = [];
const NO_HIGHLIGHTS: ReturnType<typeof highlightReviewSelectedLines> = {};

function releaseImages(images: ReadonlyArray<DraftComposerImageAttachment>) {
  void releaseUnusedComposerAttachmentFiles(images).catch((error) =>
    console.warn("[review comment] could not release attachment files", error),
  );
}

type ReviewCommentComposerSheetProps = StaticScreenProps<{
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
}>;

const PreviewLine = memo(function PreviewLine({
  line,
  rowHeight,
  fontSize,
  highlightedLinesById,
}: {
  line: ReturnType<typeof getSelectedReviewCommentLines>[number];
  rowHeight: number;
  fontSize: number;
  highlightedLinesById: ReturnType<typeof highlightReviewSelectedLines>;
}) {
  return (
    <View
      className={cn("flex-row items-start", changeTone(line.change))}
      style={{ height: rowHeight }}
    >
      <ReviewChangeBar change={line.change} height={rowHeight} />
      <Text className="w-9 py-1 pr-1 text-right text-2xs font-mono text-foreground-muted">
        {getReviewUnifiedLineNumber(line) ?? ""}
      </Text>
      <View className="min-w-0 flex-1 shrink-0 px-1 py-1">
        <DiffTokenText
          fallback={line.content}
          tokens={highlightedLinesById[line.id] ?? null}
          change={line.change}
          fontSize={fontSize}
          lineHeight={rowHeight}
        />
      </View>
    </View>
  );
});

export function ReviewCommentComposerSheet(props: ReviewCommentComposerSheetProps) {
  const gt = useSafeGT();
  const isAndroid = Platform.OS === "android";
  const navigation = useNavigation();
  const insets = useSafeAreaInsets();
  const { width, fontScale } = useWindowDimensions();
  const { themeAppearance: selectedTheme } = useAppearancePreferences();
  const target = useReviewCommentTarget();
  const { codeSurface } = useAppearanceCodeSurface();
  const { environmentId, threadId } = props.route.params;
  const [commentText, setCommentText] = useState("");
  const [attachments, setAttachments] = useState<ReadonlyArray<DraftComposerImageAttachment>>([]);
  const ownedImages = useRef(new Map<string, () => void>());
  const pickerLifetime = useRef<AbortController | null>(null);
  const [previewFile, setPreviewFile] = useState<FilePreviewSource | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- picker results belong to this sheet's lifetime
  useEffect(() => {
    const controller = new AbortController();
    pickerLifetime.current = controller;
    return () => {
      controller.abort();
      pickerLifetime.current = null;
      for (const release of ownedImages.current.values()) release();
      ownedImages.current.clear();
    };
  }, []);

  const addImages = (images: ReadonlyArray<DraftComposerImageAttachment>, signal: AbortSignal) => {
    if (signal.aborted) {
      releaseImages(images);
      return;
    }
    for (const image of images) {
      if (image.fileUri) {
        ownedImages.current.set(
          image.id,
          retainComposerAttachmentFile(image.fileUri, () => releaseImages([image])),
        );
      }
    }
    setAttachments((current) => [...current, ...images]);
  };

  const { selectedLines, highlightedLinesById } = useMemo(() => {
    if (!target) return { selectedLines: NO_LINES, highlightedLinesById: NO_HIGHLIGHTS };
    const lines = getSelectedReviewCommentLines(target);
    return {
      selectedLines: lines,
      highlightedLinesById: highlightReviewSelectedLines({
        filePath: target.filePath,
        lines,
        theme: selectedTheme,
      }),
    };
  }, [selectedTheme, target]);
  const firstLine = selectedLines[0] ?? null;
  const lastLine = selectedLines[selectedLines.length - 1] ?? null;
  const firstNumber = firstLine ? getReviewUnifiedLineNumber(firstLine) : null;
  const lastNumber = lastLine ? getReviewUnifiedLineNumber(lastLine) : null;
  const canSubmit =
    commentText.trim().length > 0 && target !== null && !!environmentId && !!threadId;
  const selectionLabel =
    selectedLines.length === 1
      ? firstNumber !== null
        ? gt("Line {line}", { line: firstNumber })
        : gt("File comment")
      : firstNumber !== null && lastNumber !== null && firstNumber < lastNumber
        ? gt("Lines {start}-{end}", { start: firstNumber, end: lastNumber })
        : gt("{count} lines selected", { count: selectedLines.length });
  const previewHeight = Math.max(
    Math.min(selectedLines.length, REVIEW_COMMENT_PREVIEW_MAX_LINES) * codeSurface.rowHeight,
    codeSurface.rowHeight,
  );
  const previewViewportWidth = Math.max(width - 40, 280);
  const previewListWidth = sourceLineListWidth({
    lines: selectedLines.map((line) => line.content),
    fontSize: codeSurface.fontSize * fontScale,
    gutterWidth: 48,
    viewportWidth: previewViewportWidth,
    maxWidth: REVIEW_COMMENT_PREVIEW_MAX_WIDTH,
  });
  const dismissComposer = useCallback(() => {
    clearReviewCommentTarget();
    navigation.goBack();
  }, [navigation]);
  const handleNativePaste = useNativePaste((uris) => {
    const signal = pickerLifetime.current?.signal;
    if (!signal || signal.aborted) return;
    void (async () => {
      try {
        const result = await convertPastedImagesToAttachments({
          uris,
          existingCount: attachments.length,
        });
        if (result.attachments.length > 0) {
          addImages(result.attachments, signal);
        }
        if (result.error) Dialog.alert(gt("Could not paste image"), result.error);
      } catch (error) {
        console.error("[review comment] error converting pasted images", error);
      }
    })();
  });

  async function handlePickImages(): Promise<void> {
    const signal = pickerLifetime.current?.signal;
    if (!signal || signal.aborted) return;
    const result = await pickComposerDraftImages({ existingCount: attachments.length });
    if (result.images.length > 0) {
      addImages(result.images, signal);
    }
    if (!signal.aborted && result.error) {
      setPendingConnectionError(result.error);
    }
  }

  const handleSubmit = useCallback(() => {
    if (!target || !environmentId || !threadId || commentText.trim().length === 0) {
      return;
    }

    appendReviewCommentToDraft({
      environmentId,
      threadId,
      text: formatReviewCommentContext(target, commentText),
      attachments,
    });
    for (const release of ownedImages.current.values()) release();
    ownedImages.current.clear();
    setAttachments([]);
    dismissComposer();
  }, [attachments, commentText, dismissComposer, environmentId, target, threadId]);

  return (
    <View className="flex-1 bg-sheet">
      <KeyboardAvoidingView automaticOffset behavior="padding" className="flex-1">
        <View
          className="flex-1 px-5"
          style={{
            paddingTop: isAndroid ? insets.top + 8 : 8,
            paddingBottom: target
              ? isAndroid
                ? 8 + 48 + Math.max(insets.bottom, 10)
                : 0
              : Math.max(insets.bottom, 18),
          }}
        >
          <View className="flex-row items-center justify-between py-2">
            <Pressable
              className="bg-subtle h-12 w-12 items-center justify-center rounded-full"
              onPress={dismissComposer}
            >
              <SymbolView
                name="xmark"
                size={18}
                tintColorClassName={"accent-icon"}
                type="monochrome"
              />
            </Pressable>

            <Text className="text-lg font-goat-bold text-foreground">{gt("Add Comment")}</Text>

            <View className="h-12 w-12" />
          </View>

          {!target ? (
            <View className="rounded-[22px] border border-border bg-card px-4 py-5">
              <Text className="text-base font-goat-bold text-foreground">{gt("No selection")}</Text>
              <Text className="mt-1 text-sm leading-normal text-foreground-muted">
                {gt("Select a diff line or range first.")}
              </Text>
            </View>
          ) : (
            <View className="min-h-0 flex-1 gap-4">
              <View className="gap-1 px-1">
                <Text className="text-2xs font-goat-bold uppercase text-foreground-muted">
                  {selectionLabel}
                </Text>
                <Text
                  className="font-mono text-xs leading-snug text-foreground-muted"
                  ellipsizeMode="middle"
                  numberOfLines={2}
                >
                  {target.filePath}
                </Text>
              </View>

              <View className="overflow-hidden rounded-[22px] border border-border bg-card">
                <ScrollView
                  horizontal
                  bounces={false}
                  keyboardShouldPersistTaps="always"
                  showsHorizontalScrollIndicator={false}
                >
                  <LegendList
                    key={codeSurface.rowHeight}
                    data={selectedLines}
                    keyExtractor={(line) => line.id}
                    recycleItems
                    estimatedItemSize={codeSurface.rowHeight}
                    getFixedItemSize={() => codeSurface.rowHeight}
                    bounces={false}
                    scrollEnabled={selectedLines.length > REVIEW_COMMENT_PREVIEW_MAX_LINES}
                    nestedScrollEnabled
                    keyboardShouldPersistTaps="always"
                    showsVerticalScrollIndicator={
                      selectedLines.length > REVIEW_COMMENT_PREVIEW_MAX_LINES
                    }
                    style={{ height: previewHeight, width: previewListWidth }}
                    extraData={{ highlightedLinesById, codeSurface }}
                    renderItem={({ item }) => (
                      <PreviewLine
                        line={item}
                        rowHeight={codeSurface.rowHeight}
                        fontSize={codeSurface.fontSize}
                        highlightedLinesById={highlightedLinesById}
                      />
                    )}
                  />
                </ScrollView>
              </View>

              <View className="min-h-0 flex-1 gap-2">
                <Text className="text-sm font-goat-bold text-foreground">{gt("Comment")}</Text>
                <View className="min-h-[132px] flex-1 overflow-hidden rounded-[20px] border border-border bg-card">
                  <View className="min-h-0 flex-1 px-4 pt-3.5">
                    <TextInputWrapper onPaste={handleNativePaste} style={{ flex: 1, minHeight: 0 }}>
                      <TextInput
                        autoFocus
                        multiline
                        scrollEnabled
                        placeholder={gt("Leave a comment...")}
                        textAlignVertical="top"
                        value={commentText}
                        onChangeText={setCommentText}
                        className="h-full min-h-0 flex-1 border-0 bg-transparent px-0 py-0 font-sans text-base"
                      />
                    </TextInputWrapper>
                  </View>
                  {attachments.length > 0 ? (
                    <View className="px-4 pb-3 pt-2">
                      <ComposerAttachmentStrip
                        attachments={attachments}
                        imageBorderRadius={16}
                        imageSize={60}
                        onPressPreview={setPreviewFile}
                        removeButtonPlacement="gutter"
                        onRemove={(imageId) => {
                          ownedImages.current.get(imageId)?.();
                          ownedImages.current.delete(imageId);
                          setAttachments((current) =>
                            current.filter((image) => image.id !== imageId),
                          );
                        }}
                      />
                    </View>
                  ) : null}
                </View>
              </View>
            </View>
          )}
        </View>
        {!isAndroid && target ? (
          <View className="flex-row items-center gap-3 bg-sheet px-5 py-2">
            <ControlPill
              accessibilityLabel={gt("Add image")}
              icon="plus"
              onPress={() => void handlePickImages()}
            />
            <View className="flex-1" />
            <ControlPill
              accessibilityLabel={gt("Comment", { $context: "verb" })}
              icon="arrow.up"
              label={gt("Comment", { $context: "verb" })}
              variant="primary"
              disabled={!canSubmit}
              onPress={handleSubmit}
            />
          </View>
        ) : null}
      </KeyboardAvoidingView>
      {isAndroid && target ? (
        <KeyboardStickyView
          className="absolute inset-x-0 bottom-0"
          offset={{ closed: 0, opened: 0 }}
        >
          <View
            className="flex-row items-center gap-3 border-t border-border bg-sheet px-5 pt-2"
            style={{ paddingBottom: Math.max(insets.bottom, 10) }}
          >
            <ControlPill
              accessibilityLabel={gt("Add image")}
              icon="plus"
              onPress={() => void handlePickImages()}
            />
            <View className="flex-1" />
            <ControlPill
              accessibilityLabel={gt("Comment", { $context: "verb" })}
              icon="arrow.up"
              label={gt("Comment", { $context: "verb" })}
              variant="primary"
              disabled={!canSubmit}
              onPress={handleSubmit}
            />
          </View>
        </KeyboardStickyView>
      ) : null}
      <FilePreviewModal source={previewFile} onRequestClose={() => setPreviewFile(null)} />
    </View>
  );
}
