package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiQuotedMessage
import expo.modules.goatpenrs.core.quotedReplyExcerpt
import expo.modules.goatpenrs.core.quotedReplyFallbackText
import expo.modules.goatpenrs.core.quotedReplyFromJson
import expo.modules.goatpenrs.core.quotedReplyIsCommand
import expo.modules.goatpenrs.core.quotedReplySplitLegacy
import expo.modules.goatpenrs.core.quotedReplyToJson

/** The quote rules of the shared Rust library (`quoted_reply_ffi`). */
internal object DirectQuotedReplyUniFfi : QuotedReplyCore {
    override fun excerpt(markdown: String): String = quotedReplyExcerpt(markdown)

    override fun splitLegacy(text: String, hasAttachments: Boolean): LegacyQuote? =
        quotedReplySplitLegacy(text, hasAttachments)?.let { LegacyQuote(it.quoted, it.excerpt, it.body) }

    override fun fallbackText(quote: QuotedMessage, text: String): String = quotedReplyFallbackText(quote.toFfi(), text)
    override fun isCommand(text: String): Boolean = quotedReplyIsCommand(text)
    override fun fromJson(json: String): QuotedMessage? = quotedReplyFromJson(json)?.toApp()
    override fun toJson(quote: QuotedMessage): String? = quotedReplyToJson(quote.toFfi())

    private fun QuotedMessage.toFfi() = FfiQuotedMessage(
        excerpt = excerpt, messageId = messageId, selectedText = selectedText, authorLabel = authorLabel, authorKind = authorKind,
        authorBotId = authorBotId, sourceThreadId = sourceThreadId, sourceMachineId = sourceMachineId,
    )

    private fun FfiQuotedMessage.toApp() = QuotedMessage(
        excerpt = excerpt, messageId = messageId, selectedText = selectedText, authorLabel = authorLabel, authorKind = authorKind,
        authorBotId = authorBotId, sourceThreadId = sourceThreadId, sourceMachineId = sourceMachineId,
    )
}
