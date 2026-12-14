import { useState } from "react";
import { TextInput, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { AppText as Text } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { ModalSheet } from "../../components/ui/ModalSheet";
import { useSafeGT } from "../../i18n/safeGT";
import { encodeBracketedTerminalPaste } from "./terminalInput";

export interface TerminalComposePalette {
  readonly foreground: string;
  readonly mutedForeground: string;
  readonly border: string;
  readonly surface: string;
}

export function TerminalComposeSheet(props: {
  readonly palette: TerminalComposePalette;
  readonly onClose: () => void;
  readonly onSend: (payload: string) => Promise<boolean> | void;
}) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);

  const canSend = text.length > 0 && !sending;

  const submit = (sendEnter: boolean) => {
    if (!canSend) return;
    const payload = encodeBracketedTerminalPaste(text, { sendEnter });
    if (payload.length === 0) return;
    setSending(true);
    void Promise.resolve(props.onSend(payload))
      .then((sent) => {
        if (sent !== false) {
          props.onClose();
        }
      })
      .finally(() => {
        setSending(false);
      });
  };

  return (
    <ModalSheet title={gt("Compose command")} onClose={props.onClose} testID="terminal-compose-sheet">
      <View className="gap-3 px-4 pt-2 pb-4">
        <Text className="text-xs text-foreground-muted">
          {gt("Type or dictate multi-line input, then send as a single paste.")}
        </Text>
        <TextInput
          testID="terminal-compose-input"
          accessibilityLabel={gt("Terminal input")}
          autoFocus
          multiline
          placeholder={gt("Write a command or message…")}
          placeholderTextColor={props.palette.mutedForeground}
          textAlignVertical="top"
          value={text}
          onChangeText={setText}
          style={{
            height: 168,
            borderRadius: 12,
            borderWidth: 1,
            borderColor: props.palette.border,
            backgroundColor: props.palette.surface,
            color: props.palette.foreground,
            fontSize: 16,
            padding: 12,
          }}
        />
        <View
          className="flex-row items-center gap-3 pt-1"
          style={{ paddingBottom: Math.max(8, insets.bottom) }}
        >
          <View className="flex-1">
            <Button
              tone="secondary"
              fullWidth
              disabled={!canSend}
              label={gt("Paste")}
              onPress={() => void submit(false)}
            />
          </View>
          <View className="flex-1">
            <Button
              tone="primary"
              fullWidth
              loading={sending}
              disabled={!canSend}
              label={gt("Send & Enter")}
              onPress={() => void submit(true)}
            />
          </View>
        </View>
      </View>
    </ModalSheet>
  );
}
