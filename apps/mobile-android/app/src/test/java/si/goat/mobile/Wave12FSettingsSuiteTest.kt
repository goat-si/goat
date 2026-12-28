package si.goat.mobile

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.Dispatchers
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.SettingsAccountDeletion
import si.goat.mobile.features.settings.SettingsAccountState
import si.goat.mobile.features.settings.pages.SettingsActionEffect
import si.goat.mobile.features.settings.SettingsAppearancePrefs
import si.goat.mobile.features.settings.SettingsChecklist
import si.goat.mobile.features.settings.SettingsChecklistStep
import si.goat.mobile.features.settings.SettingsColorScheme
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.pages.SettingsControl
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.SettingsDeletionForm
import si.goat.mobile.features.settings.SettingsEnvironment
import si.goat.mobile.features.settings.SettingsEnvironmentKind
import si.goat.mobile.features.settings.SettingsFollowUpBehavior
import si.goat.mobile.features.settings.SettingsHub
import si.goat.mobile.features.settings.SettingsHubInputs
import si.goat.mobile.features.settings.SettingsHubSection
import si.goat.mobile.features.settings.SettingsHubSectionRows
import si.goat.mobile.features.settings.SettingsLocale
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.pages.SettingsPageUi
import si.goat.mobile.features.settings.pages.SettingsPages
import si.goat.mobile.features.settings.SettingsProjectGroup
import si.goat.mobile.features.settings.SettingsProjectGrouping
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsScope
import si.goat.mobile.features.settings.SettingsScopeFilter
import si.goat.mobile.features.settings.SettingsSearch
import si.goat.mobile.preview.SettingsSuiteFixtures
import si.goat.mobile.features.settings.SettingsSuiteLoadState
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsSurface
import si.goat.mobile.features.settings.SettingsThemePalette
import si.goat.mobile.features.settings.SettingsToolCallVisibility
import si.goat.mobile.features.settings.StorageBytes

@OptIn(ExperimentalCoroutinesApi::class)
class Wave12FSettingsSuiteTest {
    private val dispatcher = StandardTestDispatcher()

