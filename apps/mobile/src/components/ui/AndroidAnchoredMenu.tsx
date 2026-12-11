import type { MenuAction, MenuComponentProps } from "@react-native-menu/menu";
import type { ReactNode } from "react";
import { isValidElement, use, useEffect, useEffectEvent, useRef, useState } from "react";
import type { AccessibilityState, StyleProp, ViewInstance, ViewStyle } from "react-native";
import { Pressable, ScrollView, View } from "react-native";
import { KeyboardController, useKeyboardState } from "react-native-keyboard-controller";

import { useHardwareBack } from "../../lib/backHandler";
import {
  deriveMenuHorizontalPlacement,
  deriveMenuVerticalPlacement,
} from "../../lib/menu-placement";
import { WindowHingeContext } from "../../native/window-hinge-context";
import { OverlayPortal } from "./OverlayPortal";
import { useAndroidControlSizing } from "./useAndroidControlSizing";
import { MenuPopup } from "./MenuPopup";

const SCREEN_MARGIN = 12;
const ANCHOR_GAP = 6;

const sameHinge = (
  a: { readonly x: number; readonly width: number } | null,
  b: { readonly x: number; readonly width: number } | null,
) => a === b || (a !== null && b !== null && a.x === b.x && a.width === b.width);

// Freeze both snapshots at opening so keyboard and screen reflows cannot flip menu direction.
type AnchorSnapshot = {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly keyboardWasVisible: boolean;
};

type OverlayFrame = {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
};

export type AndroidAnchoredMenuProps = {
  readonly actions: readonly MenuAction[];
  readonly title?: string;
  readonly onPressAction?: MenuComponentProps["onPressAction"];
  /** The menu closed: a choice (before `onPressAction`), an outside tap, Back, or its owner unmounting it. */
  readonly onClose?: () => void;
  readonly className?: string;
  readonly style?: StyleProp<ViewStyle>;
  /** Names the anchor button; without it the anchor takes the label of the button it wraps. */
  readonly accessibilityLabel?: string;
  readonly accessibilityState?: AccessibilityState;
  /**
   * React Native content becomes one anchor button. A Compose button (IconButton,
   * FloatingActionButton) publishes its own node that the anchor cannot hide, so pass it through
   * the function form, `(open) => <IconButton onPress={open} … />`, to make it the one button.
   */
  readonly children: ReactNode | ((open: () => void) => ReactNode);
};

type TriggerAccessibilityProps = {
  readonly accessibilityLabel?: unknown;
  readonly accessibilityState?: AccessibilityState;
  readonly selected?: boolean;
  readonly children?: ReactNode;
};

/** The label and selection of the button an anchor wraps, looking through single wrappers. */
function wrappedButtonAccessibility(node: ReactNode): {
  readonly label?: string;
  readonly selected?: boolean;
} {
  if (!isValidElement<TriggerAccessibilityProps>(node)) return {};
  const { accessibilityLabel, accessibilityState, selected, children } = node.props;
  if (typeof accessibilityLabel === "string") {
    return { label: accessibilityLabel, selected: accessibilityState?.selected ?? selected };
  }
  return wrappedButtonAccessibility(children);
}

/**
 * Requests are coalesced: a later request replaces the earlier one, and only the latest request's
 * measurement can open or close the menu. One close settles the current open: a choice, Back, an
 * outside tap, an anchor that cannot be measured, or the menu unmounting, whichever comes first.
 */
function useOwedOpen(onClose: (() => void) | undefined) {
  const owed = useRef<number | null>(null);
  const latest = useRef(0);
  return {
    request: () => {
      latest.current += 1;
      owed.current = latest.current;
      return latest.current;
    },
    isCurrent: (token: number) => owed.current === token,
    settle: () => {
      if (owed.current === null) return;
      owed.current = null;
      onClose?.();
    },
  };
}

