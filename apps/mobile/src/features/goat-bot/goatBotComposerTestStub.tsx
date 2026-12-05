import { useImperativeHandle, useRef, type ComponentProps } from "react";
import { Pressable, Text, TextInput, type TextInputInstance, View } from "react-native";

import type { GoatBotComposer as RealGoatBotComposer } from "./GoatBotComposer";

/**
 * For suites about the chat's rows, events and notes, which mock React Native their own way: the
 * composer as its cards, its +, a plain message box and Send. GoatBotScreen.composer.test and the
 * goatBotScreenTestHarness suites render the real one. The box answers to the screen's editor
 * handle as the real composer's native editor does.
 */
export function GoatBotComposer(props: ComponentProps<typeof RealGoatBotComposer>) {
  const { inputRef, title, text, onChangeText, editable, canSend, onSend, plus, children } = props;
  const boxRef = useRef<TextInputInstance>(null);
  useImperativeHandle(inputRef, () => ({
    focus: () => boxRef.current?.focus(),
    blur: () => boxRef.current?.blur(),
    setSelection: (selection) => boxRef.current?.setSelection(selection.start, selection.end),
  }));
  return (
    <View>
      {children}
      {plus}
      <TextInput
        ref={boxRef}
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
