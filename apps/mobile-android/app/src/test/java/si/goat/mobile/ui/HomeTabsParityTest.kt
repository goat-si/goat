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
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.InboxBucket
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.ThreadListActionCall
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.bots.botStatusLine
import si.goat.mobile.features.bots.BotRosterCore
import si.goat.mobile.features.inbox.InboxBiometricAuthorizer
import si.goat.mobile.features.inbox.InboxBiometricOutcome
import si.goat.mobile.features.inbox.InboxKindFilter
import si.goat.mobile.features.inbox.InboxViewMode
import si.goat.mobile.features.inbox.InboxViewModel
import si.goat.mobile.features.inbox.filterInboxWaitingItems
import si.goat.mobile.features.inbox.groupInboxItemsByMachine
import si.goat.mobile.features.inbox.inboxItemKindDisplayLabel
import si.goat.mobile.features.inbox.resolveFocusInboxItem
import si.goat.mobile.features.threads.list.SCRATCH_PROJECT_KEY
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2RowVariant
import si.goat.mobile.features.threads.list.ThreadRowAction
import si.goat.mobile.features.threads.list.ThreadRowActionContext
import si.goat.mobile.features.threads.list.ThreadRowActionResolver
import si.goat.mobile.features.threads.list.ThreadStatusTone
import si.goat.mobile.features.threads.list.ThreadsViewModel
import si.goat.mobile.features.threads.list.threadMatchesProject
import si.goat.mobile.features.threads.list.resolveDefaultSnoozePresets
import si.goat.mobile.features.threads.list.resolveThreadStatusWord
import si.goat.mobile.navigation.AccountMenuEntryId
import si.goat.mobile.navigation.AccountMenuRow
import si.goat.mobile.navigation.accountMenuRows
import si.goat.mobile.navigation.buildAccountMenuEntries
import si.goat.mobile.navigation.formatMachinePillLabel
import si.goat.mobile.navigation.formatPairedHostsStatus
import java.io.File

