import { Pressable } from "react-native";

import { SymbolView } from "./AppSymbol";

/** Eye toggle that shows or hides a secret field's typed text with 500ms arming protection. */
export function SecretRevealButton(props: {
  readonly revealed: boolean;
  readonly armed?: boolean;
  readonly disabled?: boolean;
  readonly onPress: () => void;
}) {
  const arming = !props.revealed && props.armed === false;
  const disabled = props.disabled === true || arming;
  return (
    <Pressable
      onPress={props.onPress}
      disabled={disabled}
      hitSlop={6}
      accessibilityRole="button"
      accessibilityState={{ disabled, busy: arming }}
      accessibilityLabel={props.revealed ? "Hide secret" : "Show secret"}
      className={
        arming
          ? "size-10 items-center justify-center opacity-45"
          : "size-10 items-center justify-center"
      }
    >
      <SymbolView
        name={props.revealed ? "eye.slash" : "eye"}
        size={18}
        tintColorClassName="accent-icon-muted"
      />
    </Pressable>
  );
}
