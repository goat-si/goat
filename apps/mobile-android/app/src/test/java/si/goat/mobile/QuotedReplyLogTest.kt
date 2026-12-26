package si.goat.mobile

import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.core.rpc.InheritedHistoryParser
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.LoggedQuotes
import si.goat.mobile.core.rpc.QuotedReplies
import si.goat.mobile.core.rpc.withLoggedQuote
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.detail.quoteOfMessage
import si.goat.mobile.features.threads.detail.userMessageActionTarget

/** What a row knows about its message after the log was read: the computer's id, the quote, and only the person's own words. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class QuotedReplyLogTest {
    private val quote = """{"excerpt":"Found it.","messageId":"msg-1","authorLabel":"GOAT","authorKind":"bot"}"""
    private val ownersCase = QuotedReplyCoreStandIn.cases("legacy").first { it.getString("name") == "the owner's case" }

    @Before
    fun setUp() {
        QuotedReplies.testCore = QuotedReplyCoreStandIn()
        LoggedQuotes.clearForTests()
    }

    @After
    fun tearDown() {
        QuotedReplies.testCore = null
        LoggedQuotes.clearForTests()
        ServerQueueAndHoldStore.clearAllForTests()
    }

    private fun rows(vararg lines: String): List<ThreadFeedItem> =
        LiveGoatCoreClientFeedParser.parseThreadPage("""{"threadId":"thr-q","lines":[${lines.joinToString(",")}]}""").items

    private fun accepted(id: String, text: String, extra: String = "") =
        JSONObject("""{"seq":2,"type":"input.accepted","inputId":"$id","from":{"kind":"user"}$extra}""").put("text", text).toString()

    @Test
    fun aRowKnowsTheIdTheComputerUses() {
        assertEquals("inp-1", rows(accepted("inp-1", "Why?")).single().hostMessageId)
        assertEquals(
            "msg-9",
            rows("""{"seq":3,"type":"item.completed","item":{"id":"item-9","messageId":"msg-9","type":"assistant_message","text":"Because"}}""").single().hostMessageId,
        )
        assertEquals(
            "An answer without a message id has its item id", "item-9",
            rows("""{"seq":3,"type":"item.completed","item":{"id":"item-9","type":"assistant_message","text":"Because"}}""").single().hostMessageId,
        )
    }

    @Test
    fun aNotifiedLineIsNamedByItsPlaceInTheLog() {
        val row = rows("""{"seq":41,"type":"user.notified","id":"n-1","kind":"message","source":"session","text":"Done"}""").single()
        assertEquals("n-1", row.id)
        assertEquals("notify:41", row.hostMessageId)
    }

    @Test
    fun anIdThisPhoneMadeUpIsNotNamed() {
        val row = rows("""{"seq":7,"type":"item.completed","item":{"type":"assistant_message","text":"Because"}}""").single()
        assertEquals("seq-7", row.id)
        assertNull(row.hostMessageId)
    }

    @Test
    fun theFieldIsReadAndTheTextStaysWhole() {
        val row = rows(accepted("inp-1", "> mine\n\nWhy?", ""","quotedMessage":$quote""")).single()
        assertEquals("Found it.", row.quote?.excerpt)
        assertEquals("msg-1", row.quote?.messageId)
        assertEquals("Words that look like a quote are the person's own here", "> mine\n\nWhy?", row.body)
    }

    @Test
    fun theEnginesOwnItemKeepsTheQuoteOfTheInputItCovers() {
        val covering = """{"seq":5,"type":"item.completed","item":{"id":"i-5","messageId":"inp-1","type":"user_message","text":"Why?"}}"""
        val row = rows(accepted("inp-1", "Why?", ""","quotedMessage":$quote"""), covering).single()
        assertEquals("inp-1", row.hostMessageId)
        assertEquals("Found it.", row.quote?.excerpt)
    }

    @Test
    fun theBlockTheComputerWroteForTheModelIsNotShown() {
        fun echo(text: String) = JSONObject("""{"seq":5,"type":"item.completed","item":{"id":"i-5","messageId":"inp-1","type":"user_message"}}""")
            .apply { getJSONObject("item").put("text", text) }.toString()
        val block = "\n\n<quoted_message author=\"GOAT\" author_kind=\"bot\" text=\"full\">\n<original>\nFound it.\n</original>\n</quoted_message>"
        val row = rows(accepted("inp-1", "Why?", ""","quotedMessage":$quote"""), echo("Why?$block")).single()
        assertEquals("Why?" to "Found it.", row.body to row.quote?.excerpt)
        assertEquals("The input can be on a page that is not loaded", "Why?", rows(echo("Why?$block")).single().body)
        assertEquals("Words about the tag stay", "What is <quoted_message> for?", rows(echo("What is <quoted_message> for?")).single().body)
    }

    @Test
    fun theQuoteAlsoComesFromALaterPage() {
        val covering = rows("""{"seq":5,"type":"item.completed","item":{"id":"i-5","messageId":"inp-1","type":"user_message","text":"Why?"}}""").single()
        assertNull(covering.quote)
        rows(accepted("inp-1", "Why?", ""","quotedMessage":$quote"""))
        assertEquals("Found it.", covering.withLoggedQuote().quote?.excerpt)
    }

    @Test
    fun anOldMessageShowsItsQuoteApartFromItsWords() {
        val row = rows(accepted("inp-1", ownersCase.getString("text"))).single()
        val split = ownersCase.getJSONObject("expect")
        assertEquals(split.getString("body"), row.body)
        assertEquals(split.getString("excerpt"), row.quote?.excerpt)
        assertTrue(row.quote!!.isWrittenInText)
        val target = userMessageActionTarget("k", row, null)
        assertEquals("Copy, Select text and Share start from the words", split.getString("body"), target.rawMarkdown)
        assertEquals("So does Edit", split.getString("body"), target.editText)
    }

    @Test
    fun aQueuedMessageHasItsQuoteAndKeepsItWhenItsTextChanges() {
        ServerQueueAndHoldStore.recordFold(
            "env::thr-q",
            JSONObject().put("queuedInputs", org.json.JSONArray().put(JSONObject("""{"inputId":"inp-1","text":"Why?","quotedMessage":$quote}"""))
                .put(JSONObject().put("inputId", "inp-2").put("text", ownersCase.getString("text")))),
        )
        val (withField, old) = ServerQueueAndHoldStore.serverQueuedFor("env::thr-q")
        assertEquals("Why?" to "Found it.", withField.text to withField.quote?.excerpt)
        assertEquals("inp-1", withField.hostMessageId)
        assertEquals(ownersCase.getJSONObject("expect").getString("body"), old.text)
        ServerQueueAndHoldStore.applyLiveLine("env::thr-q", JSONObject("""{"seq":9,"type":"input.changed","inputId":"inp-1","text":"How?"}"""))
        val changed = ServerQueueAndHoldStore.serverQueuedFor("env::thr-q").first()
        assertEquals("How?" to "Found it.", changed.text to changed.quote?.excerpt)
        // Changed into a command and back: the computer still has the quote.
        for (text in listOf("/compact", "Why now?")) {
            ServerQueueAndHoldStore.applyLiveLine("env::thr-q", JSONObject("""{"seq":10,"type":"input.changed","inputId":"inp-1","text":"$text"}"""))
        }
        assertEquals("Found it.", ServerQueueAndHoldStore.serverQueuedFor("env::thr-q").first().quote?.excerpt)
    }

    @Test
    fun quotingAMessageThatQuotesTakesOnlyItsWords() {
        val row = rows(accepted("inp-1", ownersCase.getString("text"))).single()
        val made = quoteOfMessage(row, userMessageActionTarget("k", row, null).rawMarkdown, "나", "Assistant")!!
        assertEquals(QuotedMessage(row.body, "inp-1", authorLabel = "나", authorKind = QuotedMessage.PERSON), made)
    }

    @Test
    fun aNoticeOfTheThreadBeforeAForkHasNoName() {
        val at = """"at":"2026-12-22T10:00:00Z""""
        val answer = """{"seq":3,$at,"type":"item.completed","runId":"r1","item":{"id":"i1","type":"assistant_message","messageId":"m1","text":"Fixed.","status":"completed"}}"""
        val notice = """{"seq":50,$at,"type":"user.notified","text":"Build is green"}"""
        val history = InheritedHistoryParser.parse(JSONObject("""{"segments":[{"threadId":"parent","lines":[$answer,$notice]}]}"""))
        assertEquals(mapOf("Fixed." to "m1", "Build is green" to null), history.items.associate { it.body to it.hostMessageId })
    }
}
