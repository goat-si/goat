import type { IconButtonProps } from "./IconButton.types";
import { NativeThemeHost } from "./NativeThemeHost.android";
import {
  FilledIconButton,
  FilledIconToggleButton,
  FilledTonalIconButton,
  IconButton as ComposeIconButton,
  IconToggleButton,
} from "@expo/ui/jetpack-compose";
import { semantics, size } from "@expo/ui/jetpack-compose/modifiers";
import { View } from "react-native";

import { useControlTheme } from "./useControlTheme";
import { useAndroidControlSizing } from "./useAndroidControlSizing";
import { SymbolView } from "./AppSymbol";

export function IconButton(props: IconButtonProps) {
  const { colors } = useControlTheme();
  const { iconSize, buttonSize } = useAndroidControlSizing();
  // Enforce Android's 48dp minimum touch target even in compact sidebars while preventing
  // large baseFontSize scales from bloating narrow sidebar buttons beyond 48dp.
  const buttonHeight = Math.max(48, buttonSize);
  const buttonWidth = props.compact ? 48 : buttonHeight;
  const variant = props.variant ?? "standard";
  const Component =
    variant === "standard"
      ? ComposeIconButton
      : variant === "tonal"
        ? FilledTonalIconButton
        : FilledIconButton;
  // @expo/ui has no tonal toggle; the filled one with the tonal container color looks the same.
  const ToggleComponent = variant === "standard" ? IconToggleButton : FilledIconToggleButton;
  const containerColor =
    variant === "primary"
      ? colors["--color-primary"]
      : variant === "danger"
        ? colors["--color-danger"]
        : colors["--color-secondary"];
  const iconTint = props.disabled
    ? "accent-icon-subtle"
    : variant === "primary"
      ? "accent-primary-foreground"
      : variant === "danger"
        ? "accent-danger-foreground"
        : variant === "tonal"
          ? "accent-secondary-foreground"
          : (props.tintColorClassName ?? "accent-foreground");
  // A Compose button always publishes its own accessibility node, and a hidden parent view does
  // not remove it, so that node is the one accessible control and carries the label. An icon
  // button with a selected state is a Compose toggle button, whose node also carries that state.
  const modifiers = [
    size(buttonWidth, buttonHeight),
    semantics({ contentDescription: props.accessibilityLabel }),
  ];
  const containerColors =
    variant === "standard"
      ? undefined
      : { containerColor, disabledContainerColor: colors["--color-subtle-strong"] };
  return (
    <View style={{ width: buttonWidth, height: buttonHeight }}>
      <View>
        <NativeThemeHost
          ignoreSafeAreaKeyboardInsets
          style={{ width: buttonWidth, height: buttonHeight }}
        >
          {props.selected === undefined ? (
            <Component
              onClick={props.onPress}
              enabled={!props.disabled}
              modifiers={modifiers}
              colors={containerColors}
            >
              {null}
            </Component>
          ) : (
            <ToggleComponent
              checked={props.selected}
              onCheckedChange={() => props.onPress?.()}
              enabled={!props.disabled}
              modifiers={modifiers}
              // The same container whether checked or not: the selected look stays the caller's.
              colors={
                containerColors && {
                  ...containerColors,
                  checkedContainerColor: containerColors.containerColor,
                }
              }
            >
              {null}
            </ToggleComponent>
          )}
        </NativeThemeHost>
      </View>
      {/* Keep RN SVG measurement outside Compose; the native button owns touch and ripple. */}
      <View pointerEvents="none" className="absolute inset-0 items-center justify-center">
        <SymbolView
          name={props.icon === "ellipsis" ? { ios: "ellipsis", android: "more_vert" } : props.icon}
          size={iconSize * (props.iconScale ?? 1)}
          tintColorClassName={iconTint}
          type="monochrome"
        />
      </View>
    </View>
  );
}
