package si.goat.mobile.core.ffi

import si.goat.mobile.features.richcontent.marks.InlineMarkScanner

/** Without the Rust library a mark stays the text it was written as. */
internal object DirectInlineMarksUniFfi {
    fun strip(text: String, excerpt: Boolean): String = text
    fun live(text: String): String = text
    fun keepEscapes(text: String): String = text
    fun restoreEscapes(text: String): String = text
    fun pieces(parsed: String): List<InlineMarkScanner.Piece>? = null
    fun wrap(parts: List<String>, parsed: Boolean): List<Pair<String, String>>? = null
}
