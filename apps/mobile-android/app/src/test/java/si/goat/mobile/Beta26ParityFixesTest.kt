package si.goat.mobile

import androidx.compose.runtime.mutableStateOf
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.Beta26Computer.Companion.ENV
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsGoatBotPrefs
import si.goat.mobile.features.settings.bot.BotProfileEditorSheet
import si.goat.mobile.features.settings.bot.ConnectorDetails
import si.goat.mobile.features.settings.bot.ConnectorDetailsController
import si.goat.mobile.features.settings.bot.ConnectorDetailsSection
import si.goat.mobile.features.settings.bot.botProfilePatch
import si.goat.mobile.features.settings.bot.mainBotWorkMachines
import si.goat.mobile.features.settings.mainBotDraftImpl
import si.goat.mobile.features.settings.saveMainBotImpl
import si.goat.mobile.features.threads.list.ThreadHostAccessStore
import si.goat.mobile.features.threads.list.ThreadsEmptyStateKind
import si.goat.mobile.features.threads.list.ThreadsUiState
import si.goat.mobile.features.threads.list.deriveThreadsEmptyState
import si.goat.mobile.features.threads.list.withHostProtocol

/** Beta .26, P3-I7, P3-I11 and P3-I12 of AUDIT_BLANK_FLASH_AND_PARITY. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "en")
class Beta26ParityFixesTest {
    private var openUi: Beta26Ui? = null

    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
        ThreadHostAccessStore.clearForTesting()
    }

    @After
    fun tearDown() {
        openUi?.close()
        ThreadHostAccessStore.clearForTesting()
        Dispatchers.resetMain()
    }

    // ---- P3-I7 ----

    private fun shown(): Pair<ThreadsUiState, ThreadsEmptyStateKind> {
        val state = ThreadsUiState(connectionState = CoreConnectionState.Connected(ENV, "Mac Studio", "Relay"), hasLoadedShellSnapshot = true)
            .withHostProtocol(ThreadHostAccessStore.snapshot.value)
        return state to deriveThreadsEmptyState(state.toCatalogEmptyInput(), projectCount = 0).kind
    }

    @Test
    fun i7_aProtocolMismatchSaysWhichSideToUpdate() = runTest {
        val pc = Beta26Computer.start(this) { put("protocolVersion", 3).put("minProtocolVersion", 2) }
        val (state, kind) = shown()
        assertTrue(state.isClientUnsupported)
        assertEquals(ThreadsEmptyStateKind.CLIENT_NOT_SUPPORTED, kind)
        assertEquals("This app is the older side", false, state.isHostOutdated)
        pc.hello { put("protocolVersion", 0).put("minProtocolVersion", 0) }
        assertEquals("The computer is the older side", true to true, shown().first.let { it.isClientUnsupported to it.isHostOutdated })
    }

    @Test
    fun i7_versionsThatOverlapOrAreNotNamedAreFine() = runTest {
        val pc = Beta26Computer.start(this) { put("protocolVersion", 2).put("minProtocolVersion", 1) }
        assertFalse(shown().first.isClientUnsupported)
        pc.hello()
        assertFalse(shown().first.isClientUnsupported)
        pc.hello { put("protocolVersion", 2) }
        assertFalse(shown().first.isClientUnsupported)
        assertEquals(ThreadsEmptyStateKind.NO_PROJECTS_FOUND, shown().second)
    }

    // ---- P3-I11 ----

    private val Beta26Computer.settings get() = client.settingsSuite as LiveSettingsSuiteService

    @Test
    fun i11_theMainBotsWorkMachineIsSetAndCleared() = runTest {
        val pc = Beta26Computer.start(this)
        val service = pc.settings
        val prefs = SettingsGoatBotPrefs()
        val none = service.mainBotDraftImpl(ENV, prefs)
        assertNull(none.workMachineId)
        val set = botProfilePatch(none, none.copy(workMachineId = "node-macmini"))
        assertEquals("node-macmini", set.getString("defaultWorkMachineId"))
        pc.showBot { put("defaultWorkMachineId", "node-macmini") }
        val saved = service.mainBotDraftImpl(ENV, prefs)
        assertEquals("node-macmini", saved.workMachineId)
        val cleared = botProfilePatch(saved, saved.copy(workMachineId = null))
        assertTrue(cleared.has("defaultWorkMachineId") && cleared.isNull("defaultWorkMachineId"))
        assertFalse("An untouched one is not sent", botProfilePatch(saved, saved.copy(name = "Ada")).has("defaultWorkMachineId"))

        pc.answers["update_bot"] = { JSONObject().put("bot", pc.bot()).toString() }
        assertTrue("The bot that comes back has none", answered(pc) { service.saveMainBotImpl(ENV, cleared) } is M4CResult.Success)
        assertTrue("An older computer ignores it", answered(pc) { service.saveMainBotImpl(ENV, set) } is M4CResult.Failure)
        assertEquals("node-macmini", pc.sent("update_bot").last().getString("defaultWorkMachineId"))
    }

    @Test
    fun i11_theEditorOffersTheMachines() = runTest {
        val pc = Beta26Computer.start(this)
        pc.hostStatus { put("executionMachineDefaults", true) }
        val saved = pc.settings.mainBotDraftImpl(ENV, SettingsGoatBotPrefs(mainBotName = "GOAT"))
        val patches = ArrayList<JSONObject>()
        val machines = pc.settings.mainBotWorkMachines(ENV)
        assertEquals(listOf("macmini"), machines?.map { it.name }?.filter { it == "macmini" })
        val ui = Beta26Ui {
            BotProfileEditorSheet(saved, ENV, null, onDismiss = {}, workMachines = machines) { patch -> patches += patch; M4CResult.Success(Unit) }
        }.also { openUi = it }
        assertTrue("${ui.texts()}", ui.has("Default work machine"))
        ui.click("macmini")
        ui.click("Save")
        assertEquals(Beta26Computer.REMOTE, patches.single().getString("defaultWorkMachineId"))
        pc.hostStatus { }
        assertNull("An older computer does not keep one", pc.settings.mainBotWorkMachines(ENV))
    }

    // ---- P3-I12 ----

    private fun Beta26Computer.connectorSays(instructions: String) {
        http["/api/connectors/snapshot"] = {
            200 to JSONObject().put("connectors", JSONArray().put(JSONObject().put("id", "linear").put("displayName", "Linear").put("customInstructions", instructions))).toString()
        }
        http["/api/connectors/update"] = { 200 to "{}" }
    }

    @Test
    fun i12_instructionsChangedElsewhereAreNotReplacedUnseen() = runTest {
        val pc = Beta26Computer.start(this)
        pc.connectorSays("Changed on the desktop")
        val controller = ConnectorDetailsController(pc.settings, ENV, CoroutineScope(UnconfinedTestDispatcher(testScheduler))) {}
        controller.saveInstructions("linear", "Mine", seen = "Old")
        pc.pump()
        assertEquals("Nothing is sent", emptyList<Any>(), pc.posts.filter { it.first == "/api/connectors/update" })
        assertEquals("Changed on the desktop", controller.newerInstructions["linear"])
        controller.saveInstructions("linear", "Mine", seen = "Changed on the desktop")
        pc.await("the save") { !controller.busy }
        assertEquals("The person has seen it", "Mine", pc.posts.single { it.first == "/api/connectors/update" }.second.getString("customInstructions"))
        assertNull(controller.newerInstructions["linear"])
    }

    @Test
    fun i12_nothingIsSentWhenTheSavedTextCannotBeRead() = runTest {
        val pc = Beta26Computer.start(this)
        pc.http["/api/connectors/snapshot"] = { 503 to "{}" }
        val controller = ConnectorDetailsController(pc.settings, ENV, CoroutineScope(UnconfinedTestDispatcher(testScheduler))) {}
        controller.saveInstructions("linear", "Mine", seen = "Old")
        pc.pump()
        assertEquals(emptyList<Any>(), pc.posts)
        assertTrue(controller.errors.isNotEmpty())
        assertFalse(controller.busy)
    }

    @Test
    fun i12_aRefreshKeepsTheTextBeingTyped() = runTest {
        val pc = Beta26Computer.start(this)
        pc.connectorSays("Changed on the desktop")
        val details = mutableStateOf(ConnectorDetails(instructions = mapOf("linear" to "Old")))
        val controller = ConnectorDetailsController(pc.settings, ENV, CoroutineScope(Dispatchers.Main.immediate)) {}
        val ui = Beta26Ui { ConnectorDetailsSection("linear", details.value, controller) }.also { openUi = it }
        ui.click("Custom instructions")
        ui.type("Custom instructions", "Mine")
        details.value = ConnectorDetails(instructions = mapOf("linear" to "Changed on the desktop"))
        ui.settle()
        assertTrue("${ui.texts()}", ui.has("Mine"))
        ui.click("Save instructions")
        pc.pump()
        ui.settle()
        assertEquals("The first save only shows the other text", emptyList<Any>(), pc.posts)
        assertTrue("${ui.texts()}", ui.has("Changed on the desktop"))
        ui.click("Save instructions")
        pc.await("the save") { !controller.busy }
        ui.settle()
        assertEquals("Mine", pc.posts.single().second.getString("customInstructions"))
        assertFalse("The notice goes away", ui.has("Save again to replace"))
    }

    @Test
    fun i12_anUntouchedFieldFollowsTheComputer() = runTest {
        val pc = Beta26Computer.start(this)
        val details = mutableStateOf(ConnectorDetails(instructions = mapOf("linear" to "Old")))
        val controller = ConnectorDetailsController(pc.settings, ENV, CoroutineScope(Dispatchers.Main.immediate)) {}
        val ui = Beta26Ui { ConnectorDetailsSection("linear", details.value, controller) }.also { openUi = it }
        ui.click("Custom instructions")
        details.value = ConnectorDetails(instructions = mapOf("linear" to "New"))
        ui.settle()
        assertTrue("${ui.texts()}", ui.has("New"))
        assertFalse(ui.canClick("Save instructions"))
    }

    /** Runs a call that waits for the computer, and lets the computer answer. */
    private suspend fun <T> TestScope.answered(pc: Beta26Computer, call: suspend () -> T): T {
        val result = async(UnconfinedTestDispatcher(testScheduler)) { call() }
        pc.pump()
        return result.await()
    }
}
