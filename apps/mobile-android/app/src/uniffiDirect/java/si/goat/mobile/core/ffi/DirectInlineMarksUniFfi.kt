package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiInlineMark
import expo.modules.goatpenrs.core.holdBackUnfinishedMark
import expo.modules.goatpenrs.core.keepMarkEscapes
import expo.modules.goatpenrs.core.parsedMarkPieces
import expo.modules.goatpenrs.core.restoreMarkEscapes
import expo.modules.goatpenrs.core.stripFeedMarks
import expo.modules.goatpenrs.core.wrapMarksAroundParts
import java.nio.charset.CharacterCodingException
import si.goat.mobile.features.richcontent.marks.InlineMark
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner

/** The feed functions of inline_marks_ffi.rs through the generated bindings. */
internal object DirectInlineMarksUniFfi {
    fun strip(text: String, excerpt: Boolean): String = read(text, text) { stripFeedMarks(it, excerpt) }
    fun live(text: String): String = read(text, text, ::holdBackUnfinishedMark)
    fun keepEscapes(text: String): String = read(text, text, ::keepMarkEscapes)
    fun restoreEscapes(text: String): String = read(text, text, ::restoreMarkEscapes)

    fun pieces(parsed: String): List<InlineMarkScanner.Piece>? = read(parsed, null) { text ->
        parsedMarkPieces(text)?.map { InlineMarkScanner.Piece(it.utf16Start.toInt(), it.utf16End.toInt(), it.mark?.toMark()) }
    }

    fun wrap(parts: List<String>, parsed: Boolean): List<Pair<String, String>>? =
        read(parts, null) { texts -> wrapMarksAroundParts(texts.map(::whole), parsed)?.map { it.before to it.after } }

    private fun FfiInlineMark.toMark() = InlineMark(rank.toInt(), InlineMark.Tone.valueOf(tone.name))

    private inline fun <T, R> read(value: T, without: R, call: (T) -> R): R = try {
        call(value)
    } catch (_: LinkageError) {
        without
    }

    private inline fun <R> read(text: String, without: R, call: (String) -> R): R = try {
        call(text)
    } catch (_: LinkageError) {
        without
    } catch (_: CharacterCodingException) {
        call(whole(text))
    }

    /** Text that is cut inside an emoji, which Rust cannot take, with a question mark for the half. Offsets stay. */
    private fun whole(text: String) = String(text.toByteArray())
}
