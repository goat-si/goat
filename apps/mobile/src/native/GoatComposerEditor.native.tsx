import {
  COMPOSER_PASTE_COLLAPSE_MIN_BYTES,
  COMPOSER_PASTE_COLLAPSE_MIN_LINES,
} from "@goat2/client";
import { PROVIDER_SEND_TURN_MAX_INPUT_CHARS } from "@goat2/contracts";
import { collectComposerInlineTokens } from "@goat2/shared/composerInlineTokens";
import { composerContextEditorTokens, composerSkillLabels } from "../lib/composerContext";
import { useComposerModelTokens } from "./useComposerModelTokens";
import { requireNativeView } from "expo";
import { TextInputWrapper } from "expo-paste-input";
import {
  useCallback,
  useEffect,
  useImperativeHandle,
  useMemo,
  useRef,
  useState,
  type Ref,
} from "react";
import type { NativeSyntheticEvent, ViewProps } from "react-native";
import { Platform, StyleSheet } from "react-native";

import {
  composerChipSizeSuffix,
  contextChipIcon,
  contextChipAccent,
  contextChipPresentation,
  contextRecordFileName,
} from "../lib/composerChipPresentation";
import {
  buildComposerBotMentionIndex,
  resolveComposerBotChip,
} from "../lib/composerBotMentions";
import { contextChipIconUri } from "../lib/contextChipIconSource";
import { MOBILE_TYPOGRAPHY } from "../lib/typography";
import { useNativePaste } from "../lib/useNativePaste";
import { FONT_FAMILIES } from "../lib/fontFamilies";
import { useAppearancePreferences } from "../features/settings/appearance/AppearancePreferencesProvider";
import { useUniwindTheme } from "../lib/useUniwindTheme";
import { createNativeComposerTheme } from "../lib/nativeComposerTheme";
import {
  acknowledgeComposerNativeEvent,
  assumeComposerControlledState,
  isComposerNativeEcho,
  pruneAcknowledgedComposerNativeEvents,
  resolveComposerControlledEventCount,
  type ComposerNativeEventSnapshot,
} from "./composerEditorRevision";
import type { ComposerEditorProps, ComposerEditorSelection } from "./GoatComposerEditor.types";

const NATIVE_MODULE_NAME = "GoatComposerEditor";
const EMPTY_SKILLS: NonNullable<ComposerEditorProps["skills"]> = [];

type NativeEditorEvent = NativeSyntheticEvent<{
  readonly value: string;
  readonly selection: ComposerEditorSelection;
  readonly eventCount: number;
  readonly replaceRevision?: number;
}>;

type NativeSelectionEvent = NativeSyntheticEvent<{
  readonly value: string;
  readonly selection: ComposerEditorSelection;
  readonly eventCount: number;
  readonly replaceRevision?: number;
}>;

type NativePasteImagesEvent = NativeSyntheticEvent<{
  readonly uris: ReadonlyArray<string>;
}>;

type NativePasteTextEvent = NativeSyntheticEvent<{
  readonly value: string;
  readonly eventCount: number;
  readonly text: string;
  readonly selection: ComposerEditorSelection;
  readonly replaceRevision?: number;
}>;

interface NativeComposerEditorRef {
  focus: () => Promise<void>;
  blur: () => Promise<void>;
  setSelection: (start: number, end: number) => Promise<void>;
}

