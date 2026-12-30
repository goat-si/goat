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
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.liveview.overlay.Wave11FBrowserTab
import si.goat.mobile.features.settings.GlobalSkillsInventoryResult
import si.goat.mobile.features.settings.LiveSettingsSuiteParsers
import si.goat.mobile.features.settings.parseGlobalSkills
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.UnconfiguredSettingsSuiteService
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.composer.MentionPicksStore
import si.goat.mobile.features.threads.detail.ComposerContextWireCodec
import si.goat.mobile.features.threads.detail.ComposerContextWireRecord
import si.goat.mobile.features.threads.detail.ComposerDesktopTargets
import si.goat.mobile.features.threads.detail.ComposerPopoverRow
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
        ComposerContextWireCodec.prepareForWire("See " + row.insertText + "now", listOfNotNull(row.contextRecord))

    @Test
    fun aWindowIsSentWithItsAppAndItsId() = runTest(UnconfinedTestDispatcher()) {
        val row = ThreadViewModel("env-at::thr-1", client(), backgroundScope).rows("@window:rel").single()
        for (records in listOf(listOfNotNull(row.contextRecord), emptyList())) {
            val wire = ComposerContextWireCodec.prepareForWire(row.insertText, records)
            val window = wire.contextRecords.single() as ComposerContextWireRecord.Window
            assertEquals(listOf("com.apple.Safari", "42", "Safari", "Release notes"), listOf(window.appBundleId, window.windowId, window.appName, window.windowTitle))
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
        val wire = sent(row)
        assertTrue(wire.text, "](https://goat.dev/a_%28b%29) now" in wire.text)
        assertEquals("t-1", (wire.contextRecords.single() as ComposerContextWireRecord.Tab).tabId)
        assertFalse("A tab without its record is a name", "goat-context://" in ComposerContextWireCodec.prepareForWire(row.insertText).text)
    }

    @Test
    fun onlyTheLinkOfATabSendsItAndTwoTabsStayApart() {
        val tabs = ComposerDesktopTargets.tabMentions(
            listOf(Wave11FBrowserTab("a.b", title = "One", url = "https://one.example"), Wave11FBrowserTab("a_b", title = "Two", url = "https://two.example")),
        )
        val records = tabs.records.values.toList()
        assertEquals(2, records.map { it.mentionId }.toSet().size)
        val first = ComposerContextWireCodec.prepareForWire(tabs.suggestions.first().insertText, records)
        assertEquals(listOf("a.b"), first.contextRecords.map { (it as ComposerContextWireRecord.Tab).tabId })
        assertTrue(first.text, "https://one.example" in first.text)
        val long = listOf("Aa", "BB").map { ComposerContextWireCodec.tabMentionId("a".repeat(64) + it) }
        assertEquals("Long ids with one string hash", 2, long.toSet().size)
        assertTrue(long.all { it.length <= 128 })
        val typed = records.joinToString(" ") { it.mentionId }
        assertTrue("A mention that was deleted", ComposerContextWireCodec.prepareForWire("About $typed", records).contextRecords.isEmpty())
    }

    @Test
    fun aSkillKeepsEverythingTheComputerSaysAboutIt() {
        val skill = LiveSettingsSuiteParsers.parseGlobalSkills(skills).skills.single()
        assertEquals(listOf("codex", "codex", "codex", "codexclaw", "Lint it"), listOf(skill.scope, skill.source, skill.harnessId, skill.pluginName, skill.displayName))
        assertEquals(listOf(listOf("claude"), listOf("claude"), listOf("tidy")), listOf(skill.alsoIn, skill.alsoInHarnesses, skill.aliases))
    }
}
