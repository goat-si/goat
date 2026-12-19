import { useMemo, useState, type ReactNode } from "react";
import {
  Platform,
  Pressable,
  ScrollView,
  Share,
  Text,
  TextInput,
  View,
  type AccessibilityActionEvent,
  type StyleProp,
  type ViewStyle,
} from "react-native";
import { AdaptiveSheetContainer } from "../../components/ui/AdaptiveSheetContainer";

import * as Dialog from "../../components/ui/Dialog";
import { Menu } from "../../components/ui/Menu";
import { SymbolView } from "../../components/ui/AppSymbol";
import { useSafeGT } from "../../i18n/safeGT";
import { useScaledTextRole } from "../settings/appearance/useScaledTextRole";
import { MobileSheetSafeArea } from "./MobileSheetSafeArea";
import { useGoatBotCopyFeedback } from "./useGoatBotCopyFeedback";

type GoatBotMessageAction = "copy" | "select" | "share";

const SPOKEN = { target: "message", copied: "Message copied", failed: "Couldn't copy the message" };

function isMessageAction(name: string): name is GoatBotMessageAction {
  return name === "copy" || name === "select" || name === "share";
}

/**
 * A message's Copy, Select text and Share: the copy with its spoken result, the share sheet, and
 * the sheet that shows the whole text for selecting part of it.
 */
function useGoatBotMessageActions(text: string) {
  const { copy } = useGoatBotCopyFeedback(SPOKEN);
  const [selecting, setSelecting] = useState(false);
  const perform = (action: GoatBotMessageAction) => {
    if (action === "copy") {
      // Sighted people see the failure too, as the coding thread's Copy shows it.
      void copy(text).then((done) => {
        if (!done) Dialog.alert("Could not copy", "Try again.");
      });
    } else if (action === "select") setSelecting(true);
    else {
      void Share.share({ message: text }).catch(() =>
        Dialog.alert("Could not share", "Try again."),
      );
    }
  };
  const sheet = (
    <GoatBotSelectTextSheet text={text} open={selecting} onClose={() => setSelecting(false)} />
  );
  return { perform, sheet };
}

/**
 * A message bubble whose long press opens the platform's own message menu (Copy, Select text,
 * Share), as messengers do: on iOS the bubble lifts over a blurred chat with the menu under it.
 * There is no inline Copy button. Nested links and buttons keep their own taps. With an
 * accessibility label the bubble is one element with the same three actions; without one its
 * contents stay separate, so the links in a bot's words stay reachable.
 */
export function GoatBotMessageActions(props: {
  readonly text: string;
  readonly children: ReactNode;
  readonly accessibilityLabel?: string | undefined;
  /** Where the bubble sits in its row; the menu's view is the row's child, so it carries this. */
  readonly alignSelf?: "flex-start" | "flex-end" | "stretch" | undefined;
  readonly style?: StyleProp<ViewStyle>;
}) {
  const gt = useSafeGT();
  const actions = useGoatBotMessageActions(props.text);
  const grouped = props.accessibilityLabel !== undefined;
  const menuActions = useMemo(
    () => [
      { id: "copy", title: gt("Copy"), image: "doc.on.doc" },
      { id: "select", title: gt("Select text"), image: "character.cursor.ibeam" },
      { id: "share", title: gt("Share"), image: "square.and.arrow.up" },
    ],
    [gt],
  );
  const accessibilityActions = useMemo(
    () => menuActions.map((item) => ({ name: item.id, label: item.title })),
    [menuActions],
  );
  const onAccessibilityAction = (event: AccessibilityActionEvent) => {
    const name = event.nativeEvent.actionName;
    if (isMessageAction(name)) actions.perform(name);
  };
  return (
    <>
      <Menu
        shouldOpenOnLongPress
        actions={menuActions}
        onPressAction={({ nativeEvent }) => {
          if (isMessageAction(nativeEvent.event)) actions.perform(nativeEvent.event);
        }}
        style={[props.alignSelf ? { alignSelf: props.alignSelf } : undefined, props.style]}
      >
        <Pressable
          testID="goat-bot-message"
          accessible={grouped}
          accessibilityLabel={props.accessibilityLabel}
          accessibilityActions={grouped ? accessibilityActions : undefined}
          onAccessibilityAction={grouped ? onAccessibilityAction : undefined}
        >
          {props.children}
        </Pressable>
      </Menu>
      {actions.sheet}
    </>
  );
}

/**
 * Compact neutral Copy button for wide bot chat bubbles whose embedded WebView/visual captures
 * long-press gestures so Copy stays reachable with a 44pt+ target.
 */
export function GoatBotMessageCopyButton(props: { readonly text: string }) {
  const gt = useSafeGT();
  const label = useScaledTextRole("label");
  const { copied, copy } = useGoatBotCopyFeedback(SPOKEN);
  return (
    <Pressable
      testID="goat-bot-wide-copy-button"
      accessibilityRole="button"
      accessibilityLabel={copied ? gt("Copied") : gt("Copy")}
      onPress={() => {
        void copy(props.text).then((done) => {
          if (!done) Dialog.alert("Could not copy", "Try again.");
        });
      }}
      className="mt-1 min-h-[44px] min-w-[44px] android:min-h-12 android:min-w-12 flex-row items-center gap-1.5 self-start active:opacity-70"
    >
      <SymbolView
        name={copied ? "checkmark" : "doc.on.doc"}
        size={13}
        tintColorClassName="accent-icon-muted"
      />
      <Text className="text-foreground-muted" style={label}>
        {copied ? gt("Copied") : gt("Copy")}
      </Text>
    </Pressable>
  );
}

/**
 * The whole message in a sheet of its own, away from the chat's scrolling, so a part of it can be
 * selected and copied. iOS selects a range only in a read-only text view; Android's selectable
 * text does it in place.
 */
function GoatBotSelectTextSheet(props: {
  readonly text: string;
  readonly open: boolean;
  readonly onClose: () => void;
}) {
  const body = useScaledTextRole("body");
  const label = useScaledTextRole("label");
  return (
    <AdaptiveSheetContainer
      kind="document"
      className="flex-1 bg-screen"
      visible={props.open}
      statusBarTranslucent
      navigationBarTranslucent
      animationType="slide"
      presentationStyle="pageSheet"
      onRequestClose={props.onClose}
    >
      <MobileSheetSafeArea>
        <View className="flex-1 bg-screen">
          <View className="flex-row items-center justify-between px-4 pt-2">
            <Text accessibilityRole="header" className="font-semibold text-foreground" style={label}>
              Select text
            </Text>
            <Pressable
              accessibilityRole="button"
              onPress={props.onClose}
              className="min-h-[44px] min-w-[44px] android:min-h-[48px] android:min-w-[48px] items-center justify-center px-2 active:opacity-70"
            >
              <Text className="text-foreground" style={label}>
                Done
              </Text>
            </Pressable>
          </View>
          {Platform.OS === "ios" ? (
            <TextInput
              multiline
              editable={false}
              scrollEnabled
              value={props.text}
              accessibilityLabel="Message text"
              className="flex-1 px-4 pb-6 text-foreground"
              style={body}
            />
          ) : (
            <ScrollView contentContainerStyle={{ paddingHorizontal: 16, paddingBottom: 24 }}>
              <Text selectable className="text-foreground" style={body}>
                {props.text}
              </Text>
            </ScrollView>
          )}
        </View>
      </MobileSheetSafeArea>
    </AdaptiveSheetContainer>
  );
}

