package si.goat.mobile.features.richcontent.marks

import si.goat.mobile.core.ffi.DirectInlineMarksUniFfi

/** The emphasis of `:mark[text]{rank=1..3 tone=neutral|good|warn|danger}`. Rank 1 is the strongest. */
data class InlineMark(val rank: Int = 2, val tone: Tone = Tone.NEUTRAL) {
    enum class Tone(val wireName: String) {
        NEUTRAL("neutral"),
        GOOD("good"),
        WARN("warn"),
        DANGER("danger"),
        ;

        companion object {
            fun fromName(name: String): Tone? = entries.firstOrNull { it.wireName.equals(name, ignoreCase = true) }
        }
    }
}

/**
 * Reads marks with the scanner of the host (Rust `inline_marks/parse.rs`). Without the library a mark stays the text it was written as.
 * Nearly every text holds none, so each call looks for the start of one before it hands the text over.
 */
internal object InlineMarkScanner {
    /** A part of the text that stays, with the mark on it. */
    data class Piece(val start: Int, val end: Int, val mark: InlineMark?)

    /** Stands for code, a formula or a link in parsed text: marks do not read it. */
    const val BLANK = '\u0000'

    /** Stands for a backslash the parser would take away, as in Rust `feed.rs`. */
    private const val ESCAPE = '\u0001'
    private const val OPENER = ":mark["

    fun mayContain(text: CharSequence): Boolean {
        var previous = BLANK
        for (char in text) {
            if (char == '[' && previous == 'k') return true
            if (char == ESCAPE) return true
            previous = char
        }
        return false
    }

    /**
     * The Markdown without mark syntax, for Copy, Share and one-line previews. Code keeps what it shows. An [excerpt] of a message
     * may start inside a mark, and end in one before its "…".
     */
    fun strip(source: String, excerpt: Boolean = false): String {
        val isCut = excerpt && source.endsWith('…')
        if (!mayContain(source) && !(excerpt && ']' in source) && !(isCut && ":m" in source)) return source
        return DirectInlineMarksUniFfi.strip(source, excerpt)
    }

    /** A source that is still being written, without the start of a mark or of its attributes at the end. */
    fun live(source: String): String =
        if ((1 until OPENER.length).any { source.endsWith(OPENER.take(it)) } || mayContain(source)) DirectInlineMarksUniFfi.live(source) else source

    /** The marks of parsed text. Null when it holds no mark syntax. */
    fun pieces(parsed: CharSequence): List<Piece>? = if (mayContain(parsed)) DirectInlineMarksUniFfi.pieces(parsed.toString()) else null

    /** Whether the parser would take away a backslash that decides what a mark is. */
    fun hasEscapes(source: String): Boolean = guardingEscapes(source) != source

    /** The source as the parser gets it, with the backslashes kept that the marks of the parsed text need. */
    fun guardingEscapes(source: String): String {
        if (!mayContain(source) || listOf("\\$OPENER", "\\[", "\\]", "\\{").none { it in source }) return source
        return DirectInlineMarksUniFfi.keepEscapes(source)
    }

    /** What the parser found to be code or a formula, with its backslashes back. */
    fun restoringEscapes(text: String): String = if (ESCAPE in text) DirectInlineMarksUniFfi.restoreEscapes(text) else text
}
