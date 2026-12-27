package si.goat.mobile

import android.app.Application
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Offset
import java.time.ZoneOffset
import java.util.Locale
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.features.bots.chat.GoatBotChatRow
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullUiState
import si.goat.mobile.features.bots.chat.GoatBotGroupPosition
import si.goat.mobile.features.bots.chat.GoatBotLoadState
import si.goat.mobile.features.bots.chat.GoatBotStepsOpenState
import si.goat.mobile.features.bots.chat.GoatBotQuoteActions
import si.goat.mobile.features.bots.chat.GoatBotTimeline
import si.goat.mobile.features.bots.chat.GoatBotTranscript
import si.goat.mobile.features.bots.chat.GoatBotTranscriptState
import si.goat.mobile.features.bots.chat.toTranscriptState

/** Bubbles of one group stand close together, with the time and one "..." under the last of them. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w400dp-h860dp-xhdpi", shadows = [Beta33NoMagnifier::class])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class BotBubbleGroupTest {
    private var transcript by mutableStateOf(GoatBotTranscriptState())
    private val stream = MutableStateFlow<GoatBotEntry.Bot?>(null)
    private val quoted = mutableListOf<String>()
    private val quotes = GoatBotQuoteActions(onQuote = { entry, selected -> quoted += selected ?: (entry as GoatBotEntry.Bot).text }, onOpen = {})

    private fun bot(id: String, atSeconds: Int, text: String = "Alpha $id") = GoatBotEntry.Bot(id, text, atSeconds * 1_000L)

    private fun transcriptOf(vararg entries: GoatBotEntry): GoatBotTranscriptState = GoatBotFullUiState(
        loadState = GoatBotLoadState.Loaded(
            GoatBotFullSnapshot(botName = "GOAT", machineName = "", isOnline = true, entries = entries.toList(), routines = emptyList()),
        ),
        rows = GoatBotTimeline.build(entries.toList(), ZoneOffset.UTC, 5_000_000L, Locale.US),
    ).toTranscriptState()

    private fun chat(vararg entries: GoatBotEntry, verify: Beta33TouchScreen.() -> Unit) {
        transcript = transcriptOf(*entries)
        val screen = Beta33TouchScreen {
            GoatBotTranscript(
                transcript = transcript, streamingFlow = stream, botName = "GOAT", focusedEntryId = null, onLoadOlderHistory = {},
                loadAvatarImage = null, onOpenArtifact = null, onAnswer = { _, _ -> }, onAnswerFreeform = { _, _ -> }, onAnswerForm = { _, _ -> }, onRespond = { _, _ -> },
                onResolve = { _, _ -> }, onRetryMessage = {}, onEditMessage = {}, onDiscardMessage = {}, quotes = quotes,
                onCopyFeedback = {}, onActionError = {}, onRecordVisit = {}, stepsOpenState = GoatBotStepsOpenState(), conversationKey = "c",
            )
        }
        try { screen.verify() } finally { screen.close() }
    }

    /** From the words of one bubble to the words of the next, in dp. */
    private fun Beta33TouchScreen.gap(above: String, below: String) = boundsOf(below).top - boundsOf(above).bottom

    // 10 dp of padding in each bubble and 4 between them.
    private val tight = 24f

    @Test
    fun bubblesOfAGroupStandCloseTogetherAboveOneMenu() {
        chat(bot("one", 1), bot("two", 2)) {
            assertEquals(tight, gap("Alpha one", "Alpha two"), 1.5f)
            assertEquals(1, count(MORE))
        }
        chat(bot("one", 1), bot("two", 2), bot("three", 3)) {
            assertEquals(tight, gap("Alpha one", "Alpha two"), 1.5f)
            assertEquals(tight, gap("Alpha two", "Alpha three"), 1.5f)
            assertEquals(1, count(MORE))
            assertTrue(boundsOf(MORE).top >= boundsOf("Alpha three").bottom)
        }
    }

    @Test
    fun aMessageMoreThanFiveMinutesLaterHasItsOwnMenu() = chat(bot("one", 1), bot("two", 400)) { assertEquals(2, count(MORE)) }

    @Test
    fun aLongPressOnAMessageInTheMiddleReachesItsOwnActions() = chat(bot("one", 1), bot("two", 2), bot("three", 3)) {
        for (id in listOf("one", "two")) {
            longPress(placeOf("Alpha $id"))
            assertEquals("the words are selected", 2, handles())
            toolbarClick(MORE)
            assertEquals("the selection ends", 0, handles())
            for (action in listOf("Copy", "Select text", "Share", "Quote reply", REPORT)) assertTrue("$action in ${texts()}", has(action))
            quoted.clear()
            click("Quote reply")
            assertEquals("the action is for the message that was pressed", listOf("Alpha $id"), quoted)
        }
        longPress(placeOf("Alpha three"))
        assertFalse("the last one has its button: ${toolbarItems()}", MORE in toolbarItems())
    }

    @Test
    fun aLongPressBesideTheWordsOpensTheMenuRightAway() = chat(bot("one", 1), bot("two", 2)) {
        val words = boundsOf("Alpha one")
        longPress(Offset((words.left - 7) * density, words.center.y * density))
        assertTrue("${texts()}", has("Select text"))
        click("Quote reply")
        assertEquals(listOf("Alpha one"), quoted)
    }

    /** The reply that is being written already stands where it stays, so its end moves nothing. */
    @Test
    fun aReplyThatJoinsTheGroupDoesNotMoveWhenItIsFinished() {
        val live = bot("streaming-t", 2, "Alpha two")
        stream.value = live
        chat(bot("one", 1), live) {
            assertEquals(GoatBotGroupPosition.LAST, transcript.streamingPosition)
            assertEquals(1, count(MORE))
            val before = boundsOf("Alpha one").top to boundsOf("Alpha two").top
            assertEquals(tight, gap("Alpha one", "Alpha two"), 1.5f)
            transcript = transcriptOf(bot("one", 1), bot("two", 2))
            stream.value = null
            settle(20)
            assertEquals(before, boundsOf("Alpha one").top to boundsOf("Alpha two").top)
        }
    }

    @Test
    fun aHiddenRowTakesNoMenuAwayAndACardCarriesItBelow() {
        val log = GoatBotEntry.WorkLog("log", 3_000L, "Ran a command")
        val hidden = transcriptOf(bot("one", 1), bot("two", 2), log).settledRows.filterIsInstance<GoatBotChatRow.Item>()
        assertEquals(listOf("one" to false, "two" to true), hidden.map { it.entry.id to it.hasFooter })
        assertEquals(listOf(GoatBotGroupPosition.FIRST, GoatBotGroupPosition.LAST), hidden.map { it.position })

        val card = GoatBotEntry.Artifact("card", 3_000L, "artifact", "Report", 1)
        val withCard = transcriptOf(bot("one", 1), bot("two", 2), card).settledRows.filterIsInstance<GoatBotChatRow.Item>()
        assertEquals(listOf(false, false), withCard.dropLast(1).map { it.hasFooter })
        assertEquals("the menu of the reply stands under its card", listOf(null, null, "two"), withCard.map { it.footerReply?.id })
        assertEquals(GoatBotGroupPosition.LAST, withCard.last().position)
    }

    private companion object {
        const val MORE = "Message actions"
        const val REPORT = "Report AI output"
    }
}
