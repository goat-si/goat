import type { EnvironmentId } from "@goat/contracts";
import { useRef, type ComponentProps, type ReactNode, type RefObject } from "react";
import {
  Platform,
  Pressable,
  Text,
  TextInput,
  type TextInputInstance,
  View,
} from "react-native";
import Animated, { FadeOut } from "react-native-reanimated";

import { ComposerActionButton } from "../../components/ComposerToolbar";
import type { DraftComposerAttachment } from "../../lib/composerImages";
import { themeColorWithAlpha } from "../../lib/mobileTheme";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { useComposerTextRole } from "../settings/appearance/useScaledTextRole";
import { ComposerSurface } from "../threads/ComposerSurface";
import { COMPOSER_ATTACHMENT_ENTERING } from "../threads/composerVisualConstants";
import { useCompactComposerEditor } from "../threads/useCompactComposerEditor";
import { GoatBotAttachmentStrip } from "./GoatBotComposerAttachments";
import { GoatBotModelPill } from "./GoatBotModelPill";
import type { GoatBotModelPillMenu } from "./goatBotModelPillMenu";

/**
 * The bot chat's message box, built like a coding thread's composer (ThreadComposer): one glass
 * surface with +, the box, the model and Send in a row. A box that wraps rises above that row, as
 * the coding composer's does, and the cards that concern the next message sit above the surface.
 * Send stays in the theme's neutral ink for every bot; a member's color never reaches it.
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
  const compact = useCompactComposerEditor(bodyText, props.text);
  const { onContentSizeChange, scrollEnabled, contentInsetVertical } = compact.editorProps;
  // The editor keeps one row while the text fits its slot, by the text's height and own width. A
  // native input reports its frame's width, wider than the slot, so a hidden copy of the text
  // measures the width, as the coding composer's editor measures its text.
  const measured = useRef({ width: 0, height: 0 });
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
            className="px-[14px] pb-2.5 pt-2"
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
        <View className="flex-row items-end" onLayout={compact.onRowLayout}>
          {props.plus}
          {/* The box's slot in the row; once the text wraps the box leaves it for the row above. */}
          <Animated.View
            className="min-w-0 flex-1"
            onLayout={compact.onEditorLayout}
            style={[
              { minWidth: 0 },
              compact.containerStyle,
              compact.isWide ? { flex: 0, width: 0 } : undefined,
            ]}
          />
          <Animated.View style={compact.editorStyle}>
            {/* The whole slot focuses the box, not only its one line of text. */}
            <Pressable
              accessible={false}
              onPress={() => inputRef.current?.focus()}
              style={{
                flex: 1,
                paddingVertical: contentInsetVertical,
                justifyContent: compact.isExpanded ? "flex-start" : "center",
              }}
            >
              <TextInput
                ref={inputRef}
                accessibilityLabel={`Message ${props.title}`}
                placeholder={`Message ${props.title}`}
                placeholderTextColorClassName="accent-placeholder"
                value={props.text}
                onChangeText={props.onChangeText}
                multiline
                editable={props.editable}
                accessibilityState={{ disabled: !props.editable }}
                scrollEnabled={scrollEnabled}
                onContentSizeChange={(event) => {
                  measured.current.height = event.nativeEvent.contentSize.height;
                  onContentSizeChange({ ...measured.current });
                }}
                style={{
                  ...(compact.isExpanded ? { flex: 1 } : {}),
                  padding: 0,
                  ...bodyText,
                  color: foreground,
                }}
              />
              <Text
                accessibilityElementsHidden
                importantForAccessibility="no-hide-descendants"
                pointerEvents="none"
                onLayout={(event) => {
                  measured.current.width = event.nativeEvent.layout.width;
                  onContentSizeChange({ ...measured.current });
                }}
                style={{ ...bodyText, position: "absolute", left: 0, top: 0, opacity: 0 }}
              >
                {props.text}
              </Text>
            </Pressable>
          </Animated.View>
          <View
            className="min-w-0 shrink flex-row items-center"
            style={compact.isWide ? { flex: 1, justifyContent: "flex-end" } : undefined}
          >
            {props.modelMenu ? <GoatBotModelPill menu={props.modelMenu} wide={compact.isWide} /> : null}
            <ComposerActionButton
              accessibilityLabel="Send message"
              icon="arrow.up"
              variant="primary"
              disabled={!props.canSend}
              onPress={props.onSend}
            />
          </View>
        </View>
      </ComposerSurface>
    </Animated.View>
  );
}
