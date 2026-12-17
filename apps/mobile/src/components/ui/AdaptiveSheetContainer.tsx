import { useState, type ReactNode } from "react";
import { Modal, useWindowDimensions, View, type ModalProps, type StyleProp, type ViewStyle } from "react-native";

import { deriveSheetColumnFrame } from "../../lib/adaptive-viewport";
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

/**
 * A modal sheet that follows the window: it rotates with the app and, on a window at least 600 wide,
 * keeps its content in a centered column (560 for forms, 720 for documents) instead of stretching
 * across a tablet or an unfolded foldable, and on one side of a separating fold when the sheet spans
 * it. The background still fills the sheet; on a phone the content uses the full width as before.
 */
export function AdaptiveSheetContainer(
  props: Omit<ModalProps, "supportedOrientations" | "children"> & {
    readonly kind?: "form" | "document";
    readonly className?: string;
    readonly style?: StyleProp<ViewStyle>;
    readonly children: ReactNode;
  },
) {
  const { kind, className, style, children, ...modalProps } = props;
  return (
    <Modal {...modalProps} supportedOrientations={MODAL_SUPPORTED_ORIENTATIONS}>
      <AdaptiveSheetColumn kind={kind} className={className} style={style}>
        {children}
      </AdaptiveSheetColumn>
    </Modal>
  );
}

/** The centered column alone, for content already inside a native sheet. */
export function AdaptiveSheetColumn(props: {
  readonly kind?: "form" | "document";
  readonly className?: string;
  readonly style?: StyleProp<ViewStyle>;
  readonly children: ReactNode;
}) {
  const window = useWindowDimensions();
  const viewport = useAdaptiveViewport();
  // The window is the first guess; the sheet's own width (an iPad form sheet is narrower) replaces it.
  const [measuredWidth, setMeasuredWidth] = useState<number | null>(null);
  const paneWidth = measuredWidth ?? window.width;
  // Only a sheet as wide as the window crosses its fold (Android's full-screen modal when spanned).
  const spansWindow = viewport !== null && Math.abs(paneWidth - viewport.width) < 1;
  const hinge = spansWindow && viewport.axis === "vertical" && viewport.separating ? viewport.hingeBounds : null;
  const column = deriveSheetColumnFrame({ paneWidth, kind: props.kind, hinge });
  return (
    <View
      className={props.className ?? "flex-1"}
      style={props.style}
      onLayout={(event) => setMeasuredWidth(event.nativeEvent.layout.width)}
    >
      <View
        testID="adaptive-sheet-column"
        style={column === null ? { flex: 1 } : { flex: 1, width: column.width, marginLeft: column.left, alignSelf: "flex-start" }}
      >
        {props.children}
      </View>
    </View>
  );
}
