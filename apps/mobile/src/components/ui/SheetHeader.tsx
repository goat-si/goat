import { Pressable, View } from "react-native";

import { NativeStackScreenOptions } from "../../native/StackHeader";
import { AppActivityIndicator } from "./AppActivityIndicator";
import { AppText } from "./AppText";
import { SymbolView } from "./AppSymbol";
import { IconButton } from "./IconButton";
import { Toolbar } from "./Toolbar";
import { useControlTheme } from "./useControlTheme";
import type { SheetCloseButtonProps, SheetHeaderProps } from "./SheetHeader.types";

export function SheetCloseButton(props: SheetCloseButtonProps) {
  return (
    <IconButton
      icon="xmark"
      accessibilityLabel={props.accessibilityLabel ?? (props.onCancel ? "Cancel" : "Close")}
      disabled={props.disabled}
      onPress={props.onCancel ?? props.onClose}
    />
  );
}

export function SheetHeader(props: SheetHeaderProps) {
  return props.presentation !== "inline" ? (
    <NativeSheetHeader {...props} />
  ) : (
    <InlineSheetHeader {...props} />
  );
}

function NativeSheetHeader(props: SheetHeaderProps) {
  const { colors } = useControlTheme();
  const onDismiss = props.onCancel ?? props.onClose;
  const dismissLabel = props.accessibilityLabel ?? (props.onCancel ? "Cancel" : "Close");
  const confirmation = props.confirm;

  // Toolbar children are parsed as native items, so keep the actual Button
  // elements here instead of hiding them behind another component.
  return (
    <>
      <NativeStackScreenOptions
        options={{
          title: props.title,
          headerBackVisible: false,
          unstable_headerSubtitle: props.subtitle,
        }}
      />
      {onDismiss ? (
        <Toolbar placement="left">
          <Toolbar.Button
            icon="xmark"
            accessibilityLabel={dismissLabel}
            onPress={onDismiss}
            disabled={props.dismissDisabled}
          />
        </Toolbar>
      ) : null}
      {confirmation || props.trailing ? (
        <Toolbar placement="right">
          {props.trailing ? (
            <Toolbar.Custom>
              <View>{props.trailing}</View>
            </Toolbar.Custom>
          ) : null}
          {confirmation?.loading ? (
            <Toolbar.Custom>
              <View
                className="size-[44px] items-center justify-center"
                accessible
                accessibilityLabel={confirmation.label}
                accessibilityState={{ busy: true }}
              >
                <AppActivityIndicator colorClassName="accent-prominent-action" />
              </View>
            </Toolbar.Custom>
          ) : confirmation ? (
            <Toolbar.Button
              icon="checkmark"
              variant="prominent"
              visibilityPriority="high"
              tintColor={colors["--color-prominent-action"]}
              accessibilityLabel={confirmation.label}
              disabled={confirmation.disabled}
              onPress={confirmation.onPress}
            />
          ) : null}
        </Toolbar>
      ) : null}
    </>
  );
}

function InlineConfirmation({
  confirmation,
}: {
  readonly confirmation: NonNullable<SheetHeaderProps["confirm"]>;
}) {
  const confirmDisabled = confirmation.disabled || confirmation.loading;
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={confirmation.label}
      accessibilityState={{
        disabled: Boolean(confirmDisabled),
        busy: Boolean(confirmation.loading),
      }}
      disabled={confirmDisabled}
      onPress={confirmation.onPress}
      className={
        confirmDisabled
          ? "size-[44px] items-center justify-center rounded-full bg-subtle-strong"
          : "size-[44px] items-center justify-center rounded-full bg-prominent-action"
      }
    >
      {confirmation.loading ? (
        <AppActivityIndicator colorClassName="accent-icon-subtle" />
      ) : (
        <SymbolView
          name="checkmark"
          size={20}
          tintColorClassName={
            confirmDisabled ? "accent-icon-subtle" : "accent-prominent-action-foreground"
          }
        />
      )}
    </Pressable>
  );
}

function InlineSheetHeader(props: SheetHeaderProps) {
  const hasDismiss = Boolean(props.onCancel || props.onClose);
  const close = props.onCancel ? (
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
  const back = props.onBack ? (
    props.backLabel ? (
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={props.backAccessibilityLabel ?? props.backLabel}
        hitSlop={8}
        onPress={props.onBack}
        className="min-h-[44px] min-w-[44px] flex-row items-center gap-1.5 pr-2 active:opacity-75"
      >
        <SymbolView name="chevron.left" size={16} tintColorClassName="accent-icon" type="monochrome" />
        <AppText numberOfLines={1} className="font-goat-medium text-sm text-foreground">
          {props.backLabel}
        </AppText>
      </Pressable>
    ) : (
      <IconButton
        icon="chevron.left"
        accessibilityLabel={props.backAccessibilityLabel ?? "Back"}
        onPress={props.onBack}
      />
    )
  ) : null;
  const confirm = props.confirm ? <InlineConfirmation confirmation={props.confirm} /> : null;
  const leading = back ?? close;
  const trailingClose = back && hasDismiss ? close : null;
  const trailing =
    props.trailing || confirm || trailingClose ? (
      <View className="flex-row items-center gap-2">
        {props.trailing}
        {confirm}
        {trailingClose}
      </View>
    ) : undefined;

  return (
    <View
      className={
        props.showBottomBorder
          ? "flex-row items-center gap-3 border-b border-border bg-screen px-4 py-2"
          : "flex-row items-center gap-3 px-4 pt-3 pb-3"
      }
    >
      {leading}
      {props.title || props.subtitle ? (
        <View className="min-w-0 flex-1 gap-1">
          {props.title ? (
            <AppText numberOfLines={1} className="text-base font-goat-bold text-foreground">
              {props.title}
            </AppText>
          ) : null}
          {props.subtitle ? (
            <AppText
              numberOfLines={1}
              ellipsizeMode="middle"
              className="text-xs text-foreground-muted"
            >
              {props.subtitle}
            </AppText>
          ) : null}
        </View>
      ) : (
        <View className="flex-1" />
      )}
      {trailing}
    </View>
  );
}
