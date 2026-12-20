package si.goat.mobile.ui

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.BotRunStatus
import si.goat.mobile.core.BotSummary
import si.goat.mobile.core.InboxBucket
import si.goat.mobile.core.InboxItemKind
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.ThreadSummary
import si.goat.mobile.ui.features.bots.BotsViewModel
import si.goat.mobile.ui.features.bots.MAX_PINNED_BOTS
import si.goat.mobile.ui.features.bots.formatBotHeroStatus
import si.goat.mobile.ui.features.bots.partitionBotRoster
import si.goat.mobile.ui.features.inbox.InboxBiometricAuthorizer
import si.goat.mobile.ui.features.inbox.InboxBiometricOutcome
import si.goat.mobile.ui.features.inbox.InboxKindFilter
import si.goat.mobile.ui.features.inbox.InboxViewMode
import si.goat.mobile.ui.features.inbox.InboxViewModel
import si.goat.mobile.ui.features.inbox.filterInboxWaitingItems
import si.goat.mobile.ui.features.inbox.groupInboxItemsByMachine
import si.goat.mobile.ui.features.inbox.inboxItemKindDisplayLabel
import si.goat.mobile.ui.features.inbox.resolveFocusInboxItem
import si.goat.mobile.ui.features.threads.NO_PROJECT_FILTER_KEY
import si.goat.mobile.ui.features.threads.ThreadRowContextMenuItemId
import si.goat.mobile.ui.features.threads.ThreadRowVisualStatus
import si.goat.mobile.ui.features.threads.ThreadSnoozePreset
import si.goat.mobile.ui.features.threads.ThreadsViewModel
import si.goat.mobile.ui.features.threads.buildThreadRowContextMenuItems
import si.goat.mobile.ui.features.threads.resolveThreadRowVisualStatus
import si.goat.mobile.ui.features.threads.shouldRecedeThreadRow
import si.goat.mobile.ui.workspace.AccountMenuEntryId
import si.goat.mobile.ui.workspace.buildAccountMenuEntries
import si.goat.mobile.ui.workspace.formatMachinePillLabel
import si.goat.mobile.ui.workspace.formatPairedHostsStatus
import java.io.File

/**
 * Wave 3-A Android Home 4-Tabs & Account Popover 1:1 RN parity tests covering all 8 RN reference
 * screenshots (Threads list/rows/swipe/long-press/project-filter, Inbox grouped & focus modes,
 * Account popover, and Bots paired hero/list).
 */
@OptIn(ExperimentalCoroutinesApi::class)
class HomeTabsParityTest {

    // ---- Screenshot 7: Account Menu Popover ----

    @Test
    fun accountPopoverSubtitleAndEntriesMatchRnContract() {
        assertEquals("No hosts paired", formatPairedHostsStatus(onlineCount = 0, totalCount = 0))
        assertEquals("1 of 1 paired host online", formatPairedHostsStatus(onlineCount = 1, totalCount = 1))
        assertEquals("0 of 1 paired host online", formatPairedHostsStatus(onlineCount = 0, totalCount = 1))
        assertEquals("2 of 3 paired hosts online", formatPairedHostsStatus(onlineCount = 2, totalCount = 3))
        assertEquals("1 of 1 paired host online", formatPairedHostsStatus(onlineCount = 5, totalCount = 1))

        val pairedEntries = buildAccountMenuEntries(
            pairedHostCount = 1,
            openPrCount = 2,
            canOpenMediaStudio = true,
        )
        assertEquals(
            listOf(
                AccountMenuEntryId.ACCOUNT,
                AccountMenuEntryId.PAIRED_HOSTS,
                AccountMenuEntryId.PULL_REQUESTS,
                AccountMenuEntryId.MEDIA_STUDIO,
                AccountMenuEntryId.USAGE,
                AccountMenuEntryId.SETTINGS,
                AccountMenuEntryId.PAIR_MACHINE,
            ),
            pairedEntries.map { it.id },
        )
        assertEquals("1", pairedEntries.first { it.id == AccountMenuEntryId.PAIRED_HOSTS }.badge)
        assertEquals("2", pairedEntries.first { it.id == AccountMenuEntryId.PULL_REQUESTS }.badge)
        assertEquals(0, pairedEntries.first { it.id == AccountMenuEntryId.USAGE }.group)
        assertEquals(1, pairedEntries.first { it.id == AccountMenuEntryId.SETTINGS }.group)
        assertEquals(1, pairedEntries.first { it.id == AccountMenuEntryId.PAIR_MACHINE }.group)

        // When no hosts are paired, Media Studio is hidden and badges are null.
        val unpairedEntries = buildAccountMenuEntries(
            pairedHostCount = 0,
            openPrCount = 0,
            canOpenMediaStudio = true,
        )
        assertFalse(unpairedEntries.any { it.id == AccountMenuEntryId.MEDIA_STUDIO })
        assertNull(unpairedEntries.first { it.id == AccountMenuEntryId.PAIRED_HOSTS }.badge)
        assertNull(unpairedEntries.first { it.id == AccountMenuEntryId.PULL_REQUESTS }.badge)
    }

