package si.goat.mobile.features.voice.live

/**
 * The words of one call, in the order they were said. In a call over the computer's own speech recognition the replies come
 * from the conversation, not from the session, so they are kept beside the session's captions and survive its snapshots.
 * Not thread safe: the call's lock guards it.
 */
internal class LiveVoiceCaptionBook {
    /** The words of the sessions before a reconnect. */
    private val earlier = ArrayList<LiveVoiceV2CaptionItem>()
    private var session = ""
    private var nextEarlierSeq = Long.MIN_VALUE
    private val captions = linkedMapOf<Pair<String, String>, LiveVoiceV2CaptionItem>()

    /** Each reply by the caption it answers. */
    private val replies = linkedMapOf<Pair<String, String>, LiveVoiceV2CaptionItem>()

    val items: List<LiveVoiceV2CaptionItem>
        get() = earlier + current

    /** The words of the session that runs now. */
    val current: List<LiveVoiceV2CaptionItem>
        get() = captions.flatMap { (key, item) -> listOfNotNull(item, replies[key]) }

    fun apply(caption: LiveV2Caption, seq: Long) {
        val key = caption.turnId to caption.segmentId
        val existing = captions[key]
        if (existing != null && caption.rev < existing.rev) return
        val (text, isFinal, interrupted) = when (caption.op) {
            LiveV2CaptionOp.DISCARD -> {
                captions.remove(key)
                return
            }
            LiveV2CaptionOp.APPEND -> Triple(existing?.text.orEmpty() + caption.text.orEmpty(), false, false)
            LiveV2CaptionOp.REPLACE -> Triple(caption.text.orEmpty(), false, false)
            LiveV2CaptionOp.FINAL -> Triple(caption.text ?: existing?.text.orEmpty(), true, existing?.interrupted ?: false)
            LiveV2CaptionOp.INTERRUPT -> Triple(caption.text ?: heard(existing?.text.orEmpty(), caption.heardChars), true, true)
        }
        captions[key] = LiveVoiceV2CaptionItem(
            caption.turnId, caption.segmentId, caption.utteranceId, caption.role,
            text, isFinal, interrupted, caption.rev, existing?.firstSeq ?: seq,
        )
        while (captions.size > MAX_RETAINED_CAPTIONS) captions.remove(captions.keys.first())
    }

    fun restore(snapshot: LiveV2Snapshot) {
        captions.clear()
        for (segment in (snapshot.recentFinals + snapshot.activeSegments).sortedBy { it.firstSeq }) {
            val c = segment.caption
            captions[c.turnId to c.segmentId] = LiveVoiceV2CaptionItem(
                c.turnId, c.segmentId, c.utteranceId, c.role, c.text.orEmpty(),
                c.op == LiveV2CaptionOp.FINAL || c.op == LiveV2CaptionOp.INTERRUPT,
                c.op == LiveV2CaptionOp.INTERRUPT, c.rev, segment.firstSeq,
            )
        }
    }

    /** What the conversation answered to [said] in session [sessionId], so far or in full. */
    fun answer(sessionId: String, said: LiveVoiceV2CaptionItem, text: String, isFinal: Boolean) {
        val reply = LiveVoiceV2CaptionItem(
            turnId = said.turnId, segmentId = "${said.segmentId}:reply", utteranceId = "${said.utteranceId}:reply",
            role = LiveV2Role.ASSISTANT, text = text, isFinal = isFinal, interrupted = false, rev = 0L, firstSeq = said.firstSeq,
        )
        if (sessionId == session) {
            replies[said.turnId to said.segmentId] = reply
            while (replies.size > MAX_RETAINED_CAPTIONS) replies.remove(replies.keys.first())
            return
        }
        // The line dropped while the agent was working. The answer still belongs under the question.
        val turnId = "$sessionId/${said.turnId}"
        val question = earlier.indexOfFirst { it.turnId == turnId && it.segmentId == said.segmentId }
        if (question < 0) return
        val old = earlier.indexOfFirst { it.turnId == turnId && it.segmentId == reply.segmentId }
        val placed = reply.copy(turnId = turnId, firstSeq = earlier[question].firstSeq)
        if (old >= 0) earlier[old] = placed else earlier.add(question + 1, placed)
    }

    /**
     * A new session numbers its turns from the start again. What was said before stays on screen, and nothing of it can be
     * taken for something new.
     */
    fun startSession(sessionId: String) {
        current.mapTo(earlier) { it.copy(turnId = "$session/${it.turnId}", isFinal = true, firstSeq = nextEarlierSeq++) }
        while (earlier.size > MAX_RETAINED_CAPTIONS) earlier.removeAt(0)
        captions.clear()
        replies.clear()
        session = sessionId
    }

    fun clear() {
        earlier.clear()
        captions.clear()
        replies.clear()
    }

    private fun heard(text: String, heardChars: Long?): String {
        if (heardChars == null || text.isEmpty()) return text
        val limit = heardChars.coerceIn(0L, Int.MAX_VALUE.toLong()).toInt()
        if (limit >= text.codePointCount(0, text.length)) return text
        return text.substring(0, text.offsetByCodePoints(0, limit))
    }

    private companion object {
        const val MAX_RETAINED_CAPTIONS = 100
    }
}
