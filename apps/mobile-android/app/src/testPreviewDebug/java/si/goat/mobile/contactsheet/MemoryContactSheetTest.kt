package si.goat.mobile.contactsheet

import android.content.res.Resources
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.Composable
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import androidx.compose.foundation.layout.fillMaxSize
import java.io.File
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.junit.Test
import org.junit.runner.RunWith
import si.goat.mobile.features.library.BotNotes
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.library.GoatLibraryClient
import si.goat.mobile.features.library.GoatMemoryClient
import si.goat.mobile.features.library.LibraryPhoneCapabilities
import si.goat.mobile.features.library.MemoryDocument
import si.goat.mobile.features.library.MemoryFile
import si.goat.mobile.features.library.MemoryStatus
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.library.memory.MemoryBrowser
import si.goat.mobile.features.library.memory.LibraryScreen
import si.goat.mobile.features.library.memory.LibrarySearchState
import si.goat.mobile.features.library.memory.LibrarySegment
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.CompletableDeferred
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator

/** RN features/library/HostMemoryBrowser.tsx:270-687. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class MemoryContactSheetTest {
    private fun setMemoryContent(activity: ComponentActivity, dark: Boolean = false, content: @Composable () -> Unit) {
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        activity.setContent {
            GoatNativeTheme(darkTheme = dark, dynamicColor = false) {
                GoatNavigationHost(navigator) {
                    Surface(Modifier.fillMaxSize()) { content() }
                }
            }
        }
    }

    @Test fun rendersAndNavigatesMemoryInBothThemes() {
        for (dark in listOf(false, true)) {
            val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
            val client = PreviewGoatCoreClient()
            setMemoryContent(controller.get(), dark) {
                MemoryBrowser(client, "host-mac-lan", "Mac Studio", true, true, true, "", {}, {})
            }
            val ui = ComposeWindowDriver(); ui.settle(); ui.assertShows("4 memory files")
            capture(ui, "populated", dark)
            ui.assertShows("Remember the project context.")
            capture(ui, "bot-notes", dark)
            ui.click("people"); ui.assertShows("All memory · people"); capture(ui, "folder", dark)
            ui.click("Alice, people/alice.md"); ui.assertShows("people/alice.md"); capture(ui, "reader", dark)
            controller.get().onBackPressedDispatcher.onBackPressed(); ui.settle(); ui.assertShows("All memory · people")
            controller.get().onBackPressedDispatcher.onBackPressed(); ui.settle(); ui.assertShows("4 memory files")
            controller.pause().stop().destroy()
            val denied = Robolectric.buildActivity(ComponentActivity::class.java).setup()
            setMemoryContent(denied.get(), dark) {
                MemoryBrowser(client, "host-mac-lan", "Mac Studio", true, false, false, "", {}, {})
            }
            ui.settle(); ui.assertShows("Memory is managed on Mac Studio"); capture(ui, "denied", dark)
            denied.pause().stop().destroy()
        }
        retriesReadsAndDoesNotCallDisabledCapabilities()
        missingSeamShowsUnavailableAndBrowseFilesActs()
        listErrorCanBeRetried()
        libraryBrowseFilesSwitchesSegment()
        loadingAndOfflineStates()
    }
    private fun retriesReadsAndDoesNotCallDisabledCapabilities() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val fake = object : GoatMemoryClient {
            var calls = 0
            var reads = 0
            var noteCalls = 0
            override suspend fun memoryStatus(environmentId: String): MemoryStatus? = null
            override suspend fun memoryListFiles(environmentId: String): List<MemoryFile> { calls++; return listOf(MemoryFile("file.md", 1)) }
            override suspend fun memoryReadFile(environmentId: String, path: String): MemoryDocument {
                reads++
                if (reads == 1) error("Read failed")
                return MemoryDocument(path, "Recovered", 1)
            }
            override suspend fun listBotNotes(environmentId: String): BotNotes { noteCalls++; return BotNotes(emptyList()) }
        }
        setMemoryContent(controller.get()) {
            MemoryBrowser(fake, "machine", "Machine", true, true, false, "", {}, {})
        }
        val ui = ComposeWindowDriver(); ui.settle(); ui.assertShows("1 memory file"); ui.click("file.md"); ui.assertShows("Read failed")
        ui.click("Retry"); ui.assertShows("Recovered")
        org.junit.Assert.assertEquals(2, fake.reads)
        org.junit.Assert.assertEquals(0, fake.noteCalls)
        controller.pause().stop().destroy()
        val denied = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        setMemoryContent(denied.get()) {
            MemoryBrowser(fake, "machine", "Machine", true, false, false, "", {}, {})
        }
        ui.settle(); ui.assertShows("Memory is managed on Machine")
        org.junit.Assert.assertEquals(1, fake.calls)
        denied.pause().stop().destroy()
    }

    private fun missingSeamShowsUnavailableAndBrowseFilesActs() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        var browsed = false
        setMemoryContent(controller.get()) {
            MemoryBrowser(null, "machine", "Machine", true, null, false, "", { browsed = true }, {})
        }
        val ui = ComposeWindowDriver(); ui.settle(); ui.assertShows("Memory is managed on Machine")
        ui.click("Browse files")
        org.junit.Assert.assertTrue(browsed)
        controller.pause().stop().destroy()
    }

    private fun listErrorCanBeRetried() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val fake = object : GoatMemoryClient {
            var calls = 0
            override suspend fun memoryStatus(environmentId: String): MemoryStatus? = null
            override suspend fun memoryListFiles(environmentId: String): List<MemoryFile> {
                calls++
                if (calls == 1) error("Host busy")
                return emptyList()
            }
            override suspend fun memoryReadFile(environmentId: String, path: String) = MemoryDocument(path, "", 0)
            override suspend fun listBotNotes(environmentId: String) = BotNotes(emptyList())
        }
        try {
            setMemoryContent(controller.get()) {
                MemoryBrowser(fake, "machine", "Machine", true, true, false, "", {}, {})
            }
            val ui = ComposeWindowDriver(); ui.settle(); ui.assertShows("Host busy")
            ui.click("Retry"); ui.assertShows("No memory files yet")
            org.junit.Assert.assertEquals(2, fake.calls)
        } finally { controller.pause().stop().destroy() }
    }

    private fun libraryBrowseFilesSwitchesSegment() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val preview = PreviewGoatCoreClient()
        val client = object : GoatCoreClient by preview, GoatLibraryClient {
            override val libraryProjects = preview.libraryProjects
            override val libraryPhoneCapabilities = MutableStateFlow(mapOf(
                "host-mac-lan" to LibraryPhoneCapabilities(supportsHostMemory = false),
            ))
        }
        val search = LibrarySearchState()
        try {
            setMemoryContent(controller.get()) {
                LibraryScreen(client, search, onOpenPairing = {}, onOpenArtifact = { _, _, _, _ -> })
            }
            val ui = ComposeWindowDriver(); ui.settle()
            ui.assertShows("Memory is managed on Mac Studio")
            ui.click("Browse files")
            org.junit.Assert.assertEquals(LibrarySegment.FILES, search.segment)
            ui.assertShows("goat2")
        } finally { controller.pause().stop().destroy() }
    }

    private fun loadingAndOfflineStates() {
        val result = CompletableDeferred<List<MemoryFile>>()
        val client = object : GoatMemoryClient {
            var calls = 0
            override suspend fun memoryStatus(environmentId: String): MemoryStatus? = null
            override suspend fun memoryListFiles(environmentId: String): List<MemoryFile> { calls++; return result.await() }
            override suspend fun memoryReadFile(environmentId: String, path: String) = MemoryDocument(path, "", 0)
            override suspend fun listBotNotes(environmentId: String) = BotNotes(emptyList())
        }
        val loading = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            setMemoryContent(loading.get()) {
                MemoryBrowser(client, "machine", "Machine", true, true, false, "", {}, {})
            }
            val ui = ComposeWindowDriver(); ui.assertShows("Loading host memory...")
            result.complete(emptyList()); ui.assertShows("No memory files yet")
        } finally { loading.pause().stop().destroy() }
        val offline = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            setMemoryContent(offline.get()) {
                MemoryBrowser(client, "machine", "Machine", false, true, false, "", {}, {})
            }
            val ui = ComposeWindowDriver(); ui.settle(); ui.assertShows("Connect to Machine to browse memory")
            org.junit.Assert.assertEquals(1, client.calls)
        } finally { offline.pause().stop().destroy() }
    }

    private fun capture(ui: ComposeWindowDriver, name: String, dark: Boolean) {
        val metrics = Resources.getSystem().displayMetrics
        ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), File("build/outputs/library-memory/$name-${if (dark) "dark" else "light"}.png"))
    }
}