interface NativeComposerEditorProps extends ViewProps {
  readonly ref?: Ref<NativeComposerEditorRef>;
  readonly controlledDocumentJson: string;
  readonly clipboardFragment: string;
  readonly themeJson: string;
  readonly placeholder: string;
  readonly fontFamily: string;
  readonly fontSize: number;
  readonly lineHeight: number;
  readonly contentInsetVertical: number;
  readonly singleLineCentered: boolean;
  readonly editable: boolean;
  readonly readOnly: boolean;
  readonly scrollEnabled: boolean;
  readonly autoFocus: boolean;
  readonly autoCorrect: boolean;
  readonly spellCheck: boolean;
  readonly onComposerChange: (event: NativeEditorEvent) => void;
  readonly onComposerSelectionChange?: (event: NativeSelectionEvent) => void;
  readonly onComposerPasteImages?: (event: NativePasteImagesEvent) => void;
  readonly onComposerContextPress?: (
    event: NativeSyntheticEvent<{ source: string; start: number; end: number }>,
  ) => void;
  readonly onComposerPasteContext?: (
    event: NativePasteTextEvent & NativeSyntheticEvent<{ fragment: string; html: string }>,
  ) => void;
  readonly textPasteThresholdBytes: number;
  readonly textPasteThresholdLines: number;
  readonly maxInputChars: number;
  readonly onComposerPasteText?: (event: NativePasteTextEvent) => void;
  readonly onComposerFocus?: () => void;
  readonly onComposerBlur?: () => void;
  readonly onComposerContentSizeChange?: (
    event: NativeSyntheticEvent<{ readonly width: number; readonly height: number }>,
  ) => void;
}

const NativeView = requireNativeView<NativeComposerEditorProps>(NATIVE_MODULE_NAME);

// A view command rejects with "Unable to find the view" when the composer's native view is
// unmounted, which can happen while an open question hides the composer slot. There is nothing
// to act on then.
function settleViewCommand(command: Promise<void> | undefined): void {
  command?.catch(() => undefined);
}

function basename(path: string): string {
  const separator = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  return separator >= 0 ? path.slice(separator + 1) : path;
}

