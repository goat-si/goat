import { MenuView } from "@react-native-menu/menu";
import {
  cloneElement,
  isValidElement,
  useMemo,
  useState,
  type ComponentProps,
  type ReactElement,
} from "react";
import type { ColorValue, PressableProps } from "react-native";
import { withUniwind } from "uniwind";
import { useAppearancePreferences } from "../../features/settings/appearance/AppearancePreferencesProvider";
import { withMenuActionIconColors } from "../../lib/menu-action-colors";
import type { MenuProps } from "./Menu.types";

const ThemedMenuView = withUniwind(
  function NativeMenuView({
    iconColor,
    destructiveIconColor,
    ...props
  }: ComponentProps<typeof MenuView> & {
    readonly iconColor?: ColorValue;
    readonly destructiveIconColor?: ColorValue;
  }) {
    const actions = useMemo(
      () =>
        withMenuActionIconColors(props.actions, {
          icon: iconColor,
          destructiveIcon: destructiveIconColor,
        }),
      [props.actions, iconColor, destructiveIconColor],
    );
    return <MenuView {...props} actions={actions} />;
  },
  {
    iconColor: { fromClassName: "iconColorClassName", styleProperty: "accentColor" },
    destructiveIconColor: {
      fromClassName: "destructiveIconColorClassName",
      styleProperty: "accentColor",
    },
  },
);

function createMenuPressController() {
  const menuPress = { isPreparing: false, isOpen: false, suppressPress: false };
  let pendingPress: (() => void) | null = null;
  return {
    onTouchStart(
      event: Parameters<NonNullable<PressableProps["onTouchStart"]>>[0],
      forward: PressableProps["onTouchStart"],
    ) {
      // onPressIn can repeat within one gesture when a finger leaves and re-enters the row.
      menuPress.isPreparing = false;
      menuPress.suppressPress = menuPress.isOpen;
      pendingPress = null;
      forward?.(event);
    },
    onPress(
      event: Parameters<NonNullable<PressableProps["onPress"]>>[0],
      forward: PressableProps["onPress"],
    ) {
      // Accessibility clicks lack touch identifiers and must ignore previous touch cancellation.
      const isTouch = typeof event.nativeEvent.identifier === "number";
      if (isTouch ? menuPress.suppressPress : menuPress.isOpen) {
        return;
      }
      if (isTouch && menuPress.isPreparing) {
        // A release can precede native display; let UIKit's display/cancel callback decide its outcome.
        event.persist();
        pendingPress = () => forward?.(event);
        return;
      }
      forward?.(event);
    },
    onMenuInteractionStart(forward?: () => void) {
      menuPress.isPreparing = true;
      forward?.();
    },
    onOpenMenu(forward?: () => void) {
      menuPress.isPreparing = false;
      menuPress.isOpen = true;
      menuPress.suppressPress = true;
      pendingPress = null;
      forward?.();
    },
    onCloseMenu(forward?: () => void) {
      menuPress.isPreparing = false;
      menuPress.isOpen = false;
      // Keep cancellation through finger-up even if the menu dismisses first.
      const press = pendingPress;
      pendingPress = null;
      forward?.();
      if (!menuPress.suppressPress) {
        press?.();
      }
    },
  };
}

type LongPressMenuChildProps = Pick<
  PressableProps,
  | "disabled"
  | "onTouchStart"
  | "onPress"
  | "accessibilityRole"
  | "accessibilityLabel"
  | "accessibilityHint"
  | "accessibilityState"
  | "accessibilityActions"
  | "onAccessibilityAction"
  | "onAccessibilityTap"
>;