    @Test
    fun machinePillLabelFormatsAllSelectedAndUnpairedStates() {
        assertEquals("Pair machine", formatMachinePillLabel(null, onlineCount = 0, totalCount = 0))
        assertEquals("All machines · 1/1", formatMachinePillLabel(null, onlineCount = 1, totalCount = 1))
        assertEquals("Demo Mac · 2/3", formatMachinePillLabel("Demo Mac", onlineCount = 2, totalCount = 3))
    }

    // ---- Screenshots 1-4: Threads rows, swipe-left settle/snooze, long-press menu, project filter ----

    @Test
    fun threadsRowVisualStatusAndRecedeRuleMatchRnPriorityRows() {
        val base = ThreadSummary(
            id = "t1",
            title = "Pick the release channel",
            projectName = "goat-mobile-demo",
            environmentName = "Demo Mac",
            updatedRelativeLabel = "55m",
        )

        val inputStatus = resolveThreadRowVisualStatus(base.copy(needsAttention = true), InboxItemKind.QUESTION)
        assertEquals(ThreadRowVisualStatus.INPUT, inputStatus)
        assertFalse(shouldRecedeThreadRow(inputStatus))

        val approvalStatus = resolveThreadRowVisualStatus(base.copy(needsAttention = true), InboxItemKind.APPROVAL)
        assertEquals(ThreadRowVisualStatus.APPROVAL, approvalStatus)
        assertFalse(shouldRecedeThreadRow(approvalStatus))

        val workingStatus = resolveThreadRowVisualStatus(base.copy(isRunning = true), null)
        assertEquals(ThreadRowVisualStatus.WORKING, workingStatus)
        assertTrue(shouldRecedeThreadRow(workingStatus))

        val idleStatus = resolveThreadRowVisualStatus(base, null)
        assertEquals(ThreadRowVisualStatus.IDLE, idleStatus)
        assertFalse(shouldRecedeThreadRow(idleStatus))
    }

    @Test
    fun threadLongPressContextMenuMatchesScreenshotOrderAndDisabledForkSubtitle() {
        val active = ThreadSummary(
            id = "t-active",
            title = "Pick the release channel",
            projectName = "goat-mobile-demo",
            environmentName = "Demo Mac",
            updatedRelativeLabel = "55m",
            isPinned = false,
            isArchived = false,
        )
        val items = buildThreadRowContextMenuItems(active, canFork = false)
        assertEquals(
            listOf(
                ThreadRowContextMenuItemId.COPY_THREAD,
                ThreadRowContextMenuItemId.FORK_THREAD,
                ThreadRowContextMenuItemId.COPY_THREAD_ID,
                ThreadRowContextMenuItemId.SETTLE_OR_RESTORE,
                ThreadRowContextMenuItemId.SNOOZE,
                ThreadRowContextMenuItemId.PIN_OR_UNPIN,
                ThreadRowContextMenuItemId.MORE,
            ),
            items.map { it.id },
        )
        assertEquals(
            listOf("Copy thread", "Fork thread", "Copy thread ID", "Settle", "Snooze", "Pin", "More"),
            items.map { it.title },
        )
        val fork = items.first { it.id == ThreadRowContextMenuItemId.FORK_THREAD }
        assertFalse(fork.enabled)
        assertEquals("This thread has no turn to fork from yet.", fork.subtitle)
        assertTrue(items.first { it.id == ThreadRowContextMenuItemId.SNOOZE }.hasSubmenu)
        assertTrue(items.first { it.id == ThreadRowContextMenuItemId.MORE }.hasSubmenu)

        val archived = active.copy(isArchived = true)
        val archivedItems = buildThreadRowContextMenuItems(archived, canFork = false)
        assertEquals("Restore", archivedItems.first { it.id == ThreadRowContextMenuItemId.SETTLE_OR_RESTORE }.title)
        assertFalse(archivedItems.any { it.id == ThreadRowContextMenuItemId.SNOOZE })
        assertFalse(archivedItems.any { it.id == ThreadRowContextMenuItemId.PIN_OR_UNPIN })
    }

