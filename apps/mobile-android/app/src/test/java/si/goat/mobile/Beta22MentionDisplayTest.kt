package si.goat.mobile

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.threads.composer.ComposerMentionLinks
import si.goat.mobile.features.threads.detail.ComposerContextDisplay

/** A mention is edited and pasted as one piece, comes back as the draft it was, and the block for the agent is removed from a sent message. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta22mentions"])
class Beta22MentionDisplayTest : Beta22ThreadSteerSyncHarness() {
    private val draft = "[@Browser](capability:browser) 네이버 열어줘"
    private val sent = sentWith("[Capability: Browser; ref=capability_browser] 네이버 열어줘", "browser")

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
        assertEquals(draft, ComposerContextDisplay.forDraft(sent))
        val phone = "[Capability: Phone; ref=capability_phone]"
        val both = sentWith("Use [Capability: Computer; ref=capability_computer-use] then $phone, and $phone again", "computer-use", "phone")
        assertEquals("Use [@Computer](capability:computer-use) then [@Phone](capability:phone), and [@Phone](capability:phone) again", ComposerContextDisplay.forDraft(both))
        assertEquals("The web's own wording of a phone", "@Phone now", ComposerContextDisplay.forCopy("[Phone](goat-context://v1/phone-capability/capability_phone) now"))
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
}

/** A message as the host stores it: the marks where the mentions stood, and the block for the agent. */
internal fun sentWith(text: String, vararg capabilities: String): String = capabilities.joinToString(
    "\n", prefix = "$text\n\n<goat_context version=\"1\">\n", postfix = "\n</goat_context>",
) { "<context kind=\"capability\" id=\"capability_$it\">\ncapability: $it\nUse it for this turn.\n</context>" }
