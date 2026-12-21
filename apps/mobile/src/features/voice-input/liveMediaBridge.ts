// The only vocabulary between React Native and the isolated media document. SDP crosses as
// data. No authorization material, thread metadata or chat history has a field here.
export const LIVE_MEDIA_ORIGIN = "https://live-voice.invalid/";
const MAX_SDP = 96_000;
const MAX_EVENT = 100_000;

export interface MediaCommand {
  readonly answer?: string;
  readonly speaker?: boolean;
  /** Disables the microphone track. The peer, the document and the call stay. */
  readonly mute?: boolean;
  /** Silences the current reply locally until the next one starts. */
  readonly cut?: boolean;
  readonly stop?: true;
}
export type MediaEvent =
  | { readonly kind: "offer"; readonly sdp: string }
  | { readonly kind: "connected" }
  | { readonly kind: "level"; readonly rms: number }
  | { readonly kind: "unsupported" }
  | { readonly kind: "failed"; readonly reason?: "mic_denied" | "mic_busy" };

/** Copies the known fields only, so a caller cannot leak anything else into the WebView. */
export function encodeMediaCommand(command: MediaCommand): string {
  const out: { answer?: string; speaker?: boolean; mute?: boolean; cut?: boolean; stop?: true } = {};
  if (command.stop === true) out.stop = true;
  if (typeof command.answer === "string" && command.answer && command.answer.length < MAX_SDP)
    out.answer = command.answer;
  if (typeof command.speaker === "boolean") out.speaker = command.speaker;
  if (typeof command.mute === "boolean") out.mute = command.mute;
  if (typeof command.cut === "boolean") out.cut = command.cut;
  return JSON.stringify(out);
}

/** Null means the message is not part of the protocol; the caller treats that as a failure. */
export function decodeMediaEvent(raw: string): MediaEvent | null {
  if (typeof raw !== "string" || raw.length > MAX_EVENT) return null;
  let message: unknown;
  try {
    message = JSON.parse(raw);
  } catch {
    return null;
  }
  if (!message || typeof message !== "object") return null;
  const m = message as Record<string, unknown>;
  if (m.failed === true)
    return m.reason === "NotAllowedError"
      ? { kind: "failed", reason: "mic_denied" }
      : m.reason === "NotReadableError"
        ? { kind: "failed", reason: "mic_busy" }
        : { kind: "failed" };
  if (m.unsupported === true) return { kind: "unsupported" };
  if (typeof m.offer === "string")
    return m.offer && m.offer.length < MAX_SDP ? { kind: "offer", sdp: m.offer } : null;
  if (m.connected === true) return { kind: "connected" };
  if (typeof m.rms === "number" && Number.isFinite(m.rms))
    return { kind: "level", rms: Math.max(0, Math.min(1, m.rms)) };
  return null;
}

// Static, isolated media document. The microphone track starts disabled and follows the mute
// flag, which arrives together with the answer, so nothing is sent before mute is known.
export const LIVE_MEDIA_SCRIPT = `
const notify = data => window.ReactNativeWebView.postMessage(JSON.stringify(data));
let peer, stream, meter = null, context, analyser = null, samples = null, stopped = false, muted = true, speaker = true, cut = false;
const audio = document.querySelector('audio');
function stopMeter(emitZero) {
  if (meter !== null) {
    clearInterval(meter);
    meter = null;
    if (emitZero && !stopped) notify({rms:0});
  }
}
function syncMeter() {
  if (!analyser || stopped || muted || document.visibilityState === 'hidden') {
    stopMeter(true);
    return;
  }
  if (meter !== null) return;
  meter = setInterval(() => {
    analyser.getFloatTimeDomainData(samples);
    let energy = 0;
    for (const s of samples) energy += s*s;
    notify({rms:Math.sqrt(energy/samples.length)});
  },100);
}
function apply() {
  audio.muted = cut || !speaker;
  if (stream) stream.getAudioTracks().forEach(t => { t.enabled = !muted; });
  syncMeter();
}
function stop() {
  stopped = true;
  document.removeEventListener?.('visibilitychange', syncMeter);
  stopMeter(false);
  analyser = null;
  samples = null;
  if (stream) stream.getTracks().forEach(t => t.stop());
  if (peer) peer.close();
  if (context) context.close();
  audio.srcObject = null;
}
function failed(reason) { if (!stopped) { stop(); notify(reason ? {failed:true,reason} : {failed:true}); } }
function receive(e) {
  let m;
  try { m = JSON.parse(e.data); } catch { return; }
  if (!m || typeof m !== 'object') return;
  if (m.stop) return stop();
  if (stopped) return;
  if (typeof m.mute === 'boolean') muted = m.mute;
  if (typeof m.speaker === 'boolean') speaker = m.speaker;
  if (typeof m.cut === 'boolean') cut = m.cut;
  apply();
  if (typeof m.answer === 'string' && peer) peer.setRemoteDescription({type:'answer',sdp:m.answer}).catch(() => failed());
}
document.addEventListener('message',receive);
document.addEventListener('visibilitychange',syncMeter);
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
  peer.ontrack = e => { audio.srcObject = e.streams[0] || new MediaStream([e.track]); audio.play().catch(() => failed()); };
  stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation:true }, video:false });
  if (stopped) return stop();
  stream.getAudioTracks().forEach(t => { t.enabled = !muted; t.onended = () => failed(); peer.addTrack(t,stream); });
  const offer = await peer.createOffer();
  if (stopped) return;
  await peer.setLocalDescription(offer);
  if (stopped) return;
  notify({offer:offer.sdp});
  context = new AudioContext();
  analyser = context.createAnalyser();
  context.createMediaStreamSource(stream).connect(analyser);
  samples = new Float32Array(512);
  syncMeter();
}
start().catch(e => failed(e && (e.name === 'NotAllowedError' || e.name === 'NotReadableError') ? e.name : undefined));
`;

export const LIVE_MEDIA_HTML =
  "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; webrtc 'allow'; script-src 'unsafe-inline'; media-src blob:\">\n" +
  "<audio autoplay playsinline></audio><script>" +
  LIVE_MEDIA_SCRIPT +
  "</script>";