function applyLongPressAccessibilityMenuProps(
  props: MenuProps,
  baseMenuProps: Omit<MenuProps, "className">,
  pressController: ReturnType<typeof createMenuPressController>,
): {
  readonly menuProps: Omit<MenuProps, "className">;
  readonly children: MenuProps["children"];
} {
  const rawChildren = baseMenuProps.children;
  if (!props.shouldOpenOnLongPress || !isValidElement(rawChildren)) {
    return { menuProps: baseMenuProps, children: rawChildren };
  }

  const child = rawChildren as ReactElement<LongPressMenuChildProps>;
  const childOnPress = child.props.onPress;
  const childOnAccessibilityTap = child.props.onAccessibilityTap;
  const childOnAccessibilityAction = child.props.onAccessibilityAction;
  const invokeAccessibleActivation = (
    tapHandler: (() => void) | undefined,
    pressHandler: PressableProps["onPress"] | undefined,
  ) => {
    if (child.props.disabled) return;
    const syntheticEvent = { nativeEvent: {}, persist: () => {} } as Parameters<
      NonNullable<PressableProps["onPress"]>
    >[0];
    pressController.onPress(syntheticEvent, () => {
      if (tapHandler !== undefined) {
        tapHandler();
        return;
      }
      pressHandler?.(syntheticEvent);
    });
  };
  const wrapAccessibilityAction = (
    handler: PressableProps["onAccessibilityAction"] | undefined,
  ): PressableProps["onAccessibilityAction"] | undefined => {
    if (handler === undefined) return undefined;
    return (event) => {
      if (event.nativeEvent.actionName === "activate") {
        if (child.props.disabled) return;
        const syntheticEvent = { nativeEvent: {}, persist: () => {} } as Parameters<
          NonNullable<PressableProps["onPress"]>
        >[0];
        pressController.onPress(syntheticEvent, () => handler(event));
        return;
      }
      handler(event);
    };
  };

  const guardedChildTap =
    childOnAccessibilityTap !== undefined
      ? () => invokeAccessibleActivation(childOnAccessibilityTap, undefined)
      : undefined;
  const guardedChildAction = wrapAccessibilityAction(childOnAccessibilityAction);
  const children = cloneElement(child, {
    onTouchStart: (event) => pressController.onTouchStart(event, child.props.onTouchStart),
    onPress: (event) => pressController.onPress(event, childOnPress),
    ...(guardedChildTap !== undefined ? { onAccessibilityTap: guardedChildTap } : {}),
    ...(guardedChildAction !== undefined ? { onAccessibilityAction: guardedChildAction } : {}),
  });

  // Native MenuView hosts a UIButton contentView that intercepts iOS VoiceOver focus on Fabric.
  // Mirror the wrapped row's accessibility semantics and activation onto MenuView so VoiceOver
  // double-tap activates the child cleanly without breaking swipe or long-press context menus.
  const baseAccessibilityState = props.accessibilityState ?? child.props.accessibilityState;
  const accessibilityState =
    child.props.disabled !== undefined && baseAccessibilityState?.disabled === undefined
      ? { ...baseAccessibilityState, disabled: Boolean(child.props.disabled) }
      : baseAccessibilityState;
  const onAccessibilityTap =
    props.onAccessibilityTap !== undefined
      ? () => invokeAccessibleActivation(props.onAccessibilityTap, undefined)
      : childOnAccessibilityTap !== undefined || childOnPress !== undefined
        ? () => invokeAccessibleActivation(childOnAccessibilityTap, childOnPress)
        : undefined;

  return {
    menuProps: {
      ...baseMenuProps,
      accessibilityRole: props.accessibilityRole ?? child.props.accessibilityRole,
      accessibilityLabel: props.accessibilityLabel ?? child.props.accessibilityLabel,
      accessibilityHint: props.accessibilityHint ?? child.props.accessibilityHint,
      accessibilityState,
      accessibilityActions: props.accessibilityActions ?? child.props.accessibilityActions,
      onAccessibilityAction: wrapAccessibilityAction(
        props.onAccessibilityAction ?? childOnAccessibilityAction,
      ),
      ...(onAccessibilityTap !== undefined ? { onAccessibilityTap } : {}),
      onMenuInteractionStart: () =>
        pressController.onMenuInteractionStart(props.onMenuInteractionStart),
      onOpenMenu: () => pressController.onOpenMenu(props.onOpenMenu),
      onCloseMenu: () => pressController.onCloseMenu(props.onCloseMenu),
    },
    children,
  };
}

export function Menu(props: MenuProps) {
  const { themeAppearance } = useAppearancePreferences();
  const isDarkMode = themeAppearance === "dark";
  const [pressController] = useState(createMenuPressController);

  const { className: _className, ...baseMenuProps } = props;
  const { menuProps, children } = applyLongPressAccessibilityMenuProps(
    props,
    baseMenuProps,
    pressController,
  );
  return (
    <ThemedMenuView
      {...menuProps}
      iconColorClassName="accent-icon"
      destructiveIconColorClassName="accent-danger-foreground"
      themeVariant={isDarkMode ? "dark" : "light"}
    >
      {children}
    </ThemedMenuView>
  );
}
