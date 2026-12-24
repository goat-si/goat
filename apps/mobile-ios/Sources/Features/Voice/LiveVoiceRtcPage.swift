import Foundation

/// What the phone tells the isolated WebRTC page (RN liveMediaBridge.ts). SDP and Realtime events cross as data. No key,
/// thread text or chat history has a field here.
struct LiveVoiceRtcCommand: Equatable, Sendable {
    var answer: String?
    var mute: Bool?
    /// False silences the replies. The call goes on.
    var speaker: Bool?
    /// Silences the reply that is playing until the next one starts.
    var cut: Bool?
    /// One event for the provider's data channel.
    var channel: String?
    var stop = false

    var json: String {
        var out: [String: Any] = [:]
        if let answer { out["answer"] = answer }
        if let mute { out["mute"] = mute }
        if let speaker { out["speaker"] = speaker }
        if let cut { out["cut"] = cut }
        if let channel { out["channel"] = channel }
        if stop { out["stop"] = true }
        return LiveGoatCoreClientProjections.encodeJSON(out)
    }
}

enum LiveVoiceRtcEvent: Equatable, Sendable {
    case offer(String)
    case connected
    case level(Double)
    /// True while the system has the microphone, for a phone call for example.
    case interrupted(Bool)
    /// This phone's web view has no WebRTC. Said before any microphone or offer.
    case unsupported
    case failed(LiveVoiceErrorCause?)
    case channelOpen
    /// A Realtime event of the provider, as it arrived.
    case provider(String)

    static let maxMessageLength = 300_000

    /// Nil is not part of the protocol. The caller ends the connection.
    init?(_ raw: String) {
        guard raw.utf8.count <= Self.maxMessageLength, let message = LiveGoatCoreClientProjections.parseJSONObject(raw) else { return nil }
        if message["failed"] as? Bool == true {
            self = switch message["reason"] as? String {
            case "NotAllowedError": .failed(.micDenied)
            case "NotReadableError": .failed(.micBusy)
            default: .failed(nil)
            }
        } else if message["unsupported"] as? Bool == true {
            self = .unsupported
        } else if let sdp = message["offer"] as? String {
            guard Self.isValidOffer(sdp) else { return nil }
            self = .offer(sdp)
        } else if message["connected"] as? Bool == true {
            self = .connected
        } else if message["channelOpen"] as? Bool == true {
            self = .channelOpen
        } else if let event = message["provider"] as? String {
            self = .provider(event)
        } else if let rms = message["rms"] as? Double, rms.isFinite {
            self = .level(min(1, max(0, rms)))
        } else if let isInterrupted = message["interrupted"] as? Bool {
            self = .interrupted(isInterrupted)
        } else {
            return nil
        }
    }

    static func isValidOffer(_ sdp: String) -> Bool {
        !sdp.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && sdp.unicodeScalars.count <= LiveVoiceV2Wire.maxSdpScalars
    }
}

/// The document that owns the peer connection and the microphone of a call.
enum LiveVoiceRtcPage {
    static let host = "live-voice.invalid"
    static let origin = URL(string: "https://live-voice.invalid/")!
    static let handlerName = "liveVoiceRtc"
    /// The page's one entry point, called with a LiveVoiceRtcCommand as JSON.
    static let receiver = "goatLiveReceive"

    /// The microphone is for this page's own main frame alone, and never with the camera.
    static func grantsMicrophone(scheme: String, host: String, isMainFrame: Bool, isMicrophoneOnly: Bool) -> Bool {
        scheme == "https" && host == Self.host && isMainFrame && isMicrophoneOnly
    }

    static func allowsNavigation(to url: URL?) -> Bool { url == origin || url?.absoluteString == "about:blank" }

    /// Provider events reach the phone only for a call whose computer cannot see them (openai_webrtc).
    static func html(forwardsProviderEvents: Bool) -> String {
        """
        <!doctype html><meta http-equiv="Content-Security-Policy" content="default-src 'none'; webrtc 'allow'; script-src 'unsafe-inline'; media-src blob:">
        <audio autoplay playsinline></audio><script>const forwards = \(forwardsProviderEvents);
        \(script)</script>
        """
    }