    @Before
    fun setUp() {
        Dispatchers.setMain(dispatcher)
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    @Test
    fun s1DefaultPhoneHubOmitsGatedRows() {
        val visibility = SettingsSurface.resolve(emptyList(), SettingsScope())
        assertTrue(visibility.hostMode)
        assertTrue(visibility.showGoat2AccountRow)
        assertFalse(visibility.showHubDevicesRow)
        assertFalse(visibility.showServerSettingsSection)
        assertFalse(visibility.showScheduledTasksRow)
        assertFalse(visibility.showGoatConnectComingSoonRow)
        assertFalse(visibility.goatBotHomeSupported)

        val sections = SettingsHub.build(visibility, SettingsHubInputs())
        assertEquals(
            listOf(
                SettingsHubSection.CONNECTIONS,
                SettingsHubSection.INTERFACE,
                SettingsHubSection.AUTOMATIONS,
                SettingsHubSection.PROJECTS_AND_THREADS,
                SettingsHubSection.APP,
            ),
            sections.map { it.section },
        )
        assertEquals(listOf("Account", "Paired hosts", "Notifications"), labels(sections, SettingsHubSection.CONNECTIONS))
        assertEquals(listOf("Appearance", "Keyboard", "Language", "Microphone"), labels(sections, SettingsHubSection.INTERFACE))
        assertEquals(listOf("Agent approvals", "Decision inbox"), labels(sections, SettingsHubSection.AUTOMATIONS))
        assertEquals(
            listOf("Project grouping", "Thread behavior", "Follow-ups", "Archived threads"),
            labels(sections, SettingsHubSection.PROJECTS_AND_THREADS),
        )
        assertEquals(listOf("About GOAT2"), labels(sections, SettingsHubSection.APP))
        assertEquals("None", row(sections, "SettingsEnvironments").value)
        assertEquals("System default", row(sections, "SettingsLanguage").value)
        val flat = sections.flatMap { it.rows }.map { it.label }
        listOf(
            "Navigation tabs",
            "Linked computers",
            "Scheduled tasks",
            "GOAT Bot",
            "Channels",
            "Connectors",
        ).forEach { assertFalse(flat.contains(it)) }
        assertTrue(SettingsRoute.entries.none { it.title == "Library" })
        assertEquals(
            listOf(
                SettingsChecklistStep.PAIR_MACHINE,
                SettingsChecklistStep.VERIFY_CONNECTION,
                SettingsChecklistStep.NOTIFICATIONS,
            ),
            SettingsChecklist.steps(visibility, computerUsePlatform = null),
        )
        assertFalse(
            SettingsChecklist.steps(visibility, computerUsePlatform = "other")
                .contains(SettingsChecklistStep.COMPUTER_USE),
        )
        assertTrue(
            SettingsChecklist.steps(visibility, computerUsePlatform = "macos")
                .contains(SettingsChecklistStep.COMPUTER_USE),
        )
        assertEquals("All setup steps complete", SettingsChecklist.progress(3, 3))
        assertEquals("1 of 3 complete", SettingsChecklist.progress(1, 3))
        assertEquals("Show checklist", SettingsChecklist.SHOW)
        assertEquals("Hide checklist", SettingsChecklist.HIDE)
        assertEquals("Reset progress", SettingsChecklist.RESET)
        assertEquals("Setup checklist", SettingsChecklist.HEADER)
        assertNull(SettingsChecklist.routeFor(SettingsChecklistStep.PAIR_MACHINE))
        assertEquals(SettingsRoute.PAIRED_HOSTS, SettingsChecklist.routeFor(SettingsChecklistStep.COMPUTER_USE))
        assertFalse(SettingsChecklist.visibleWhenQuery(" theme "))
        assertTrue(SettingsChecklist.visibleWhenQuery("   "))
    }

    @Test
    fun s2GatesScopeFilterMemoryAndDisabledServerRows() {
        val goat = env("studio", "Mac Studio (Office)", SettingsEnvironmentKind.GOAT2, connected = true, penTarget = "pen")
        val offlineV1 = env("legacy", "Legacy", SettingsEnvironmentKind.V1, connected = false)
        val mixed = SettingsSurface.resolve(
            listOf(goat, offlineV1),
            SettingsScope(selectedEnvironmentIds = setOf("legacy")),
        )
        assertFalse(mixed.hostMode)
        assertEquals(0, mixed.serverTargetCount)
        assertTrue(mixed.showServerSettingsSection)
        val disabled = SettingsHub.build(mixed, SettingsHubInputs())
        assertTrue(labels(disabled, SettingsHubSection.CONNECTIONS).contains("Linked computers"))
        assertTrue(labels(disabled, SettingsHubSection.AUTOMATIONS).contains("Scheduled tasks"))
        val provider = row(disabled, "SettingsProviderAccounts")
        assertTrue(provider.disabled)
        listOf(
            "SettingsEnvironmentNewThreads",
            "SettingsEnvironmentSourceControl",
            "SettingsEnvironmentAgentBehavior",
            "SettingsEnvironmentMaintenance",
        ).forEach { assertTrue(row(disabled, it).disabled) }

        val home = env("home", "Mac Studio (Office)", SettingsEnvironmentKind.GOAT2, supportsHome = true, connected = true)
        val withBot = SettingsSurface.resolve(listOf(home), SettingsScope())
        assertTrue(withBot.goatBotHomeSupported)
        assertEquals(
            listOf("GOAT Bot", "Channels", "Connectors", "Agent approvals", "Decision inbox"),
            labels(SettingsHub.build(withBot, SettingsHubInputs()), SettingsHubSection.AUTOMATIONS),
        )
        val legacy = SettingsSurface.resolve(listOf(home), SettingsScope(), legacyPrimarySelection = true)
        assertFalse(legacy.goatBotHomeSupported)

        val tabs = listOf("Bots", "Threads", "Inbox", "Library", "Archive")
        val overflow = SettingsHub.build(withBot, SettingsHubInputs(registeredTabs = tabs))
        assertEquals(SettingsHubSection.OVERFLOW, overflow.first().section)
        assertEquals(listOf("Archive"), overflow.first().rows.map { it.label })
        assertTrue(labels(overflow, SettingsHubSection.INTERFACE).contains("Navigation tabs"))
        val split = SettingsHub.build(withBot, SettingsHubInputs(registeredTabs = tabs, splitView = true))
        assertFalse(split.any { it.section == SettingsHubSection.OVERFLOW })
        assertTrue(labels(split, SettingsHubSection.INTERFACE).contains("Navigation tabs"))

        val project = SettingsHub.build(withBot, SettingsHubInputs(selectedProjectLabel = "goat2"))
        assertEquals("goat2", row(project, "SettingsProjectOverview").value)
        assertEquals("Overview", row(project, "SettingsProjectOverview").label)

        val blank = env("blank", "  ", SettingsEnvironmentKind.GOAT2, memoryReachable = true, connected = true)
        val hidden = env("hidden", "Hidden", SettingsEnvironmentKind.GOAT2, memoryReachable = false, connected = true)
        val v1 = env("v1", "Legacy Box", SettingsEnvironmentKind.V1, memoryReachable = true, connected = true)
        val memoryVisibility = SettingsSurface.resolve(listOf(goat.copy(memoryReachable = true), blank, hidden, v1), SettingsScope())
        val memoryHub = SettingsHub.build(memoryVisibility, SettingsHubInputs())
        val projectLabels = labels(memoryHub, SettingsHubSection.PROJECTS_AND_THREADS)
        assertTrue(projectLabels.contains("Memory · Mac Studio (Office)"))
        assertTrue(projectLabels.contains("Memory · Unknown device"))
        assertFalse(projectLabels.any { it.contains("Hidden") })
        assertEquals("memory-studio", row(memoryHub, "memory-studio").id)
        assertEquals("memory-blank", row(memoryHub, "memory-blank").id)
        val serverLabels = labels(memoryHub, SettingsHubSection.SERVER_SETTINGS)
        assertEquals("Memory · Legacy Box", serverLabels.first())
        assertEquals("memory-v1", row(memoryHub, "memory-v1").id)

        val cloud = SettingsSurface.resolve(listOf(v1), SettingsScope(), hasCloudConfig = true)
        assertTrue(cloud.showAccountRow)
        assertFalse(cloud.hostMode)
        val checklist = SettingsChecklist.steps(cloud, computerUsePlatform = null)
        assertTrue(checklist.contains(SettingsChecklistStep.ACCOUNT))
        assertTrue(checklist.contains(SettingsChecklistStep.PROVIDERS))
        assertEquals(SettingsRoute.PROVIDER_ACCOUNTS, SettingsChecklist.routeFor(SettingsChecklistStep.PROVIDERS))
        assertEquals(SettingsRoute.PAIRED_HOSTS, SettingsChecklist.routeFor(SettingsChecklistStep.ACCOUNT))

        val connect = SettingsSurface.resolve(listOf(v1), SettingsScope())
        assertTrue(connect.showGoatConnectComingSoonRow)
        val connectRow = row(SettingsHub.build(connect, SettingsHubInputs()), "goat-connect")
        assertEquals("Remote connection unavailable", connectRow.label)
        assertEquals("Connect with Tailscale for now.", connectRow.value)
        assertEquals("https://tailscale.com/kb/1017/install", connectRow.externalUrl)

        assertEquals("Settings scope", SettingsScopeFilter.MENU_TITLE)
        assertEquals("Filter settings environments and projects", SettingsScopeFilter.A11Y)
        assertEquals("All environments", SettingsScopeFilter.environmentsActionTitle(null, 2))
        assertEquals("1 environment", SettingsScopeFilter.environmentsActionTitle(1, 2))
        assertEquals("2 environments", SettingsScopeFilter.environmentsActionTitle(2, 3))
        val all = setOf("a", "b")
        assertNull(SettingsScopeFilter.select(SettingsScope(), setOf("a", "b", "nope"), all).selectedEnvironmentIds)
        assertEquals(setOf("a"), SettingsScopeFilter.select(SettingsScope(), setOf("a", "nope"), all).selectedEnvironmentIds)
        val groups = listOf(SettingsProjectGroup("app", "App", archived = true), SettingsProjectGroup("web", "Web"))
        assertEquals("All projects", SettingsScopeFilter.projectTitle(null, groups))
        assertEquals("Unavailable project", SettingsScopeFilter.projectTitle("missing", groups))
        assertEquals("App · Archived", SettingsScopeFilter.projectTitle("app", groups))
        assertEquals("Web", SettingsScopeFilter.projectTitle("web", groups))
    }

    @Test
    fun s3PairedHostsValue() {
        assertEquals("None", SettingsHub.pairedHostsValue(0, 0))
        assertEquals("2", SettingsHub.pairedHostsValue(2, 2))
        assertEquals("2 · 5 in fleet", SettingsHub.pairedHostsValue(2, 5))
    }

    @Test
    fun s4SearchFoldAndFilters() {
        assertEquals(SettingsSearch.fold("espanol"), SettingsSearch.fold("Español"))
        assertEquals(SettingsSearch.fold("espanol"), SettingsSearch.fold("\"Español\""))
        val visibility = SettingsSurface.resolve(emptyList(), SettingsScope())
        val hub = SettingsHub.build(visibility, SettingsHubInputs())
        assertEquals(hub.map { it.section }, SettingsSearch.filter(hub, "").map { it.section })
        assertEquals(listOf("Appearance"), labels(SettingsSearch.filter(hub, "APPEARANCE"), SettingsHubSection.INTERFACE))
        assertEquals("SettingsEnvironments", row(SettingsSearch.filter(hub, "machines"), "SettingsEnvironments").id)
        assertEquals("SettingsEnvironments", row(SettingsSearch.filter(hub, "tailscale"), "SettingsEnvironments").id)
        assertTrue(SettingsSearch.filter(hub, "cron").isEmpty())
        assertTrue(SettingsSearch.filter(hub, "zzznonexistentquery999").isEmpty())
        assertEquals("No results", SettingsSearch.EMPTY_TITLE)
        val terms = SettingsSearch.SETTINGS_SEARCH_TERMS
        assertEquals("GitHub is under Source control", listOf("SettingsEnvironmentSourceControl"), terms.filterValues { "github" in it }.keys.toList())
        assertEquals("No settings match \u201Cfoo\u201D.", SettingsSearch.emptyDetail("  foo "))

        val v1 = env("v1", "Legacy", SettingsEnvironmentKind.V1, connected = true)
        val gated = SettingsHub.build(SettingsSurface.resolve(listOf(v1), SettingsScope()), SettingsHubInputs())
        assertEquals("Scheduled tasks", row(SettingsSearch.filter(gated, "cron"), "SettingsScheduledTasks").label)

        val labelScore = SettingsSearch.score("appearance", "Appearance", emptyList())
        val keywordScore = SettingsSearch.score("appearance", "Other row", listOf("appearance"))
        assertNotNull(labelScore)
        assertNotNull(keywordScore)
        assertTrue(labelScore!! > keywordScore!!)
        assertNull(SettingsSearch.score("co", "Provider accounts", listOf("codex", "connectors")))
        assertNotNull(SettingsSearch.score("bot", "Channels", listOf("bot")))
    }

    @Test
    fun s5DeletionCanSubmitMatrix() {
        val account = signedIn()
        val ready = SettingsDeletionForm(
            acknowledged = true,
            email = "avery@example.com",
            phrase = SettingsAccountDeletion.REQUIRED_PHRASE,
        )
        assertFalse(SettingsAccountDeletion.canSubmit(account, SettingsDeletionForm(), true, true, false))
        assertTrue(SettingsAccountDeletion.canSubmit(account, ready, true, true, false))
        assertFalse(SettingsAccountDeletion.canSubmit(account, ready.copy(phrase = "DELETE MY ACCOUNT"), true, true, false))
        assertFalse(SettingsAccountDeletion.canSubmit(account, ready.copy(phrase = "delete account"), true, true, false))
        assertFalse(SettingsAccountDeletion.canSubmit(account, ready.copy(phrase = " DELETE ACCOUNT"), true, true, false))
        assertTrue(
            SettingsAccountDeletion.canSubmit(
                account,
                ready.copy(email = " AVERY@EXAMPLE.COM "),
                true,
                true,
                false,
            ),
        )
        assertFalse(SettingsAccountDeletion.canSubmit(account, ready.copy(email = "other@example.com"), true, true, false))
        assertTrue(
            SettingsAccountDeletion.canSubmit(
                account.copy(deletionPending = true),
                ready.copy(email = "wrong@example.com"),
                true,
                true,
                false,
            ),
        )
        assertFalse(
            SettingsAccountDeletion.canSubmit(
                account.copy(signedIn = false, deletionPending = false),
                ready,
                true,
                true,
                false,
            ),
        )
        assertFalse(SettingsAccountDeletion.canSubmit(account, ready, true, true, true))
        assertFalse(SettingsAccountDeletion.canSubmit(account, ready, false, false, false))
        assertFalse(SettingsAccountDeletion.canSubmit(account, ready, true, false, false))
        val disconnected = env("g", "Mac Studio (Office)", SettingsEnvironmentKind.GOAT2, connected = false, penTarget = "pen-studio")
        val primary = SettingsAccountDeletion.primaryEnvironment(listOf(disconnected))
        assertEquals("g", primary?.id)
        assertTrue(
            SettingsAccountDeletion.canSubmit(
                account,
                ready,
                hasPrimaryEnvironment = primary != null,
                hasTarget = primary?.penTarget != null,
                inFlight = false,
            ),
        )
        val preferred = SettingsAccountDeletion.primaryEnvironment(
            listOf(
                disconnected,
                env("live", "cc-03 (Linux Builder)", SettingsEnvironmentKind.GOAT2, connected = true, penTarget = "pen-live"),
            ),
        )
        assertEquals("live", preferred?.id)
        assertEquals("Delete account", SettingsAccountDeletion.title(pending = false))
        assertEquals("Complete account deletion", SettingsAccountDeletion.title(pending = true))
        assertEquals("Permanently delete account", SettingsAccountDeletion.buttonLabel(pending = false, submitting = false, checking = false))
        assertEquals("Retry completing deletion", SettingsAccountDeletion.buttonLabel(pending = true, submitting = false, checking = false))
        assertEquals("Deleting account…", SettingsAccountDeletion.buttonLabel(pending = false, submitting = true, checking = false))
        assertEquals("Checking deletion status…", SettingsAccountDeletion.buttonLabel(pending = true, submitting = false, checking = true))
        assertEquals("Cloud account", SettingsAccountDeletion.stepLabel("cloud_account"))
        assertEquals("In progress", SettingsAccountDeletion.stepStatus("in_progress"))
    }

    private fun labels(sections: List<SettingsHubSectionRows>, section: SettingsHubSection): List<String> =
        sections.first { it.section == section }.rows.map { it.label }

    private fun row(sections: List<SettingsHubSectionRows>, id: String) =
        sections.flatMap { it.rows }.first { it.id == id }

    private fun env(
        id: String,
        label: String,
        kind: SettingsEnvironmentKind,
        connected: Boolean = true,
        supportsHome: Boolean = false,
        memoryReachable: Boolean = false,
        penTarget: String? = null,
    ) = SettingsEnvironment(
        id = id,
        label = label,
        kind = kind,
        supportsHome = supportsHome,
        memoryReachable = memoryReachable,
        connected = connected,
        penTarget = penTarget,
    )

    private fun signedIn() = SettingsAccountState(
        signedIn = true,
        displayName = "Avery Chen",
        email = "avery@example.com",
        accountId = "acct_avery",
        providerLabel = "Google",
        plan = si.goat.mobile.features.settings.SettingsAccountPlan.PRO,
        meshBound = true,
        machineName = "Mac Studio (Office)",
        deletionPending = false,
        activeRunsCount = 0,
    )

    private fun TestScope.loadedModel(service: SettingsSuiteService): SettingsSuiteViewModel {
        val viewModel = SettingsSuiteViewModel(service)
        viewModel.load()
        advanceUntilIdle()
        return viewModel
    }

    private fun TestScope.readyDeletion(service: RecordingSuiteService): SettingsSuiteViewModel {
        val viewModel = loadedModel(service)
        viewModel.updateDeletionForm(
            SettingsDeletionForm(
                acknowledged = true,
                email = "avery@example.com",
                phrase = SettingsAccountDeletion.REQUIRED_PHRASE,
            ),
        )
        return viewModel
    }

    private fun deviceRevoked(viewModel: SettingsSuiteViewModel, id: String): Boolean {
        val snapshot = (viewModel.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot
        return snapshot.devices.first { it.id == id }.revoked
    }

    private fun threadOf(viewModel: SettingsSuiteViewModel) =
        (viewModel.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.threadBehavior

    private class RecordingSuiteService(
        initial: SettingsSuiteSnapshot = SettingsSuiteFixtures.snapshot(),
        private val deleteResult: M4CResult<SettingsSuiteSnapshot>? = null,
    ) : SettingsSuiteService {
        var deleteCalls: Int = 0
        private var current = initial

        override suspend fun loadSnapshot(): M4CResult<SettingsSuiteSnapshot> = M4CResult.Success(current)

        override suspend fun apply(mutation: SettingsMutation): M4CResult<SettingsSuiteSnapshot> =
            M4CResult.Success(current)

        override suspend fun deleteAccount(email: String, phrase: String): M4CResult<SettingsSuiteSnapshot> {
            deleteCalls += 1
            return deleteResult ?: M4CResult.Success(current)
        }
    }

    private class DeferredApplyService(
        private val initial: SettingsSuiteSnapshot,
    ) : SettingsSuiteService {
        val applies = ArrayDeque<CompletableDeferred<M4CResult<SettingsSuiteSnapshot>>>()

        override suspend fun loadSnapshot(): M4CResult<SettingsSuiteSnapshot> = M4CResult.Success(initial)

        override suspend fun apply(mutation: SettingsMutation): M4CResult<SettingsSuiteSnapshot> {
            val gate = CompletableDeferred<M4CResult<SettingsSuiteSnapshot>>()
            applies.addLast(gate)
            return gate.await()
        }

        override suspend fun deleteAccount(email: String, phrase: String): M4CResult<SettingsSuiteSnapshot> =
            M4CResult.Success(initial)
    }
}
