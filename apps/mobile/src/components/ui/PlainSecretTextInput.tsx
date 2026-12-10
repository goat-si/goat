import { sanitizeAccessibleSecretLabel } from "@goat2/client";
import { View } from "react-native";

import { AppTextInput } from "./AppText";
import { SecretRevealButton } from "./SecretRevealButton";
import type { SecretTextInputProps } from "./SecretTextInput.types";
import { useSecretReveal } from "./useSecretReveal";

/** Masked field for a value that must stay out of password managers, suggestions, and passive AX reads. */
export function PlainSecretTextInput(
  props: SecretTextInputProps & { readonly maskOnWindowBlur?: boolean },
) {
  const [revealed, toggleRevealed, revealMeta] = useSecretReveal(
    props.editable,
    props.maskOnWindowBlur,
  );
  const safeLabel = sanitizeAccessibleSecretLabel(
    props.accessibilityLabel,
    "Secret value",
    props.value,
  );
  return (
    <View className="justify-center">
      <AppTextInput
        className="pr-12"
        accessibilityLabel={safeLabel}
        accessibilityValue={{ text: revealed ? "Sensitive value visible" : "Hidden" }}
        placeholder={props.placeholder}
        value={props.value}
        onChangeText={props.onChangeText}
        editable={props.editable}
        onFocus={props.onFocus}
        onBlur={() => {
          if (revealed) revealMeta.mask();
        }}
        secureTextEntry={!revealed}
        contextMenuHidden={!revealed}
        selectTextOnFocus={false}
        autoCorrect={false}
        autoCapitalize="none"
        autoComplete="off"
        textContentType="none"
        importantForAutofill="no"
        spellCheck={false}
        returnKeyType="done"
        onSubmitEditing={(event) => props.onSubmitEditing(event.nativeEvent.text)}
      />
      <View className="absolute right-1.5">
        <SecretRevealButton
          revealed={revealed}
          armed={revealMeta.armed}
          disabled={!props.editable}
          onPress={toggleRevealed}
        />
      </View>
    </View>
  );
}
