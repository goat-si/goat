package si.goat.mobile

import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.rememberScrollState
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatDestinationRegistry
import androidx.compose.foundation.layout.Column
import si.goat.mobile.features.threads.UserInputQuestion
import si.goat.mobile.features.threads.UserInputOption
import si.goat.mobile.features.threads.PendingUserInput
import si.goat.mobile.features.bots.chat.GoatBotQuestionForm
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.LocalSaveableStateRegistry
import androidx.compose.runtime.saveable.SaveableStateRegistry
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotQuestionCard

/** A tap on an answer chooses it. Only the button sends it. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "en-w411dp-h891dp-xhdpi", application = android.app.Application::class)
class BotQuestionChooseThenSendTest {
    private val send get() = RuntimeEnvironment.getApplication().getString(R.string.b34_question_send_own)
    private val question = GoatBotEntry.Bot("q1", "Which track?", 1_000L, options = listOf("Beta", "Nightly"))

    private val sent = mutableListOf<Int>()
    private val written = mutableListOf<String>()
    private var entry by mutableStateOf(question)
    private var sending by mutableStateOf(false)
    private var online by mutableStateOf(true)

    private fun card(verify: Beta25TestScreen.() -> Unit) {
        val screen = Beta25TestScreen {
            GoatNativeTheme { GoatBotQuestionCard(entry, canAnswer = online && !sending, onAnswer = { sent += it }, onAnswerFreeform = { written += it }, isSending = sending) }
        }
        try { screen.verify() } finally { screen.close() }
    }

    @Test
    fun aTapChoosesAndAnotherTapChangesTheChoice() = card {
        click("Beta")
        assertEquals(listOf("A. Beta"), chosenLabels())
        click("Nightly")
        assertEquals(listOf("B. Nightly"), chosenLabels())
        assertEquals("nothing is sent by a tap", emptyList<Int>(), sent)
    }

    @Test
    fun theButtonSendsOnceSomethingIsChosen() = card {
        assertFalse(isEnabled(send))
        click("Nightly")
        click(send)
        assertEquals(listOf(1), sent)
        sending = true
        settle()
        assertFalse("the button says that it is on its way", has(send))
        assertFalse(isEnabled("Sending…"))
        assertFalse(isEnabled("Beta"))
    }

    @Test
    fun aChoiceThatWasNotSentStays() = card {
        click("Nightly")
        click(send)
        sending = true
        settle()
        sending = false
        settle()
        assertEquals(listOf("B. Nightly"), chosenLabels())
        click(send)
        assertEquals(listOf(1, 1), sent)
    }

    @Test
    fun anAnswerOfOnesOwnAndAChoiceTakeTurns() = card {
        click("Beta")
        click("Something else")
        assertFalse("the choice is taken back", "A. Beta" in chosenLabels())
        assertEquals(listOf("Something else. Type your own answer"), chosenLabels())
        assertFalse("nothing is written yet", isEnabled(send))
        click("Something else")
        assertEquals("a second tap keeps it", listOf("Something else. Type your own answer"), chosenLabels())
        type("Canary")
        click("Nightly")
        assertEquals(listOf("B. Nightly"), chosenLabels())
        click("Something else")
        assertEquals("the words are still there", "Canary", fieldText())
        click(send)
        assertEquals(listOf("Canary"), written)
        assertEquals(emptyList<Int>(), sent)
    }

    @Test
    fun aQuestionAnsweredElsewhereCloses() = card {
        click("Beta")
        entry = question.copy(answerIndex = 1)
        settle()
        assertFalse(has(send))
        assertTrue("Nightly" in texts())
        assertFalse("Beta" in texts())
    }

    @Test
    fun aLostConnectionKeepsTheChoice() = card {
        click("Beta")
        online = false
        settle()
        assertFalse(isEnabled(send))
        online = true
        settle()
        assertEquals(listOf("A. Beta"), chosenLabels())
        assertTrue(isEnabled(send))
    }

    @Test
    fun theChoiceBelongsToOneQuestion() = card {
        click("Beta")
        entry = question.copy(id = "q2", options = listOf("Red", "Blue"))
        settle()
        assertEquals(emptyList<String>(), chosenLabels())
        assertFalse(isEnabled(send))
    }

    /** A new screen built from what the last one saved, as after a rotation. Returns what this one saves. */
    private fun screenFrom(
        saved: Map<String, List<Any?>>?, question: GoatBotEntry.Bot = this.question, verify: Beta25TestScreen.() -> Unit,
    ): Map<String, List<Any?>> {
        val registry = SaveableStateRegistry(saved) { true }
        val screen = Beta25TestScreen {
            CompositionLocalProvider(LocalSaveableStateRegistry provides registry) {
                GoatNativeTheme { GoatBotQuestionCard(question, canAnswer = true, onAnswer = { sent += it }, onAnswerFreeform = { written += it }) }
            }
        }
        try {
            screen.verify()
            return registry.performSave()
        } finally {
            screen.close()
        }
    }

    @Test
    fun theChoiceAndTheWordsSurviveANewScreen() {
        val first = screenFrom(null) {
            click("Something else")
            type("Canary")
            click("Nightly")
        }
        val second = screenFrom(first) {
            assertEquals(listOf("B. Nightly"), chosenLabels())
            click(send)
            assertEquals(listOf(1), sent)
            click("Something else")
        }
        screenFrom(second) { assertEquals("Canary", fieldText()) }
    }

    @Test
    fun aSavedChoiceIsNeverAnotherOption() {
        val saved = screenFrom(null) { click("Nightly") }
        for (options in listOf(listOf("Beta", "Delete everything"), listOf("Beta"))) screenFrom(saved, question.copy(options = options)) {
            assertEquals("$options", emptyList<String>(), chosenLabels())
            assertFalse(isEnabled(send))
        }
        screenFrom(saved, question.copy(options = listOf("Nightly", "Beta"))) { assertEquals(listOf("A. Nightly"), chosenLabels()) }
    }

    @Test
    fun theButtonIsWholeAtTheLargestTextInEveryLanguage() {
        for (tag in listOf("en", "de", "es", "fr", "ja", "ko", "pt-rBR", "ru", "zh")) {
            RuntimeEnvironment.setQualifiers("+$tag-w320dp-h891dp")
            RuntimeEnvironment.setFontScale(2f)
            val screen = Beta25TestScreen {
                // As wide as in the chat.
                GoatNativeTheme { Column(Modifier.padding(horizontal = 16.dp)) { GoatBotQuestionCard(entry, canAnswer = true, onAnswer = {}, onAnswerFreeform = {}) } }
            }
            try {
                assertTrue("$tag: ${screen.texts()}", screen.isWhole(send))
                if (tag != "en") assertFalse("$tag: ${screen.texts()}", "Something else" in screen.texts() || "Send answer" in screen.texts())
            } finally {
                screen.close()
            }
        }
    }

    /** In French the button of a form needs a second line on a small phone, and the button of one question on a very narrow card. */
    @Test
    fun aLongNameOfTheButtonTakesASecondLine() {
        RuntimeEnvironment.setQualifiers("+fr-w320dp-h891dp")
        RuntimeEnvironment.setFontScale(2f)
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry(), onUnregisteredRoute = {})
        val submit = RuntimeEnvironment.getApplication().getString(R.string.b23t_input_submit)
        val form = PendingUserInput("r", listOf(UserInputQuestion("a", "", "A", listOf(UserInputOption("1"))), UserInputQuestion("b", "", "B", listOf(UserInputOption("2")))))
        val screen = Beta25TestScreen {
            GoatNativeTheme {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                    Column(Modifier.verticalScroll(rememberScrollState()).padding(horizontal = 16.dp)) {
                        GoatBotQuestionForm("f", form, canAnswer = true, isSending = false, onAnswer = {})
                        Column(Modifier.width(260.dp)) { GoatBotQuestionCard(question, canAnswer = true, onAnswer = {}, onAnswerFreeform = {}) }
                    }
                }
            }
        }
        try {
            assertTrue("${screen.texts()}", screen.isWhole(submit))
            assertTrue("${screen.texts()}", screen.isWhole(send))
        } finally {
            screen.close()
        }
    }
}