/**
 * Wave 3-A Android Home 4-Tabs & Account Popover 1:1 RN parity tests covering all 8 RN reference
 * screenshots (Threads list/rows/swipe/long-press/project-filter, Inbox grouped & focus modes,
 * Account popover, and Bots paired hero/list) reconciled against the Batch-1 A01/A02/A03/A04
 * integrated architecture.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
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

        // Shell accountMenuRows matches the exact same RN primary/secondary grouping and Media Studio gate.
        val shellPaired = accountMenuRows(canOpen = { true }, machineCount = 1)
        assertEquals(
            listOf(
                AccountMenuRow.ACCOUNT,
                AccountMenuRow.PAIRED_HOSTS,
                AccountMenuRow.PULL_REQUESTS,
                AccountMenuRow.MEDIA_STUDIO,
                AccountMenuRow.USAGE,
            ),
            shellPaired.primary,
        )
        assertEquals(listOf(AccountMenuRow.SETTINGS, AccountMenuRow.PAIR_MACHINE), shellPaired.secondary)

        // When no hosts are paired, Media Studio is hidden and badges are null.
        val unpairedEntries = buildAccountMenuEntries(
            pairedHostCount = 0,
            openPrCount = 0,
            canOpenMediaStudio = true,
        )
        assertFalse(unpairedEntries.any { it.id == AccountMenuEntryId.MEDIA_STUDIO })
        assertNull(unpairedEntries.first { it.id == AccountMenuEntryId.PAIRED_HOSTS }.badge)
        assertNull(unpairedEntries.first { it.id == AccountMenuEntryId.PULL_REQUESTS }.badge)
        assertFalse(accountMenuRows(canOpen = { true }, machineCount = 0).primary.contains(AccountMenuRow.MEDIA_STUDIO))
    }

    @Test
    fun machinePillLabelFormatsAllSelectedAndUnpairedStates() {
        assertEquals("Pair machine", formatMachinePillLabel(null, onlineCount = 0, totalCount = 0))
        assertEquals("All machines · 1/1", formatMachinePillLabel(null, onlineCount = 1, totalCount = 1))
        assertEquals("Demo Mac · 2/3", formatMachinePillLabel("Demo Mac", onlineCount = 2, totalCount = 3))
    }

    // ---- Screenshots 1-4: Threads rows, swipe-left settle/snooze, long-press menu, project filter ----

    @Test
    fun threadsRowVisualStatusAndIdleQuietRuleMatchRnPriorityRows() {
        val inputWord = resolveThreadStatusWord(ThreadListStatus.INPUT)
        assertNotNull(inputWord)
        assertEquals(ThreadStatusTone.FOCUS, inputWord!!.tone)
        assertFalse(inputWord.showsSpinner)

        val approvalWord = resolveThreadStatusWord(ThreadListStatus.APPROVAL)
        assertNotNull(approvalWord)
        assertEquals(ThreadStatusTone.WARNING, approvalWord!!.tone)
        assertFalse(approvalWord.showsSpinner)

        val workingWord = resolveThreadStatusWord(ThreadListStatus.WORKING)
        assertNotNull(workingWord)
        assertEquals(ThreadStatusTone.MUTED, workingWord!!.tone)
        assertTrue(workingWord.showsSpinner)

        // Idle/ready rows show zero status word (INV-08, PHIL-02).
        assertNull(resolveThreadStatusWord(ThreadListStatus.READY))
    }

    @Test
    fun threadLongPressContextMenuMatchesRnOrderAndDisabledForkSubtitle() {
        val active = ThreadSummary(
            id = "t-active",
            title = "Pick the release channel",
            projectName = "goat-mobile-demo",
            environmentName = "Demo Mac",
            updatedRelativeLabel = "55m",
            isPinned = false,
            isArchived = false,
        )
        val rowEntry = ThreadListV2Entry.ThreadRow(
            thread = active,
            variant = ThreadListV2RowVariant.CARD,
            status = ThreadListStatus.INPUT,
            statusWord = resolveThreadStatusWord(ThreadListStatus.INPUT),
            workingDurationLabel = null,
            isUnread = true,
            isWoke = false,
            isPinned = false,
            isSnoozed = false,
            snoozeWakeLabel = null,
            timeLabel = "55m",
            depth = 0,
            providerId = "codex",
            providerHistory = emptyList(),
            folderAndOriginLabel = "goat-mobile-demo",
            hasProject = true,
            lastError = null,
            searchExcerpt = null,
            showWorktreeGlyph = false,
            prControl = null,
            machineLabel = "Demo Mac",
            hasQueuedMessages = false,
            showTrailingDivider = true,
        )
        val forkDisabledReason = "This thread has no turn to fork from yet."
        val allCalls = setOf(
            ThreadListActionCall.SETTLE,
            ThreadListActionCall.UNSETTLE,
            ThreadListActionCall.SNOOZE,
            ThreadListActionCall.UNSNOOZE,
            ThreadListActionCall.PIN,
            ThreadListActionCall.FORK,
            ThreadListActionCall.ARCHIVE,
            ThreadListActionCall.DELETE,
        )
        val menu = ThreadRowActionResolver.resolveMenu(
            ThreadRowActionContext(
                entry = rowEntry,
                metadata = ThreadListItemMetadata(
                    threadId = active.id,
                    environmentId = active.environmentId,
                    canFork = false,
                    forkDisabledReason = forkDisabledReason,
                ),
                availableCalls = allCalls,
                snoozePresets = resolveDefaultSnoozePresets(nowEpochMs = 1_700_000_000_000L, is24Hour = true),
            ),
        )
        val coreOrder = menu.map { it.id }.filter {
            it in setOf("copy-thread", "fork:current", "copy-thread-id", "settle", "snooze", "pin")
        }
        assertEquals(
            listOf("copy-thread", "fork:current", "copy-thread-id", "settle", "snooze", "pin"),
            coreOrder,
        )
        val fork = menu.first { it.id == "fork:current" }
        assertTrue(fork.disabled)
        assertEquals(forkDisabledReason, fork.subtitle)
        val snooze = menu.first { it.id == "snooze" }
        assertTrue(snooze.children.isNotEmpty())

        // Settled/slim rows offer Un-settle and hide Snooze.
        val settledMenu = ThreadRowActionResolver.resolveMenu(
            ThreadRowActionContext(
                entry = rowEntry.copy(variant = ThreadListV2RowVariant.SLIM, isSettled = true),
                metadata = ThreadListItemMetadata(
                    threadId = active.id,
                    environmentId = active.environmentId,
                    isSettled = true,
                ),
                availableCalls = allCalls,
                snoozePresets = resolveDefaultSnoozePresets(nowEpochMs = 1_700_000_000_000L, is24Hour = true),
            ),
        )
        assertTrue(settledMenu.any { it.id == "unsettle" && it.title == "Un-settle" })
        assertFalse(settledMenu.any { it.id == "snooze" })
    }

    @Test
    fun threadsSearchToggleProjectFilterTerminalsAndSwipeSettleSnoozeUndoWork() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val vm = ThreadsViewModel(coreClient = client, scope = backgroundScope)

        // Search starts collapsed; openSearch opens & cancelSearch clears
        assertFalse(vm.uiState.value.isSearchOpen)
        vm.openSearch()
        assertTrue(vm.uiState.value.isSearchOpen)
        vm.updateSearchQuery("backoff")
        assertEquals(1, vm.uiState.value.flatThreads.size)
        vm.cancelSearch()
        assertFalse(vm.uiState.value.isSearchOpen)
        assertEquals("", vm.uiState.value.searchQuery)
        assertEquals(3, vm.uiState.value.flatThreads.size)

        // Project filter: All projects -> specific project -> No project -> All projects
        assertNull(vm.uiState.value.selectedProject)
        assertTrue(vm.uiState.value.availableProjects.any { it.key == "goat" })
        assertTrue(vm.uiState.value.availableProjects.any { it.key == "goat-docs" })

        vm.selectProject("goat-docs")
        assertEquals("goat-docs", vm.uiState.value.selectedProject?.key)
        assertEquals(1, vm.uiState.value.flatThreads.size)
        assertEquals("thread-fleet-sync", vm.uiState.value.flatThreads.single().id)

        // Selecting a scratch project key matches only threads without a project; when none exist
        // in the active workspace, ThreadsViewModel avoids trapping the user on an empty stale filter.
        assertFalse(threadMatchesProject(vm.uiState.value.flatThreads.single(), SCRATCH_PROJECT_KEY))
        assertTrue(
            threadMatchesProject(
                ThreadSummary(
                    id = "scratch-1",
                    title = "Quick note",
                    projectName = "",
                    environmentName = "Mac Studio (Office)",
                    updatedRelativeLabel = "1m",
                ),
                SCRATCH_PROJECT_KEY,
            ),
        )
        vm.selectProject(SCRATCH_PROJECT_KEY)
        assertNull(vm.uiState.value.selectedProject)

        vm.selectProject(null)
        assertEquals(3, vm.uiState.value.flatThreads.size)

        // Terminals filter toggle
        assertFalse(vm.uiState.value.terminalsSelected)
        vm.toggleTerminals()
        assertTrue(vm.uiState.value.terminalsSelected)
        vm.toggleTerminals()
        assertFalse(vm.uiState.value.terminalsSelected)

        // Swipe-left Snooze removes thread from active Priority list and Undo restores it
        val snoozeTarget = vm.uiState.value.listItems
            .filterIsInstance<ThreadListV2Entry.ThreadRow>()
            .first { it.thread.id == "thread-m3b" }
        val snoozePreset = resolveDefaultSnoozePresets(nowEpochMs = vm.currentClockEpochMs(), is24Hour = true).first()
        vm.performRowAction(
            action = ThreadRowAction.Snooze(snoozePreset.snoozedUntilEpochMs, snoozePreset.whenLabel),
            entry = snoozeTarget,
        )
        assertNotNull(vm.uiState.value.rowActions.undoNotice)
        vm.undoLastAction()
        assertNull(vm.uiState.value.rowActions.undoNotice)
        assertTrue(vm.uiState.value.flatThreads.any { it.id == "thread-m3b" })

        // Swipe-left Settle settles thread and Undo restores it
        val settleTarget = vm.uiState.value.listItems
            .filterIsInstance<ThreadListV2Entry.ThreadRow>()
            .first { it.thread.id == "thread-pen-relay" }
        vm.performRowAction(action = ThreadRowAction.Settle, entry = settleTarget)
        assertNotNull(vm.uiState.value.rowActions.undoNotice)
        vm.undoLastAction()
        assertNull(vm.uiState.value.rowActions.undoNotice)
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
        val nowMs = 1_700_000_600_000L
        val singleRunningBot = BotRosterEntry(
            id = "goat-main",
            name = "GOAT",
            isMain = true,
            working = true,
            startedAtMs = nowMs - 120_000L,
        )
        val heroStatus = botStatusLine(singleRunningBot, computer = "Demo Mac", nowMs = nowMs)
        assertTrue(heroStatus.working)
        assertFalse(heroStatus.needsYou)
        assertEquals("Working 2m · Demo Mac", heroStatus.subtitle)

        val singleSections = BotRosterCore.sections(listOf(singleRunningBot), pinnedIds = emptyList(), showAll = false)
        assertEquals(1, singleSections.pinned.size)
        assertTrue(singleSections.unpinned.isEmpty())

        val roster = listOf(
            BotRosterEntry(id = "bot-main", name = "GOAT", isMain = true),
            BotRosterEntry(id = "bot-triage", name = "Triage Bot", waiting = true),
            BotRosterEntry(id = "bot-docs", name = "Docs Bot"),
            BotRosterEntry(id = "bot-release", name = "Release Bot"),
            BotRosterEntry(id = "bot-qa", name = "QA Bot"),
            BotRosterEntry(id = "bot-ops", name = "Ops Bot"),
            BotRosterEntry(id = "bot-extra", name = "Extra Bot"),
        )
        val defaultSections = BotRosterCore.sections(roster, pinnedIds = null, showAll = false)
        assertEquals(3, defaultSections.pinned.size)
        assertEquals("bot-main", defaultSections.pinned.first().id)
        assertEquals(4, defaultSections.unpinned.size)
        assertTrue(defaultSections.canPinMore)

        // Pinning promotes unpinned bots into pinned grid (capped at 6) and main bot stays pinned.
        val pinnedFour = BotRosterCore.sections(
            roster,
            pinnedIds = listOf("bot-triage", "bot-docs", "bot-release"),
            showAll = false,
        )
        assertEquals(4, pinnedFour.pinned.size)
        assertEquals("bot-main", pinnedFour.pinned.first().id)
        assertEquals(3, pinnedFour.unpinned.size)

        val cappedSections = BotRosterCore.sections(
            roster,
            pinnedIds = roster.map { it.id },
            showAll = false,
        )
        assertEquals(6, cappedSections.pinned.size)
        assertFalse(cappedSections.canPinMore)
        assertEquals("Behind the main bot the order is by name, so Triage is the seventh", listOf("bot-triage"), cappedSections.unpinned.map { it.id })

        // Unpinning returns the bot to unpinned rows.
        val unpinnedRelease = BotRosterCore.sections(
            roster,
            pinnedIds = listOf("bot-triage", "bot-docs"),
            showAll = false,
        )
        assertEquals(3, unpinnedRelease.pinned.size)
        assertTrue(unpinnedRelease.unpinned.any { it.id == "bot-release" })

        // Machine filter switches bot roster machine cleanly via GoatBotRosterClient.
        val client = PreviewGoatCoreClient()
        assertEquals(CoreActionResult.Accepted, client.selectBotRosterMachine("host-cloud-pen"))
        assertEquals("host-cloud-pen", client.botRoster.value.environmentId)
        assertEquals("Cloud Hub EU", client.botRoster.value.computerLabel)
        assertEquals(CoreActionResult.Accepted, client.selectBotRosterMachine(null))
        assertEquals("host-mac-lan", client.botRoster.value.environmentId)
    }

    // ---- Design System & Structural Guardrails ----

    @Test
    fun newHomeChromeFilesRespectOpaqueOverlays12spFloorAndDockWiring() {
        val accountSrc = source("navigation/AccountMenuPopover.kt")
        val chromeSrc = source("navigation/HomeChromeParts.kt")
        val shellSrc = source("navigation/WorkspaceShell.kt")
        val swipeSrc = source("designsystem/components/GoatRowInteractionComponents.kt")
        val inboxGroupSrc = source("designsystem/components/GoatInboxGroup.kt")
        val botsRosterSrc = source("features/bots/tab/BotsRosterContent.kt")
        val inboxVmSrc = source("features/inbox/InboxViewModel.kt")

        // 12sp hard floor on AccountMenuPopover and HomeChromeParts
        listOf(
            "navigation/AccountMenuPopover.kt" to accountSrc,
            "navigation/HomeChromeParts.kt" to chromeSrc,
        ).forEach { (path, content) ->
            assertFalse("$path must not use labelSmall", content.contains("labelSmall"))
            val subFloor = Regex("""\b([0-9]|10|11)\.sp\b""").find(content)
            assertNull("$path must not hardcode <12.sp (${subFloor?.value})", subFloor)
        }

        // AccountMenuPopover is 100% opaque card surface (INV-06), scrollable, and uses sibling backdrop
        assertTrue(accountSrc.contains("color = colors.card"))
        assertTrue(accountSrc.contains("verticalScroll(rememberScrollState())"))
        assertFalse(accountSrc.contains("onClick = {}"))
        assertTrue(shellSrc.contains("WorkspaceAccountMenu("))
        assertTrue(accountSrc.contains("internal fun WorkspaceAccountMenu("))
        assertTrue(shellSrc.contains("GoatFloatingDockLayout("))
        assertTrue(chromeSrc.contains("GoatCapsuleDock("))

        // C-Gate R1 P1 structural regressions: swipe tray guarded when closed, 48dp inbox pills, unpin semantics
        assertTrue(swipeSrc.contains("if (offsetPx < -1f || revealed)"))
        assertTrue(inboxGroupSrc.contains("heightIn(min = GoatTokens.MinTouchTarget)"))
        assertTrue(botsRosterSrc.contains("R.string.bot_roster_unpin_name"))

        // Inbox approvals stay fail-closed gated on biometric verification
        assertTrue(
            "InboxViewModel must keep protected approvals fail-closed gated on biometric authorization",
            inboxVmSrc.contains("FailClosedInboxBiometricAuthorizer") &&
                inboxVmSrc.contains("requiresBiometricProtection()"),
        )
    }

    private fun source(relativeUnderMobile: String): String {
        val relative = "src/main/java/si/goat/mobile/$relativeUnderMobile"
        val file = listOf(File(relative), File("app/$relative"), File("apps/mobile-android/app/$relative"))
            .firstOrNull { it.isFile } ?: error("missing $relative")
        return file.readText()
    }
}
