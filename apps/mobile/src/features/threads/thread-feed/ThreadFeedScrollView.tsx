import type { ComponentPropsWithRef } from "react";
import { NativeScrollViewMarker } from "../../../native/NativeScrollViewMarker";
import Animated from "react-native-reanimated";

// LegendList only computes hook visibility when the list has a viewability config.
export const THREAD_MEDIA_VIEWABILITY_CONFIG = { itemVisiblePercentThreshold: 0 };

// The composer and overlays beside the feed keep UIKit from finding it on its own, so
// register it with the screen controller. Header minimization observes this scroll view.
export function ThreadFeedScrollView(props: ComponentPropsWithRef<typeof Animated.ScrollView>) {
  return (
    <NativeScrollViewMarker style={{ flex: 1 }}>
      <Animated.ScrollView {...props} />
    </NativeScrollViewMarker>
  );
}
