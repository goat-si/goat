package si.goat.mobile.features.voice.live

import org.json.JSONObject

/** The origin of the hidden media page. The name can never resolve, and the microphone is granted to it alone. */
internal const val LIVE_MEDIA_ORIGIN = "https://live-voice.invalid"
internal const val LIVE_MEDIA_URL = "$LIVE_MEDIA_ORIGIN/"

/** The name of the page's only way to reach the app. */
internal const val LIVE_MEDIA_BRIDGE = "GoatLiveMedia"

private const val MAX_MEDIA_EVENT_CHARS = 100_000

/** The OpenAI data channel events the app reads. The page drops every other one, session instructions included. */
internal val LIVE_PROVIDER_EVENTS: Set<String> = setOf(
    "response.audio_transcript.delta",
    "response.output_audio_transcript.delta",
    "response.audio_transcript.done",
    "response.output_audio_transcript.done",
    "conversation.item.input_audio_transcription.delta",
    "conversation.item.input_audio_transcription.completed",
    "input_audio_buffer.speech_started",
    "input_audio_buffer.speech_stopped",
    "output_audio_buffer.started",
    "output_audio_buffer.stopped",
    "output_audio_buffer.cleared",
    "response.created",
    "response.done",
    "response.function_call_arguments.done",
)

/**
 * What the app may tell the page (RN `liveMediaBridge.ts`). SDP and data channel messages cross as data. There is no field for
 * a key, a token or a thread.
 */
internal data class LiveMediaCommand(
    val answer: String? = null,
    /** False silences replies until it is true again. */
    val speaker: Boolean? = null,
    /** Disables the microphone track. The peer and the call stay. */
    val mute: Boolean? = null,
    /** Silences the current reply until the next one starts. */
    val cut: Boolean? = null,
    /** One message for the OpenAI data channel. */
    val provider: String? = null,
    val stop: Boolean = false,
) {
    fun encode(): String = JSONObject().apply {
        if (stop) put("stop", true)
        answer?.takeIf { it.isNotBlank() && withinCodePoints(it, LIVE_V2_MAX_SDP) }?.let { put("answer", it) }
        speaker?.let { put("speaker", it) }
        mute?.let { put("mute", it) }
        cut?.let { put("cut", it) }
        provider?.let { put("provider", it) }
    }.toString()
}

internal sealed interface LiveMediaEvent {
    data class Offer(val sdp: String) : LiveMediaEvent
    data object Connected : LiveMediaEvent
    data class Level(val rms: Float) : LiveMediaEvent

    /** The page has no working microphone now, and the call goes on. Unmute tries again. */
    data object MicrophoneLost : LiveMediaEvent

    /** This phone's WebView has no WebRTC. Nothing was opened yet, so another transport may be used. */
    data object Unsupported : LiveMediaEvent
    data class Failed(val code: LiveV2ErrorCode = LiveV2ErrorCode.DISCONNECTED) : LiveMediaEvent

    /** The OpenAI data channel opened. */
    data object ChannelOpen : LiveMediaEvent
    data class Provider(val json: String) : LiveMediaEvent
}

/** Null means the message is not part of the protocol. The caller treats that as a failure. */
internal fun decodeLiveMediaEvent(raw: String?): LiveMediaEvent? {
    if (raw == null || raw.length > MAX_MEDIA_EVENT_CHARS) return null
    val m = runCatching { JSONObject(raw) }.getOrNull() ?: return null
    return when {
        m.opt("failed") == true -> LiveMediaEvent.Failed(
            when (m.optStringOrNull("reason")) {
                "NotAllowedError" -> LiveV2ErrorCode.MIC_DENIED
                "NotReadableError" -> LiveV2ErrorCode.MIC_BUSY
                else -> LiveV2ErrorCode.DISCONNECTED
            },
        )
        m.opt("unsupported") == true -> LiveMediaEvent.Unsupported
        m.has("offer") -> m.optStringOrNull("offer")
            ?.takeIf { it.isNotBlank() && withinCodePoints(it, LIVE_V2_MAX_SDP) }
            ?.let(LiveMediaEvent::Offer)
        m.opt("connected") == true -> LiveMediaEvent.Connected
        m.opt("microphone") == false -> LiveMediaEvent.MicrophoneLost
        m.opt("channel") == true -> LiveMediaEvent.ChannelOpen
        m.has("provider") -> m.optStringOrNull("provider")?.let(LiveMediaEvent::Provider)
        m.has("rms") -> (m.opt("rms") as? Number)?.toFloat()?.takeIf(Float::isFinite)
            ?.let { LiveMediaEvent.Level(it.coerceIn(0f, 1f)) }
        else -> null
    }
}

/**
 * The page that holds the peer connection and the microphone. The track starts disabled and follows the mute flag, which
 * arrives together with the answer, so nothing is sent before mute is known. There is no trickle ICE, as in React Native.
 */
internal fun liveMediaHtml(readsProvider: Boolean): String =
    "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; webrtc 'allow'; " +
        "script-src 'unsafe-inline'; media-src blob:\">\n<audio autoplay playsinline></audio><script>" +
        LIVE_MEDIA_SCRIPT
            .replace("__READS_PROVIDER__", readsProvider.toString())
            .replace("__PROVIDER_EVENTS__", LIVE_PROVIDER_EVENTS.joinToString(",", "[", "]") { "\"$it\"" }) +
        "</script>"