    // The track starts disabled and follows the mute flag that arrives with the answer, so nothing is sent before mute is known.
    private static let script = """
    const notify = data => window.webkit.messageHandlers.liveVoiceRtc.postMessage(JSON.stringify(data));
    const wanted = new Set(['response.audio_transcript.delta','response.output_audio_transcript.delta','response.audio_transcript.done',
      'response.output_audio_transcript.done','conversation.item.input_audio_transcription.delta',
      'conversation.item.input_audio_transcription.completed','input_audio_buffer.speech_started','input_audio_buffer.speech_stopped',
      'response.created','response.done','output_audio_buffer.cleared','response.function_call_arguments.done']);
    let peer, channel, stream, context, analyser = null, samples = null, meter = null;
    let stopped = false, muted = true, speaker = true, cut = false, check = null;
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
    function sayInterrupted() {
      if (!stopped && stream) notify({interrupted:stream.getAudioTracks().some(t => t.muted)});
    }
    // An interruption also stops the meter and the replies.
    function resumeSound() {
      if (context && context.state !== 'running') context.resume().catch(() => {});
      if (audio.srcObject && audio.paused) audio.play().catch(() => {});
    }
    // The microphone gets a moment to start, then the page says if it did.
    function wake() {
      resumeSound();
      clearTimeout(check);
      check = setTimeout(sayInterrupted, 1500);
    }
    function stop() {
      stopped = true;
      clearTimeout(check);
      document.removeEventListener('visibilitychange', syncMeter);
      stopMeter(false);
      analyser = null;
      samples = null;
      if (stream) stream.getTracks().forEach(t => { t.onended = t.onmute = t.onunmute = null; t.stop(); });
      if (channel) { channel.onmessage = null; channel.close(); }
      if (peer) peer.close();
      if (context) context.close();
      audio.srcObject = null;
    }
    function failed(reason) { if (!stopped) { stop(); notify(reason ? {failed:true,reason} : {failed:true}); } }
    window.goatLiveReceive = raw => {
      let m;
      try { m = JSON.parse(raw); } catch { return; }
      if (!m || typeof m !== 'object') return;
      if (m.stop) return stop();
      if (stopped) return;
      if (typeof m.mute === 'boolean') muted = m.mute;
      if (typeof m.speaker === 'boolean') speaker = m.speaker;
      if (typeof m.cut === 'boolean') cut = m.cut;
      apply();
      if (m.mute === false) wake();
      if (typeof m.channel === 'string' && channel && channel.readyState === 'open') channel.send(m.channel);
      if (typeof m.answer === 'string' && peer) peer.setRemoteDescription({type:'answer',sdp:m.answer}).catch(() => failed());
    };
    document.addEventListener('visibilitychange',syncMeter);
    window.addEventListener('pagehide',stop);
    function gathered() {
      if (peer.iceGatheringState === 'complete') return Promise.resolve();
      return new Promise(resolve => {
        const timer = setTimeout(resolve, 1000);
        peer.addEventListener('icegatheringstatechange', () => {
          if (peer.iceGatheringState === 'complete') { clearTimeout(timer); resolve(); }
        });
      });
    }
    async function start() {
      if (typeof RTCPeerConnection !== 'function' || !navigator.mediaDevices?.getUserMedia) return notify({unsupported:true});
      peer = new RTCPeerConnection();
      channel = peer.createDataChannel('oai-events');
      if (forwards) {
        channel.onopen = () => { if (!stopped) notify({channelOpen:true}); };
        channel.onmessage = e => {
          if (stopped || typeof e.data !== 'string' || e.data.length > 100000) return;
          let type;
          try { type = JSON.parse(e.data).type; } catch { return; }
          if (wanted.has(type)) notify({provider:e.data});
        };
      }
      peer.onconnectionstatechange = () => {
        if (peer.connectionState === 'connected') notify({connected:true});
        if (['disconnected','failed','closed'].includes(peer.connectionState)) failed();
      };
      peer.ontrack = e => { audio.srcObject = e.streams[0] || new MediaStream([e.track]); audio.play().catch(() => failed()); };
      stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation:true }, video:false });
      if (stopped) return stop();
      stream.getAudioTracks().forEach(t => {
        t.enabled = !muted;
        t.onended = () => failed();
        t.onmute = sayInterrupted;
        t.onunmute = () => { resumeSound(); sayInterrupted(); };
        peer.addTrack(t,stream);
      });
      await peer.setLocalDescription(await peer.createOffer());
      await gathered();
      if (stopped) return;
      const sdp = peer.localDescription.sdp;
      if (!sdp || sdp.length > 65536) return failed();
      notify({offer:sdp});
      if (stream.getAudioTracks().some(t => t.muted)) sayInterrupted();
      context = new AudioContext();
      analyser = context.createAnalyser();
      context.createMediaStreamSource(stream).connect(analyser);
      samples = new Float32Array(512);
      syncMeter();
    }
    start().catch(e => failed(e && (e.name === 'NotAllowedError' || e.name === 'NotReadableError') ? e.name : undefined));
    """
}
