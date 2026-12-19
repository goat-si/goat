package si.goat.mobile

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.features.settingssuite.PreviewSettingsSuiteService
import si.goat.mobile.features.settingssuite.ProjectOverviewState
import si.goat.mobile.features.settingssuite.SettingsActionEffect
import si.goat.mobile.features.settingssuite.SettingsArchiveLogic
import si.goat.mobile.features.settingssuite.SettingsArchivedThread
import si.goat.mobile.features.settingssuite.SettingsBackupModel
import si.goat.mobile.features.settingssuite.SettingsBotMember
import si.goat.mobile.features.settingssuite.SettingsChannel
import si.goat.mobile.features.settingssuite.SettingsChannelPlatform
import si.goat.mobile.features.settingssuite.SettingsChannelStatus
import si.goat.mobile.features.settingssuite.SettingsChannelsLogic
import si.goat.mobile.features.settingssuite.SettingsConfirmation
import si.goat.mobile.features.settingssuite.SettingsConnector
import si.goat.mobile.features.settingssuite.SettingsConnectorAccess
import si.goat.mobile.features.settingssuite.SettingsConnectorApproval
import si.goat.mobile.features.settingssuite.SettingsConnectorApprovalKind
import si.goat.mobile.features.settingssuite.SettingsConnectorStatus
import si.goat.mobile.features.settingssuite.SettingsConnectorsLogic
import si.goat.mobile.features.settingssuite.SettingsControl
import si.goat.mobile.features.settingssuite.SettingsControlIds
import si.goat.mobile.features.settingssuite.SettingsEnvironment
import si.goat.mobile.features.settingssuite.SettingsEnvironmentKind
import si.goat.mobile.features.settingssuite.SettingsGoatBotLogic
import si.goat.mobile.features.settingssuite.SettingsGoatBotPrefs
import si.goat.mobile.features.settingssuite.SettingsHubInputs
import si.goat.mobile.features.settingssuite.SettingsModelChoice
import si.goat.mobile.features.settingssuite.SettingsMutation
import si.goat.mobile.features.settingssuite.SettingsPageUi
import si.goat.mobile.features.settingssuite.SettingsPages
import si.goat.mobile.features.settingssuite.SettingsProjectCheckout
import si.goat.mobile.features.settingssuite.SettingsProjectGroup
import si.goat.mobile.features.settingssuite.SettingsProjectOverviewLogic
import si.goat.mobile.features.settingssuite.SettingsRoute
import si.goat.mobile.features.settingssuite.SettingsScheduledTask
import si.goat.mobile.features.settingssuite.SettingsScope
import si.goat.mobile.features.settingssuite.SettingsSuiteFixtures
import si.goat.mobile.features.settingssuite.SettingsSuiteLoadState
import si.goat.mobile.features.settingssuite.SettingsSuiteViewModel

