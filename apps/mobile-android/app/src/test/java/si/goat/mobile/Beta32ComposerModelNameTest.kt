package si.goat.mobile

import android.app.Application
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.components.GoatComposerCapsule
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.bots.chat.GoatBotComposerBar
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullUiState
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotLoadState
import si.goat.mobile.features.bots.chat.UnconfiguredGoatBotFullService
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ComposerCompactModelTrigger
import si.goat.mobile.features.threads.detail.ThreadComposerBar
import si.goat.mobile.features.threads.detail.ThreadUiState
import si.goat.mobile.features.threads.newtask.NewTaskDraftComposerBar
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

/**
 * AND-B32-L1: with one line the model button of the three composers is the provider's mark. With more it also names the model and its
 * effort. The provider is never written, because its mark says it.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w400dp-h860dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class Beta32ComposerModelNameTest {
    private val model = ComposerModelOption(
        id = "neon", label = "Gemini Neon", provider = "work", efforts = listOf("Low", "High"), modes = listOf("Standard", "Fast"),
        providerInstanceId = "work", providerDriver = "antigravity", providerAccentColor = "#D9480F", providerHasSiblings = true,
    )
    private val selection = ComposerSelection(modelId = "neon", modelLabel = "Gemini Neon", effort = "High", mode = "Standard", providerInstanceId = "work")

    /** The only account of its provider, so TalkBack does not say an account either. */
    private val single = model.copy(provider = "Antigravity", providerInstanceId = "antigravity", providerAccentColor = null, providerHasSiblings = false)

    private inner class Composers(private val model: ComposerModelOption, private val selection: ComposerSelection) {
        @Composable
        fun Thread(draft: String) = ThreadComposerBar(
            state = ThreadUiState(threadId = "t-1", hasSnapshot = true, draftText = draft, composerSelection = selection, availableModels = listOf(model)),
            onDraftChange = {}, onSend = {}, onStop = {}, onOpenModelPicker = {}, onRemoveAttachment = {},
        )

        @Composable
        fun Bot(draft: String) {
            val snapshot = GoatBotFullSnapshot(
                botName = "GOAT Bot", machineName = "Mac Studio", isOnline = true, entries = emptyList(), routines = emptyList(),
                availableModels = listOf(model), selectedModel = selection,
            )
            GoatBotComposerBar(
                state = GoatBotFullUiState(loadState = GoatBotLoadState.Loaded(snapshot), composerText = draft), botName = "GOAT Bot",
                viewModel = remember { GoatBotFullViewModel(UnconfiguredGoatBotFullService()) },
            )
        }

        @Composable
        fun NewTask(draft: String) = NewTaskDraftComposerBar(
            requestId = "r-1", environmentId = "env-1", coreClient = PreviewGoatCoreClient(), text = draft, attachments = emptyList(), submitting = false,
            connected = true, canSend = true, sendBlockedReason = null, selection = selection, model = model, hasModels = true, onTextChange = {},
            onAttachmentsAdded = { 0 }, onRemoveAttachment = {}, onOpenModelPicker = {}, onSend = {}, voiceTranscriber = null,
        )

        val all: Map<String, @Composable (String) -> Unit> = mapOf("thread" to { Thread(it) }, "bot" to { Bot(it) }, "new task" to { NewTask(it) })
    }

    private val shared get() = Composers(model, selection)

    private fun screen(dark: Boolean = false, content: @Composable () -> Unit): Beta25TestScreen {
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        return Beta25TestScreen { CompositionLocalProvider(LocalGoatNavigator provides navigator) { GoatNativeTheme(darkTheme = dark, content = content) } }
    }

    /** What the button writes: every text on screen that names a model, an effort, an account or a provider. */
    private fun Beta25TestScreen.written() = texts().filter { text -> listOf("Gemini", "High", "work", "Antigravity").any { it in text } }

    private fun eachComposer(drafts: List<String>, check: Beta25TestScreen.(about: String) -> Unit) {
        val single = Composers(single, selection.copy(providerInstanceId = "antigravity"))
        for ((account, composers, spoken) in listOf(Triple("several accounts", shared, SPOKEN), Triple("one account", single, SPOKEN_SINGLE))) {
            for ((name, composer) in composers.all) for (draft in drafts) {
                val screen = screen { composer(draft) }
                try {
                    val about = "$name, $account, ${draft.take(12)}: ${screen.texts()}"
                    assertTrue("$about is named for TalkBack", screen.has(spoken))
                    val (width, height) = screen.sizeOf(spoken)
                    assertTrue("$about is $width x $height", width >= 48f && height >= 48f)
                    screen.check(about)
                } finally {
                    screen.close()
                }
            }
        }
    }

    @Test
    fun oneLineShowsTheMarkAlone() = eachComposer(listOf("", "One line")) { about ->
        assertEquals(about, emptyList<String>(), written())
    }

    @Test
    fun severalLinesNameTheModelAndItsEffortAndNeverTheProvider() = eachComposer(listOf("First line\nSecond line", "First\nSecond\nThird")) { about ->
        assertEquals(about, listOf("Gemini Neon", "High"), written())
    }

    @Test
    fun aLineThatWrapsCountsAsSeveral() = eachComposer(listOf(WRAPPED)) { about ->
        assertEquals(about, listOf("Gemini Neon", "High"), written())
    }

    @Test
    fun aMessageThatFitsOnOneLineAgainShowsTheMarkAgain() {
        val link = "See [Foo.kt](app/src/main/java/si/goat/mobile/features/threads/detail/Foo.kt)"
        val steps = listOf(
            "Hi" to false, "Hi\n" to true, "Hi" to false, WRAPPED to true, "Short" to false, "$link $WRAPPED" to true, link to false,
            "" to false, "A new message" to false, WRAPPED.repeat(6) to true, "" to false,
        )
        for ((name, composer) in shared.all) {
            var draft by mutableStateOf("")
            val screen = screen { composer(draft) }
            try {
                for ((next, tall) in steps) {
                    draft = next
                    screen.settle()
                    assertEquals("$name: ${next.take(30)}", if (tall) listOf("Gemini Neon", "High") else emptyList(), screen.written())
                }
            } finally {
                screen.close()
            }
        }
    }

    @Test
    fun aLineThatFitsAfterTheFontGetsSmallerShowsTheMarkAgain() {
        for ((name, composer) in shared.all) {
            var fontScale by mutableStateOf(1f)
            val screen = screen {
                CompositionLocalProvider(LocalDensity provides Density(LocalDensity.current.density, fontScale)) { composer("A line that only just fits") }
            }
            try {
                for (scale in listOf(1f, 2f, 1f)) {
                    fontScale = scale
                    screen.settle()
                    assertEquals("$name at $scale", if (scale == 2f) listOf("Gemini Neon", "High") else emptyList(), screen.written())
                }
            } finally {
                screen.close()
            }
        }
    }

    /** As when the list beside a thread hides: the composer gets wider and the screen does not. */
    @Test
    fun aComposerThatGetsWiderWhileItIsTallShowsTheMarkAgain() {
        for ((name, composer) in shared.all) {
            var width by mutableStateOf(390.dp)
            val screen = screen { Box { Box(Modifier.width(width)) { composer("A line that only just fits") } } }
            try {
                for (next in listOf(390.dp, 250.dp, 390.dp, 260.dp, 250.dp, 380.dp)) {
                    width = next
                    screen.settle()
                    assertEquals("$name at $next", if (next < 300.dp) listOf("Gemini Neon", "High") else emptyList(), screen.written())
                }
            } finally {
                screen.close()
            }
        }
    }

    @Test
    fun aPhotoOpensTheTallComposerAndAnotherThreadHasItsOwnText() {
        val photo = ComposerAttachment("a-1", "photo.png", AttachmentKind.IMAGE, "1 MB")
        var state by mutableStateOf(ThreadUiState(threadId = "t-1", hasSnapshot = true, composerSelection = selection, availableModels = listOf(model)))
        val screen = screen { ThreadComposerBar(state, onDraftChange = {}, onSend = {}, onStop = {}, onOpenModelPicker = {}, onRemoveAttachment = {}) }
        try {
            val steps = listOf(
                state.copy(draftText = "One line") to false,
                state.copy(draftText = "One line", attachments = listOf(photo)) to true,
                state.copy(draftText = "One line") to false,
                state.copy(threadId = "t-2", draftText = WRAPPED) to true,
                state.copy(threadId = "t-3", draftText = "One line") to false,
                state.copy(threadId = "t-2", draftText = WRAPPED, attachments = listOf(photo)) to true,
                state.copy(threadId = "t-2", draftText = WRAPPED) to true,
            )
            for ((next, tall) in steps) {
                state = next
                screen.settle()
                assertEquals("${next.threadId}, ${next.draftText}, ${next.attachments.size}", if (tall) listOf("Gemini Neon", "High") else emptyList(), screen.written())
            }
        } finally {
            screen.close()
        }
    }

    @Test
    fun aLongNameGivesWayToItsEffortAndToTheMicrophoneAndALargeFontShowsTheNameAlone() {
        val long = selection.copy(modelLabel = "GPT-6.3 Astra with a very long name", effort = "Extra High")
        for (fontScale in listOf(1f, 2f)) {
            val screen = screen {
                CompositionLocalProvider(LocalDensity provides Density(LocalDensity.current.density, fontScale)) {
                    // The outer box takes the size of the screen, so the inner one keeps its own.
                    Box {
                        Box(Modifier.width(320.dp)) {
                            GoatComposerCapsule(
                                leading = { Box(Modifier.size(48.dp)) }, field = {}, expanded = true,
                                action = { Box(Modifier.size(48.dp).semantics { contentDescription = "send" }) },
                                rail = {
                                    ComposerCompactModelTrigger(long, model, true, {}, Modifier.weight(1f, fill = false), expanded = true)
                                    Box(Modifier.size(48.dp).semantics { contentDescription = "microphone" })
                                },
                            )
                        }
                    }
                }
            }
            try {
                val name = screen.boundsOf(long.modelLabel)
                val microphone = screen.boundsOf("microphone")
                assertTrue(screen.isDrawn(long.modelLabel))
                if (fontScale == 1f) {
                    val effort = screen.boundsOf("Extra High")
                    assertTrue("$name, $effort", name.width >= 40f && effort.width >= 50f && name.right <= effort.left && effort.right <= microphone.left)
                } else {
                    assertFalse("half an effort says nothing", screen.isDrawn("Extra High"))
                    assertTrue("$name", name.width >= 80f)
                }
                assertTrue("font $fontScale: one line", name.height <= 28f * fontScale)
                assertEquals("font $fontScale: the capsule ends at 320dp", 320f, screen.boundsOf("send").right, 0.6f)
                assertEquals("font $fontScale", 48f, microphone.width, 0.6f)
                assertTrue("font $fontScale: $name, $microphone", name.right <= microphone.left && microphone.right <= screen.boundsOf("send").left + 0.6f)
                screen.save("long-name-font-$fontScale")
            } finally {
                screen.close()
            }
        }
    }

    @Test
    fun persistentStandsForTheEffortAndNoModelAsksForOne() {
        fun written(selection: ComposerSelection): List<String> {
            val screen = screen { ComposerCompactModelTrigger(selection, model, enabled = false, onClick = {}, expanded = true) }
            return try { screen.texts() } finally { screen.close() }
        }
        assertEquals(listOf("Gemini Neon"), written(selection.copy(mode = "Persistent")))
        assertEquals("a model without efforts", listOf("Gemini Neon"), written(selection.copy(effort = "")))
        RuntimeEnvironment.setQualifiers("+ko")
        assertEquals(listOf("모델 선택"), written(ComposerSelection()))
    }

    @Test
    fun rendersTheComposersInLightAndDark() {
        assumeTrue("set AND_B31_RENDER_DIR to write the renders", !System.getenv("AND_B31_RENDER_DIR").isNullOrBlank())
        val drafts = listOf("One line", "First line\nSecond line\nThird line")
        for (dark in listOf(false, true)) {
            val screen = screen(dark) {
                Column(Modifier.fillMaxSize().background(GoatTheme.colors.screen).padding(top = 24.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    for (composer in shared.all.values) for (draft in drafts) composer(draft)
                }
            }
            try { screen.save("composers-" + if (dark) "dark" else "light") } finally { screen.close() }
        }
    }

    private companion object {
        const val SPOKEN = "Model Gemini Neon, work, Effort High. Change model and effort"
        const val SPOKEN_SINGLE = "Model Gemini Neon, Effort High. Change model and effort"
        const val WRAPPED = "A message without a new line that is too long for the one line of a small composer"
    }
}
