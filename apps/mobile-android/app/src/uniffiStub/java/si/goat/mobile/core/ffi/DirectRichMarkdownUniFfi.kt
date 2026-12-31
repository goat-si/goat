package si.goat.mobile.core.ffi

import si.goat.mobile.features.richcontent.markdown.RustMarkdownDetailsPart
import si.goat.mobile.features.richcontent.markdown.RustMarkdownImage
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownDocument
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownOptions
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownText
import si.goat.mobile.features.richcontent.markdown.RustStreamingMarkdownSession

/**
 * Compile-time stub seam used ONLY on headless CI hosts when generated UniFFI bindings
 * (`expo.modules.goatpenrs.core.*`) are absent. Zero reflection.
 */
internal object DirectRichMarkdownUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = false
    const val isAvailable: Boolean = false

    fun parseRichMarkdownOrNull(
        markdown: String,
        options: RustRichMarkdownOptions = RustRichMarkdownOptions(),
    ): RustRichMarkdownDocument? = null

    fun parseInlineOrNull(text: String, mathEnabled: Boolean): RustRichMarkdownText? = null

    fun findImagesOrNull(text: String): List<RustMarkdownImage>? = null

    fun splitDetailsOrNull(text: String): List<RustMarkdownDetailsPart>? = null

    fun isDangerousAddress(address: String): Boolean = true

    fun openStreamingSessionOrNull(): RustStreamingMarkdownSession? = null
}
