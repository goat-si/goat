package si.goat.mobile

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TextFieldValue
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.composer.ComposerInlineTokenVisualTransformation
import si.goat.mobile.features.threads.composer.ComposerMentionLinks
import si.goat.mobile.features.threads.detail.ComposerContextDisplay
import si.goat.mobile.features.threads.detail.ComposerContextWireCodec
import si.goat.mobile.features.threads.detail.ThreadDraftEntry
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.detail.ThreadPromptLink

/** A mention reads as its name everywhere: never the block for the agent, its marker or an address (phone QA 2026-12-22). */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta22mentions"])
class Beta22MentionDisplayTest : Beta22ThreadSteerSyncHarness() {
    private val draft = "[@Browser](capability:browser) 네이버 열어줘"
    private val sent = ComposerContextWireCodec.expandCapabilityMentionsForSend(draft)
    private val field = ComposerInlineTokenVisualTransformation(GoatTokens.DarkColors)

    private fun assertClean(shown: List<String>) = listOf("goat_context", "[Capability:", "goat-context://", "](capability:", "](app:").forEach { raw ->
        assertTrue("\"$raw\" is on screen: $shown", shown.none { raw in it })
    }

    @Test
    fun aSentMessageShowsTheMentionAndNothingForTheAgent() {
        assertTrue("What the host stores", "<goat_context" in sent && "[Capability: Browser; ref=capability_browser]" in sent)
        assertEquals("[Browser](goat-context://v1/capability/capability_browser) 네이버 열어줘", ComposerContextDisplay.forDisplay(sent))
        assertEquals("@Browser 네이버 열어줘", ComposerContextDisplay.forCopy(sent))
        val link = requireNotNull(ThreadPromptLink.linkForMessage(ComposerContextDisplay.forCopy(sent)))
        assertTrue(link, "goat_context" !in link && "Browser" in link)

        val message = ThreadFeedItem("m1", ThreadMessageKind.USER, "You", sent, "now", runId = "r0", createdAtEpochMs = 1)
        mounted(HostClient(snapshot().copy(items = listOf(message)))) {
            assertNotNull("The bubble: ${shown()}", findContaining("@Browser 네이버 열어줘"))
            assertClean(shown())
        }
    }

    @Test
    fun aMessageStillWaitingShowsTheMentionToo() {
        val waiting = OutboxMessageItem(id = "outbox-1", threadId = key, text = sent, status = OutboxStatus.QUEUED)
        mounted(HostClient(snapshot(outbox = listOf(waiting)))) {
            assertNotNull("The waiting bubble: ${shown()}", findContaining("@Browser 네이버 열어줘"))
            assertClean(shown())
        }
    }

    @Test
    fun onlyTheAgentsOwnBlockIsRemoved() {
        val untouched = listOf(
            "Explain this:\n```xml\n$sent\n```",
            "The marker [Capability: Browser; ref=capability_browser] alone is text",
            "<goat_context version=\"1\"> in a sentence",
            "Hi\n\n<goat_context version=\"1\">\n<context kind=\"thread\" id=\"t\">\nx\n</context>\n</goat_context>",
        )
        for (text in untouched) assertEquals(text, ComposerContextDisplay.forDisplay(text))

        val code = "`[Capability: Browser; ref=capability_browser]` and $sent"
        assertTrue("A code span keeps its text", ComposerContextDisplay.forDisplay(code).startsWith("`[Capability: Browser; ref=capability_browser]` and [Browser]"))
        val withOther = sent.replace("</goat_context>", "<context kind=\"thread\" id=\"t\">\nx\n</context>\n</goat_context>")
        assertTrue("An entry this app does not know stays", ComposerContextDisplay.forDisplay(withOther).endsWith("<context kind=\"thread\" id=\"t\">\nx\n</context>\n</goat_context>"))
        val reviewed = "$sent\n\n<review_comment id=\"1\">\nRename this\n</review_comment>"
        assertEquals("[Browser](goat-context://v1/capability/capability_browser) 네이버 열어줘\n\n<review_comment id=\"1\">\nRename this\n</review_comment>", ComposerContextDisplay.forDisplay(reviewed))
    }

    @Test
    fun everyCapabilityComesBackAsTheDraftItWasSentFrom() {
        for (written in listOf(draft, "Use [@Computer](capability:computer-use) then [@Phone](capability:phone), and [@Phone](capability:phone) again")) {
            assertEquals(written, ComposerContextDisplay.forDraft(ComposerContextWireCodec.expandCapabilityMentionsForSend(written)))
        }
        assertEquals("The web's own wording of a phone", "@Phone now", ComposerContextDisplay.forCopy("[Phone](goat-context://v1/phone-capability/capability_phone) now"))
    }