function AnchoredMenuOverlay(props: {
  readonly anchor: AnchorSnapshot;
  readonly actions: readonly MenuAction[];
  readonly title?: string;
  readonly onPressAction?: MenuComponentProps["onPressAction"];
  readonly onClose: () => void;
}) {
  const { scale, menuWidth: desiredMenuWidth, menuItemHeight } = useAndroidControlSizing();
  const [path, setPath] = useState<readonly MenuAction[]>([]);
  const [overlay, setOverlay] = useState<OverlayFrame | null>(null);
  const windowHinge = use(WindowHingeContext);
  const overlayRef = useRef<ViewInstance>(null);
  // The anchor is frozen at opening; a fold, unfold or DeX window resize moves it, so the menu closes.
  const [openedHinge] = useState(windowHinge);
  const postureChanged = !sameHinge(openedHinge, windowHinge);
  const openedSize = useRef<{ readonly width: number; readonly height: number } | null>(null);

  const keyboardVisible = useKeyboardState((state) => state.isVisible);
  const keyboardHeight = useKeyboardState((state) => state.height);
  const closeOnHide = useEffectEvent(props.onClose);
  // oxlint-disable-next-line goat/react-effect-budget -- The keyboard and fold posture are external state; dismiss a menu anchored to the old layout.
  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- The system keyboard changed outside React.
    if ((props.anchor.keyboardWasVisible && !keyboardVisible) || postureChanged) closeOnHide();
  }, [props.anchor.keyboardWasVisible, keyboardVisible, postureChanged]);

  const measureOverlay = () => {
    overlayRef.current?.measureInWindow((x, y, width, height) => {
      // An answer for an overlay that has since closed must not close the menu opened after it.
      if (overlayRef.current === null) return;
      // The overlay fills the window, so a new size is a new window: Z Fold cover/inner or DeX resize.
      const opened = openedSize.current;
      if (opened !== null && (opened.width !== width || opened.height !== height)) {
        props.onClose();
        return;
      }
      openedSize.current = { width, height };
      setOverlay({ x, y, width, height });
    });
  };

  // Only the in-window (keyboard) presentation needs this; the native popup
  // handles back itself.
  useHardwareBack(props.anchor.keyboardWasVisible, () => {
    if (path.length > 0) {
      setPath((current) => current.slice(0, -1));
    } else {
      props.onClose();
    }
    return true;
  });

  const parent = path[path.length - 1] ?? null;
  const levelActions = (parent?.subactions ?? props.actions).filter(
    (action) => !(action.attributes?.hidden ?? false),
  );
  const local =
    overlay === null
      ? null
      : {
          x: props.anchor.x - overlay.x,
          y: props.anchor.y - overlay.y,
          width: props.anchor.width,
          height: props.anchor.height,
        };
  const { left, width: menuWidth } =
    local === null || overlay === null
      ? { left: 0, width: desiredMenuWidth }
      : deriveMenuHorizontalPlacement({
          anchorX: local.x,
          anchorWidth: local.width,
          overlayWidth: overlay.width,
          desiredWidth: desiredMenuWidth,
          margin: SCREEN_MARGIN,
          hinge: windowHinge && { x: windowHinge.x - overlay.x, width: windowHinge.width },
        });
  // Floating Samsung Keyboard reports isVisible=true with height=0; subtract only positive IME insets.
  const effectiveKeyboardInset = keyboardVisible && keyboardHeight > 0 ? keyboardHeight : 0;
  const verticalPlacement =
    local === null || overlay === null
      ? null
      : deriveMenuVerticalPlacement({
          anchorY: local.y,
          anchorHeight: local.height,
          overlayHeight: overlay.height,
          // This in-window menu preserves keyboard focus; subtract the IME area so its items remain tappable.
          keyboardInset: effectiveKeyboardInset,
          gap: ANCHOR_GAP,
          margin: SCREEN_MARGIN,
          minHeight: 2 * menuItemHeight + 14 * scale,
        });

  const onPressItem = (action: MenuAction) => {
    if ((action.subactions?.length ?? 0) > 0) {
      setPath((current) => [...current, action]);
      return;
    }
    props.onClose();
    if (action.id !== undefined) {
      props.onPressAction?.({
        nativeEvent: { event: action.id },
      } as Parameters<NonNullable<MenuComponentProps["onPressAction"]>>[0]);
    }
  };

  return (
    <OverlayPortal>
      <View
        ref={overlayRef}
        collapsable={false}
        className="absolute inset-0"
        onLayout={measureOverlay}
      >
        <Pressable accessible={false} className="absolute inset-0" onPress={props.onClose} />
        {local === null ? null : !props.anchor.keyboardWasVisible ? (
          <MenuPopup
            // Compose aligns to the trigger's start if it fits; hinge-safe triggers keep menus on their side.
            anchor={windowHinge ? { ...local, x: left, width: menuWidth } : local}
            menuWidth={menuWidth}
            actions={levelActions}
            title={props.title}
            parent={parent}
            onPress={onPressItem}
            onBack={() => setPath((current) => current.slice(0, -1))}
            onClose={props.onClose}
          />
        ) : (
          <View
            // No entering animation: it freezes this frame before the Compose host reports its size.
            className="absolute overflow-hidden border border-input-border bg-card-alt shadow-md"
            style={{
              left,
              width: menuWidth,
              borderRadius: 12 * scale,
              ...verticalPlacement,
            }}
          >
            {/* Compose DropdownMenu takes focus; in-window editor menus preserve the keyboard. */}

            {/* The first item tap must act while the keyboard is open. */}
            <ScrollView
              contentContainerStyle={{ paddingVertical: 7 * scale }}
              bounces={false}
              keyboardShouldPersistTaps="always"
              showsVerticalScrollIndicator={false}
            >
              <MenuPopup
                inline
                anchor={local}
                menuWidth={menuWidth}
                actions={levelActions}
                title={props.title}
                parent={parent}
                onPress={onPressItem}
                onBack={() => setPath((current) => current.slice(0, -1))}
                onClose={props.onClose}
              />
            </ScrollView>
          </View>
        )}
      </View>
    </OverlayPortal>
  );
}

