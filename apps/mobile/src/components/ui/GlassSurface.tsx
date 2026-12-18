import { GlassView, isGlassEffectAPIAvailable } from "expo-glass-effect";
import type { ReactNode, Ref } from "react";
import {
  Platform,
  StyleSheet,
  View,
  type BoxShadowValue,
  type ColorValue,
  type ViewInstance,
  type ViewProps,
  type ViewStyle,
} from "react-native";
import { withUniwind } from "uniwind";

import { MOBILE_SHAPE } from "../../lib/designTokens";
import { cn } from "../../lib/cn";
import {
  androidSupportsBoxShadow,
  hasExplicitBackgroundClass,
  supportsNativeLiquidGlass,
} from "../../lib/native-glass-capability";
import { LEGACY_PRE_IOS26_PREVIEW } from "../../native/native-glass";
import { useAppearancePreferences } from "../../features/settings/appearance/AppearancePreferencesProvider";
import { GlassBackdrop } from "./GlassBackdrop";

// Explicit mappings keep the native glassEffectStyle enum out of style-array conversion.
const ThemedGlassView = withUniwind(GlassView, {
  style: { fromClassName: "className" },
  tintColor: { fromClassName: "tintColorClassName", styleProperty: "accentColor" },
});

/** Grounded L3 overlay shadow for Android surfaces where iOS Liquid Glass is unavailable. */
export function androidFloatingSurfaceShadow(isDarkMode: boolean): ReadonlyArray<BoxShadowValue> {
  return isDarkMode
    ? [
        { offsetX: 0, offsetY: 4, blurRadius: 14, color: "rgba(0, 0, 0, 0.48)" },
        { offsetX: 0, offsetY: 1, blurRadius: 2, color: "rgba(0, 0, 0, 0.36)" },
      ]
    : [
        { offsetX: 0, offsetY: 2, blurRadius: 10, color: "rgba(0, 0, 0, 0.08)" },
        { offsetX: 0, offsetY: 1, blurRadius: 2, color: "rgba(0, 0, 0, 0.05)" },
      ];
}

interface GlassSurfaceProps extends ViewProps {
  readonly ref?: Ref<ViewInstance>;
  readonly children: ReactNode;
  readonly glassEffectStyle?: "clear" | "regular" | "none";
  /**
   * Recessed Precision (INV-06): surfaces are 100% opaque by default with zero iOS blur.
   * Set `liquidGlass` explicitly to opt into native iOS Liquid Glass / blur translucency.
   */
  readonly liquidGlass?: boolean;
  // null leaves UIKit's material untinted instead of applying the theme tint.
  readonly tintColor?: ColorValue | null;
  readonly tintColorClassName?: string;
  readonly chrome?: "default" | "none";
  readonly fallbackColor?: ColorValue;
  readonly fallbackClassName?: string;
}

export function GlassSurface({
  ref,
  children,
  glassEffectStyle = "regular",
  liquidGlass = false,
  chrome = "default",
  tintColor,
  tintColorClassName,
  fallbackColor,
  fallbackClassName,
  className,
  style,
  ...props
}: GlassSurfaceProps) {
  const { themeAppearance } = useAppearancePreferences();
  const isDarkMode = themeAppearance === "dark";
  const isAndroid = Platform.OS === "android";
  const useLiquidGlass = liquidGlass === true && glassEffectStyle !== "none";
  const supportsGlass =
    useLiquidGlass &&
    !LEGACY_PRE_IOS26_PREVIEW &&
    supportsNativeLiquidGlass(Platform.OS, isGlassEffectAPIAvailable());
  const hasIosFallbackShadow = chrome !== "none" && !isAndroid;
  const hasAndroidBoxShadow =
    chrome !== "none" && androidSupportsBoxShadow(Platform.OS, Platform.Version);
  const hasAndroidLegacyElevation = chrome !== "none" && isAndroid && !hasAndroidBoxShadow;
  const flatStyle = style ? StyleSheet.flatten(style) : undefined;
  const resolvedRadius = flatStyle?.borderRadius ?? MOBILE_SHAPE.glass;
  const baseSurfaceStyle: ViewStyle = {
    borderRadius: MOBILE_SHAPE.glass,
    overflow: "hidden",
  };
  // Native Liquid Glass (`ExpoGlassEffect.GlassView`) renders its own material shadow and cannot
  // calculate a CALayer shadow without an opaque background; keep RN shadow styles on opaque/fallback only.
  // On iOS opaque surfaces, avoid setting `overflow: "hidden"` on the shadow host view so UIKit does not
  // clip the CALayer shadow; the opaque backdrop rounds itself to `resolvedRadius`.
  // On Android API 28+, use crisp CSS boxShadow with elevation 0 to avoid harsh Material 2 ambient
  // shadows; on API 24-27 where OutsetBoxShadowDrawable is unavailable, fall back to gentle elevation 2.
  const fallbackSurfaceStyle: ViewStyle = {
    borderRadius: MOBILE_SHAPE.glass,
    ...(hasIosFallbackShadow ? undefined : { overflow: "hidden" }),
    shadowColor: hasIosFallbackShadow ? "#000000" : "transparent",
    shadowOpacity: hasIosFallbackShadow ? (isDarkMode ? 0.36 : 0.08) : 0,
    shadowRadius: hasIosFallbackShadow ? 16 : 0,
    shadowOffset: { width: 0, height: hasIosFallbackShadow ? 8 : 0 },
    elevation: hasAndroidLegacyElevation ? 2 : 0,
    ...(hasAndroidBoxShadow ? { boxShadow: androidFloatingSurfaceShadow(isDarkMode) } : undefined),
  };

  if (supportsGlass) {
    return (
      <ThemedGlassView
        {...props}
        ref={ref}
        className={cn(
          chrome === "none"
            ? "border-0 border-transparent bg-transparent"
            : "border border-border bg-glass-surface",
          className,
        )}
        glassEffectStyle={glassEffectStyle}
        tintColor={tintColor == null ? undefined : String(tintColor)}
        tintColorClassName={
          tintColorClassName ?? (tintColor === undefined ? "accent-glass-tint" : undefined)
        }
        colorScheme={isDarkMode ? "dark" : "light"}
        style={[baseSurfaceStyle, style]}
      >
        {children}
      </ThemedGlassView>
    );
  }

  const skipAndroidBackdrop =
    isAndroid && fallbackColor === undefined && hasExplicitBackgroundClass(fallbackClassName);

  return (
    <View
      {...props}
      ref={ref}
      className={cn(
        chrome === "none"
          ? "border-0 border-transparent"
          : isAndroid
            ? "border border-input-border"
            : "border border-border",
        fallbackClassName,
        className,
      )}
      style={[fallbackSurfaceStyle, style]}
    >
      {skipAndroidBackdrop ? null : (
        <GlassBackdrop
          fallbackColor={fallbackColor}
          liquidGlass={useLiquidGlass}
          borderRadius={hasIosFallbackShadow ? resolvedRadius : undefined}
        />
      )}
      {children}
    </View>
  );
}
