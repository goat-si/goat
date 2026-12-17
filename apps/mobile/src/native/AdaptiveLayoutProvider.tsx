import { useCallback, useMemo, useState, type ReactNode } from "react";
import { Platform, useWindowDimensions } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import {
  deriveAdaptiveViewport,
  legacyBookFold,
  normalizeFoldFeature,
  verticalHingeOf,
  type Rect,
  type WindowFoldFeature,
} from "../lib/adaptive-viewport";
import type { VerticalHinge } from "../lib/layout";
import { AndroidHingeObserver } from "./AndroidHingeObserver";
import { nativeWorkspaceColumnsSupportedFor } from "./NativeWorkspaceColumns";
import { useNativeLayoutMetrics } from "./native-layout-metrics";
import { WindowHingeContext } from "./window-hinge-context";
import { AdaptiveViewportContext, DetailFrameContext, RegisterDetailFrameContext } from "./adaptive-layout-context";

/**
 * One window measurement for the whole app. It sits above navigation, Live and the overlay portal
 * so that the root stack, the workspace columns and window-level overlays all read the same size
 * class, fold and detail rectangle. It only changes values: nothing below remounts on a resize.
 */

const IS_PAD = Platform.OS === "ios" && Platform.isPad;


interface ReportedFold {
  readonly windowHinge: VerticalHinge | null;
  readonly feature: unknown;
}

/** Picks the fold for this window: the full feature when the native build sends one, else the legacy book hinge. */
export function resolveReportedFold(
  reported: ReportedFold | null,
  window: { readonly width: number; readonly height: number },
): WindowFoldFeature | null {
  if (!reported) return null;
  // A build that sends the full feature owns the answer: a stale one (measured for another window)
  // is dropped as a whole rather than falling back to its legacy x.
  if (reported.feature !== null && reported.feature !== undefined) {
    return normalizeFoldFeature(reported.feature, window);
  }
  return legacyBookFold(reported.windowHinge, window);
}

export function AdaptiveLayoutProvider(props: { readonly children: ReactNode }) {
  const windowDimensions = useWindowDimensions();
  const nativeMetrics = useNativeLayoutMetrics();
  const insets = useSafeAreaInsets();
  const incoming = nativeMetrics ?? windowDimensions;
  // A transient zero-sized frame (window teardown, Activity recreation) keeps the last real one.
  const [lastValid, setLastValid] = useState({ width: incoming.width, height: incoming.height });
  const incomingValid = incoming.width > 0 && incoming.height > 0;
  if (incomingValid && (lastValid.width !== incoming.width || lastValid.height !== incoming.height)) {
    setLastValid({ width: incoming.width, height: incoming.height });
  }
  const width = incomingValid ? incoming.width : lastValid.width;
  const height = incomingValid ? incoming.height : lastValid.height;
  const [reportedFold, setReportedFold] = useState<ReportedFold | null>(null);
  const handleHingeChange = useCallback(
    (_hinge: VerticalHinge | null, windowHinge: VerticalHinge | null, feature: unknown) => {
      setReportedFold(windowHinge === null && feature === null ? null : { windowHinge, feature });
    },
    [],
  );
  const fold = useMemo(() => resolveReportedFold(reportedFold, { width, height }), [reportedFold, width, height]);
  const nativeWorkspace = Platform.OS === "ios" && nativeWorkspaceColumnsSupportedFor(nativeMetrics);
  const viewport = useMemo(
    () =>
      deriveAdaptiveViewport({
        width,
        height,
        platform: Platform.OS,
        isPad: IS_PAD,
        safeArea: insets,
        nativeMetrics,
        nativeWorkspace,
        fold,
      }),
    [width, height, insets, nativeMetrics, nativeWorkspace, fold],
  );
  const legacyHinge = verticalHingeOf(viewport);
  const hingeX = legacyHinge?.x;
  const hingeWidth = legacyHinge?.width;
  const windowHinge = useMemo(
    () => (hingeX === undefined || hingeWidth === undefined ? null : { x: hingeX, width: hingeWidth }),
    [hingeX, hingeWidth],
  );
  const [detail, setDetail] = useState<{ readonly token: symbol; readonly frame: Rect } | null>(null);
  const registerDetailFrame = useCallback((frame: Rect) => {
    const token = Symbol("detail-frame");
    setDetail({ token, frame });
    return () => setDetail((current) => (current?.token === token ? null : current));
  }, []);
  const detailFrame = detail?.frame ?? null;
  return (
    <AdaptiveViewportContext value={viewport}>
      <WindowHingeContext value={windowHinge}>
        <RegisterDetailFrameContext value={registerDetailFrame}>
          <DetailFrameContext value={detailFrame}>
            {Platform.OS === "android" ? <AndroidHingeObserver onChange={handleHingeChange} /> : null}
            {props.children}
          </DetailFrameContext>
        </RegisterDetailFrameContext>
      </WindowHingeContext>
    </AdaptiveViewportContext>
  );
}

export {
  useAdaptiveViewport,
  useRegisterDetailFrame,
  useRequiredAdaptiveViewport,
  useWindowDetailFrame,
} from "./adaptive-layout-context";