    @Test
    fun theComposerShowsNamesAndKeepsTheCaretRight() {
        val text = "[@Browser](capability:browser) 그리고 [@Notes](app:com.apple.Notes) [Thread: Fix &#91;CI&#93;](thread:thr_1) 끝"
        val shown = field.filter(AnnotatedString(text))
        assertEquals("@Browser 그리고 @Notes Thread: Fix [CI] 끝", shown.text.text)
        val map = shown.offsetMapping
        assertEquals(0, map.originalToTransformed(0))
        assertEquals("@Browser".length, map.originalToTransformed("[@Browser](capability:browser)".length))
        assertEquals(shown.text.length, map.originalToTransformed(text.length))
        assertEquals(text.length, map.transformedToOriginal(shown.text.length))
        var last = 0
        for (at in 0..text.length) map.originalToTransformed(at).let { assertTrue("$at", it in last..shown.text.length); last = it }
        last = 0
        for (at in 0..shown.text.length) {
            val original = map.transformedToOriginal(at)
            assertTrue("$at", original in last..text.length)
            assertTrue("The caret never lands inside a hidden address", ComposerMentionLinks.find(text).none { original > it.start && original < it.end })
            last = original
        }
        assertSame("Text without mentions keeps its offsets", OffsetMapping.Identity, field.filter(AnnotatedString("한글 입력")).offsetMapping)
        assertEquals("Code shows as written", "`[@Browser](capability:browser)`", field.filter(AnnotatedString("`[@Browser](capability:browser)`")).text.text)
    }

    @Test
    fun aMentionIsEditedAsOnePiece() {
        val mention = "[@Browser](capability:browser)"
        fun value(text: String, caret: Int, composing: TextRange? = null) = TextFieldValue(text, TextRange(caret), composing)
        val before = value("열기 $mention 지금", 3 + mention.length)
        val backspaced = ComposerMentionLinks.keepWhole(before, value("열기 ${mention.dropLast(1)} 지금", 2 + mention.length))
        assertEquals("Backspace removes the mention, not one hidden letter", "열기  지금", backspaced.text)
        assertEquals(TextRange(3), backspaced.selection)

        val typed = value("열기 $mention 지금ㅎ", 3 + mention.length + 4, TextRange(3 + mention.length + 3, 3 + mention.length + 4))
        assertSame("Typing Hangul beside a mention passes through untouched", typed, ComposerMentionLinks.keepWhole(before, typed))
        val twice = value("$mention$mention", mention.length * 2)
        assertEquals(mention, ComposerMentionLinks.keepWhole(twice, value(twice.text.dropLast(1), twice.text.length - 1)).text)
        val cleared = value("", 0)
        assertSame(cleared, ComposerMentionLinks.keepWhole(before, cleared))
        assertEquals("The caret steps over it", 3 + mention.length, ComposerMentionLinks.keepWhole(before.copy(selection = TextRange(3)), before.copy(selection = TextRange(4))).selection.end)
    }

    @Test
    fun textOverAMentionArrivesAsItWasPasted() {
        val mention = "[@Browser](capability:browser)"
        fun replaceAll(old: String, new: String) =
            ComposerMentionLinks.keepWhole(TextFieldValue(old, TextRange(0, old.length)), TextFieldValue(new, TextRange(new.length))).text
        assertEquals("[Bug] crash", replaceAll("$mention open x", "[Bug] crash"))
        assertEquals("go [@Phone](capability:phone) now", replaceAll("go $mention", "go [@Phone](capability:phone) now"))
        assertEquals("", replaceAll("go $mention", ""))
        val closed = TextFieldValue("(see $mention)", TextRange(mention.length + 6))
        assertEquals("A parenthesis after a mention goes alone", "(see $mention", ComposerMentionLinks.keepWhole(closed, TextFieldValue("(see $mention", TextRange(mention.length + 5))).text)
    }

    @Test
    fun thePickedMentionIsANameInTheRealComposer() {
        val drafts = ThreadDraftStore(persistence = null).apply { put(key, ThreadDraftEntry(draftText = draft)) }
        mounted(HostClient(snapshot()), drafts) {
            assertNotNull("The field: ${fieldTexts()}", fieldTexts().firstOrNull { it == "@Browser 네이버 열어줘" })
            assertClean(fieldTexts())
            assertNull(findContaining("](capability:"))
        }
    }
}
