package si.goat.mobile.features.voice.live

internal val LiveV2Transport.isWebRtc: Boolean
    get() = this == LiveV2Transport.CODEX_WEBRTC || this == LiveV2Transport.OPENAI_WEBRTC

/** The transport of the voice service the person picked. ElevenLabs offers no live call, so it says nothing here. */
internal fun chosenLiveVoiceTransport(byok: LiveVoiceByokUiState): LiveV2Transport? =
    if (!byok.isProviderChosen) null else when (byok.selectedProvider) {
        LiveVoiceByokProvider.OPENAI -> LiveV2Transport.OPENAI_WEBRTC
        LiveVoiceByokProvider.GEMINI -> LiveV2Transport.GEMINI_PCM
        LiveVoiceByokProvider.GROK -> LiveV2Transport.XAI_PCM
        LiveVoiceByokProvider.ELEVENLABS -> null
    }

/**
 * Picks among what the computer [offered]: the person's choice first, then a voice service that hears and answers by itself.
 * Speech on the computer comes last, because there a reply takes a whole turn of the conversation.
 */
internal fun chooseLiveVoiceTransport(
    preferred: LiveV2Transport?,
    offered: List<LiveV2Transport>,
    hasWebRtc: Boolean,
): LiveV2Transport? {
    val usable = offered.filter { hasWebRtc || !it.isWebRtc }
    return preferred?.takeIf { it in usable } ?: AUTOMATIC_ORDER.firstOrNull { it in usable }
}

private val AUTOMATIC_ORDER = listOf(
    LiveV2Transport.CODEX_WEBRTC,
    LiveV2Transport.OPENAI_WEBRTC,
    LiveV2Transport.GEMINI_PCM,
    LiveV2Transport.XAI_PCM,
    LiveV2Transport.LOCAL_STT,
)

/** The request for a transport that carries sound over the session's own socket. Null for WebRTC, which needs an offer. */
internal fun LiveV2Transport.pcmOffer(): LiveV2Offer? = when (this) {
    LiveV2Transport.CODEX_WEBRTC, LiveV2Transport.OPENAI_WEBRTC -> null
    LiveV2Transport.GEMINI_PCM -> LiveV2Offer.GeminiPcm(LiveV2AudioFormat.PCM16, LIVE_VOICE_DEFAULT_CAPTURE_SAMPLE_RATE_HZ)
    LiveV2Transport.XAI_PCM -> LiveV2Offer.XaiPcm(LiveV2AudioFormat.PCM16, LIVE_VOICE_DEFAULT_CAPTURE_SAMPLE_RATE_HZ)
    LiveV2Transport.LOCAL_STT -> LiveV2Offer.LocalStt(LiveV2AudioFormat.PCM16, LIVE_VOICE_DEFAULT_CAPTURE_SAMPLE_RATE_HZ)
}

/** The WebRTC request with this phone's SDP. Null when the host would refuse the SDP, or for a PCM transport. */
internal fun LiveV2Transport.webRtcOffer(sdp: String): LiveV2Offer? {
    if (sdp.isBlank() || !withinCodePoints(sdp, LIVE_V2_MAX_SDP)) return null
    return when (this) {
        LiveV2Transport.CODEX_WEBRTC -> LiveV2Offer.CodexWebrtc(sdp)
        LiveV2Transport.OPENAI_WEBRTC -> LiveV2Offer.OpenaiWebrtc(sdp)
        else -> null
    }
}

/** The computer's SDP. Null when it answered with another transport than the one that was asked for. */
internal fun LiveV2Media.answerTo(asked: LiveV2Transport): String? = when (this) {
    is LiveV2Media.CodexWebrtc -> answer.takeIf { asked == LiveV2Transport.CODEX_WEBRTC }
    is LiveV2Media.OpenaiWebrtc -> answer.takeIf { asked == LiveV2Transport.OPENAI_WEBRTC }
    else -> null
}

/** Null when the WebView plays the replies. */
internal val LiveV2Media.playbackSampleRateHz: Int?
    get() = when (this) {
        is LiveV2Media.GeminiPcm -> sampleRateHz
        is LiveV2Media.XaiPcm -> sampleRateHz
        is LiveV2Media.LocalStt -> sampleRateHz
        is LiveV2Media.CodexWebrtc, is LiveV2Media.OpenaiWebrtc -> null
    }