export function ComposerEditor({
  ref,
  skills = EMPTY_SKILLS,
  selection,
  replaceRevision,
  replaceKeepsTyping = false,
  style,
  textStyle,
  onChangeText,
  onSelectionChange,
  onPasteImages,
  onPasteText,
  onFocus,
  onBlur,
  onContentSizeChange,
  contentInsetVertical = 0,
  ...props
}: ComposerEditorProps) {
  const nativeRef = useRef<NativeComposerEditorRef>(null);
  const mostRecentEventCountRef = useRef(0);
  const [mostRecentEventCount, setMostRecentEventCount] = useState(0);
  // Start history empty so restored drafts or recycled views receive a non-echo controlled payload.
  const [nativeEventSnapshots, setNativeEventSnapshots] = useState<
    ReadonlyArray<ComposerNativeEventSnapshot>
  >([]);
  // The text the parent last replaced itself (Send clears the box). It is one-shot: the next
  // native edit or a render showing other text ends it, so a later stale render of the same text
  // cannot erase newer keystrokes.
  const [replacement, setReplacement] = useState<{
    readonly revision: number | undefined;
    readonly value: string | null;
  }>(() => ({ revision: replaceRevision, value: null }));
  let replacedValue = replacement.value;
  if (replacement.revision !== replaceRevision) {
    replacedValue = props.value;
    setReplacement({ revision: replaceRevision, value: props.value });
  } else if (replacedValue !== null && replacedValue !== props.value) {
    replacedValue = null;
    setReplacement({ revision: replaceRevision, value: null });
  }
  // Tokens advance from the previous committed value; render-phase state keeps
  // an abandoned render from leaking a trailing token into the next one.
  const [confirmedTokens, setConfirmedTokens] = useState(() => ({
    value: props.value,
    tokens: collectComposerInlineTokens(props.value),
  }));
  let tokens = confirmedTokens.tokens;
  if (confirmedTokens.value !== props.value) {
    tokens = collectComposerInlineTokens(props.value, {
      preserveTrailingFrom: confirmedTokens.tokens,
    });
    setConfirmedTokens({ value: props.value, tokens });
  }
  const theme = useUniwindTheme();
  const handlePaste = useNativePaste((uris) => onPasteImages?.(uris));

  useImperativeHandle(
    ref,
    () => ({
      focus: () => settleViewCommand(nativeRef.current?.focus()),
      blur: () => settleViewCommand(nativeRef.current?.blur()),
      setSelection: (nextSelection) =>
        settleViewCommand(nativeRef.current?.setSelection(nextSelection.start, nextSelection.end)),
    }),
    [],
  );

  const skillLabels = useMemo(() => composerSkillLabels(skills), [skills]);
  const modelTokens = useComposerModelTokens(props.value);
  const botMentionIndex = useMemo(
    () => buildComposerBotMentionIndex(props.botMentions),
    [props.botMentions],
  );
  const chipTextColor = createNativeComposerTheme(theme).text;
  const tokensJson = useMemo(() => {
    return JSON.stringify(
      composerContextEditorTokens(props.value, tokens, skillLabels, modelTokens).map((token) => {
        if (token.type === "mention") {
          const botChip = resolveComposerBotChip(token.value, botMentionIndex, theme);
          if (botChip !== null) {
            return {
              type: "bot",
              source: token.source,
              start: token.start,
              end: token.end,
              accent: chipTextColor,
              label: botChip.label,
              detail: "",
              iconUri: botChip.iconUri,
              tintsIcon: false,
              botAvatar: botChip.botAvatar,
            };
          }
        }
        const record =
          token.type === "context"
            ? props.context?.records.find((record) => record.contextId === token.contextId)
            : undefined;
        const presentation = contextChipPresentation(
          token.type === "context" ? token.kind : token.type === "model" ? "skill" : token.type,
          record,
        );
        const icon = contextChipIcon(
          presentation,
          token.type === "mention" ? token.value : contextRecordFileName(record),
        );
        const appIconUri =
          token.type === "context" ? props.appChipIconUris?.get(token.contextId) : undefined;
        return {
          type: token.type === "model" ? "skill" : token.type,
          source: token.source,
          start: token.start,
          end: token.end,
          accent: contextChipAccent(presentation.accent, theme, chipTextColor),
          label:
            token.type === "skill"
              ? (skillLabels.get(token.value) ?? token.value)
              : token.type === "model"
                ? `${token.instanceId}/${token.model}`
                : token.type === "context"
                  ? `${token.label}${props.context?.records.some((record) => record.contextId === token.contextId) ? "" : " · unavailable"}`
                  : basename(token.value).normalize("NFC"),
          detail: token.type === "context" ? composerChipSizeSuffix(record) : "",
          iconUri: appIconUri ?? contextChipIconUri(icon),
          tintsIcon: appIconUri === undefined && icon.kind === "chip",
        };
      }),
    );
  }, [
    props.value,
    modelTokens,
    botMentionIndex,
    tokens,
    props.context,
    props.appChipIconUris,
    skillLabels,
    theme,
    chipTextColor,
  ]);
  // Every render resolves against the snapshot history, so a render whose
  // (value, selection) lags the acknowledged native state is stamped behind
  // the native revision and rejected by the editor instead of re-applying a
  // stale caret or stale text mid-typing.
  const controlledEventCount = resolveComposerControlledEventCount(
    props.value,
    selection ?? null,
    mostRecentEventCount,
    nativeEventSnapshots,
    replacedValue,
  );
  const acknowledgesLatestNativeEvent = isComposerNativeEcho(
    props.value,
    selection ?? null,
    mostRecentEventCount,
    nativeEventSnapshots,
  );
  const isNativeEcho =
    controlledEventCount === mostRecentEventCount && acknowledgesLatestNativeEvent;
  // Native applies a payload with a new replace revision over its own unrendered events, and its
  // later events report the revision, so the ones raised before the replacement are dropped.
  const nativeReplaceRevision = replaceRevision ?? 0;
  // The text JS last saw in the box: on Send, native keeps anything typed after it that JS never saw.
  const replaceBase =
    replacedValue === null || !replaceKeepsTyping
      ? null
      : (nativeEventSnapshots.at(-1)?.value ?? null);
  const controlledDocumentJson = useMemo(
    () =>
      JSON.stringify({
        value: props.value,
        selection: isNativeEcho ? null : (selection ?? null),
        tokensJson,
        mostRecentEventCount: controlledEventCount,
        isNativeEcho,
        replaceRevision: nativeReplaceRevision,
        replaceBase,
      }),
    [
      props.value,
      isNativeEcho,
      selection,
      tokensJson,
      controlledEventCount,
      nativeReplaceRevision,
      replaceBase,
    ],
  );
  useEffect(() => {
    if (!acknowledgesLatestNativeEvent) return;
    setNativeEventSnapshots((current) => {
      const pruned = pruneAcknowledgedComposerNativeEvents(current, mostRecentEventCount);
      return pruned.length === current.length ? current : pruned;
    });
  }, [acknowledgesLatestNativeEvent, mostRecentEventCount]);
  const assumedValue = props.value;
  useEffect(() => {
    // Newer native events make this payload stale; do not record it as applied.
    if (isNativeEcho || controlledEventCount !== mostRecentEventCountRef.current) return;
    setNativeEventSnapshots((current) => {
      const next = assumeComposerControlledState(current, controlledEventCount, assumedValue);
      return next.length === current.length &&
        next.every(
          (entry, index) =>
            entry.eventCount === current[index]?.eventCount &&
            entry.value === current[index]?.value &&
            entry.selection === current[index]?.selection,
        )
        ? current
        : next;
    });
  }, [
    assumedValue,
    controlledEventCount,
    isNativeEcho,
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Every changed native payload, including selection-only changes, must update the assumed native snapshot.
    controlledDocumentJson,
  ]);
  const acceptNativeEvent = useCallback(
    (
      eventCount: number,
      value: string,
      nextSelection: ComposerEditorSelection,
      eventReplaceRevision: number | undefined,
      currentReplaceRevision: number,
    ) => {
      const acknowledgedEventCount = acknowledgeComposerNativeEvent(
        mostRecentEventCountRef.current,
        eventCount,
        eventReplaceRevision,
        currentReplaceRevision,
      );
      if (acknowledgedEventCount === null) {
        return false;
      }
      mostRecentEventCountRef.current = acknowledgedEventCount;
      setReplacement((current) =>
        current.value === null ? current : { revision: current.revision, value: null },
      );
      setNativeEventSnapshots((current) => [
        ...current,
        {
          eventCount: acknowledgedEventCount,
          value,
          selection: nextSelection,
        },
      ]);
      return acknowledgedEventCount;
    },
    [],
  );
  const { systemColorsActive } = useAppearancePreferences();
  const themeJson = useMemo(
    () =>
      JSON.stringify({
        ...createNativeComposerTheme(theme),
        selection: Platform.OS === "android" || systemColorsActive ? theme["--color-focus"] : null,
      }),
    [theme, systemColorsActive],
  );
  const resolvedTextStyle = StyleSheet.flatten(textStyle) ?? {};
  const regularFontFamily = FONT_FAMILIES.regular;
  return (
    <TextInputWrapper onPaste={handlePaste} style={[{ minHeight: 0 }, style]}>
      <NativeView
        ref={nativeRef}
        controlledDocumentJson={controlledDocumentJson}
        clipboardFragment={props.clipboardFragment ?? ""}
        themeJson={themeJson}
        placeholder={props.placeholder ?? ""}
        fontFamily={
          typeof resolvedTextStyle.fontFamily === "string"
            ? resolvedTextStyle.fontFamily
            : regularFontFamily
        }
        fontSize={
          typeof resolvedTextStyle.fontSize === "number"
            ? resolvedTextStyle.fontSize
            : MOBILE_TYPOGRAPHY.body.fontSize
        }
        lineHeight={
          typeof resolvedTextStyle.lineHeight === "number"
            ? resolvedTextStyle.lineHeight
            : MOBILE_TYPOGRAPHY.body.lineHeight
        }
        contentInsetVertical={contentInsetVertical}
        singleLineCentered={props.singleLineCentered ?? false}
        editable={props.editable ?? true}
        readOnly={props.readOnly ?? false}
        scrollEnabled={props.scrollEnabled ?? true}
        autoFocus={props.autoFocus ?? false}
        autoCorrect={props.autoCorrect ?? true}
        spellCheck={props.spellCheck ?? true}
        textPasteThresholdBytes={onPasteText ? COMPOSER_PASTE_COLLAPSE_MIN_BYTES : 0}
        textPasteThresholdLines={onPasteText ? COMPOSER_PASTE_COLLAPSE_MIN_LINES : 0}
        maxInputChars={PROVIDER_SEND_TURN_MAX_INPUT_CHARS}
        style={{ flex: 1, minHeight: 0 }}
        onComposerChange={(event) => {
          const acknowledgedEventCount = acceptNativeEvent(
            event.nativeEvent.eventCount,
            event.nativeEvent.value,
            event.nativeEvent.selection,
            event.nativeEvent.replaceRevision,
            nativeReplaceRevision,
          );
          if (acknowledgedEventCount === false) return;
          onChangeText(event.nativeEvent.value);
          onSelectionChange?.(event.nativeEvent.selection);
          setMostRecentEventCount(acknowledgedEventCount);
        }}
        onComposerSelectionChange={(event) => {
          const acknowledgedEventCount = acceptNativeEvent(
            event.nativeEvent.eventCount,
            event.nativeEvent.value,
            event.nativeEvent.selection,
            event.nativeEvent.replaceRevision,
            nativeReplaceRevision,
          );
          if (acknowledgedEventCount === false) return;
          // Android selection events may precede text changes; publish text and revision together to reject stale drafts.
          if (event.nativeEvent.value !== props.value) {
            onChangeText(event.nativeEvent.value);
          }
          onSelectionChange?.(event.nativeEvent.selection);
          setMostRecentEventCount(acknowledgedEventCount);
        }}
        onComposerPasteImages={(event) => onPasteImages?.(event.nativeEvent.uris)}
        onComposerContextPress={(event) => props.onContextPress?.(event.nativeEvent)}
        onComposerPasteContext={(event) => {
          const paste = event.nativeEvent;
          const acknowledgedEventCount = acceptNativeEvent(
            paste.eventCount,
            paste.value,
            paste.selection,
            paste.replaceRevision,
            nativeReplaceRevision,
          );
          if (acknowledgedEventCount === false) return;
          onChangeText(paste.value);
          onSelectionChange?.(paste.selection);
          props.onPasteContext?.(paste);
          setMostRecentEventCount(acknowledgedEventCount);
        }}
        onComposerPasteText={(event) => {
          const paste = event.nativeEvent;
          const acknowledgedEventCount = acceptNativeEvent(
            paste.eventCount,
            paste.value,
            paste.selection,
            paste.replaceRevision,
            nativeReplaceRevision,
          );
          if (acknowledgedEventCount === false) return;
          // Sync before capturing async paste targets; props may lag the last native keystroke.
          onChangeText(paste.value);
          onSelectionChange?.(paste.selection);
          onPasteText?.(paste);
          setMostRecentEventCount(acknowledgedEventCount);
        }}
        onComposerFocus={onFocus}
        onComposerBlur={onBlur}
        onComposerContentSizeChange={
          onContentSizeChange === undefined
            ? undefined
            : (event) => onContentSizeChange(event.nativeEvent)
        }
      />
    </TextInputWrapper>
  );
}

export type {
  ComposerEditorHandle,
  ComposerEditorProps,
  ComposerEditorSelection,
  ComposerTextPaste,
} from "./GoatComposerEditor.types";