    @Test
    fun threadsSearchToggleProjectFilterAndSwipeSettleSnoozeUndoWork() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val vm = ThreadsViewModel(coreClient = client, scope = backgroundScope)

        // Search starts collapsed; toggle opens & clears on close
        assertFalse(vm.uiState.value.isSearchOpen)
        vm.toggleSearchOpen()
        assertTrue(vm.uiState.value.isSearchOpen)
        vm.updateSearchQuery("backoff")
        assertEquals(1, vm.uiState.value.flatThreads.size)
        vm.toggleSearchOpen()
        assertFalse(vm.uiState.value.isSearchOpen)
        assertEquals("", vm.uiState.value.searchQuery)
        assertEquals(3, vm.uiState.value.flatThreads.size)

        // Project filter: All projects -> specific project -> No project -> All projects
        assertEquals("All projects", vm.uiState.value.selectedProjectDisplayLabel)
        assertTrue("goat" in vm.uiState.value.availableProjects)
        assertTrue("goat-docs" in vm.uiState.value.availableProjects)

        vm.selectProject("goat-docs")
        assertEquals("goat-docs", vm.uiState.value.selectedProjectDisplayLabel)
        assertEquals(1, vm.uiState.value.flatThreads.size)
        assertEquals("thread-fleet-sync", vm.uiState.value.flatThreads.single().id)

        vm.selectProject(NO_PROJECT_FILTER_KEY)
        assertEquals("No project", vm.uiState.value.selectedProjectDisplayLabel)
        assertEquals(0, vm.uiState.value.flatThreads.size)

        vm.selectProject(null)
        assertEquals(3, vm.uiState.value.flatThreads.size)

        // Terminals filter toggle
        assertFalse(vm.uiState.value.terminalsFilterSelected)
        vm.toggleTerminalsFilter()
        assertTrue(vm.uiState.value.terminalsFilterSelected)
        vm.toggleTerminalsFilter()
        assertFalse(vm.uiState.value.terminalsFilterSelected)

        // Swipe-left Snooze removes thread from active Priority list and pins exact linkedInboxItemId
        val target = vm.uiState.value.flatThreads.first { it.id == "thread-m3b" }
        vm.snoozeThread(target, ThreadSnoozePreset.ONE_HOUR)
        assertFalse(vm.uiState.value.flatThreads.any { it.id == "thread-m3b" })
        val undoSnooze = vm.uiState.value.undoSnooze
        assertNotNull(undoSnooze)
        assertEquals("appr-release-1", undoSnooze!!.linkedInboxItemId)

        vm.undoLastSnooze()
        assertNull(vm.uiState.value.undoSnooze)
        assertTrue(vm.uiState.value.flatThreads.any { it.id == "thread-m3b" })

