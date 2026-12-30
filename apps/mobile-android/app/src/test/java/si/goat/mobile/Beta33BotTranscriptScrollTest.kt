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
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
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

/** An older page that did not arrive stops the loading until the person tries again. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w400dp-h860dp-xhdpi")
class Beta33BotTranscriptScrollTest {
    private var transcript by mutableStateOf(GoatBotTranscriptState())
    private var loads = 0
    private var onLoad: () -> Unit = {}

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

    @Test
    fun anOlderPageThatDidNotArriveOffersToTryAgain() {
        transcript = GoatBotTranscriptState(settledRows = rows(98..100), hasMoreHistory = true, olderHistoryFailed = true)
        shown {
            assertEquals("It is not asked for again and again", 0, loads)
            click("Retry")
            assertEquals(1, loads)
        }
    }

    private companion object {
    }
}