export function AndroidAnchoredMenu(props: AndroidAnchoredMenuProps) {
  const [anchor, setAnchor] = useState<AnchorSnapshot | null>(null);
  // State, not a ref: `open` reaches render-prop children, and the compiler
  // bails out of the whole component when a ref might be read during render.
  const [anchorNode, setAnchorNode] = useState<ViewInstance | null>(null);

  const owed = useOwedOpen(props.onClose);
  const close = () => {
    setAnchor(null);
    owed.settle();
  };
  const closeOnCleanup = useEffectEvent(close);
  // oxlint-disable-next-line goat/react-effect-budget -- A menu whose row leaves, or whose tab hides it, closes and settles its open with its owner.
  useEffect(() => () => closeOnCleanup(), []);

  const open = () => {
    const token = owed.request();
    if (anchorNode === null) {
      close();
      return;
    }
    // A mounted host view always calls back, with zeros on failure; only an unmounted one does not.
    anchorNode.measureInWindow((x, y, width, height) => {
      // Closed, unmounted or superseded meanwhile, or nothing to anchor to: no menu.
      if (!owed.isCurrent(token)) return;
      if (width <= 0 || height <= 0) {
        close();
        return;
      }
      const keyboardWasVisible =
        typeof KeyboardController?.isVisible === "function"
          ? KeyboardController.isVisible()
          : false;
      setAnchor({ x, y, width, height, keyboardWasVisible });
    });
  };

  // The anchor is the one button: it takes the wrapped button's label and hides that button, so
  // Android does not expose an unlabelled anchor beside it at the same place.
  const wrapped =
    typeof props.children === "function" ? {} : wrappedButtonAccessibility(props.children);
  const anchorLabel = props.accessibilityLabel ?? wrapped.label;

  return (
    <>
      {typeof props.children === "function" ? (
        <View
          ref={setAnchorNode}
          collapsable={false}
          className={props.className}
          style={props.style}
        >
          {props.children(open)}
        </View>
      ) : (
        <Pressable
          ref={setAnchorNode}
          accessibilityRole="button"
          accessibilityLabel={anchorLabel}
          accessibilityState={{
            ...props.accessibilityState,
            selected: props.accessibilityState?.selected ?? wrapped.selected,
            expanded: anchor !== null,
          }}
          className={props.className}
          collapsable={false}
          style={props.style}
          onPress={open}
        >
          <View
            pointerEvents="none"
            importantForAccessibility={anchorLabel === undefined ? "auto" : "no-hide-descendants"}
          >
            {props.children}
          </View>
        </Pressable>
      )}
      {anchor === null ? null : (
        <AnchoredMenuOverlay
          anchor={anchor}
          actions={props.actions}
          title={props.title}
          onPressAction={props.onPressAction}
          onClose={close}
        />
      )}
    </>
  );
}
