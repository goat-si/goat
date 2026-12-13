import { View } from "react-native";
import { WebView } from "react-native-webview";
import type { RtcBridge } from "./liveRtc";

// Static, isolated media document. SDP is passed as data, never as executable script.
const origin = "https://live-voice.invalid/";
const source = {
  baseUrl: origin,
  html: `<!doctype html><meta http-equiv="Content-Security-Policy" content="default-src 'none'; webrtc 'allow'; script-src 'unsafe-inline'; media-src blob:">
<audio autoplay playsinline></audio><script>
const notify = data => window.ReactNativeWebView.postMessage(JSON.stringify(data));
let peer, stream, meter, context, stopped = false;
const audio = document.querySelector('audio');
function stop() {
  stopped = true;
  clearInterval(meter);
  if (stream) stream.getTracks().forEach(t => t.stop());
  if (peer) peer.close();
  if (context) context.close();
  audio.srcObject = null;
}
function failed() { if (!stopped) { stop(); notify({failed:true}); } }
function receive(e) {
  const m = JSON.parse(e.data);
  if (m.stop) return stop();
  if (typeof m.speaker === 'boolean') audio.muted = !m.speaker;
  if (m.answer) peer.setRemoteDescription({type:'answer',sdp:m.answer}).catch(failed);
}
document.addEventListener('message',receive);
window.addEventListener('message',receive);
window.addEventListener('pagehide',stop);
async function start() {
  if (typeof RTCPeerConnection !== 'function' || !navigator.mediaDevices?.getUserMedia) {
    notify({unsupported:true});
    return;
  }
  peer = new RTCPeerConnection();
  peer.createDataChannel('oai-events');
  peer.onconnectionstatechange = () => {
    if (peer.connectionState === 'connected') notify({connected:true});
    if (['disconnected','failed','closed'].includes(peer.connectionState)) failed();
  };
  peer.ontrack = e => { audio.srcObject = e.streams[0] || new MediaStream([e.track]); audio.play().catch(failed); };
  stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation:true }, video:false });
  if (stopped) return stop();
  stream.getAudioTracks().forEach(t => { t.onended = failed; peer.addTrack(t,stream); });
  const offer = await peer.createOffer();
  if (stopped) return;
  await peer.setLocalDescription(offer);
  if (stopped) return;
  notify({offer:offer.sdp});
  context = new AudioContext();
  const analyser = context.createAnalyser();
  context.createMediaStreamSource(stream).connect(analyser);
  const samples = new Float32Array(512);
  meter = setInterval(() => {
    analyser.getFloatTimeDomainData(samples);
    let energy = 0;
    for (const s of samples) energy += s*s;
    notify({rms:Math.sqrt(energy/samples.length)});
  },100);
}
start().catch(failed);
</script>`,
};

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
          request.url === "about:blank" || request.url === origin
        }
        onMessage={(event) => peer.receive(event.nativeEvent.data)}
        onError={peer.fail}
        onRenderProcessGone={peer.fail}
        onContentProcessDidTerminate={peer.fail}
      />
    </View>
  );
}
