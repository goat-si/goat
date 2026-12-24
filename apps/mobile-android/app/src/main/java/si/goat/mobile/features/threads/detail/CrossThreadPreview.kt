package si.goat.mobile.features.threads.detail

/** The longest one-line preview of a message between threads (`packages/goat2-client/src/botInputNotice.ts`). */
internal const val CROSS_THREAD_PREVIEW_CHARS = 140
private const val SKILL_OPEN = "<goat_skill"
private const val SKILL_CLOSE = "</goat_skill>"
/** A first line sits near the top; a longer lead-in is not worth reading for one line. */
private const val PREVIEW_SCAN_CHARS = 8_000
private val SENDER_NOTE = Regex(
    """^\[GOAT: the agent in GOAT thread "(?:[^"\\]|\\.)+"(?: on linked environment "(?:[^"\\]|\\.)+")? sent this message, not the user\.](?=\s|$)""",
)

/** A message between threads without the note GOAT writes in front of it for the agent. */
internal fun crossThreadBody(text: String): String {
    val trimmed = text.trimStart()
    val note = SENDER_NOTE.find(trimmed) ?: return text
    return trimmed.substring(note.range.last + 1).trimStart()
}

/** The first line with words of a message between threads, as plain text. Empty when it has none. */
internal fun crossThreadPreview(text: String?, maxChars: Int = CROSS_THREAD_PREVIEW_CHARS): String {
    var body = crossThreadBody(text.orEmpty()).trimStart()
    // Skill instructions GOAT put in front of the sender's own words.
    while (body.startsWith(SKILL_OPEN)) {
        val close = body.indexOf(SKILL_CLOSE)
        if (close < 0) return ""
        body = body.substring(close + SKILL_CLOSE.length).trimStart()
    }
    for (raw in body.take(PREVIEW_SCAN_CHARS).lineSequence()) {
        val line = raw.trim()
        if (line.isEmpty() || line.startsWith("```") || line.startsWith("---")) continue
        val plain = ThreadRemoteReportsParser.previewText(line, PREVIEW_SCAN_CHARS).trim()
        if (plain.isEmpty()) continue
        val length = plain.codePointCount(0, plain.length)
        if (length <= maxChars) return plain
        return plain.substring(0, plain.offsetByCodePoints(0, maxChars - 1)).trimEnd(' ', '\u200d') + "…"
    }
    return ""
}
