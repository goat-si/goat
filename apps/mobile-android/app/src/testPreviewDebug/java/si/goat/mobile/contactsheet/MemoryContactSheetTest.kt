package si.goat.mobile.contactsheet

import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.Composable
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import androidx.compose.foundation.layout.fillMaxSize
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.junit.Test
import org.junit.runner.RunWith
import si.goat.mobile.features.library.BotNotes
import si.goat.mobile.features.library.GoatMemoryClient
import si.goat.mobile.features.library.MemoryDocument
import si.goat.mobile.features.library.MemoryFile
import si.goat.mobile.features.library.MemoryStatus
import si.goat.mobile.features.library.memory.MemoryBrowser
import kotlinx.coroutines.CompletableDeferred
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator

/** The memory browser asks only for what a computer allows, retries failed reads, and waits while it is offline. */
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
        retriesReadsAndDoesNotCallDisabledCapabilities()
        listErrorCanBeRetried()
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
}
