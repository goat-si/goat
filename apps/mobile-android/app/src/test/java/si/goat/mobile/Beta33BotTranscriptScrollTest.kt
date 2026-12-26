package si.goat.mobile

import android.app.Application
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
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
import si.goat.mobile.core.rpc.isTooLargeLineId
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotStepsOpenState
import si.goat.mobile.features.bots.chat.GoatBotTimeline
import si.goat.mobile.features.bots.chat.GoatBotTranscript
import si.goat.mobile.features.bots.chat.GoatBotTranscriptState
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator

/** AND-B33-L3: when the bot chat asks for older messages, and that nothing moves under the reader when messages come. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w400dp-h860dp-xhdpi")
class Beta33BotTranscriptScrollTest {
    private var transcript by mutableStateOf(GoatBotTranscriptState())
    private var loads = 0
    private var onLoad: () -> Unit = {}
    /** Which way older messages are, once known: the list is laid out from its end, so they can be on either side of zero. */
    private var olderIs = 0

    private fun rows(seqs: Iterable<Int>) = GoatBotTimeline.build(seqs.map { GoatBotEntry.Bot("b$it", "Answer $it", it * 1_000L) }, ZoneOffset.UTC, 5_000_000L, Locale.US)

    @Composable
    private fun Transcript() = CompositionLocalProvider(LocalGoatNavigator provides GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())) {
        GoatBotTranscript(
            transcript = transcript, streamingFlow = MutableStateFlow(null), botName = "GOAT Bot", focusedEntryId = null,
            onLoadOlderHistory = { loads += 1; onLoad() },
            loadAvatarImage = null, onOpenArtifact = null, onAnswer = { _, _ -> }, onAnswerFreeform = { _, _ -> }, onAnswerForm = { _, _ -> }, onRespond = { _, _ -> },
            onResolve = { _, _ -> }, onRetryMessage = {}, onEditMessage = {}, onDiscardMessage = {}, onRecordVisit = {},
            stepsOpenState = GoatBotStepsOpenState(), conversationKey = "c",
        )
    }

    private fun shown(check: Beta25TestScreen.() -> Unit) {
        val screen = Beta25TestScreen { GoatNativeTheme { Box(Modifier.fillMaxSize()) { Transcript() } } }
        try { screen.check() } finally { screen.close() }
    }

    // ---- When older messages are asked for ----

    @Test
    fun aChatThatDoesNotFillTheScreenGoesOnAfterPagesWithoutAMessage() {
        transcript = GoatBotTranscriptState(settledRows = rows(98..100), hasMoreHistory = true)
        onLoad = { transcript = transcript.copy(isLoadingOlderHistory = true) }
        shown {
            assertEquals("The end of the history is on screen", 1, loads)
            repeat(3) {
                transcript = transcript.copy(isLoadingOlderHistory = false)
                settle()
            }
            assertEquals("A page of tool calls changes no row, and is not the end", 4, loads)
            transcript = transcript.copy(settledRows = rows(95..100), isLoadingOlderHistory = false)
            settle()
            assertEquals("A short page does not fill the screen either", 5, loads)
            transcript = transcript.copy(settledRows = rows(1..100), isLoadingOlderHistory = false)
            settle()
            assertEquals("Now nobody looks at the start", 5, loads)
        }
    }

    @Test
    fun aReaderAtTheNewestEndLoadsNothing() {
        transcript = GoatBotTranscriptState(settledRows = rows(1..100), hasMoreHistory = true)
        shown { assertEquals(0, loads) }
    }

    @Test
    fun aReaderWhoFollowsTheEndAndThenScrollsUpGetsOlderMessages() {
        transcript = GoatBotTranscriptState(settledRows = rows(1..100), hasMoreHistory = true)
        onLoad = { transcript = transcript.copy(isLoadingOlderHistory = true) }
        shown {
            transcript = transcript.copy(settledRows = rows(1..101))
            settle()
            assertEquals("At the end", 0, loads)
            scrollToTheStart()
            assertEquals(1, loads)
            val place = boundsOf("Answer 1").top
            transcript = transcript.copy(settledRows = rows(-99..101), isLoadingOlderHistory = false)
            settle()
            assertEquals("The first message stays where it was", place, boundsOf("Answer 1").top, 60f)
            assertEquals("The older ones are above it, out of sight", 1, loads)
            scrollToTheStart()
            assertEquals("And lead on", 2, loads)
        }
    }

    // ---- The reader's place ----

    @Test
    fun messagesThatComeInBelowDoNotMoveTheReader() {
        val read = 1..100
        transcript = GoatBotTranscriptState(settledRows = rows(read + (601..700)))
        shown {
            scrollToTheStart()
            val place = boundsOf("Answer 5").top
            transcript = transcript.copy(settledRows = rows(read + (401..700)))
            settle()
            assertTrue("The messages that are read are on screen: ${texts().take(8)}", has("Answer 5"))
            assertEquals(place, boundsOf("Answer 5").top, 1f)
            transcript = transcript.copy(settledRows = rows(1..700))
            settle()
            assertTrue("Also after the rest: ${texts().take(8)}", has("Answer 5"))
            assertEquals(place, boundsOf("Answer 5").top, 1f)
            assertFalse("Nothing moved to the end", has("Answer 700"))
        }
    }

    @Test
    fun aGapThatFillsRightBelowTheReaderDoesNotMoveHim() {
        fun entries(seqs: Iterable<Int>) = seqs.map { GoatBotEntry.Bot("b$it", "Answer $it", it * 1_000L) }
        fun timeline(entries: List<GoatBotEntry>) = GoatBotTimeline.build(entries, ZoneOffset.UTC, 5_000_000L, Locale.US)
        val gap = GoatBotEntry.Event("history-gap:100", "", 100_000L, isNotice = true)
        transcript = GoatBotTranscriptState(settledRows = timeline(entries(1..100) + gap + entries(601..700)))
        shown {
            scrollToTheStart()
            // Down again until the gap is the last thing on screen.
            var steps = 0
            while (!has(BETWEEN) && steps++ < 400) { scrollBy(-olderIs * 60f); settle() }
            assertTrue("The gap says what it is: ${texts().take(4)}", has(BETWEEN))
            assertFalse(has("Answer 601"))
            val place = boundsOf("Answer 95").top
            transcript = transcript.copy(settledRows = rows(1..700))
            settle()
            assertTrue("The reader still has his messages: ${texts().take(4)}", has("Answer 95"))
            assertEquals(place, boundsOf("Answer 95").top, 60f)
            assertFalse("The mark is gone", has(BETWEEN))
        }
    }

    @Test
    fun anOlderPageThatDidNotArriveOffersToTryAgain() {
        transcript = GoatBotTranscriptState(settledRows = rows(98..100), hasMoreHistory = true, olderHistoryFailed = true)
        shown {
            assertEquals("It is not asked for again and again", 0, loads)
            click("Retry")
            assertEquals(1, loads)
        }
    }

    @Test
    @Config(qualifiers = "ko-w400dp-h860dp-xhdpi")
    fun theRowsForMissingMessagesSpeakTheLanguageOfThePerson() {
        val entries = listOf(
            GoatBotEntry.Bot("b1", "Answer 1", 1_000L), GoatBotEntry.Event("too-large-line:2", "This message is too large to load here.", 2_000L),
            GoatBotEntry.Event("history-gap:3", "loading", 3_000L, isNotice = true), GoatBotEntry.Bot("b9", "Answer 9", 9_000L),
        )
        assertTrue(isTooLargeLineId(entries[1].id))
        transcript = GoatBotTranscriptState(settledRows = GoatBotTimeline.build(entries, ZoneOffset.UTC, 5_000_000L, Locale.KOREA))
        shown {
            val texts = texts()
            assertTrue("Neither shows what its entry holds: $texts", texts.none { "too large" in it || it == "loading" })
            assertTrue("$texts", texts.count { text -> text.any { it in '가'..'힣' } } >= 2)
        }
    }

    @Test
    fun aReaderAtTheEndStaysThereWhenAGapFills() {
        transcript = GoatBotTranscriptState(settledRows = rows((1..100) + (601..700)))
        shown {
            transcript = transcript.copy(settledRows = rows(1..700))
            settle()
            assertTrue("${texts().takeLast(5)}", has("Answer 700"))
        }
    }

    /** Step by step, each until the list is at rest: a scroll that still runs would go on into what comes in. */
    private fun Beta25TestScreen.scrollToTheStart() {
        fun step(pixels: Float): Boolean {
            val before = texts()
            scrollBy(pixels)
            repeat(8) { settle() }
            return texts() != before
        }
        // At the newest end only one way leads anywhere.
        if (olderIs == 0) olderIs = if (step(-1_500f)) -1 else 1
        var steps = 0
        while (step(olderIs * 1_500f) && steps < 60) steps += 1
        assertTrue("The start was reached", steps < 60)
    }

    private companion object {
        const val BETWEEN = "Loading the messages in between…"
    }
}
