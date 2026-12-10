import {
  TERMINAL_KEY_BAR_EXTRA_KEYS,
  TERMINAL_KEY_BAR_FIXED_KEYS,
  TERMINAL_KEY_MIN_TARGET_PT,
  terminalKeyBarHeight,
  type StickyLevel,
  type StickyModifiers,
  type TerminalKeyBarKey,
} from "@goat2/client";
import { Platform, Pressable, ScrollView, View } from "react-native";

import { AppText as Text } from "../../../components/ui/AppText";
import { SymbolView } from "../../../components/ui/AppSymbol";
import { useSafeGT, type SafeGTFn } from "../../../i18n/safeGT";
import type { TerminalTheme } from "../terminalTheme";

export const SPECIAL_KEY_BAR_HEIGHT = terminalKeyBarHeight(Platform.OS === "android" ? "android" : "ios");

function keyLabel(key: TerminalKeyBarKey, gt: SafeGTFn): string {
  switch (key) {
    case "esc":
      return "esc";
    case "tab":
      return "tab";
    case "ctrl":
      return "ctrl";
    case "alt":
      return "alt";
    case "up":
      return "↑";
    case "down":
      return "↓";
    case "left":
      return "←";
    case "right":
      return "→";
    case "ctrl-c":
      return "^C";
    case "paste":
      return gt("Paste");
    case "clear":
      return gt("Clear");
    case "attach-output":
      return gt("Attach output");
  }
}

function keyAccessibilityLabel(key: TerminalKeyBarKey, gt: SafeGTFn): string {
  switch (key) {
    case "esc":
      return gt("Escape");
    case "tab":
      return gt("Tab");
    case "ctrl":
      return gt("Control");
    case "alt":
      return gt("Alt");
    case "up":
      return gt("Arrow up");
    case "down":
      return gt("Arrow down");
    case "left":
      return gt("Arrow left");
    case "right":
      return gt("Arrow right");
    case "ctrl-c":
      return gt("Interrupt (Control C)");
    default:
      return keyLabel(key, gt);
  }
}

function stickyHint(level: StickyLevel, gt: SafeGTFn): string {
  if (level === "locked") return gt("Locked. Tap to release.");
  if (level === "one-shot") return gt("Applies to the next key. Tap again quickly to lock.");
  return gt("Tap for the next key, double-tap to lock.");
}

/**
 * The touch terminal's Special Key Bar (Part 7 MUX-4): 8 fixed keys, then Alt, Paste, Clear and Attach output in the
 * same horizontal scroll. Ctrl and Alt are sticky toggles: one-shot (outlined) or locked (filled).
 */
export function TerminalSpecialKeyBar(props: {
  readonly modifiers: StickyModifiers;
  readonly theme: TerminalTheme;
  readonly keyboardVisible: boolean;
  readonly canAttachOutput: boolean;
  readonly onKey: (key: TerminalKeyBarKey) => void;
  readonly onToggleKeyboard: () => void;
}) {
  const gt = useSafeGT();
  const keys: ReadonlyArray<TerminalKeyBarKey> = [
    ...TERMINAL_KEY_BAR_FIXED_KEYS,
    ...TERMINAL_KEY_BAR_EXTRA_KEYS.filter((key) => key !== "attach-output" || props.canAttachOutput),
  ];
  return (
    <View
      accessibilityRole="toolbar"
      accessibilityLabel={gt("Terminal keys")}
      style={{
        height: SPECIAL_KEY_BAR_HEIGHT,
        flexDirection: "row",
        alignItems: "center",
        backgroundColor: props.theme.background,
        borderTopColor: props.theme.border,
        borderTopWidth: 1,
      }}
    >
      <ScrollView
        horizontal
        keyboardShouldPersistTaps="always"
        showsHorizontalScrollIndicator={false}
        contentContainerStyle={{ alignItems: "center", gap: 2, paddingHorizontal: 4 }}
        style={{ flex: 1 }}
      >
        {keys.map((key) => {
          const sticky = key === "ctrl" || key === "alt" ? props.modifiers[key] : null;
          const filled = sticky === "locked";
          const outlined = sticky === "one-shot";
          return (
            <Pressable
              key={key}
              testID={"terminal-key-" + key}
              accessibilityRole={sticky === null ? "button" : "togglebutton"}
              accessibilityLabel={keyAccessibilityLabel(key, gt)}
              accessibilityHint={sticky === null ? undefined : stickyHint(sticky, gt)}
              accessibilityState={
                sticky === null ? undefined : { checked: filled ? true : outlined ? "mixed" : false }
              }
              onPress={() => props.onKey(key)}
              style={({ pressed }) => ({
                minWidth: TERMINAL_KEY_MIN_TARGET_PT,
                height: TERMINAL_KEY_MIN_TARGET_PT,
                paddingHorizontal: 8,
                alignItems: "center",
                justifyContent: "center",
                borderRadius: 8,
                borderWidth: 1,
                borderColor: outlined || filled ? props.theme.foreground : "transparent",
                backgroundColor: filled ? props.theme.foreground : pressed ? props.theme.border : "transparent",
              })}
            >
              <Text
                style={{
                  color: filled ? props.theme.background : props.theme.foreground,
                  fontSize: 15,
                  fontVariant: ["tabular-nums"],
                }}
              >
                {keyLabel(key, gt)}
              </Text>
            </Pressable>
          );
        })}
      </ScrollView>
      <Pressable
        testID="terminal-key-keyboard"
        accessibilityRole="button"
        accessibilityLabel={props.keyboardVisible ? gt("Dismiss keyboard") : gt("Show keyboard")}
        onPress={props.onToggleKeyboard}
        style={{
          width: TERMINAL_KEY_MIN_TARGET_PT,
          height: TERMINAL_KEY_MIN_TARGET_PT,
          alignItems: "center",
          justifyContent: "center",
        }}
      >
        <SymbolView
          name={
            props.keyboardVisible
              ? { ios: "keyboard.chevron.compact.down", android: "keyboard_hide" }
              : { ios: "keyboard", android: "keyboard" }
          }
          size={18}
          tintColor={props.theme.foreground}
          type="monochrome"
        />
      </Pressable>
    </View>
  );
}
