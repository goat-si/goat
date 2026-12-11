import { useState } from "react";
import { Pressable, View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { SymbolView, type AppSymbolName } from "../../components/ui/AppSymbol";
import { ModalSheet } from "../../components/ui/ModalSheet";
import { useSafeGT } from "../../i18n/safeGT";
import { NewTerminalLauncher } from "../terminal/NewTerminalSheet";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";

/**
 * The phone's unified "+" sheet (Part 7 MUX-4): two named choices. New chat starts the usual new chat in one tap. New
 * terminal turns this sheet into the terminal launcher (machine, folder, Open terminal) in place, so nothing has to
 * present a second sheet while this one is still animating away.
 */
export function NewChatOrTerminalSheet(props: {
  readonly onNewChat: () => void;
  readonly onClose: () => void;
}) {
  const gt = useSafeGT();
  const { themeVariables } = useAppearancePreferences();
  const [terminal, setTerminal] = useState(false);
  const ink = themeVariables["--color-foreground"];
  const surface = themeVariables["--color-card"];
  const border = themeVariables["--color-border"];
  const muted = themeVariables["--color-foreground-muted"];

  const choice = (input: {
    readonly testID: string;
    readonly icon: AppSymbolName;
    readonly title: string;
    readonly detail: string;
    readonly onPress: () => void;
  }) => (
    <Pressable
      testID={input.testID}
      accessibilityRole="button"
      accessibilityLabel={input.title}
      accessibilityHint={input.detail}
      onPress={input.onPress}
      style={{
        minHeight: 64,
        flexDirection: "row",
        alignItems: "center",
        gap: 12,
        paddingHorizontal: 14,
        paddingVertical: 12,
        borderRadius: 14,
        borderWidth: 1,
        borderColor: border,
        backgroundColor: surface,
      }}
    >
      <SymbolView name={input.icon} size={20} tintColor={ink} type="monochrome" />
      <View style={{ flex: 1, gap: 2 }}>
        <Text style={{ color: ink, fontSize: 16, fontWeight: "600" }}>{input.title}</Text>
        <Text style={{ color: muted, fontSize: 13 }}>{input.detail}</Text>
      </View>
      <SymbolView name="chevron.right" size={14} tintColor={muted} type="monochrome" />
    </Pressable>
  );

  if (terminal) {
    return (
      <ModalSheet title={gt("New terminal")} onClose={props.onClose} testID="terminal-launcher">
        <NewTerminalLauncher onClose={props.onClose} />
      </ModalSheet>
    );
  }

  return (
    <ModalSheet title={gt("New")} onClose={props.onClose}>
      <View style={{ flex: 1 }}>
        <View style={{ paddingHorizontal: 16, paddingTop: 8, gap: 12 }}>
          {choice({
            testID: "new-sheet-chat",
            icon: { ios: "bubble.left", android: "chat_bubble" },
            title: gt("New chat"),
            detail: gt("Ask an agent in a new conversation"),
            onPress: () => {
              props.onClose();
              props.onNewChat();
            },
          })}
          {choice({
            testID: "new-sheet-terminal",
            icon: "terminal",
            title: gt("New terminal"),
            detail: gt("Open a shell on one of your machines"),
            onPress: () => setTerminal(true),
          })}
        </View>
      </View>
    </ModalSheet>
  );
}

