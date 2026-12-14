import { useAtomValue } from "@effect/atom-react";
import { replaceTextSelection } from "@goat2/client/text-paste";
import type { EnvironmentId } from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";
import { useLayoutEffect, useRef, useState, type ComponentProps, type ReactNode, type RefObject } from "react";
import { Platform, View } from "react-native";
import Animated, { FadeOut, ReduceMotion } from "react-native-reanimated";

import { ComposerActionButton } from "../../components/ComposerToolbar";
import { useSafeGT } from "../../i18n/safeGT";
import { MOBILE_COMPOSER } from "../../lib/designTokens";
import type { DraftComposerAttachment } from "../../lib/composerImages";
import { themeColorWithAlpha } from "../../lib/mobileTheme";
import { ComposerEditor, type ComposerEditorHandle } from "../../native/GoatComposerEditor";
import { useSidebarWorkspaceTabs } from "../workspace/useSystemWorkspaceTabBar";
import { mobilePreferencesAtom } from "../../state/preferences";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { useComposerTextRole } from "../settings/appearance/useScaledTextRole";
import { ComposerSurface } from "../threads/ComposerSurface";
import { COMPOSER_ATTACHMENT_ENTERING } from "../threads/composerVisualConstants";
import { useStableComposerEvent } from "../threads/useStableComposerEvent";
import { useCompactComposerEditor } from "../threads/useCompactComposerEditor";
import {
  ComposerDictationCancelAction,
  ComposerDictationDraftContent,
  ComposerDictationPrimaryAction,
  ComposerDictationStartAction,
  ComposerDictationStatus,
  ComposerDictationToolbar,
} from "../voice-input/ComposerDictationControl";
import { GoatBotAttachmentStrip, discardGoatBotPaste } from "./GoatBotComposerAttachments";
import { GoatBotModelPill } from "./GoatBotModelPill";
import { GoatBotSuggestTray } from "./GoatBotSuggestTray";
import {
  applyGoatBotSuggestion,
  detectGoatBotTrigger,
  goatBotCaretAfterEdit,
  goatBotSuggestions,
  type GoatBotSuggestion,
  type GoatBotTriggerSources,
} from "./goatBotComposerTriggers";
import type { GoatBotModelPillMenu } from "./goatBotModelPillMenu";
import { LivePrimaryAction } from "../../components/LivePrimaryAction";
import { useGoatBotDictation, type GoatBotVoiceTarget } from "./useGoatBotDictation";
import type { GoatBotComposerStopControl } from "./useGoatBotTurnStop";

/**
 * The bot chat's message box: a compact 1-row glass pill (`[ +  Message  [Provider v]  [Mic]  (↑) ]`)
 * matching `ThreadComposer`, expanding smoothly into two rows only when text wraps onto 2+ lines or
 * attachments exist. While dictation runs the row flips to its dictation controls. Send stays in
 * the theme's neutral ink for every bot; a member's color never reaches the composer.
 */
