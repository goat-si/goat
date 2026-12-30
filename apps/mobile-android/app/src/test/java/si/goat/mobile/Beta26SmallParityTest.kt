package si.goat.mobile

import android.content.Context
import androidx.compose.ui.platform.UriHandler
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.devtools.terminal.isTerminalLinkRefused
import si.goat.mobile.features.devtools.terminal.openTerminalLink
import si.goat.mobile.features.settings.LiveSettingsSuiteParsers
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskReadOnlyTrigger
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskRecord
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskSchedule
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskThreadMode
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskUpsertRequest
import si.goat.mobile.features.settings.scheduledtasks.SettingsScheduledTaskEditorViewModel
import si.goat.mobile.features.settings.scheduledtasks.TaskOperation
import si.goat.mobile.features.settings.scheduledtasks.canManageTasks
import si.goat.mobile.features.settings.scheduledtasks.permits
import si.goat.mobile.features.settings.scheduledtasks.withBot
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Beta .26: small differences to iOS in scheduled tasks, the Bots row and links in a terminal. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = android.app.Application::class)
class Beta26SmallParityTest {
    private val context: Context get() = ApplicationProvider.getApplicationContext()

    // ---- P3-I8, P3-I9: tasks with a trigger this app cannot edit ----

    private fun parsed(schedule: String?) = LiveSettingsSuiteParsers.parseScheduledTaskRecord(
        "env-studio",
        JSONObject().put("scheduledTaskId", "st").put("title", "T").put("prompt", "P").put("enabled", true).apply { schedule?.let { put("schedule", JSONObject(it)) } },
    )

    @Test
    fun aTaskWithAnotherTriggerKeepsItAndNeverGetsATime() {
        assertEquals(ScheduledTaskReadOnlyTrigger.AppEvent("github"), parsed("""{"type":"app_event","provider":"github"}""").readOnlyTrigger)
        for (unknown in listOf(parsed("""{"type":"moon_phase"}"""), parsed(null))) {
            assertEquals(ScheduledTaskReadOnlyTrigger.Unknown, unknown.readOnlyTrigger)
            assertFalse(unknown.schedule is ScheduledTaskSchedule.FixedTime)
        }
        assertNull(parsed("""{"type":"fixed_time","timeOfDay":"08:00"}""").readOnlyTrigger)
        assertNull(parsed("""{"type":"interval","everyMs":600000}""").readOnlyTrigger)
    }

    @Test
    fun suchATaskCanOnlyBePausedAndResumed() = runTest {
        val host = (PreviewSettingsSuiteService().loadSnapshot() as M4CResult.Success).value.environments.first { it.canManageTasks }
        val normal = parsed("""{"type":"interval","everyMs":600000}""").copy(environmentId = host.id)
        assertTrue(TaskOperation.entries.all { host.permits(normal, it) })
        for (trigger in listOf(ScheduledTaskReadOnlyTrigger.AppEvent("github"), ScheduledTaskReadOnlyTrigger.Unknown)) {
            assertEquals(listOf(TaskOperation.TOGGLE), TaskOperation.entries.filter { host.permits(normal.copy(readOnlyTrigger = trigger), it) })
        }
    }

    // ---- P3-I10: a new task for a bot ----

    private class Saving(private val real: PreviewSettingsSuiteService = PreviewSettingsSuiteService()) : SettingsSuiteService by real {
        val saved = mutableListOf<ScheduledTaskUpsertRequest>()
        override suspend fun upsertScheduledTask(environmentId: String, input: ScheduledTaskUpsertRequest): M4CResult<ScheduledTaskRecord> {
            saved += input
            return real.upsertScheduledTask(environmentId, input)
        }
    }

    @Test
    fun aNewTaskForABotRunsInTheBotsChat() = runTest(UnconfinedTestDispatcher()) {
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        try {
            val service = Saving()
            val editor = SettingsScheduledTaskEditorViewModel(service)
            editor.openNew()
            editor.updateDraft { withBot(it.copy(title = "Daily", prompt = "Look"), "goat-bot-session:atlas") }
            assertTrue(editor.uiState.value.canSave)
            editor.save()
            assertEquals("goat-bot-session:atlas", service.saved.single().threadId)

            editor.openNew()
            editor.updateDraft { withBot(withBot(it.copy(title = "Daily", prompt = "Look"), "goat-bot-session:atlas"), null) }
            assertEquals(ScheduledTaskThreadMode.NEW_THREAD, editor.uiState.value.draft?.threadMode)
            editor.save()
            assertNull(service.saved.last().threadId)
        } finally {
            Dispatchers.resetMain()
        }
    }

    // ---- P3-I3, P3-I5: links in a terminal ----

    private class Browser : UriHandler {
        val opened = mutableListOf<String>()
        override fun openUri(uri: String) { opened += uri }
    }

    private fun open(url: String, client: GoatCoreClient = PreviewGoatCoreClient(), computer: String? = "host-mac-lan"): Pair<String?, List<String>> {
        val browser = Browser()
        return openTerminalLink(url, client, computer, navigator = null, context, browser) to browser.opened
    }

    @Test
    fun aPairingLinkInATerminalDoesNotOpen() {
        for (url in listOf("https://goat.si/pair?code=abc", "http://goat.si/pair#token", "HTTPS://GOAT.SI/pair")) {
            assertTrue(url, isTerminalLinkRefused(url))
            val (notice, opened) = open(url)
            assertEquals(context.getString(R.string.b26_terminal_link_refused), notice)
            assertTrue(opened.isEmpty())
        }
        val page = "https://example.com/pair"
        assertEquals(null to listOf(page), open(page))
    }

    @Test
    fun localhostInATerminalIsTheTerminalsComputer() {
        class Paired(host: HostConnectionSummary, real: PreviewGoatCoreClient = PreviewGoatCoreClient()) :
            GoatCoreClient by real, si.goat.mobile.core.media.GoatRichContentHost {
            override val workspace = MutableStateFlow(real.workspace.value.copy(hosts = listOf(host)))
        }
        val lan = PreviewGoatCoreClient().workspace.value.hosts.first().copy(
            id = "mac", name = "Studio", routeKind = ConnectionRouteKind.DIRECT_LAN, endpointSummary = "192.168.0.7:41234",
        )
        assertEquals(null to listOf("http://192.168.0.7:5173/app"), open("http://localhost:5173/app", Paired(lan), "mac"))
        val relayed = Paired(lan.copy(routeKind = ConnectionRouteKind.PEN_RELAY))
        for (address in listOf("localhost:5173", "127.0.0.1:8080", "0.0.0.0:3000")) {
            val (notice, opened) = open("http://$address/", relayed, "mac")
            assertEquals(context.getString(R.string.b25_localhost_elsewhere, address, "Studio"), notice)
            assertTrue("never this phone", opened.isEmpty())
        }
        for (address in listOf("user@localhost:3000", "127.1:3000", "0:3000", "2130706433", "0x7f.0.0.1", "[::1]:80", "[::ffff:127.0.0.1]", "[::ffff:7f00:1]", "[0:0:0:0:0:ffff:127.0.0.1]", "[::]", "app.localhost", "/localhost:3000", "%6cocalhost")) {
            assertTrue(address, open("http://$address/x", relayed, "mac").second.isEmpty())
        }
        for (address in listOf("1270.example.com", "localhost.example.com", "10.0.0.1", "[2001:db8::1]")) {
            assertEquals(address, listOf("http://$address/x"), open("http://$address/x", relayed, "mac").second)
        }
    }
}
