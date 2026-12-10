import { sanitizeAccessibleSecretLabel } from "@goat2/client";
import { requireNativeView } from "expo";
import {
  processColor,
  useWindowDimensions,
  View,
  type NativeSyntheticEvent,
  type ViewProps,
} from "react-native";

import { flattenThemeColor } from "../../lib/mobileTheme";
import { useUniwindTheme } from "../../lib/useUniwindTheme";
import { PlainSecretTextInput } from "./PlainSecretTextInput";
import { SecretRevealButton } from "./SecretRevealButton";
import type { SecretTextInputProps } from "./SecretTextInput.types";
import { useSecretReveal } from "./useSecretReveal";

interface NativeSecretInputProps extends ViewProps {
  readonly inputLabel: string;
  readonly value: string;
  readonly placeholder: string;
  readonly textColor: number;
  readonly placeholderColor: number;
  readonly cursorColor: number;
  readonly fontSize: number;
  readonly editable: boolean;
  readonly revealed: boolean;
  readonly onChangeText: (event: NativeSyntheticEvent<{ readonly value: string }>) => void;
  readonly onSubmit: (event: NativeSyntheticEvent<{ readonly value: string }>) => void;
  readonly onInputFocus: () => void;
  readonly onInputBlur?: () => void;
}

// A JS bundle can reach a binary built before this view existed (a development client, or an
// update channel); expo would render an unknown view there, so that binary keeps the plain field.
const NativeSecretInput = globalThis.expo?.getViewConfig("GoatSecretInput")
  ? requireNativeView<NativeSecretInputProps>("GoatSecretInput")
  : null;

const FONT_SIZE = 16;
const LINE_HEIGHT = 24;

function nativeColor(value: string) {
  const color = processColor(value);
  return typeof color === "number" ? color : 0;
}

/**
 * Android's React Native TextInput cannot opt out of credential autofill, so password managers
 * offer logins above the keyboard. This field is a native EditText that reports no autofill type.
 * The frame matches AppTextInput's.
 */
export function SecretTextInput(props: SecretTextInputProps) {
  const theme = useUniwindTheme();
  const surface = theme["--color-input"];
  // Sizes in dp: scaled here as the plain field's text scales with the system font size.
  const { fontScale } = useWindowDimensions();
  const [revealed, toggleRevealed, revealMeta] = useSecretReveal(props.editable, true);
  if (NativeSecretInput === null) return <PlainSecretTextInput {...props} maskOnWindowBlur />;
  const safeLabel = sanitizeAccessibleSecretLabel(
    props.accessibilityLabel,
    "Secret value",
    props.value,
  );
  return (
    <View className="min-h-13.5 flex-row items-center gap-1 rounded-2xl border border-input-border bg-input pr-1.5 pl-3.5">
      <NativeSecretInput
        inputLabel={safeLabel}
        value={props.value}
        placeholder={props.placeholder}
        textColor={nativeColor(flattenThemeColor(theme["--color-foreground"], surface))}
        placeholderColor={nativeColor(flattenThemeColor(theme["--color-placeholder"], surface))}
        cursorColor={nativeColor(flattenThemeColor(theme["--color-focus"], surface))}
        fontSize={FONT_SIZE * fontScale}
        editable={props.editable}
        revealed={revealed}
        onChangeText={(event) => props.onChangeText(event.nativeEvent.value)}
        onSubmit={(event) => props.onSubmitEditing(event.nativeEvent.value)}
        onInputFocus={() => props.onFocus?.()}
        onInputBlur={() => {
          if (revealed) revealMeta.mask();
        }}
        style={{ flex: 1, height: LINE_HEIGHT * fontScale }}
      />
      <SecretRevealButton
        revealed={revealed}
        armed={revealMeta.armed}
        disabled={!props.editable}
        onPress={toggleRevealed}
      />
    </View>
  );
}
