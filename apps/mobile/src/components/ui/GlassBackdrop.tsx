import { BlurView } from "expo-blur";
import { Platform, StyleSheet, View, type ColorValue, type ViewStyle } from "react-native";

import { useAppearancePreferences } from "../../features/settings/appearance/AppearancePreferencesProvider";
import { flattenThemeColor } from "../../lib/mobileTheme";

export function GlassBackdrop(props: {
  readonly fallbackColor?: ColorValue;
  /** Recessed Precision (INV-06): 100% opaque by default; iOS blur is strictly opt-in. */
  readonly liquidGlass?: boolean;
  readonly borderRadius?: ViewStyle["borderRadius"];
}) {
  const { themeAppearance, themeVariables } = useAppearancePreferences();
  const useBlur = Platform.OS === "ios" && props.liquidGlass === true;
  const color = props.fallbackColor ?? themeVariables["--color-glass-fallback"];
  const colorStyle: ViewStyle = {
    backgroundColor:
      useBlur || typeof color !== "string"
        ? color
        : flattenThemeColor(color, themeVariables["--color-screen"]),
    ...(props.borderRadius !== undefined ? { borderRadius: props.borderRadius } : undefined),
  };

  return (
    <>
      {useBlur ? (
        <BlurView
          pointerEvents="none"
          intensity={80}
          tint={themeAppearance === "dark" ? "dark" : "default"}
          style={[
            StyleSheet.absoluteFill,
            props.borderRadius !== undefined
              ? { borderRadius: props.borderRadius, overflow: "hidden" }
              : undefined,
          ]}
        />
      ) : null}
      <View
        pointerEvents="none"
        className="absolute inset-0 bg-glass-fallback"
        style={colorStyle}
      />
    </>
  );
}
