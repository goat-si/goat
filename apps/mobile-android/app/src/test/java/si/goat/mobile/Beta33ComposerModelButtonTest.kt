package si.goat.mobile

import android.app.Application
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import java.util.Locale
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.components.GoatComposerCapsule
import si.goat.mobile.features.bots.chat.GoatBotComposerBar
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullUiState
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotLoadState
import si.goat.mobile.features.bots.chat.UnconfiguredGoatBotFullService
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ComposerCompactModelTrigger
import si.goat.mobile.features.threads.detail.ThreadComposerBar
import si.goat.mobile.features.threads.detail.ThreadUiState
import si.goat.mobile.features.threads.newtask.NewTaskDraftComposerBar
import si.goat.mobile.preview.PreviewGoatCoreClient

/** AND-B33-L2: the model button of a tall composer in a very narrow window, and what TalkBack reads for it in each language. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w400dp-h860dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class Beta33ComposerModelButtonTest {
    private val model = ComposerModelOption(
        id = "neon", label = "Gemini Neon", provider = "Antigravity", efforts = listOf("Low", "High"), modes = listOf("Standard", "Fast", "Plan"),
        providerInstanceId = "antigravity", providerDriver = "antigravity",
    )
    private val selection = ComposerSelection(modelId = "neon", modelLabel = "Gemini Neon", effort = "High", mode = "Standard", providerInstanceId = "antigravity")

    private val language = Locale.getDefault()

    @After
    fun tearDown() = Locale.setDefault(language)

    /** As on a phone, where the language of the app is also the default of the process. */
    private fun speak(language: String) {
        RuntimeEnvironment.setQualifiers("+$language")
        Locale.setDefault(Locale.forLanguageTag(language.replace("-r", "-")))
    }

    private fun composers(selection: ComposerSelection): Map<String, @Composable () -> Unit> = mapOf(
        "thread" to {
            ThreadComposerBar(
                state = ThreadUiState(threadId = "t-1", hasSnapshot = true, draftText = TALL, composerSelection = selection, availableModels = listOf(model)),
                onDraftChange = {}, onSend = {}, onStop = {}, onOpenModelPicker = {}, onRemoveAttachment = {},
            )
        },
        "bot" to {
            val snapshot = GoatBotFullSnapshot(
                botName = "GOAT Bot", machineName = "Mac Studio", isOnline = true, entries = emptyList(), routines = emptyList(),
                availableModels = listOf(model), selectedModel = selection,
            )
            GoatBotComposerBar(
                state = GoatBotFullUiState(loadState = GoatBotLoadState.Loaded(snapshot), composerText = TALL), botName = "GOAT Bot",
                viewModel = remember { GoatBotFullViewModel(UnconfiguredGoatBotFullService()) },
            )
        },
        "new task" to {
            NewTaskDraftComposerBar(
                requestId = "r-1", environmentId = "env-1", coreClient = PreviewGoatCoreClient(), text = TALL, attachments = emptyList(), submitting = false,
                connected = true, canSend = true, sendBlockedReason = null, selection = selection, model = model, hasModels = true, onTextChange = {},
                onAttachmentsAdded = { 0 }, onRemoveAttachment = {}, onOpenModelPicker = {}, onSend = {}, voiceTranscriber = null,
            )
        },
    )

    private fun screen(content: @Composable () -> Unit, verify: Beta33TouchScreen.() -> Unit) {
        val screen = Beta33TouchScreen(content = content)
        try { screen.verify() } finally { screen.close() }
    }

    /** 220 dp is the narrowest window Android gives an app in split screen. */
    @Test
    fun theNameStaysReadableInANarrowWindow() {
        for (selected in listOf(selection, selection.copy(mode = "Fast"), selection.copy(mode = "Persistent"))) {
            for ((name, composer) in composers(selected)) for (width in listOf(220, 240, 260, 280, 300, 320, 360)) {
                screen({ Box { Box(Modifier.width(width.dp)) { composer() } } }) {
                    val about = "$name, ${selected.mode}, $width dp"
                    val letters = drawnLetters("Gemini Neon")
                    assertTrue("$about: $letters letters", letters >= 4)
                    val button = boundsOf(descriptions().first { "Gemini Neon" in it })
                    val label = boundsOf("Gemini Neon")
                    assertTrue("$about: $label in $button", label.left >= button.left - 0.6f && label.right <= button.right + 0.6f)
                    assertTrue("$about: $button in the window", button.left >= 0f && button.right <= width)
                }
            }
        }
    }

    /** With the microphone beside it, which a phone with dictation has. The capsule is 24 dp narrower than its window. */
    @Test
    fun theNameKeepsItsRoomBesideTheMicrophone() {
        for (width in listOf(196, 216, 236, 256, 276, 296, 336)) screen({
            Box {
                Box(Modifier.width(width.dp)) {
                    GoatComposerCapsule(
                        leading = { Box(Modifier.size(48.dp)) }, field = {}, expanded = true,
                        action = { Box(Modifier.size(48.dp).semantics { contentDescription = "send" }) },
                        rail = {
                            ComposerCompactModelTrigger(selection, model, true, {}, Modifier.weight(1f, fill = false), expanded = true)
                            Box(Modifier.size(48.dp).semantics { contentDescription = "microphone" })
                        },
                    )
                }
            }
        }) {
            val letters = drawnLetters("Gemini Neon")
            assertTrue("$width dp: $letters letters", letters >= 4)
            val microphone = boundsOf("microphone")
            assertEquals("$width dp", 48f, microphone.width, 0.6f)
            assertTrue("$width dp: ${boundsOf("Gemini Neon")}, $microphone", boundsOf("Gemini Neon").right <= microphone.left + 0.6f)
            assertTrue("$width dp: $microphone", microphone.right <= boundsOf("send").left + 0.6f)
        }
    }

    @Test
    fun aLargeFontInANarrowWindowStillShowsTheBeginningOfTheName() {
        for ((name, composer) in composers(selection)) screen({
            CompositionLocalProvider(LocalDensity provides Density(LocalDensity.current.density, 1.5f)) { Box { Box(Modifier.width(280.dp)) { composer() } } }
        }) {
            val letters = drawnLetters("Gemini Neon")
            assertTrue("$name: $letters letters", letters >= 4)
        }
    }

    // ---- TalkBack ----

    private fun spoken(selection: ComposerSelection): String {
        var label = ""
        screen(composers(selection).getValue("thread")) {
            label = descriptions().single { description -> "Gemini Neon" in description }
        }
        return label
    }

    @Test
    fun talkBackReadsTheButtonInTheLanguageOfThePhone() {
        val seen = mutableMapOf<String, String>()
        for (language in LANGUAGES) {
            speak(language)
            for (selected in listOf(selection, selection.copy(mode = "Fast"), selection.copy(mode = "Ultrafast"), selection.copy(mode = "Persistent"), selection.copy(mode = "Plan"))) {
                val label = spoken(selected)
                assertTrue("$language names the model: $label", "Gemini Neon" in label)
                if (selected.mode != "Persistent") assertTrue("$language names the effort: $label", RuntimeEnvironment.getApplication().getString(R.string.model_picker_effort_high) in label)
                if (language != "en") for (word in ENGLISH - SAME_WORD[language].orEmpty()) {
                    assertFalse("$language, ${selected.mode} has the English '$word': $label", Regex("\\b$word\\b").containsMatchIn(label))
                }
                assertTrue("$language, ${selected.mode} is like ${seen[label]}: $label", seen.put(label, "$language, ${selected.mode}") == null)
            }
        }
        assertEquals(LANGUAGES.size * 5, seen.size)
    }

    @Test
    fun englishAndKoreanKeepTheirWords() {
        speak("en")
        assertEquals("Model Gemini Neon, Effort High. Change model and effort", spoken(selection))
        assertEquals("Model Gemini Neon, Fast, Effort High. Change model and effort", spoken(selection.copy(mode = "Fast")))
        speak("ko")
        assertEquals("모델 Gemini Neon, 추론 높음. 모델 및 추론 강도 변경", spoken(selection))
    }

    private companion object {
        const val TALL = "First line\nSecond line"
        val LANGUAGES = listOf("en", "de", "es", "fr", "ja", "ko", "pt-rBR", "ru", "zh")

        val ENGLISH = setOf("Model", "Effort", "High", "Change model", "Fast", "Ultrafast", "Persistent", "Mode")

        /** Words another language spells as English does. */
        val SAME_WORD = mapOf("fr" to setOf("Mode"), "de" to setOf("Persistent"))
    }
}