private const val LIVE_MEDIA_SCRIPT = """
const notify = data => window.GoatLiveMedia.postMessage(JSON.stringify(data));
const readsProvider = __READS_PROVIDER__, providerEvents = new Set(__PROVIDER_EVENTS__);
let peer, channel, stream, sender = null, renewing = false, renewed = false, meter = null, context, analyser = null, samples = null, stopped = false, muted = true, speaker = true, cut = false;
const audio = document.querySelector('audio');
function stopMeter(emitZero) {
  if (meter === null) return;
  clearInterval(meter);
  meter = null;
  if (emitZero && !stopped) notify({rms:0});
}
function syncMeter() {
  if (!analyser || stopped || muted || document.visibilityState === 'hidden') return stopMeter(true);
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
// The level of the microphone in use.
function listen() {
  try {
    if (!context) context = new AudioContext();
    const source = context.createMediaStreamSource(stream);
    samples = new Float32Array(512);
    const reader = context.createAnalyser();
    source.connect(reader);
    analyser = reader;
    syncMeter();
  } catch { stopMeter(true); analyser = null; }
}
function own(track) {
  track.enabled = !muted;
  track.onended = lost;
}
const isLive = () => stream.getAudioTracks().some(t => t.readyState === 'live');
// The phone ended the microphone. A muted call opens a new one with Unmute, an open call at once, but only one time.
function lost() {
  if (stopped || muted || renewing) return;
  if (renewed) return silent();
  renewed = true;
  renew();
}
// The call goes on without a microphone and says so.
function silent() {
  muted = true;
  apply();
  notify({microphone:false});
}
async function renew() {
  if (stopped || renewing || !sender || isLive()) return;
  renewing = true;
  let isRefused = false;
  try {
    const opened = await openMicrophone();
    if (stopped) return opened.getTracks().forEach(t => t.stop());
    stream = opened;
    const track = opened.getAudioTracks()[0];
    own(track);
    await sender.replaceTrack(track);
    if (!stopped) listen();
  } catch {
    // A microphone that the peer does not send must not pass for a working one.
    stream.getTracks().forEach(t => t.stop());
    isRefused = true;
  }
  renewing = false;
  if (stopped || muted) return;
  if (isRefused) silent();
  // The new microphone can end before it is in use.
  else if (!isLive()) lost();
}
// Enabling a track starts nothing that the phone has stopped.
function wake() {
  renewed = false;
  if (context && context.state !== 'running') context.resume().catch(() => {});
  if (audio.srcObject && audio.paused) audio.play().catch(() => {});
  renew();
}
const openMicrophone = () => navigator.mediaDevices.getUserMedia({audio:{echoCancellation:true},video:false});
const microphoneError = e => e && (e.name === 'NotAllowedError' || e.name === 'NotReadableError') ? e.name : undefined;
function stop() {
  stopped = true;
  stopMeter(false);
  analyser = null;
  if (stream) stream.getTracks().forEach(t => t.stop());
  if (channel) channel.close();
  if (peer) peer.close();
  if (context) context.close().catch(() => {});
  audio.srcObject = null;
}
function failed(reason) { if (!stopped) { stop(); notify(reason ? {failed:true,reason} : {failed:true}); } }
function goatLiveCommand(raw) {
  const m = JSON.parse(raw);
  if (m.stop) return stop();
  if (stopped) return;
  const wasMuted = muted;
  if (typeof m.mute === 'boolean') muted = m.mute;
  if (typeof m.speaker === 'boolean') speaker = m.speaker;
  if (typeof m.cut === 'boolean') cut = m.cut;
  apply();
  if (wasMuted && !muted) wake();
  if (typeof m.answer === 'string' && peer) peer.setRemoteDescription({type:'answer',sdp:m.answer}).catch(() => failed());
  if (typeof m.provider === 'string' && channel && channel.readyState === 'open') channel.send(m.provider);
}
function readProvider(e) {
  if (stopped || typeof e.data !== 'string' || e.data.length > 45000) return;
  let type;
  try { type = JSON.parse(e.data).type; } catch { return; }
  if (providerEvents.has(type)) notify({provider:e.data});
}
document.addEventListener('visibilitychange',syncMeter);
window.addEventListener('pagehide',stop);
async function start() {
  if (typeof RTCPeerConnection !== 'function' || !navigator.mediaDevices?.getUserMedia) {
    notify({unsupported:true});
    return;
  }
  peer = new RTCPeerConnection();
  channel = peer.createDataChannel('oai-events');
  if (readsProvider) {
    channel.onopen = () => { if (!stopped) notify({channel:true}); };
    channel.onmessage = readProvider;
  }
  peer.onconnectionstatechange = () => {
    if (stopped) return;
    if (peer.connectionState === 'connected') notify({connected:true});
    if (['disconnected','failed','closed'].includes(peer.connectionState)) failed();
  };
  peer.ontrack = e => { audio.srcObject = e.streams[0] || new MediaStream([e.track]); audio.play().catch(() => failed()); };
  stream = await openMicrophone();
  if (stopped) return stop();
  stream.getAudioTracks().forEach(t => { own(t); sender = peer.addTrack(t,stream); });
  const offer = await peer.createOffer();
  await peer.setLocalDescription(offer);
  if (stopped) return;
  notify({offer:offer.sdp});
  listen();
}
start().catch(e => failed(microphoneError(e)));
"""
