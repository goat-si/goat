package si.goat.mobile.gallery

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import java.io.File
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.assumeRustLibrary
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ComposerContextWire
import si.goat.mobile.features.threads.detail.ComposerContextWireRecord
import si.goat.mobile.features.threads.detail.ComposerDesktopTargets
import si.goat.mobile.features.threads.detail.DesktopTarget
import si.goat.mobile.features.threads.detail.ThreadComposerBar
import si.goat.mobile.features.threads.detail.ThreadUiState
import si.goat.mobile.features.threads.newtask.NewTaskDraftComposerBar
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.threadWire

/** Writes build/outputs/composer-references: the two composers with references as their menus put them in, light and dark. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w400dp-h860dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ComposerReferencesGalleryTest {
    private val host = ComponentHost()
    private val model = ComposerModelOption(
        id = "neon", label = "Gemini Neon", provider = "Antigravity", efforts = listOf("Low", "High"), modes = listOf("Standard"),
        providerInstanceId = "antigravity", providerDriver = "antigravity",
    )
    private val selection = ComposerSelection(modelId = "neon", modelLabel = "Gemini Neon", effort = "High", mode = "Standard", providerInstanceId = "antigravity")

    @After
    fun tearDown() = host.close()

    private fun write(name: String, content: @Composable () -> Unit) {
        for (look in listOf("light", "dark")) {
            host.show(darkTheme = look == "dark") {
                val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
                CompositionLocalProvider(LocalGoatNavigator provides navigator) { Box(Modifier.padding(vertical = 12.dp)) { content() } }
            }
            ComponentHost.writePng(host.renderContent(), File("build/outputs/composer-references/android-composer-$name-$look.png"))
        }
    }

    @Test
    fun composersShowPickedReferencesByName() {
        assumeRustLibrary()
        val targets = ComposerDesktopTargets.mentions(listOf(DesktopTarget("com.apple.Safari", "Safari", emptyList(), listOf("42" to "Release notes"))))
        val fix = ComposerContextWire.link(ComposerContextWireRecord.Thread("thr_9", "thr-9", "Fix the login page"))
        val draft = "Compare " + targets.suggestions.joinToString("and ") { it.insertText } + "\nwith " + fix + "in [@Browser](capability:browser)"
        assertEquals(3, threadWire(draft, targets.records.values.toList()).contextRecords.length())
        write("thread") {
            ThreadComposerBar(
                state = ThreadUiState(threadId = "t-1", hasSnapshot = true, draftText = draft, composerSelection = selection, availableModels = listOf(model)),
                onDraftChange = {}, onSend = {}, onStop = {}, onOpenModelPicker = {}, onRemoveAttachment = {},
            )
        }
        write("new-task") {
            NewTaskDraftComposerBar(
                requestId = "r-1", environmentId = "env-1", coreClient = PreviewGoatCoreClient(), text = "Open @Safari and @browser\nand finish " + fix,
                attachments = emptyList(), submitting = false, connected = true, canSend = true, sendBlockedReason = null, selection = selection, model = model,
                hasModels = true, onTextChange = {}, onAttachmentsAdded = { 0 }, onRemoveAttachment = {}, onOpenModelPicker = {}, onSend = {}, voiceTranscriber = null,
            )
        }
    }
}
