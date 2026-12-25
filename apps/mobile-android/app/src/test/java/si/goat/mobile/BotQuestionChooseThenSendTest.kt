package si.goat.mobile

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.LocalSaveableStateRegistry
import androidx.compose.runtime.saveable.SaveableStateRegistry
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.setValue
import java.util.Locale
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
    private val send get() = RuntimeEnvironment.getApplication().getString(R.string.b23t_input_submit)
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
        assertFalse("on its way", isEnabled(send))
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
        assertFalse("its own button sends", has(send))
        type("Canary")
        click("Nightly")
        assertEquals(listOf("B. Nightly"), chosenLabels())
        assertFalse(has("Send answer"))
        click("Something else")
        assertEquals("the words are still there", "Canary", fieldText())
        click("Send answer")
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
    private fun screenFrom(saved: Map<String, List<Any?>>?, verify: Beta25TestScreen.() -> Unit): Map<String, List<Any?>> {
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
    fun theButtonReadsAsOnTheThreadCardInEveryLanguage() {
        for (tag in listOf("en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh")) {
            RuntimeEnvironment.setQualifiers("+" + if (tag == "pt-BR") "pt-rBR" else tag)
            card {
                assertTrue("$tag: ${texts()}", has(send))
                if (Locale.forLanguageTag(tag).language != "en") assertFalse("$tag: ${texts()}", "Something else" in texts())
            }
        }
    }
}
