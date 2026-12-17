import { useSafeAreaInsets } from "react-native-safe-area-context";

import {
  deriveFullScreenSidePadding,
  deriveReadableSidePadding,
  SHEET_DOCUMENT_MAX_WIDTH,
} from "../../lib/adaptive-viewport";
import { useAdaptiveViewport } from "../../native/adaptive-layout-context";

/**
 * Layout for a full-screen modal (browser, Live View, video): side padding for the side safe areas
 * and one side of a spanned fold, and the horizontal padding that keeps a bottom control dock (with
 * its own `dockPadding`) in a centered 720 column on a wide window.
 */
export function useFullScreenModalLayout(dockPadding: number): {
  readonly paddingLeft: number;
  readonly paddingRight: number;
  readonly dockPaddingHorizontal: number;
} {
  const viewport = useAdaptiveViewport();
  const insets = useSafeAreaInsets();
  const width = viewport?.width ?? 0;
  const side = deriveFullScreenSidePadding({ viewport, width, insets });
  const paneWidth = Math.max(0, width - side.paddingLeft - side.paddingRight);
  return {
    ...side,
    dockPaddingHorizontal: deriveReadableSidePadding({ paneWidth, padding: dockPadding, maxWidth: SHEET_DOCUMENT_MAX_WIDTH }),
  };
}
