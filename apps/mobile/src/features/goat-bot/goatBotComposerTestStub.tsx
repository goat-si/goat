import type { ComponentProps } from "react";
import { Pressable, Text, TextInput, View } from "react-native";

import type { GoatBotComposer as RealGoatBotComposer } from "./GoatBotComposer";

/**
 * For suites about the chat's rows, events and notes, which mock React Native their own way: the
 * composer as its cards, its +, a plain message box and Send. GoatBotScreen.composer.test and the
 * goatBotScreenTestHarness suites render the real one.
 */
export function GoatBotComposer(props: ComponentProps<typeof RealGoatBotComposer>) {
  const { inputRef, title, text, onChangeText, editable, canSend, onSend, plus, children } = props;
  return (
    <View>
      {children}
      {plus}
      <TextInput
        ref={inputRef}
        accessibilityLabel={`Message ${title}`}
        value={text}
        onChangeText={onChangeText}
        multiline
        editable={editable}
        accessibilityState={{ disabled: !editable }}
      />
      <Pressable
        accessibilityRole="button"
        accessibilityLabel="Send message"
        disabled={!canSend}
        onPress={onSend}
      >
        <Text>Send</Text>
      </Pressable>
    </View>
  );
}