/**
 * Wave 12F follow-up worker w4 tests:
 * - N3-10: Interactive GOAT Bot, Channels, and Connectors settings pages
 * - N3-11: Archived threads and Project overview interactive pages
 * - N3-03: Scheduled tasks empty copy rendered with empty sections
 */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave12F2AutomationsTest {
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
    fun n310GoatBotPageHasInteractiveHomeMembersAndBackupConfirm() = runTest(dispatcher) {
        val studio = SettingsEnvironment(
            id = "env-studio",
            label = "Mac Studio (Office)",
            kind = SettingsEnvironmentKind.GOAT2,
            supportsHome = true,
            connected = true,
        )
        val offline = SettingsEnvironment(
            id = "env-offline",
            label = "Laptop",
            kind = SettingsEnvironmentKind.GOAT2,
            supportsHome = true,
            connected = false,
        )
        val snapshot = SettingsSuiteFixtures.snapshot().copy(
            environments = listOf(studio, offline),
            goatBot = SettingsGoatBotPrefs(
                homeComputer = "Mac Studio (Office)",
                model = "GPT-5",
                backupModels = listOf(SettingsBackupModel("claude-sonnet", "Claude Sonnet 4", "Anthropic", allowed = false)),
                members = listOf(SettingsBotMember("bot-docs", "Docs Bot", archived = false)),
            ),
        )
        val page = SettingsPages.build(SettingsRoute.GOAT_BOT, snapshot, SettingsPageUi())
        val controls = page.sections.flatMap { it.controls }
        val actions = controls.filterIsInstance<SettingsControl.Action>()

        val currentHome = actions.firstOrNull { it.label == "Mac Studio (Office)" }
        assertNotNull("Expected interactive home computer row for Mac Studio (Office)", currentHome)
        assertEquals("Current home", currentHome!!.subtitle)

        val offlineHome = actions.firstOrNull { it.label == "Laptop" }
        assertNotNull("Expected offline computer row for Laptop", offlineHome)
        assertEquals("Offline", offlineHome!!.subtitle)
        assertFalse(offlineHome.enabled)

        val archiveAction = actions.firstOrNull {
            (it.effect as? SettingsActionEffect.Confirm)?.confirmation is SettingsConfirmation.ArchiveBot
        }
        assertNotNull("Expected member archive action with ArchiveBot confirmation", archiveAction)

        val backupConfirm = actions.firstOrNull {
            (it.effect as? SettingsActionEffect.Confirm)?.confirmation is SettingsConfirmation.AllowBackupModel
        }
        assertNotNull("Expected cross-provider backup model action with AllowBackupModel confirmation", backupConfirm)
        val allow = (backupConfirm!!.effect as SettingsActionEffect.Confirm).confirmation as SettingsConfirmation.AllowBackupModel
        assertEquals("Let GOAT Bot use Claude Sonnet 4 on Anthropic?", allow.title)
        assertEquals("Allow Anthropic", allow.confirmLabel)

        val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(snapshot))
        vm.load()
        advanceUntilIdle()
        vm.request(allow)
        vm.confirm(allow)
        advanceUntilIdle()
        val updated = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot
        assertTrue(updated.goatBot.backupModels.first { it.id == "claude-sonnet" }.allowed)
    }

    @Test
    fun n310ChannelsPageExposesInteractiveConnectDisconnectAndRefresh() = runTest(dispatcher) {
        val snapshot = SettingsSuiteFixtures.snapshot().copy(
            goatBot = SettingsGoatBotPrefs(homeComputer = "Mac Studio (Office)"),
            channels = listOf(
                SettingsChannel(SettingsChannelPlatform.SLACK, connected = true, workspaceLabel = "Acme HQ"),
                SettingsChannel(SettingsChannelPlatform.DISCORD, connected = false),
                SettingsChannel(SettingsChannelPlatform.TELEGRAM, connected = false),
            ),
        )
        val page = SettingsPages.build(SettingsRoute.CHANNELS, snapshot, SettingsPageUi())
        val actions = page.sections.flatMap { it.controls }.filterIsInstance<SettingsControl.Action>()
        assertTrue("Expected Refresh action on Channels page", actions.any { it.label == "Refresh" })
        val connectDiscord = actions.firstOrNull { it.label == "Connect Discord" }
        assertNotNull("Expected Connect Discord CTA on Channels page", connectDiscord)

        val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(snapshot))
        vm.load()
        advanceUntilIdle()
        vm.apply(SettingsMutation.Act(connectDiscord!!.id))
        advanceUntilIdle()
        val updated = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot
        assertTrue(updated.channels.first { it.platform == SettingsChannelPlatform.DISCORD }.connected)
    }

    @Test
    fun n310ConnectorsPageHasInteractiveAccessPickerAndRichApprovals() = runTest(dispatcher) {
        val snapshot = SettingsSuiteFixtures.snapshot().copy(
            connectorApprovals = listOf(SettingsConnectorApproval("ap-1", "Gmail")),
            connectors = listOf(
                SettingsConnector("gmail", "Gmail", SettingsConnectorStatus.CONNECTED, SettingsConnectorAccess.READ),
            ),
        )
        val page = SettingsPages.build(SettingsRoute.CONNECTORS, snapshot, SettingsPageUi())
        val choices = page.sections.flatMap { it.controls }.filterIsInstance<SettingsControl.Choice>()
        val accessChoice = choices.firstOrNull { it.options == listOf("Off", "Read", "Read & Write") }
        assertNotNull("Expected interactive Off/Read/Read & Write access picker for connector", accessChoice)
        assertEquals(1, accessChoice!!.selectedIndex)

        val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(snapshot))
        vm.load()
        advanceUntilIdle()
        vm.apply(SettingsMutation.Choose(accessChoice.id, 2))
        advanceUntilIdle()
        val updated = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot
        assertEquals(SettingsConnectorAccess.READ_WRITE, updated.connectors.first { it.id == "gmail" }.access)
    }

    @Test
    fun n310GoatBotFullFlowsHomePermissionProfileModelResetsAndArchive() = runTest(dispatcher) {
        val studio = SettingsEnvironment("env-studio", "Mac Studio (Office)", SettingsEnvironmentKind.GOAT2, supportsHome = true, connected = true)
        val readOnly = SettingsEnvironment("env-ro", "Shared Mini", SettingsEnvironmentKind.GOAT2, supportsHome = true, connected = true)
        val build = SettingsEnvironment("env-build", "cc-03 (Linux Builder)", SettingsEnvironmentKind.GOAT2, supportsHome = true, connected = true)
        val snapshot = SettingsSuiteFixtures.snapshot().copy(
            environments = listOf(studio, readOnly, build),
            goatBot = SettingsGoatBotPrefs(
                homeComputer = "Mac Studio (Office)",
                homeEnvironmentId = "env-studio",
                writableEnvironmentIds = setOf("env-studio", "env-build"),
                model = "GPT-5",
                modelProvider = "OpenAI",
                modelChoices = listOf(
                    SettingsModelChoice("gpt-5", "GPT-5", "OpenAI"),
                    SettingsModelChoice("gpt-5-mini", "GPT-5 mini", "OpenAI"),
                    SettingsModelChoice("claude-sonnet-4", "Claude Sonnet 4", "Anthropic"),
                ),
                members = listOf(SettingsBotMember("bot-docs", "Docs Bot", archived = false)),
            ),
        )
        assertEquals("Current home", SettingsGoatBotLogic.computerRowValue(snapshot, studio))
        assertEquals("Permission required", SettingsGoatBotLogic.computerRowValue(snapshot, readOnly))
        assertEquals(null, SettingsGoatBotLogic.computerRowValue(snapshot, build))

        val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(snapshot))
        vm.load()
        advanceUntilIdle()

        // Switch home to writable cc-03 (Linux Builder)
        vm.apply(SettingsMutation.Act(SettingsControlIds.GOAT_BOT_HOME_PREFIX + "env-build"))
        advanceUntilIdle()
        assertEquals("cc-03 (Linux Builder)", (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.goatBot.homeComputer)

        // Edit profile
        vm.apply(SettingsMutation.UpdateBotProfile("Chief Goat", "Triage daily PRs"))
        advanceUntilIdle()
        val edited = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.goatBot
        assertEquals("Chief Goat", edited.mainBotName)
        assertEquals("Triage daily PRs", edited.mainBotPurpose)

        // Archive then restore member bot via SettingsConfirmation.ArchiveBot
        val archiveConfirm = SettingsConfirmation.ArchiveBot("bot-docs", "Docs Bot")
        assertEquals("Archive Docs Bot?", archiveConfirm.title)
        assertEquals("It stops answering. Its conversation is kept and you can restore it from Archived.", archiveConfirm.message)
        vm.request(archiveConfirm)
        vm.confirm(archiveConfirm)
        advanceUntilIdle()
        assertTrue((vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.goatBot.members.first().archived)
        vm.apply(SettingsMutation.Act(SettingsControlIds.GOAT_BOT_RESTORE_BOT_PREFIX + "bot-docs"))
        advanceUntilIdle()
        assertFalse((vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.goatBot.members.first().archived)

        // Reset bot memory confirm matches RN copy
        val resetMem = SettingsConfirmation.ResetBotMemory("bot-main", "Chief Goat")
        assertEquals("Reset Chief Goat's memory?", resetMem.title)
        assertEquals("Reset bot memory", resetMem.confirmLabel)
        assertTrue(resetMem.message.contains("MEMORY.md"))

        // Select model + add same-provider backup + remove backup
        vm.apply(SettingsMutation.SelectBotModel("GPT-5 mini", "OpenAI"))
        vm.apply(SettingsMutation.AddBackupModel("gpt-5", "GPT-5", "OpenAI"))
        advanceUntilIdle()
        val withBackup = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.goatBot
        assertEquals("GPT-5 mini", withBackup.model)
        assertEquals(1, withBackup.backupModels.count { it.allowed })
        vm.apply(SettingsMutation.RemoveBackupModel("gpt-5"))
        advanceUntilIdle()
        assertEquals(0, (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.goatBot.backupModels.size)
    }

    @Test
    fun n310ChannelsFiltersCountAndDisconnect() = runTest(dispatcher) {
        val snapshot = SettingsSuiteFixtures.snapshot().copy(
            goatBot = SettingsGoatBotPrefs(homeComputer = "Mac Studio (Office)"),
            channels = listOf(
                SettingsChannel(SettingsChannelPlatform.SLACK, connected = true, workspaceLabel = "Acme", connectionId = "slack-1"),
                SettingsChannel(SettingsChannelPlatform.TELEGRAM, connected = true, workspaceLabel = "@avery", connectionId = "tg-1"),
            ),
        )
        assertEquals("2 connected channels", SettingsChannelsLogic.summaryStatusLabel(snapshot.channels))
        val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(snapshot))
        vm.load()
        advanceUntilIdle()

        vm.setChannelPlatformFilter(SettingsChannelPlatform.SLACK)
        val filtered = vm.uiState.value.page(SettingsRoute.CHANNELS)!!
        assertEquals(listOf(null, "Slack"), filtered.sections.map { it.title })

        vm.apply(SettingsMutation.Act(SettingsControlIds.CHANNEL_DISCONNECT_PREFIX + "slack-1"))
        advanceUntilIdle()
        val after = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot
        assertEquals("1 connected channel", SettingsChannelsLogic.summaryStatusLabel(after.channels))
        assertEquals(SettingsChannelStatus.DISABLED, after.channels.first { it.connectionId == "slack-1" }.status)
    }

    @Test
    fun n310ConnectorsRichApprovalsDraftToSendAndInstall() = runTest(dispatcher) {
        val emailApproval = SettingsConnectorApproval(
            id = "ap-mail",
            name = "Gmail",
            kind = SettingsConnectorApprovalKind.DRAFT_TO_SEND,
            originBotName = "Docs Bot",
            originRole = "subagent",
            fromLabel = "avery@example.com",
            to = listOf("team@example.com"),
            subject = "Release notes",
            bodyPreview = "Here is the summary.",
        )
        val installApproval = SettingsConnectorApproval(
            id = "ap-mcp",
            name = "Linear MCP",
            kind = SettingsConnectorApprovalKind.INSTALL,
            originThreadId = "thr_123",
            allowedDomains = listOf("api.linear.app"),
            readToolCount = 4,
            writeToolCount = 2,
            externalSendToolCount = 0,
        )
        assertEquals("Email Draft-to-Send approval", SettingsConnectorsLogic.approvalTitle(emailApproval))
        assertEquals("Approve & send", SettingsConnectorsLogic.approveButtonLabel(emailApproval))
        assertEquals("Requested by Docs Bot (subagent)", SettingsConnectorsLogic.originLabel(emailApproval))
        assertEquals("Approve install: Linear MCP", SettingsConnectorsLogic.approvalTitle(installApproval))
        assertEquals("Approve & install", SettingsConnectorsLogic.approveButtonLabel(installApproval))
        assertEquals("Requested from thread thr_123", SettingsConnectorsLogic.originLabel(installApproval))
        assertEquals("Tools: 4 read, 2 write, 0 external send", SettingsConnectorsLogic.toolsSummary(installApproval))

        val snapshot = SettingsSuiteFixtures.snapshot().copy(
            connectorApprovals = listOf(emailApproval, installApproval),
            connectors = listOf(
                SettingsConnector("gmail", "Gmail", SettingsConnectorStatus.NEEDS_RECONSENT, SettingsConnectorAccess.OFF),
            ),
        )
        val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(snapshot))
        vm.load()
        advanceUntilIdle()
        vm.apply(SettingsMutation.Act("connector.approve.ap-mail"))
        vm.apply(SettingsMutation.Act("connector.deny.ap-mcp"))
        vm.apply(SettingsMutation.Act(SettingsControlIds.CONNECTOR_RECONSENT_PREFIX + "gmail"))
        vm.apply(SettingsMutation.SetConnectorAccess("gmail", SettingsConnectorAccess.READ))
        advanceUntilIdle()
        val after = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot
        assertTrue(after.connectorApprovals.isEmpty())
        assertEquals(SettingsConnectorStatus.CONNECTED, after.connectors.first().status)
        assertEquals(SettingsConnectorAccess.READ, after.connectors.first().access)
    }

    @Test
    fun n311ArchivedThreadsSupportsEmptyCopySearchSortEnvFilterAndUnarchive() = runTest(dispatcher) {
        val emptySnapshot = SettingsSuiteFixtures.snapshot().copy(archived = emptyList())
        val emptyPage = SettingsPages.build(SettingsRoute.ARCHIVED_THREADS, emptySnapshot, SettingsPageUi())
        assertTrue("Empty archived threads must have empty sections so renderer shows empty state", emptyPage.sections.isEmpty())
        assertEquals("No archived threads", emptyPage.emptyTitle)
        assertEquals("Threads you archive will appear here.", emptyPage.emptyDetail)

        val populated = SettingsSuiteFixtures.snapshot().copy(
            archived = listOf(
                SettingsArchivedThread(
                    id = "t-old",
                    title = "Fix gradle lock",
                    machine = "Mac Studio (Office)",
                    archivedAtMillis = 1000L,
                    environmentId = "env-studio",
                    projectTitle = "goat",
                    branch = "goat2",
                ),
                SettingsArchivedThread(
                    id = "t-new",
                    title = "Ship Android parity",
                    machine = "cc-03 (Linux Builder)",
                    archivedAtMillis = 2000L,
                    environmentId = "env-build",
                    projectTitle = "goat",
                ),
            ),
        )
        assertEquals("Search archived threads", SettingsArchiveLogic.SEARCH_PLACEHOLDER)
        assertEquals("Unarchive Fix gradle lock", SettingsArchiveLogic.unarchiveAccessibility("Fix gradle lock"))

        val noMatch = SettingsPages.build(
            SettingsRoute.ARCHIVED_THREADS,
            populated,
            SettingsPageUi(archivedQuery = "zzzz-no-match"),
        )
        assertTrue(noMatch.sections.isEmpty())
        assertEquals("No matching threads", noMatch.emptyTitle)
        assertEquals("Try another search or environment.", noMatch.emptyDetail)

        val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(populated))
        vm.load()
        advanceUntilIdle()

        // Default is Newest first
        val newestFirst = vm.uiState.value.page(SettingsRoute.ARCHIVED_THREADS)!!
        assertEquals(
            listOf("Ship Android parity", "Fix gradle lock"),
            newestFirst.sections.flatMap { it.controls }.filterIsInstance<SettingsControl.Action>().map { it.label },
        )

        // Oldest first via setArchivedNewestFirst(false)
        vm.setArchivedNewestFirst(false)
        val oldestFirst = vm.uiState.value.page(SettingsRoute.ARCHIVED_THREADS)!!
        val unarchiveActions = oldestFirst.sections.flatMap { it.controls }.filterIsInstance<SettingsControl.Action>()
        assertEquals(listOf("Fix gradle lock", "Ship Android parity"), unarchiveActions.map { it.label })

        // Environment filter
        vm.setArchivedEnvironmentId("env-studio")
        val envFiltered = vm.uiState.value.page(SettingsRoute.ARCHIVED_THREADS)!!
        assertEquals(
            listOf("Fix gradle lock"),
            envFiltered.sections.flatMap { it.controls }.filterIsInstance<SettingsControl.Action>().map { it.label },
        )

        // Search query
        vm.setArchivedEnvironmentId(null)
        vm.setArchivedQuery("gradle")
        val searched = vm.uiState.value.page(SettingsRoute.ARCHIVED_THREADS)!!
        assertEquals(
            listOf("Fix gradle lock"),
            searched.sections.flatMap { it.controls }.filterIsInstance<SettingsControl.Action>().map { it.label },
        )

        // Unarchive removes the thread
        vm.setArchivedQuery("")
        vm.apply(SettingsMutation.Act(unarchiveActions.first().id))
        advanceUntilIdle()
        val after = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot
        assertEquals(listOf("t-new"), after.archived.map { it.id })
    }

    @Test
    fun n311ProjectOverviewScopeHintsRenamePinArchiveCheckoutsAndRemove() = runTest(dispatcher) {
        val checkouts = listOf(
            SettingsProjectCheckout("chk-1", "env-studio", "Mac Studio (Office)", "/Users/avery/goat", "studio.local"),
            SettingsProjectCheckout("chk-2", "env-build", "cc-03 (Linux Builder)", "/home/build/goat"),
        )
        val group = SettingsProjectGroup(
            key = "proj-goat",
            label = "goat",
            archived = false,
            pinned = false,
            checkouts = checkouts,
        )
        val unselected = SettingsSuiteFixtures.snapshot().copy(
            hubInputs = SettingsHubInputs(selectedProjectLabel = null),
            projectGroups = listOf(group),
        )
        val hintPage = SettingsPages.build(SettingsRoute.PROJECT_OVERVIEW, unselected, SettingsPageUi())
        assertTrue("Unselected project overview should have empty sections with scope filter hint", hintPage.sections.isEmpty())
        assertEquals(
            "Choose a project with the filter above to manage its name, checkouts and removal.",
            hintPage.emptyTitle,
        )

        // Project selected but scoped to an offline / non-matching environment
        val noMatchScope = SettingsScope(selectedEnvironmentIds = setOf("env-other"), selectedProjectKey = "proj-goat")
        assertEquals(ProjectOverviewState.NoCheckoutsInScope, SettingsProjectOverviewLogic.resolve(unselected, noMatchScope))
        val noMatchPage = SettingsPages.build(SettingsRoute.PROJECT_OVERVIEW, unselected, SettingsPageUi(scope = noMatchScope))
        assertEquals(
            "This project has no checkout on the selected connected environments. Change the filter above.",
            noMatchPage.emptyTitle,
        )

        val selected = unselected.copy(hubInputs = SettingsHubInputs(selectedProjectLabel = "goat"))
        val overviewPage = SettingsPages.build(SettingsRoute.PROJECT_OVERVIEW, selected, SettingsPageUi())
        val controls = overviewPage.sections.flatMap { it.controls }
        assertTrue(controls.filterIsInstance<SettingsControl.Toggle>().any { it.label == "Pin" })
        assertTrue(controls.filterIsInstance<SettingsControl.Action>().any { it.label == "Archive project" })
        assertEquals("2 checkouts", SettingsProjectOverviewLogic.checkoutCountLabel(2))
        assertEquals("Remove this project everywhere", SettingsProjectOverviewLogic.removeLabel(hasOtherMembers = false, visibleCount = 2))

        val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(selected))
        vm.load()
        advanceUntilIdle()
        vm.setScope(SettingsScope(selectedProjectKey = "proj-goat"))

        // Rename, Pin, Archive, then Unarchive
        vm.apply(SettingsMutation.RenameProject("proj-goat", "goat-core"))
        vm.apply(SettingsMutation.SetProjectPinned("proj-goat", true))
        vm.apply(SettingsMutation.SetProjectArchived("proj-goat", true))
        advanceUntilIdle()
        val edited = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.projectGroups.first()
        assertEquals("goat-core", edited.label)
        assertTrue(edited.pinned)
        assertTrue(edited.archived)
        assertEquals("Unarchive project", SettingsProjectOverviewLogic.archiveLabel(edited.archived))

        // Remove single checkout via confirm
        val removeChk = SettingsConfirmation.RemoveCheckout("proj-goat", "chk-2", "env-build", "/home/build/goat")
        assertEquals("Remove checkout", removeChk.title)
        vm.request(removeChk)
        vm.confirm(removeChk)
        advanceUntilIdle()
        assertEquals(
            listOf("chk-1"),
            (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.projectGroups.first().checkouts.map { it.id },
        )

        // Remove project via confirm
        val removeProj = SettingsConfirmation.RemoveProject("goat-core")
        vm.request(removeProj)
        vm.confirm(removeProj)
        advanceUntilIdle()
        val afterRemove = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot
        assertTrue(afterRemove.projectGroups.isEmpty())
        assertEquals(null, afterRemove.hubInputs.selectedProjectLabel)
    }

    @Test
    fun n303ScheduledTasksEmptyCopyRendersWithEmptySections() {
        val noEnvs = SettingsSuiteFixtures.snapshot().copy(
            environments = emptyList(),
            scheduledTasks = emptyList(),
        )
        val unpairedPage = SettingsPages.build(SettingsRoute.SCHEDULED_TASKS, noEnvs, SettingsPageUi())
        assertTrue("Scheduled tasks empty page must have empty sections so renderer shows emptyTitle", unpairedPage.sections.isEmpty())
        assertEquals("Connect an environment to view and create scheduled tasks.", unpairedPage.emptyTitle)

        val mismatch = SettingsPages.build(
            SettingsRoute.SCHEDULED_TASKS,
            SettingsSuiteFixtures.snapshot().copy(scheduledTasks = emptyList()),
            SettingsPageUi(scope = SettingsScope(selectedEnvironmentIds = setOf("env-nonexistent"))),
        )
        assertTrue(mismatch.sections.isEmpty())
        assertEquals("No environments match these filters. Change the filter above.", mismatch.emptyTitle)

        val connectedEmpty = SettingsSuiteFixtures.snapshot().copy(scheduledTasks = emptyList())
        val connectedPage = SettingsPages.build(SettingsRoute.SCHEDULED_TASKS, connectedEmpty, SettingsPageUi())
        assertTrue(connectedPage.sections.isEmpty())
        assertEquals("No scheduled tasks yet.", connectedPage.emptyTitle)

        val projectEmpty = SettingsPages.build(
            SettingsRoute.SCHEDULED_TASKS,
            connectedEmpty,
            SettingsPageUi(scope = SettingsScope(selectedProjectKey = "proj-goat")),
        )
        assertTrue(projectEmpty.sections.isEmpty())
        assertEquals("No tasks in this project.", projectEmpty.emptyTitle)

        val populated = connectedEmpty.copy(
            scheduledTasks = listOf(SettingsScheduledTask("task-1", "Morning check", "Weekdays at 9:00", enabled = true)),
        )
        val populatedPage = SettingsPages.build(SettingsRoute.SCHEDULED_TASKS, populated, SettingsPageUi())
        assertEquals(1, populatedPage.sections.size)
        assertEquals(null, populatedPage.emptyTitle)
    }
}