        // Swipe-left Settle archives thread and Undo restores it
        val settleTarget = vm.uiState.value.flatThreads.first { it.id == "thread-pen-relay" }
        vm.settleThread(settleTarget)
        assertFalse(vm.uiState.value.flatThreads.any { it.id == "thread-pen-relay" })
        assertNotNull(vm.uiState.value.undoArchive)
        vm.undoLastArchiveChange()
        assertTrue(vm.uiState.value.flatThreads.any { it.id == "thread-pen-relay" })
    }

    // ---- Screenshots 5-6: Inbox Grouped & Focus Modes ----

    @Test
    fun inboxGroupedAndFocusModeFiltersAccordionAndFocusCyclingWork() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val vm = InboxViewModel(
            coreClient = client,
            scope = backgroundScope,
            biometricAuthorizer = InboxBiometricAuthorizer { InboxBiometricOutcome.Authorized },
        )

        // Defaults to Grouped view with 2 waiting items grouped under Mac Studio (Office)
        assertEquals(InboxViewMode.GROUPED, vm.uiState.value.viewMode)
        assertEquals(InboxKindFilter.ALL, vm.uiState.value.kindFilter)
        assertEquals(2, vm.uiState.value.waitingItems.size)
        assertEquals(1, vm.uiState.value.approvalCount)
        assertEquals(1, vm.uiState.value.questionCount)
        assertEquals(1, vm.uiState.value.machineGroups.size)
        assertEquals("Mac Studio (Office)", vm.uiState.value.machineGroups.single().environmentName)
        assertEquals(2, vm.uiState.value.machineGroups.single().items.size)
        assertEquals("Approval", inboxItemKindDisplayLabel(InboxItemKind.APPROVAL))
        assertEquals("Question", inboxItemKindDisplayLabel(InboxItemKind.QUESTION))

        // Single-open accordion expand / collapse
        assertNull(vm.uiState.value.expandedItemId)
        vm.toggleExpandedItem("appr-release-1")
        assertEquals("appr-release-1", vm.uiState.value.expandedItemId)
        vm.toggleExpandedItem("ask-privacy-1")
        assertEquals("ask-privacy-1", vm.uiState.value.expandedItemId)
        vm.toggleExpandedItem("ask-privacy-1")
        assertNull(vm.uiState.value.expandedItemId)

        // Kind filters narrow waitingItems accurately
        vm.setKindFilter(InboxKindFilter.APPROVALS)
        assertEquals(1, vm.uiState.value.waitingItems.size)
        assertEquals("appr-release-1", vm.uiState.value.waitingItems.single().id)

        vm.setKindFilter(InboxKindFilter.QUESTIONS)
        assertEquals(1, vm.uiState.value.waitingItems.size)
        assertEquals("ask-privacy-1", vm.uiState.value.waitingItems.single().id)

        vm.setKindFilter(InboxKindFilter.SNOOZED)
        assertEquals(1, vm.uiState.value.waitingItems.size)
        assertEquals(InboxBucket.SNOOZED, vm.uiState.value.waitingItems.single().bucket)

        vm.setKindFilter(InboxKindFilter.ALL)

        // Focus mode cycles cleanly through waiting items
        vm.setViewMode(InboxViewMode.FOCUS)
        assertEquals(InboxViewMode.FOCUS, vm.uiState.value.viewMode)
        val first = resolveFocusInboxItem(vm.uiState.value.waitingItems, vm.uiState.value.focusIndex)!!
        assertEquals(1, first.second)
        assertEquals("appr-release-1", first.first.id)

        vm.nextFocusItem()
        val second = resolveFocusInboxItem(vm.uiState.value.waitingItems, vm.uiState.value.focusIndex)!!
        assertEquals(2, second.second)
        assertEquals("ask-privacy-1", second.first.id)

        vm.nextFocusItem()
        val wrapped = resolveFocusInboxItem(vm.uiState.value.waitingItems, vm.uiState.value.focusIndex)!!
        assertEquals(1, wrapped.second)

        // Typing a draft then selecting a radio option clears stale draft so the chosen option submits
        vm.updateDraftAnswer("ask-privacy-1", "stale custom text")
        vm.selectAnswerOption("ask-privacy-1", "Safe generic (Recommended)")
        assertNull(vm.uiState.value.draftAnswers["ask-privacy-1"])
        vm.submitAnswer("ask-privacy-1")
        assertEquals(1, vm.uiState.value.needsYouCount)
        assertEquals(0, vm.uiState.value.questionCount)
        assertEquals(
            "Answered: Safe generic (Recommended)",
            client.workspace.value.inboxItems.first { it.id == "ask-privacy-1" }.resolvedLabel,
        )

        // Pure helper edge checks
        assertNull(resolveFocusInboxItem(emptyList(), 0))
        assertEquals(
            0,
            filterInboxWaitingItems(client.workspace.value.inboxItems, InboxKindFilter.ALL, "Nonexistent").size,
        )
        assertEquals(
            1,
            groupInboxItemsByMachine(vm.uiState.value.waitingItems).size,
        )
    }

    // ---- Screenshot 8: Bots Paired Hero & Roster ----

    @Test
    fun botsHeroStatusPartitioningAndMachineFilterMatchRnPairedTab() = runTest(UnconfinedTestDispatcher()) {
        val singleRunningBot = BotSummary(
            id = "goat-main",
            name = "GOAT",
            environmentName = "Demo Mac",
            status = BotRunStatus.RUNNING,
            statusDetail = "Check Settings on GOAT Dev...",
            activeThreadCount = 2,
        )
        assertEquals("Running (2) Check Settings on GOAT Dev...", formatBotHeroStatus(singleRunningBot))

        val (singlePinned, singleRows) = partitionBotRoster(listOf(singleRunningBot), emptySet())
        assertEquals(1, singlePinned.size)
        assertTrue(singleRows.isEmpty())

        val client = PreviewGoatCoreClient()
        val vm = BotsViewModel(coreClient = client, scope = backgroundScope, onOpenThread = {})
        val (pinned, unpinned) = partitionBotRoster(vm.uiState.value.visibleBots, vm.uiState.value.pinnedBotIds)
        assertEquals("bot-android", pinned.single().id)
        assertEquals(2, unpinned.size)
        // Needs-attention bot sorts first in unpinned rows
        assertEquals("bot-triage", unpinned.first().id)

        // Pinning promotes bot into pinned grid (capped at MAX_PINNED_BOTS)
        vm.togglePinBot("bot-triage")
        val (pinnedAfter, unpinnedAfter) = partitionBotRoster(vm.uiState.value.visibleBots, vm.uiState.value.pinnedBotIds)
        assertEquals(2, pinnedAfter.size)
        assertEquals(1, unpinnedAfter.size)
        assertTrue(pinnedAfter.size <= MAX_PINNED_BOTS)

        // Machine filter narrows bots cleanly
        vm.selectMachine("Cloud Hub EU")
        assertEquals(1, vm.uiState.value.visibleBots.size)
        assertEquals("bot-docs", vm.uiState.value.visibleBots.single().id)
        vm.clearFilters()
        assertEquals(3, vm.uiState.value.visibleBots.size)
    }

    // ---- Design System & Structural Guardrails ----

    @Test
    fun newHomeChromeFilesRespectOpaqueOverlays12spFloorAndDockWiring() {
        val accountSrc = source("ui/workspace/AccountMenuPopover.kt")
        val chromeSrc = source("ui/workspace/HomeChromeParts.kt")
        val shellSrc = source("ui/workspace/WorkspaceShell.kt")
        val inboxSrc = source("ui/features/inbox/InboxComponents.kt")

        // 12sp hard floor on new files
        listOf(
            "ui/workspace/AccountMenuPopover.kt" to accountSrc,
            "ui/workspace/HomeChromeParts.kt" to chromeSrc,
        ).forEach { (path, content) ->
            assertFalse("$path must not use labelSmall", content.contains("labelSmall"))
            val subFloor = Regex("""\b([0-9]|10|11)\.sp\b""").find(content)
            assertNull("$path must not hardcode <12.sp (${subFloor?.value})", subFloor)
        }

        // AccountMenuPopover is 100% opaque card surface (INV-06), scrollable, and uses sibling scrim
        assertTrue(accountSrc.contains("color = colors.card"))
        assertTrue(accountSrc.contains("verticalScroll(rememberScrollState())"))
        assertFalse(accountSrc.contains("onClick = {}"))
        assertTrue(shellSrc.contains("AccountMenuPopover("))
        assertTrue(shellSrc.contains("GoatFloatingDockLayout("))
        assertTrue(chromeSrc.contains("GoatCapsuleDock("))

        // C-Gate R1 P1 structural regressions: swipe tray guarded when closed, 48dp segmented & unpin targets
        val threadsSrc = source("ui/features/threads/ThreadsComponents.kt")
        val botsSrc = source("ui/features/bots/BotsComponents.kt")
        assertTrue(threadsSrc.contains("if (showSwipeTray)"))
        assertTrue(inboxSrc.contains("minWidth = 68.dp, minHeight = GoatLayout.MinTouchTarget"))
        assertTrue(botsSrc.contains("contentDescription = \"Unpin \${bot.name}\""))

        // Inbox Allow session stays fail-closed gated on biometric requirement
        assertTrue(
            "InboxComponents must keep Allow session gated on !requiresBiometric",
            inboxSrc.contains("onAllowSession != null && !requiresBiometric"),
        )
    }

    private fun source(relativeUnderMobile: String): String {
        val relative = "src/main/java/si/goat/mobile/$relativeUnderMobile"
        val file = listOf(File(relative), File("app/$relative"), File("apps/mobile-android/app/$relative"))
            .firstOrNull { it.isFile } ?: error("missing $relative")
        return file.readText()
    }
}
