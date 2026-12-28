package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.bots.chat.loadBotSkillsCached
import si.goat.mobile.features.settings.GlobalSkillsInventoryResult
import si.goat.mobile.features.settings.LiveSettingsSuiteParsers
import si.goat.mobile.features.settings.parseGlobalSkills
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.UnconfiguredSettingsSuiteService
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.features.threads.newtask.NewTaskTriggerSupport
import si.goat.mobile.features.usage.ProviderSlashCommandParser
import si.goat.mobile.preview.PreviewGoatCoreClient

/** A skill that is turned off on the computer, or that only the model may load, is in no menu of the phone. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class DisabledSkillsStayHiddenTest {
    private val inventory = """
        {"globalSkills":{"globalSkillsDir":"/d/skills","skills":[
          {"name":"lint-on","path":"/s/lint-on","scope":"agents","source":"agents","enabled":true},
          {"name":"lint-off","path":"/s/lint-off","scope":"agents","source":"agents","enabled":false},
          {"name":"lint-model","path":"/s/lint-model","scope":"agents","source":"agents","enabled":true,"userInvocable":false}
        ]}}
    """.trimIndent()

    @Before fun setUp() = ProviderSlashCommandParser.clearForTests()
    @After fun tearDown() = ProviderSlashCommandParser.clearForTests()

    private fun client(): GoatCoreClient {
        val settings = object : SettingsSuiteService by UnconfiguredSettingsSuiteService() {
            override suspend fun rescanGlobalSkills(
                environmentId: String, threadId: String?, cwd: String?, includeBuiltIn: Boolean?,
            ): M4CResult<GlobalSkillsInventoryResult> = M4CResult.Success(LiveSettingsSuiteParsers.parseGlobalSkills(inventory))
        }
        val thread = ThreadDetailSnapshot("env-off::thr-1", "T", "Mac", "m", false, emptyList())
        return object : GoatCoreClient by PreviewGoatCoreClient() {
            override val settingsSuite: SettingsSuiteService = settings
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = MutableStateFlow(thread)
        }
    }

    @Test
    fun theMenusOfAThreadLeaveThemOut() = runTest(UnconfinedTestDispatcher()) {
        val vm = ThreadViewModel("env-off::thr-1", client(), backgroundScope)
        for ((draft, title) in listOf("\$lint" to "lint-on", "/skill:lint" to "/skill:lint-on", "@skill:lint" to "lint-on")) {
            vm.updateDraftText(draft)
            val rows = vm.uiState.value.popoverState?.sections?.flatMap { it.rows }.orEmpty()
            assertEquals(draft, listOf(title), rows.map { it.title })
        }
    }

    @Test
    fun theMenusOfANewThreadAndOfABotChatLeaveThemOut() = runTest(UnconfinedTestDispatcher()) {
        val skills = NewTaskTriggerSupport.loadSkillsCached(client(), "env-off", "/repo")
        val trigger = NewTaskTriggerSupport.detectTrigger("\$lint", 5)
        val popover = NewTaskTriggerSupport.buildPopoverState(trigger, skills, emptyList(), emptyList(), emptyList(), null, false)
        assertEquals(listOf("\$lint-on"), popover?.sections?.flatMap { it.rows }?.map { it.title })
        assertEquals(listOf("lint-on"), loadBotSkillsCached(client(), "env-off").map { it.name })
    }
}
