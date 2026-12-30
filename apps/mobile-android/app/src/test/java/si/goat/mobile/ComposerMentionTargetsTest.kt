package si.goat.mobile

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeFalse
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.RustComposerSendPath
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.bots.chat.GoatBotComposerTarget
import si.goat.mobile.features.bots.chat.prepareBotSend
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.liveview.overlay.Wave11FBrowserTab
import si.goat.mobile.features.settings.GlobalSkillsInventoryResult
import si.goat.mobile.features.settings.LiveSettingsSuiteParsers
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.UnconfiguredSettingsSuiteService
import si.goat.mobile.features.settings.parseGlobalSkills
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.composer.MentionPicksStore
import si.goat.mobile.features.threads.detail.ComposerContextWire
import si.goat.mobile.features.threads.detail.ComposerContextWireRecord
import si.goat.mobile.features.threads.detail.ComposerDesktopTargets
import si.goat.mobile.features.threads.detail.ComposerMachineRef
import si.goat.mobile.features.threads.detail.ComposerPopoverRow
import si.goat.mobile.features.threads.detail.PreparedComposerWirePayload
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.features.usage.ProviderSlashCommandParser
import si.goat.mobile.preview.PreviewGoatCoreClient

/** What a mentioned app window or open tab sends to the computer, and what the phone reads about a skill. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class ComposerMentionTargetsTest {
    private val desktop = """
        {"desktopApps":{"apps":[
          {"id":"com.apple.Safari","name":"Safari","bundleId":"com.apple.Safari","aliases":["browser"],
           "windows":[{"windowId":42,"title":"Release notes"},{"windowId":43,"title":""}]},
          {"id":"com.apple.Notes","name":"Notes","bundleId":"com.apple.Notes","windows":[]}
        ]}}
    """.trimIndent()
    private val skills = """
        {"globalSkills":{"skills":[
          {"name":"lint","scope":"codex","source":"codex","harnessId":"codex","enabled":true,"userInvocable":true,
           "alsoIn":["claude"],"alsoInHarnesses":["claude"],"pluginName":"codexclaw","aliases":["tidy"],"displayName":"Lint it"}
        ]}}
    """.trimIndent()

    @Before
    fun setUp() {
        ProviderSlashCommandParser.clearForTests()
        val context = ApplicationProvider.getApplicationContext<Context>()
        context.getSharedPreferences(MentionPicksStore.PREFS_NAME, Context.MODE_PRIVATE).edit().clear().commit()
        MentionPicksStore.attach(context)
    }

    @After fun tearDown() = ProviderSlashCommandParser.clearForTests()

    private fun client(): GoatCoreClient {
        val settings = object : SettingsSuiteService by UnconfiguredSettingsSuiteService() {
            override suspend fun rescanGlobalSkills(
                environmentId: String, threadId: String?, cwd: String?, includeBuiltIn: Boolean?,
            ): M4CResult<GlobalSkillsInventoryResult> = M4CResult.Success(LiveSettingsSuiteParsers.parseGlobalSkills(skills))
        }
        val thread = ThreadDetailSnapshot("env-at::thr-1", "T", "Mac", "m", false, emptyList())
        return object : GoatCoreClient by PreviewGoatCoreClient(), LiveViewHostRpc {
            override val settingsSuite: SettingsSuiteService = settings
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = MutableStateFlow(thread)
            override suspend fun performLiveViewRpc(
                environmentId: String?, method: String, params: JSONObject, clientRequestId: String?,
            ): CoreValueResult<String> =
                if (method == "list_desktop_apps") CoreValueResult.Success(desktop) else CoreValueResult.Failure("unsupported", isUnavailable = true)

            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
        }
    }

    private fun ThreadViewModel.rows(draft: String): List<ComposerPopoverRow> {
        updateDraftText(draft)
        return uiState.value.popoverState?.sections?.flatMap { it.rows }.orEmpty()
    }

    private fun sent(row: ComposerPopoverRow) =
        threadWire("See " + row.insertText + "now", listOfNotNull(row.contextRecord))

    @Test
    fun aWindowIsSentWithItsAppAndItsId() = runTest(UnconfinedTestDispatcher()) {
        assumeRustLibrary()
        val row = ThreadViewModel("env-at::thr-1", client(), backgroundScope).rows("@window:rel").single()
        for (records in listOf(listOfNotNull(row.contextRecord), emptyList())) {
            val wire = threadWire(row.insertText, records)
            val window = wire.contextRecords.getJSONObject(0)
            assertEquals(listOf("com.apple.Safari", "42", "Safari", "Release notes"), listOf("appBundleId", "windowId", "appName", "windowTitle").map(window::getString))
            assertTrue(wire.text, "[@Safari · Release notes](app:com.apple.Safari:42)" in wire.text)
        }
    }

    @Test
    fun anOpenTabOfTheAgentIsOfferedAndSentWithItsAddress() = runTest(UnconfinedTestDispatcher()) {
        val vm = ThreadViewModel("env-at::thr-1", client(), backgroundScope)
        assertFalse("Without a tab there is no category", vm.rows("@").any { it.id == "category:tab" })
        vm.updateBrowserTabs(listOf(Wave11FBrowserTab("t-1", title = "Docs [beta]", url = "https://goat.dev/a_(b)"), Wave11FBrowserTab("t-2")))
        assertTrue(vm.rows("@").any { it.id == "category:tab" })
        val row = vm.rows("@tab:").single()
        assertEquals("Docs [beta]", row.title)
        assumeRustLibrary()
        val wire = sent(row)
        assertTrue(wire.text, "](https://goat.dev/a_%28b%29) now" in wire.text)
        assertEquals("t-1", wire.contextRecords.getJSONObject(0).getString("tabId"))
        assertFalse("A tab without its record is a name", "goat-context://" in threadWire(row.insertText).text)
    }

    @Test
    fun onlyTheLinkOfATabSendsItAndTwoTabsStayApart() {
        assumeRustLibrary()
        val tabs = ComposerDesktopTargets.tabMentions(
            listOf(Wave11FBrowserTab("a.b", title = "One", url = "https://one.example"), Wave11FBrowserTab("a_b", title = "Two", url = "https://two.example")),
        )
        val records = tabs.records.values.toList()
        assertEquals(2, records.map { it.mentionId }.toSet().size)
        val first = threadWire(tabs.suggestions.first().insertText, records)
        assertEquals(1, first.contextRecords.length())
        assertEquals("a.b", first.contextRecords.getJSONObject(0).getString("tabId"))
        assertTrue(first.text, "https://one.example" in first.text)
        val typed = records.joinToString(" ") { it.mentionId }
        assertTrue("A mention that was deleted", threadWire("About $typed", records).contextRecords.length() == 0)
    }

    @Test
    fun aLinkWithoutAComputerNeverTakesTheComputerOfAPickedThread() {
        assumeRustLibrary()
        val picked = listOf(ComposerContextWireRecord.Thread("thr_r", "same-id", "Remote", ComposerMachineRef("studio-1", "Mac Studio")))
        val local = threadWire("See [Thread: Local](thread:same-id)", picked).contextRecords.getJSONObject(0)
        assertEquals("Local", local.getString("title"))
        assertFalse(local.has("machine"))
        val remote = threadWire("See " + ComposerContextWire.link(picked.single()), picked).contextRecords.getJSONObject(0)
        assertEquals("Mac Studio", remote.getJSONObject("machine").getString("name"))
        assertFalse("On its own computer it is local", threadWire("See " + ComposerContextWire.link(picked.single()), picked, "studio-1").contextRecords.getJSONObject(0).has("machine"))
    }

    @Test
    fun aMessageToAnotherBotCarriesItsRecipientAndItsThreads() {
        assumeRustLibrary()
        val message = checkNotNull(prepareBotSend(GoatBotComposerTarget("env::ops", "Ops"), "Check [Fix](goat-thread://v1/t-99) with [@Browser](capability:browser)"))
        val records = message.contextRecords
        assertEquals(listOf("bot", "thread"), (0 until records.length()).map { records.getJSONObject(it).getString("kind") })
        assertEquals("ops", records.getJSONObject(0).getString("botId"))
        assertEquals("t-99", records.getJSONObject(1).getString("threadId"))
        assertTrue(message.text, message.text.startsWith("Check [Fix](goat-thread://v1/t-99) with [Capability: Browser; ref=capability_browser]"))
    }

    @Test
    fun withoutTheLibraryAMessageWithAReferenceIsRefused() {
        assumeFalse(hasRustLibrary)
        assertNull(ComposerContextWire.prepare("See [T](goat-thread://v1/t)", emptyList(), RustComposerSendPath.START_THREAD, null))
        assertEquals("Plain words", threadWire("Plain words").text)
        assertNull("an edit is refused too, and the person keeps it", ComposerContextWire.expandCapabilities("Open [@Browser](capability:browser)"))
    }

    @Test
    fun aSkillKeepsEverythingTheComputerSaysAboutIt() {
        val skill = LiveSettingsSuiteParsers.parseGlobalSkills(skills).skills.single()
        assertEquals(listOf("codex", "codex", "codex", "codexclaw", "Lint it"), listOf(skill.scope, skill.source, skill.harnessId, skill.pluginName, skill.displayName))
        assertEquals(listOf(listOf("claude"), listOf("claude"), listOf("tidy")), listOf(skill.alsoIn, skill.alsoInHarnesses, skill.aliases))
    }
}

private val hasRustLibrary: Boolean by lazy { ComposerContextWire.prepare("[T](goat-thread://v1/t)", emptyList(), RustComposerSendPath.START_THREAD, null) != null }

/** The codec is only in Rust. native/goat-pen-rs/scripts/build-host-test-ffi.sh builds it for the JVM. */
internal fun assumeRustLibrary() = assumeTrue("Needs the Rust library", hasRustLibrary)

internal fun threadWire(text: String, picked: List<ComposerContextWireRecord> = emptyList(), target: String? = null): PreparedComposerWirePayload =
    checkNotNull(ComposerContextWire.prepare(text, picked, RustComposerSendPath.SEND_INPUT, target))
