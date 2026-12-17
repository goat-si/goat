import { useState, type ReactNode } from "react";
import { Modal, View, type ModalProps, type StyleProp, type ViewStyle } from "react-native";

import { deriveOverlayBand, deriveOverlaySpan, deriveSheetColumnFrame } from "../../lib/adaptive-viewport";
import { useAdaptiveViewport } from "../../native/adaptive-layout-context";

/**
 * Every orientation the app declares. React Native's Modal allows only portrait on iOS unless told
 * otherwise, which would turn a landscape iPhone or iPad back to portrait when a sheet opens.
 */
export const MODAL_SUPPORTED_ORIENTATIONS: NonNullable<ModalProps["supportedOrientations"]> = [
  "portrait",
  "portrait-upside-down",
  "landscape",
  "landscape-left",
  "landscape-right",
];

type AdaptiveSheetContainerProps = Omit<ModalProps, "supportedOrientations" | "children"> & {
  /**
   * "column" (default): the content keeps a centered column on wide windows and one side of a
   * spanned fold. "window": the content lays itself out across the window (transparent sheets with a
   * backdrop, anchored menus, full-bleed media); cards inside use AdaptiveOverlayFrame.
   */
  readonly layout?: "column" | "window";
  readonly kind?: "form" | "document";
  readonly className?: string;
  readonly style?: StyleProp<ViewStyle>;
  readonly children: ReactNode;
};

/**
 * The one Modal of the app (a test keeps every other file off React Native's Modal). It rotates with
 * the app and, on a window at least 600 wide, keeps its content in a centered column (560 for forms,
 * 720 for documents) instead of stretching across a tablet or an unfolded foldable, and on one side
 * of a separating fold when the sheet spans it. The background still fills the sheet; on a phone the
 * content uses the full width as before.
 */
export function AdaptiveSheetContainer(props: AdaptiveSheetContainerProps) {
  const { layout, kind, className, style, children, ...modalProps } = props;
  return (
    <Modal {...modalProps} supportedOrientations={MODAL_SUPPORTED_ORIENTATIONS}>
      {layout === "window" ? (
        children
      ) : (
        <AdaptiveSheetColumn kind={kind} className={className} style={style}>
          {children}
        </AdaptiveSheetColumn>
      )}
    </Modal>
  );
}

/**
 * The centered column alone, for content already inside a native sheet or a screen. With
 * `grow={false}` it sizes to its content (a control dock) instead of filling its parent.
 */
export function AdaptiveSheetColumn(props: {
  readonly kind?: "form" | "document";
  readonly className?: string;
  readonly style?: StyleProp<ViewStyle>;
  readonly grow?: boolean;
  readonly testID?: string;
  readonly children: ReactNode;
}) {
  const viewport = useAdaptiveViewport();
  // The window is the first guess; the sheet's own width (an iPad form sheet is narrower) replaces it.
  const [measuredWidth, setMeasuredWidth] = useState<number | null>(null);
  const paneWidth = measuredWidth ?? viewport?.width ?? 0;
  // Only a sheet as wide as the window crosses its fold (Android's full-screen modal when spanned).
  const spansWindow = viewport !== null && Math.abs(paneWidth - viewport.width) < 1;
  const hinge = spansWindow && viewport.axis === "vertical" && viewport.separating ? viewport.hingeBounds : null;
  const column = deriveSheetColumnFrame({ paneWidth, kind: props.kind, hinge });
  const grow = props.grow !== false;
  return (
    <View
      testID={props.testID}
      className={props.className ?? (grow ? "flex-1" : undefined)}
      style={props.style}
      onLayout={(event) => setMeasuredWidth(event.nativeEvent.layout.width)}
    >
      <View
        testID="adaptive-sheet-column"
        style={{
          ...(grow ? { flex: 1 } : null),
          ...(column === null ? null : { width: column.width, marginLeft: column.left, alignSelf: "flex-start" as const }),
        }}
      >
        {props.children}
      </View>
    </View>
  );
}

/**
 * Where the card of a window-layout sheet goes: an absolute band over the whole window, or over the
 * side of a separating fold that can hold it (left or right of a vertical one, above or below a
 * horizontal one), so a dialog or bottom sheet never lies across a Surface Duo gap, a book fold or a
 * tabletop crease. Touches outside its content fall through to the backdrop behind it.
 */
export function AdaptiveOverlayFrame(props: {
  readonly className?: string;
  readonly style?: StyleProp<ViewStyle>;
  readonly testID?: string;
  readonly children: ReactNode;
}) {
  const viewport = useAdaptiveViewport();
  const span = viewport ? deriveOverlaySpan(viewport, viewport.width) : null;
  const { top, bottom } = deriveOverlayBand(viewport);
  const band =
    span === null || (span.left === 0 && span.width === viewport?.width)
      ? { position: "absolute" as const, top, bottom, left: 0, right: 0 }
      : { position: "absolute" as const, top, bottom, left: span.left, width: span.width };
  return (
    <View
      testID={props.testID ?? "adaptive-overlay-frame"}
      pointerEvents="box-none"
      className={props.className}
      style={props.style === undefined ? band : [band, props.style]}
    >
      {props.children}
    </View>
  );
}
