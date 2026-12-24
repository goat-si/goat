package si.goat.mobile

import android.app.Application
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.bots.chat.GoatBotComposerBar
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullUiState
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotLoadState
import si.goat.mobile.features.bots.chat.UnconfiguredGoatBotFullService
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ThreadComposerBar
import si.goat.mobile.features.threads.detail.ThreadUiState
import si.goat.mobile.features.threads.newtask.NewTaskDraftComposerBar
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

/** AND-B31-L1: the model button is the provider's mark in every composer, however many lines the message has. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class)
class Beta31ComposerLogoTest {
    private val model = ComposerModelOption(
        id = "neon", label = "Gemini Neon", provider = "work", efforts = listOf("Low", "High"), modes = listOf("Standard", "Fast"),
        providerInstanceId = "work", providerDriver = "antigravity", providerAccentColor = "#D9480F", providerHasSiblings = true,
    )
    private val selection = ComposerSelection(modelId = "neon", modelLabel = "Gemini Neon", effort = "High", mode = "Standard", providerInstanceId = "work")

    @Composable
    private fun ThreadComposer(draft: String) = ThreadComposerBar(
        state = ThreadUiState(threadId = "t-1", hasSnapshot = true, draftText = draft, composerSelection = selection, availableModels = listOf(model)),
        onDraftChange = {}, onSend = {}, onStop = {}, onOpenModelPicker = {}, onRemoveAttachment = {},
    )

    @Composable
    private fun BotComposer(draft: String) {
        val snapshot = GoatBotFullSnapshot(
            botName = "GOAT Bot", machineName = "Mac Studio", isOnline = true, entries = emptyList(), routines = emptyList(),
            availableModels = listOf(model), selectedModel = selection,
        )
        GoatBotComposerBar(
            state = GoatBotFullUiState(loadState = GoatBotLoadState.Loaded(snapshot), composerText = draft), botName = "GOAT Bot",
            viewModel = GoatBotFullViewModel(UnconfiguredGoatBotFullService()),
        )
    }

    @Composable
    private fun NewTaskComposer(draft: String) = NewTaskDraftComposerBar(
        requestId = "r-1", environmentId = "env-1", coreClient = PreviewGoatCoreClient(), text = draft, attachments = emptyList(), submitting = false,
        connected = true, canSend = true, sendBlockedReason = null, selection = selection, model = model, hasModels = true, onTextChange = {},
        onAttachmentsAdded = { 0 }, onRemoveAttachment = {}, onOpenModelPicker = {}, onSend = {}, voiceTranscriber = null,
    )

    private val composers: Map<String, @Composable (String) -> Unit> = mapOf(
        "thread" to { ThreadComposer(it) }, "bot" to { BotComposer(it) }, "new task" to { NewTaskComposer(it) },
    )

    @Test
    fun theModelButtonStaysAMarkWhenTheMessageHasSeveralLines() {
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        for ((name, composer) in composers) for (draft in listOf("", "One line", "First line\nSecond line\nThird line")) {
            val screen = Beta25TestScreen {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) { GoatNativeTheme { composer(draft) } }
            }
            try {
                val about = "$name, ${draft.lines().size} lines: ${screen.texts()}"
                assertTrue("$about names the model for TalkBack", screen.has(SPOKEN))
                assertEquals("$about writes no model name", emptyList<String>(), screen.texts().filter { "Gemini" in it || it == "High" })
                val (width, height) = screen.sizeOf(SPOKEN)
                assertTrue("$about is $width x $height", width >= 48f && height >= 48f)
            } finally {
                screen.close()
            }
        }
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(sdk = [34], application = Application::class, qualifiers = "w400dp-h860dp-xhdpi")
    fun rendersTheComposersInLightAndDark() {
        assumeTrue("set AND_B31_RENDER_DIR to write the renders", !System.getenv("AND_B31_RENDER_DIR").isNullOrBlank())
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        for (dark in listOf(false, true)) {
            val screen = Beta25TestScreen {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                    GoatNativeTheme(darkTheme = dark) {
                        Column(Modifier.fillMaxSize().background(GoatTheme.colors.screen).padding(top = 24.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                            for (composer in composers.values) for (draft in listOf("One line", "First line\nSecond line\nThird line")) composer(draft)
                        }
                    }
                }
            }
            try { screen.save("composers-" + if (dark) "dark" else "light") } finally { screen.close() }
        }
    }

    private companion object {
        const val SPOKEN = "Model Gemini Neon, work, Effort High. Change model and effort"
    }
}
