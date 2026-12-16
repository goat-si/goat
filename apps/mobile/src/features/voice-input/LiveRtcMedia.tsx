import { View } from "react-native";
import { WebView } from "react-native-webview";
import { LIVE_MEDIA_HTML, LIVE_MEDIA_ORIGIN } from "./liveMediaBridge";
import type { RtcBridge } from "./liveRtc";

const source = { baseUrl: LIVE_MEDIA_ORIGIN, html: LIVE_MEDIA_HTML };

// Mounted for the whole realtime session. Mute is a message to this document, never an unmount.
export function LiveRtcMedia({ peer }: { readonly peer: RtcBridge }) {
  return (
    <View
      pointerEvents="none"
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
      style={{ position: "absolute", width: 1, height: 1, opacity: 0 }}
    >
      <WebView
        source={source}
        ref={(view) => {
          peer.attach(view ? (data) => view.postMessage(data) : null);
        }}
        incognito
        allowFileAccess={false}
        javaScriptCanOpenWindowsAutomatically={false}
        mediaCapturePermissionGrantType="grantIfSameHostElseDeny"
        allowsInlineMediaPlayback
        mediaPlaybackRequiresUserAction={false}
        onShouldStartLoadWithRequest={(request) =>
          request.url === "about:blank" || request.url === LIVE_MEDIA_ORIGIN
        }
        onMessage={(event) => peer.receive(event.nativeEvent.data)}
        onError={() => peer.fail()}
        onRenderProcessGone={() => peer.fail()}
        onContentProcessDidTerminate={() => peer.fail()}
      />
    </View>
  );
}
