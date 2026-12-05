import type { EnvironmentId } from "@goat/contracts";
import { useState, type ComponentProps, type ReactNode, type RefObject } from "react";
import { Platform, Pressable, TextInput, type TextInputInstance, View } from "react-native";
import Animated, { FadeOut } from "react-native-reanimated";

import { ComposerActionButton } from "../../components/ComposerToolbar";
import type { DraftComposerAttachment } from "../../lib/composerImages";
import { themeColorWithAlpha } from "../../lib/mobileTheme";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { useComposerTextRole } from "../settings/appearance/useScaledTextRole";
import { ComposerSurface } from "../threads/ComposerSurface";
import { COMPOSER_ATTACHMENT_ENTERING } from "../threads/composerVisualConstants";
import {
  ComposerDictationCancelAction,
  ComposerDictationPrimaryAction,
  ComposerDictationStatus,
  ComposerDictationToolbar,
} from "../voice-input/ComposerDictationControl";
import { GoatBotAttachmentStrip } from "./GoatBotComposerAttachments";
import { GoatBotModelPill } from "./GoatBotModelPill";
import type { GoatBotModelPillMenu } from "./goatBotModelPillMenu";
import { useGoatBotDictation, type GoatBotVoiceTarget } from "./useGoatBotDictation";

/** The box grows with its text up to this many lines, then scrolls. */
const MAX_LINES = 4;

/**
 * The bot chat's message box: one glass surface in two rows, always. The box takes the whole first
 * row; the second is the toolbar a coding thread's composer has (ThreadComposer): + and the model
 * on the left, the mic and Send on the right. While dictation runs that row turns into its controls.
 * The cards that concern the next message sit above the surface. Send stays in the theme's neutral
 * ink for every bot; a member's color never reaches the composer.
 */
export function GoatBotComposer(props: {
  readonly title: string;
  readonly inputRef: RefObject<TextInputInstance | null>;
  readonly text: string;
  readonly onChangeText: (text: string) => void;
  /** The chat takes messages now; otherwise the box is read-only and Send is off. */
  readonly editable: boolean;
  readonly canSend: boolean;
  readonly onSend: () => void;
  /** The chat's +: its menu, or a task's attach button; null when nothing can be added. */
  readonly plus: ReactNode;
  readonly modelMenu: GoatBotModelPillMenu | null;
  /** Whose dictation the mic starts; null while the chat has nowhere to send. */
  readonly voice: GoatBotVoiceTarget | null;
  readonly attachments: ReadonlyArray<DraftComposerAttachment>;
  readonly environmentId: EnvironmentId | null;
  readonly onRemoveAttachment: (id: string) => void;
  /** Its bottom padding, which follows the keyboard. */
  readonly paddingStyle: ComponentProps<typeof Animated.View>["style"];
  /** The cards above the surface: approvals, naming, a model notice, the question being answered. */
  readonly children?: ReactNode;
}) {
  const { inputRef } = props;
  const composerPanel = useAppearancePreferences().themeVariables["--color-composer-panel"];
  const foreground = useAppearancePreferences().themeVariables["--color-foreground"];
  const bodyText = useComposerTextRole();
  const maxHeight = bodyText.lineHeight * MAX_LINES;
  const [overflows, setOverflows] = useState(false);
  const dictation = useGoatBotDictation({
    target: props.voice,
    label: props.title,
    text: props.text,
    editable: props.editable,
    onChangeText: props.onChangeText,
  });
  const { voice, presentation, presented } = dictation;
  const editable = props.editable && !voice.freezesEditor;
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
      <ComposerSurface
        animateLayout={false}
        style={{ borderRadius: 27, borderCurve: "circular", overflow: "hidden", paddingVertical: 2 }}
      >
        {props.attachments.length > 0 ? (
          <Animated.View
            className="px-[14px] pb-1 pt-2"
            entering={COMPOSER_ATTACHMENT_ENTERING}
            exiting={FadeOut.duration(120)}
          >
            <GoatBotAttachmentStrip
              environmentId={props.environmentId}
              attachments={props.attachments}
              onRemove={props.onRemoveAttachment}
            />
          </Animated.View>
        ) : null}
        {/* Row 1: the box, the surface's full width. The whole row focuses it. */}
        <Pressable
          accessible={false}
          onPress={() => inputRef.current?.focus()}
          style={{ paddingHorizontal: 14, paddingTop: 10, paddingBottom: 2 }}
        >
          <TextInput
            ref={inputRef}
            accessibilityLabel={`Message ${props.title}`}
            placeholder={`Message ${props.title}`}
            placeholderTextColorClassName="accent-placeholder"
            value={props.text}
            onChangeText={props.onChangeText}
            onSelectionChange={(event) => dictation.onSelectionChange(event.nativeEvent.selection)}
            multiline
            editable={editable}
            accessibilityState={{ disabled: !editable }}
            scrollEnabled={overflows}
            onContentSizeChange={(event) =>
              setOverflows(event.nativeEvent.contentSize.height > maxHeight)
            }
            style={{
              padding: 0,
              minHeight: bodyText.lineHeight,
              maxHeight,
              ...bodyText,
              color: foreground,
            }}
          />
        </Pressable>
        {/* Row 2: the toolbar, or dictation's controls while it runs. */}
        <ComposerDictationToolbar showsDictation={presented}>
          <View className="h-[44px] flex-row items-center pl-1 pr-1.5">
            {presented ? (
              <>
                <ComposerDictationCancelAction presentation={presentation} onCancel={voice.cancel} />
                <ComposerDictationStatus
                  audioLevels={voice.audioLevels}
                  elapsedSeconds={voice.elapsedSeconds}
                  phase={voice.state.phase}
                  presentation={presentation}
                  onDismissError={voice.cancel}
                />
              </>
            ) : (
              <View className="min-w-0 flex-1 flex-row items-center">
                {props.plus}
                {props.modelMenu ? <GoatBotModelPill menu={props.modelMenu} /> : null}
              </View>
            )}
            <View className="shrink-0 flex-row items-center">
              <ComposerDictationPrimaryAction
                state={voice.state}
                presentation={presentation}
                isAvailable={voice.isAvailable && props.voice !== null}
                disabled={!props.editable}
                onStart={voice.start}
                onConfirm={voice.stop}
                onCancel={voice.cancel}
              />
              {presentation.showsSend ? (
                <ComposerActionButton
                  accessibilityLabel="Send message"
                  icon="arrow.up"
                  variant="primary"
                  disabled={!props.canSend || voice.blocksSubmission}
                  onPress={props.onSend}
                />
              ) : null}
            </View>
          </View>
        </ComposerDictationToolbar>
      </ComposerSurface>
    </Animated.View>
  );
}

