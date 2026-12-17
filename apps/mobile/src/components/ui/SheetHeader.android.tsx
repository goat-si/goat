import { View } from "react-native";

import { AndroidScreenHeader } from "./AndroidScreenHeader";
import { Button } from "./Button";
import { IconButton } from "./IconButton";
import type { SheetCloseButtonProps, SheetHeaderProps } from "./SheetHeader.types";

export function SheetCloseButton(props: SheetCloseButtonProps) {
  return (
    <IconButton
      icon="xmark"
      accessibilityLabel={props.accessibilityLabel ?? (props.onCancel ? "Cancel" : "Close")}
      disabled={props.disabled}
      tintColorClassName="accent-header-foreground"
      onPress={props.onCancel ?? props.onClose}
    />
  );
}

export function SheetHeader(props: SheetHeaderProps) {
  const confirmation = props.confirm;
  const dismissButton = props.onCancel ? (
    <SheetCloseButton
      onCancel={props.onCancel}
      accessibilityLabel={props.accessibilityLabel}
      disabled={props.dismissDisabled}
    />
  ) : props.onClose ? (
    <SheetCloseButton
      onClose={props.onClose}
      accessibilityLabel={props.accessibilityLabel}
      disabled={props.dismissDisabled}
    />
  ) : null;
  const backButton = props.onBack ? (
    <IconButton
      icon="arrow.left"
      accessibilityLabel={props.backAccessibilityLabel ?? props.backLabel ?? "Back"}
      tintColorClassName="accent-header-foreground"
      onPress={props.onBack}
    />
  ) : null;
  const trailingClose = backButton ? dismissButton : null;
  const trailing =
    props.trailing || confirmation || trailingClose ? (
      <View className="flex-row items-center gap-2">
        {props.trailing}
        {confirmation ? (
          <Button
            label={confirmation.label}
            tone="text"
            loading={confirmation.loading}
            disabled={confirmation.disabled}
            onPress={confirmation.onPress}
          />
        ) : null}
        {trailingClose}
      </View>
    ) : undefined;

  return (
    <AndroidScreenHeader
      embedded={props.presentation === "inline"}
      title={props.title || props.backLabel || ""}
      subtitle={props.subtitle}
      leading={backButton ?? dismissButton ?? undefined}
      trailing={trailing}
      hideBottomBorder={!props.showBottomBorder}
    />
  );
}
