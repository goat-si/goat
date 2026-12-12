import * as Apple from "expo-apple-authentication";
import { useEffect, useState } from "react";
import { View } from "react-native";
import type { MobileAppleSignInButtonProps } from "./MobileAppleSignInButton";

export function MobileAppleSignInButton({ disabled, onPress }: MobileAppleSignInButtonProps) {
  const [available, setAvailable] = useState(false);
  useEffect(() => {
    let mounted = true;
    void Apple.isAvailableAsync()
      .then((supported) => { if (mounted) setAvailable(supported); })
      .catch(() => undefined);
    return () => { mounted = false; };
  }, []);
  if (!available) return null;
  return (
    <View
      pointerEvents={disabled ? "none" : "auto"}
      accessibilityElementsHidden={disabled}
      className={disabled ? "opacity-60" : undefined}
    >
      <Apple.AppleAuthenticationButton
        buttonType={Apple.AppleAuthenticationButtonType.SIGN_IN}
        buttonStyle={Apple.AppleAuthenticationButtonStyle.WHITE_OUTLINE}
        cornerRadius={16}
        onPress={onPress}
        style={{ width: "100%", height: 44 }}
      />
    </View>
  );
}
