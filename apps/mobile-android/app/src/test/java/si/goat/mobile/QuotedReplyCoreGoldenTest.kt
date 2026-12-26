package si.goat.mobile

import org.junit.Assert.assertEquals
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.DirectQuotedReplyUniFfi
import si.goat.mobile.core.ffi.LegacyQuote
import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.core.rpc.QuotedReplies

/**
 * The shared quote vectors through the bridge the app uses. It is skipped without a library a JVM can load. With stub bindings the bridge is
 * [QuotedReplyCoreStandIn], which reads the same vectors, and then this proves nothing about the library.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class QuotedReplyCoreGoldenTest {
    private val core by lazy {
        val loads = try { DirectQuotedReplyUniFfi.isCommand("x"); true } catch (_: LinkageError) { false }
        assumeTrue("No quote library for this JVM", loads)
        DirectQuotedReplyUniFfi
    }

    @Test
    fun excerpts() = QuotedReplyCoreStandIn.cases("excerpt").forEach {
        assertEquals(it.getString("name"), it.getString("expect"), core.excerpt(it.getString("markdown")))
    }

    @Test
    fun oldMessages() = QuotedReplyCoreStandIn.cases("legacy").forEach { case ->
        val expected = case.optJSONObject("expect")?.let { LegacyQuote(it.getString("quoted"), it.getString("excerpt"), it.getString("body")) }
        assertEquals(case.getString("name"), expected, core.splitLegacy(case.getString("text"), case.optBoolean("attachments")))
    }

    @Test
    fun textForAnOlderComputer() = QuotedReplyCoreStandIn.cases("fallback").forEach { case ->
        val quote = case.getJSONObject("quote")
        val stored = QuotedMessage(quote.getString("excerpt"), selectedText = quote.optString("selectedText").ifEmpty { null })
        assertEquals(case.getString("name"), case.getString("expect"), core.fallbackText(stored, case.getString("text")))
    }

    @Test
    fun everyFieldSurvivesJson() {
        val quote = QuotedMessage("one", "m", "sel", "Ops", QuotedMessage.BOT, "ops", "thr", "node")
        assertEquals(quote, core.toJson(quote)?.let(core::fromJson))
    }

    @Test
    fun theAuthorIsOneLineWithoutControlCharacters() {
        QuotedReplies.testCore = QuotedReplyCoreStandIn()
        try {
            val quote = QuotedReplies.quote("Fixed.", "m1", " Release\n\n  notes\u0007 bot ", "bot")
            assertEquals("Release notes bot", quote?.authorLabel)
        } finally {
            QuotedReplies.testCore = null
        }
    }
}