export function GoatBotComposer(props: {
  readonly title: string;
  readonly inputRef: RefObject<ComposerEditorHandle | null>;
  readonly text: string;
  /** Bumped each time the owner replaces `text` itself (Send, a drafted request). */
  readonly replaceRevision?: number | undefined;
  /** The last replacement was Send clearing the box: native keeps typing made after it. */
  readonly replaceKeepsTyping?: boolean | undefined;
  readonly onChangeText: (text: string) => void;
  /** The chat takes messages now; otherwise the box is read-only and Send is off. */
  readonly editable: boolean;
  readonly canSend: boolean;
  readonly onSend: () => void;
  /** Interrupts the bot's active turn when the composer draft is empty. */
  readonly turnStop?: GoatBotComposerStopControl | null | undefined;
  /** The chat's +: its menu, or a task's attach button; null when nothing can be added. */
  readonly plus: ReactNode;
  readonly modelMenu: GoatBotModelPillMenu | null;
  readonly onOpenModelSettings?: (() => void) | undefined;
  readonly onClearSession?: (() => void) | undefined;
  /** Whose dictation the mic starts; null while the chat has nowhere to send. */
  readonly voice: GoatBotVoiceTarget | null;
  readonly attachments: ReadonlyArray<DraftComposerAttachment>;
  readonly environmentId: EnvironmentId | null;
  readonly onRemoveAttachment: (id: string) => void;
  /** Takes images pasted into the box as files of the message; absent where the chat takes none. */
  readonly onPasteImages?: ((uris: ReadonlyArray<string>) => void) | undefined;
  /** Its bottom padding, which follows the keyboard. */
  readonly paddingStyle: ComponentProps<typeof Animated.View>["style"];
  /**
   * What `$` (skills), `@` (bots, threads, machines) and `/` (commands) suggest while typing;
   * absent where the box offers no suggestions.
   */
  readonly triggerSources?: GoatBotTriggerSources | null | undefined;
  /**
   * A `@` pick of a bot addresses the message to it (the box shows "To <bot>") and leaves no `@handle` in the text;
   * absent where a pick inserts `@handle` as text (a task's thread).
   */
  readonly onPickBot?: ((botId: string) => void) | undefined;
  /** The cards above the surface: live status, approvals, naming, model notice, question chip. */
  readonly children?: ReactNode;
}) {
  const { inputRef, onPasteImages, onChangeText } = props;
  const gt = useSafeGT();
  const composerPanel = useAppearancePreferences().themeVariables["--color-composer-panel"];
  const foreground = useAppearancePreferences().themeVariables["--color-foreground"];
  const bodyText = useComposerTextRole();
  const compactEditor = useCompactComposerEditor(bodyText, props.text, {
    forceExpanded: props.attachments.length > 0,
  });
  const dictation = useGoatBotDictation({
    target: props.voice,
    label: props.title,
    text: props.text,
    editable: props.editable,
    onChangeText: props.onChangeText,
  });
  const { voice, presentation, presented } = dictation;
  const voiceAvailable = voice.isAvailable && props.voice !== null;
  const hasDraft = props.text.trim().length > 0 || props.attachments.length > 0;
  const turnStop = props.turnStop ?? null;
  const showStopAction = !hasDraft && turnStop !== null && turnStop.showStop;
  const stopAccessibilityLabel = turnStop?.pending
    ? gt("Stopping {title}'s current turn", { title: props.title })
    : gt("Stop {title}'s current turn", { title: props.title });
  const canSubmit =
    props.canSend && !voice.blocksSubmission && !(turnStop?.replacementBlocked ?? false);
  // Hardware Return follows Settings > Keyboard, as in a coding thread's composer.
  const preferences = useAtomValue(mobilePreferencesAtom);
  const enterBehavior = AsyncResult.isSuccess(preferences)
    ? preferences.value.composerEnterBehavior
    : undefined;
  // The selection, with the text it was measured in: an edit or a selection change moves it, and
  // text replaced from outside (sent, drafted, dictated) puts the caret back at the end.
  const [caret, setCaret] = useState<{
    readonly text: string;
    readonly start: number;
    readonly end: number;
  } | null>(null);
  // The text this box last emitted, for a selection event that arrives before it has rendered.
  const latestText = useRef<string | null>(null);
  const renderedText = useRef({ text: props.text, revision: props.replaceRevision });
  const [focused, setFocused] = useState(false);
  const [dismissedTrigger, setDismissedTrigger] = useState<{
    readonly key: string;
    readonly revision: number;
    readonly minLength: number;
  } | null>(null);
  useLayoutEffect(() => {
    const rendered = renderedText.current;
    // A replacement (Send, chat tab switch, dictation) may leave the text unchanged, as when the
    // keystroke and Send arrived together; the emitted text is stale either way.
    if (rendered.text !== props.text || rendered.revision !== props.replaceRevision) {
      const externalChange =
        latestText.current !== props.text || rendered.revision !== props.replaceRevision;
      renderedText.current = { text: props.text, revision: props.replaceRevision };
      latestText.current = null;
      if (externalChange) {
        setDismissedTrigger(null);
      }
    }
  }, [props.text, props.replaceRevision]);
  const selection =
    caret !== null && caret.text === props.text
      ? caret
      : { start: props.text.length, end: props.text.length };
  // A selected range is not typing, as in the coding composer: no suggestions for it.
  const trigger =
    props.triggerSources &&
    focused &&
    props.editable &&
    !presented &&
    !voice.freezesEditor &&
    selection.start === selection.end
      ? detectGoatBotTrigger(props.text, selection.end)
      : null;
  const triggerKey =
    trigger === null ? null : `${trigger.kind}:${trigger.rangeStart}`;
  const replaceRevision = props.replaceRevision ?? 0;
  const triggerDismissed =
    dismissedTrigger !== null &&
    triggerKey === dismissedTrigger.key &&
    replaceRevision === dismissedTrigger.revision &&
    props.text.length >= dismissedTrigger.minLength;
  const suggestions =
    trigger && props.triggerSources && !triggerDismissed
      ? goatBotSuggestions(trigger, props.triggerSources, {
          canOpenModel: props.modelMenu !== null && props.onOpenModelSettings !== undefined,
          canClear: props.onClearSession !== undefined,
        })
      : [];
  const syncDismissedTrigger = (nextText: string, nextCursor: number) => {
    if (dismissedTrigger === null) return;
    const nextTrigger = detectGoatBotTrigger(nextText, nextCursor);
    const nextKey = nextTrigger === null ? null : `${nextTrigger.kind}:${nextTrigger.rangeStart}`;
    if (nextKey !== dismissedTrigger.key || nextText.length < dismissedTrigger.minLength) {
      setDismissedTrigger(null);
    }
  };
  const changeText = (next: string) => {
    const at = goatBotCaretAfterEdit(latestText.current ?? props.text, next);
    setCaret({ text: next, start: at, end: at });
    syncDismissedTrigger(next, at);
    latestText.current = next === props.text ? null : next;
    onChangeText(next);
  };
  const changeSelection = useStableComposerEvent((next: { readonly start: number; readonly end: number }) => {
    // Measured in the text just emitted while it has not rendered yet; otherwise in the box's text,
    // which may have been replaced from outside since this box last emitted.
    const basis = latestText.current ?? props.text;
    setCaret({ text: basis, start: next.start, end: next.end });
    syncDismissedTrigger(basis, next.end);
    dictation.onSelectionChange(next);
  });
  const pickSuggestion = (item: GoatBotSuggestion) => {
    if (trigger === null) return;
    const pickedBotId = item.kind === "bot" && props.onPickBot !== undefined ? item.botId : undefined;
    // A picked bot becomes the message's recipient: its `@query` leaves the text.
    const result = applyGoatBotSuggestion(
      props.text,
      trigger,
      pickedBotId === undefined ? item : { ...item, insert: undefined, action: "clear" },
    );
    const placed = { start: result.cursor, end: result.cursor };
    latestText.current = result.text === props.text ? null : result.text;
    setCaret({ text: result.text, ...placed });
    // Dismiss any residual multi-token `@` trigger (e.g. a multi-word machine name) only if it would
    // still produce suggestions, and release it automatically if the user backspaces into the mention.
    const residual = detectGoatBotTrigger(result.text, result.cursor);
    const residualSuggestions =
      residual !== null && props.triggerSources
        ? goatBotSuggestions(residual, props.triggerSources, {
            canOpenModel: props.modelMenu !== null && props.onOpenModelSettings !== undefined,
            canClear: props.onClearSession !== undefined,
          })
        : [];
    setDismissedTrigger(
      residual !== null && residualSuggestions.length > 0
        ? {
            key: `${residual.kind}:${residual.rangeStart}`,
            revision: replaceRevision,
            minLength: result.text.length,
          }
        : null,
    );
    onChangeText(result.text);
    dictation.onSelectionChange(placed);
    if (pickedBotId !== undefined) {
      props.onPickBot?.(pickedBotId);
      requestAnimationFrame(() => inputRef.current?.setSelection(placed));
      return;
    }
    if (item.action === "model") {
      props.onOpenModelSettings?.();
      return;
    }
    if (item.action === "clear") {
      props.onClearSession?.();
      return;
    }
    // The native editor takes the caret once the new text has committed.
    requestAnimationFrame(() => inputRef.current?.setSelection(placed));
  };
  const hasSidebarTabBar = useSidebarWorkspaceTabs() === "picker";
  const composerChrome = hasSidebarTabBar ? MOBILE_COMPOSER.large : MOBILE_COMPOSER.regular;
  const controlSize = hasSidebarTabBar ? "large" : "regular";
  // oxlint-disable-next-line goat/react-effect-budget -- Use the newly committed draft and its latest send guards once.
  useLayoutEffect(() => {
    if (voice.takeDictatedSend?.(props.text) && canSubmit) props.onSend();
  });

  return (
    <Animated.View
      className="gap-2 px-[12px]"
      style={[
        {
          paddingTop: 6,
          backgroundColor:
            Platform.OS === "android" ? themeColorWithAlpha(composerPanel, 1) : undefined,
        },
        props.paddingStyle,
      ]}
    >
      {/* The coding composer's fade from the chat into the composer; Android draws a solid panel. */}
      <View
        className={
          Platform.OS === "android"
            ? "hidden"
            : "absolute inset-0 bg-linear-to-b from-screen/0 via-screen/60 to-screen/90"
        }
        pointerEvents="none"
      />
      {props.children}
      <GoatBotSuggestTray
        items={suggestions}
        environmentId={props.environmentId}
        onSelect={pickSuggestion}
        onDismiss={
          triggerKey !== null
            ? () =>
                setDismissedTrigger({
                  key: triggerKey,
                  revision: replaceRevision,
                  minLength: props.text.length,
                })
            : undefined
        }
      />
      <ComposerSurface
        animateLayout={false}
        style={{
          borderRadius: composerChrome.borderRadius,
          borderCurve: "circular",
          overflow: "hidden",
          paddingVertical: composerChrome.paddingVertical,
        }}
      >
        {props.attachments.length > 0 ? (
          <Animated.View
            className="px-[14px] pb-1 pt-2"
            entering={COMPOSER_ATTACHMENT_ENTERING}
            exiting={FadeOut.duration(120).reduceMotion(ReduceMotion.System)}
          >
            <GoatBotAttachmentStrip
              environmentId={props.environmentId}
              attachments={props.attachments}
              onRemove={props.onRemoveAttachment}
            />
          </Animated.View>
        ) : null}
        <View onLayout={compactEditor.onRowLayout}>
          <ComposerDictationDraftContent className="flex-row items-end" compact hidden={presented}>
            {props.plus}
            <Animated.View
              className="min-w-0 flex-1"
              onLayout={compactEditor.onEditorLayout}
              style={[
                { minWidth: 0 },
                compactEditor.containerStyle,
                compactEditor.isWide ? { flex: 0, width: 0 } : undefined,
              ]}
            />
            {/* The coding composer's editor (ThreadComposer): it owns the vertical inset and reports
                unpadded text height, so the empty line stays centered in the clipped slot. */}
            <Animated.View
              style={[
                compactEditor.editorStyle,
                Platform.OS === "android" && presented ? { display: "none" } : undefined,
              ]}
            >
              <ComposerEditor
                ref={inputRef}
                multiline
                value={props.text}
                replaceRevision={props.replaceRevision}
                replaceKeepsTyping={props.replaceKeepsTyping}
                placeholder={gt("Message {title}", { title: props.title })}
                editable={props.editable}
                // Dictation locks typing but keeps focus and the keyboard, as in ThreadComposer.
                readOnly={voice.freezesEditor}
                onChangeText={changeText}
                onSelectionChange={changeSelection}
                onFocus={() => {
                  setFocused(true);
                  setDismissedTrigger(null);
                }}
                onBlur={() => {
                  setFocused(false);
                  setDismissedTrigger(null);
                }}
                // Pasted images join the message as a pick's files do, while the box takes input;
                // the native editor has already copied them, so a refused paste deletes the copies.
                onPasteImages={(uris) => {
                  if (!onPasteImages || !props.editable || voice.freezesEditor) {
                    discardGoatBotPaste(uris);
                    return;
                  }
                  onPasteImages(uris);
                }}
                // A bot chat has no context draft: copied GOAT context pastes as its plain text.
                onPasteContext={(paste) => {
                  if (!props.editable || voice.freezesEditor) return;
                  const insertion = replaceTextSelection(paste);
                  changeText(insertion.value);
                  changeSelection({ start: insertion.cursor, end: insertion.cursor });
                }}
                enterBehavior={enterBehavior}
                onSubmit={canSubmit ? () => props.onSend() : undefined}
                {...compactEditor.editorProps}
                textStyle={{ ...bodyText, color: foreground }}
              />
            </Animated.View>
            <View
              className={
                compactEditor.isWide
                  ? "min-w-0 shrink flex-row items-center"
                  : "shrink-0 flex-row items-center"
              }
              style={
                compactEditor.isWide ? { flex: 1, justifyContent: "space-between" } : undefined
              }
            >
              {props.modelMenu ? (
                <GoatBotModelPill menu={props.modelMenu} iconOnly={!compactEditor.isWide} onOpenSettings={props.onOpenModelSettings} />
              ) : (
                <View />
              )}
              <View className="shrink-0 flex-row items-center">
                <ComposerDictationStartAction
                  size={controlSize}
                  state={voice.state}
                  isAvailable={voiceAvailable}
                  disabled={!props.editable || voice.liveActive}
                  onStart={voice.start}
                  onCancel={voice.cancel}
                />
                {showStopAction ? (
                  <ComposerActionButton
                    size={controlSize}
                    accessibilityLabel={stopAccessibilityLabel}
                    icon="stop.fill"
                    variant="danger"
                    disabled={turnStop.disabled}
                    onPress={turnStop.onStop}
                  />
                ) : (
                  <LivePrimaryAction
                    size={controlSize}
                    target={!hasDraft && props.voice?.environmentId && props.voice.threadId && props.voice.botId
                      ? { environmentId: props.voice.environmentId, threadId: props.voice.threadId,
                          title: props.title, botId: props.voice.botId }
                      : null}
                    disabled={!props.editable || voice.micBusy || props.voice?.liveDisabled === true}
                  >
                  <ComposerActionButton
                    size={controlSize}
                    accessibilityLabel="Send message"
                    icon="arrow.up"
                    variant="primary"
                    disabled={!canSubmit}
                    onPress={props.onSend}
                  />
                  </LivePrimaryAction>
                )}
              </View>
            </View>
          </ComposerDictationDraftContent>
        </View>
        <Animated.View
          accessibilityElementsHidden={!presented}
          collapsable={false}
          importantForAccessibility={presented ? "auto" : "no-hide-descendants"}
          pointerEvents={presented ? "auto" : "none"}
          style={{ position: "absolute", bottom: composerChrome.paddingVertical, left: 0, right: 0 }}
        >
          <ComposerDictationToolbar showsDictation={presented} visible={presented}>
            <View className="h-[44px] flex-row items-center">
              <ComposerDictationCancelAction
                size={controlSize}
                presentation={presentation}
                onCancel={voice.cancel}
              />
              <ComposerDictationStatus
                audioLevels={voice.audioLevels}
                elapsedSeconds={voice.elapsedSeconds}
                phase={voice.state.phase}
                presentation={presentation}
                onDismissError={voice.cancel}
              />
              <View className="shrink-0 flex-row items-center">
                <ComposerDictationPrimaryAction
                  size={controlSize}
                  state={voice.state}
                  presentation={presentation}
                  isAvailable={voiceAvailable}
                  disabled={!props.editable || voice.liveActive}
                  onStart={voice.start}
                  onConfirm={voice.stop}
                  onCancel={voice.cancel}
                />
                {showStopAction ? (
                  <ComposerActionButton
                    size={controlSize}
                    accessibilityLabel={stopAccessibilityLabel}
                    icon="stop.fill"
                    variant="danger"
                    disabled={turnStop.disabled}
                    onPress={turnStop.onStop}
                  />
                ) : voice.state.phase === "recording" ? (
                  <ComposerActionButton
                    size={controlSize}
                    accessibilityLabel={gt("Stop and send")}
                    icon="arrow.up"
                    variant="primary"
                    onPress={voice.stopAndSend}
                  />
                ) : presentation.showsSend ? (
                  <ComposerActionButton
                    size={controlSize}
                    accessibilityLabel="Send message"
                    icon="arrow.up"
                    variant="primary"
                    disabled={!canSubmit}
                    onPress={props.onSend}
                  />
                ) : null}
              </View>
            </View>
          </ComposerDictationToolbar>
        </Animated.View>
      </ComposerSurface>
    </Animated.View>
  );
}
