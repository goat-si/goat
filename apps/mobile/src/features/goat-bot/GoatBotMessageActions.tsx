import { useState, type ReactNode } from "react";
import {
  ActionSheetIOS,
  Alert,
  Modal,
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

import { SymbolView } from "../../components/ui/AppSymbol";
import * as Dialog from "../../components/ui/Dialog";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { useScaledTextRole } from "../settings/appearance/useScaledTextRole";
import { triggerGoatBotSelectionHaptic } from "./goatBotHaptics";
import { MobileSheetSafeArea } from "./MobileSheetSafeArea";
import { useGoatBotCopyFeedback } from "./useGoatBotCopyFeedback";

type GoatBotMessageAction = "copy" | "select" | "share";

const SPOKEN = { target: "message", copied: "Message copied", failed: "Couldn't copy the message" };
const MENU: ReadonlyArray<{ readonly action: GoatBotMessageAction; readonly title: string }> = [
  { action: "copy", title: "Copy" },
  { action: "select", title: "Select text" },
  { action: "share", title: "Share" },
];
/** What a screen reader offers on a message: the same three choices its long press shows. */
const MESSAGE_ACCESSIBILITY_ACTIONS = MENU.map((item) => ({ name: item.action, label: item.title }));
/** The Copy button copies on activate; the rest of the menu is its other actions. */
const COPY_BUTTON_ACCESSIBILITY_ACTIONS = [
  { name: "activate" },
  ...MESSAGE_ACCESSIBILITY_ACTIONS.filter((action) => action.name !== "copy"),
];
// A real 44pt (iOS) / 48dp (Android) box: hitSlop cannot reach past the caption row it sits in.
const copyButtonSize = () => (Platform.OS === "android" ? 48 : 44);

function isMessageAction(name: string): name is GoatBotMessageAction {
  return name === "copy" || name === "select" || name === "share";
}

/**
 * A message's Copy, Select text and Share: the platform menu that offers them, the copy with its
 * spoken result, and the sheet that shows the whole text for selecting part of it.
 */
function useGoatBotMessageActions(text: string) {
  const { copied, copy } = useGoatBotCopyFeedback(SPOKEN);
  const { themeAppearance } = useAppearancePreferences();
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
  const open = () => {
    triggerGoatBotSelectionHaptic();
    if (Platform.OS === "ios") {
      ActionSheetIOS.showActionSheetWithOptions(
        {
          options: [...MENU.map((item) => item.title), "Cancel"],
          cancelButtonIndex: MENU.length,
          userInterfaceStyle: themeAppearance === "dark" ? "dark" : "light",
        },
        (index) => {
          const item = MENU[index];
          if (item) perform(item.action);
        },
      );
      return;
    }
    // Android's dialog holds three buttons, one per choice; a tap outside or Back cancels.
    Alert.alert(
      "Message",
      undefined,
      MENU.map((item) => ({ text: item.title, onPress: () => perform(item.action) })),
      { cancelable: true },
    );
  };
  const onAccessibilityAction = (event: AccessibilityActionEvent) => {
    const name = event.nativeEvent.actionName;
    if (name === "activate") perform("copy");
    else if (isMessageAction(name)) perform(name);
  };
  const sheet = (
    <GoatBotSelectTextSheet text={text} open={selecting} onClose={() => setSelecting(false)} />
  );
  return { copied, open, perform, onAccessibilityAction, sheet };
}

/**
 * A message bubble whose long press opens Copy, Select text and Share, as messengers do. Nested
 * links and buttons keep their own presses: the innermost touchable takes the gesture. With an
 * accessibility label the bubble is one element with the same three actions; without one its
 * contents stay separate, so the links in a bot's words stay reachable.
 */
export function GoatBotMessageActions(props: {
  readonly text: string;
  readonly children: ReactNode;
  readonly accessibilityLabel?: string | undefined;
  readonly className?: string;
  readonly style?: StyleProp<ViewStyle>;
}) {
  const actions = useGoatBotMessageActions(props.text);
  const grouped = props.accessibilityLabel !== undefined;
  return (
    <>
      <Pressable
        testID="goat-bot-message"
        accessible={grouped}
        accessibilityLabel={props.accessibilityLabel}
        accessibilityActions={grouped ? MESSAGE_ACCESSIBILITY_ACTIONS : undefined}
        onAccessibilityAction={grouped ? actions.onAccessibilityAction : undefined}
        onLongPress={actions.open}
        className={props.className}
        style={props.style}
      >
        {props.children}
      </Pressable>
      {actions.sheet}
    </>
  );
}

/**
 * The quiet Copy under a bot reply: one tap copies the whole reply and shows a check; a long press
 * opens the rest of the message menu, and screen readers reach it as the button's actions.
 */
export function GoatBotMessageCopyButton(props: { readonly text: string }) {
  const actions = useGoatBotMessageActions(props.text);
  const size = copyButtonSize();
  return (
    <>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={actions.copied ? "Copied" : "Copy message"}
        accessibilityActions={COPY_BUTTON_ACCESSIBILITY_ACTIONS}
        onAccessibilityAction={actions.onAccessibilityAction}
        onPress={() => actions.perform("copy")}
        onLongPress={actions.open}
        className="items-center justify-center active:opacity-50"
        style={{ width: size, height: size }}
      >
        <SymbolView
          name={actions.copied ? "checkmark" : "doc.on.doc"}
          size={13}
          tintColorClassName="accent-icon-muted"
        />
      </Pressable>
      {actions.sheet}
    </>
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
    <Modal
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
    </Modal>
  );
}

