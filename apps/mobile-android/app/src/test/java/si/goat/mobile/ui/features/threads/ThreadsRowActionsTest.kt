package si.goat.mobile.ui.features.threads

import java.time.ZoneId
import java.time.ZonedDateTime
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.ThreadListActionCall
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.list.CustomSnoozeInput
import si.goat.mobile.features.threads.list.ResolvedSnoozePreset
import si.goat.mobile.features.threads.list.SnoozeDurationUnit
import si.goat.mobile.features.threads.list.THREAD_UNDO_NOTICE_DURATION_MS
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2RowVariant
import si.goat.mobile.features.threads.list.ThreadRowAction
import si.goat.mobile.features.threads.list.ThreadRowActionContext
import si.goat.mobile.features.threads.list.ThreadRowActionResolver
import si.goat.mobile.features.threads.list.ThreadTitleRenameResolution
import si.goat.mobile.features.threads.list.ThreadUndoActionKind
import si.goat.mobile.features.threads.list.ThreadUndoStep
import si.goat.mobile.features.threads.list.formatThreadDeletionMessage
import si.goat.mobile.features.threads.list.planThreadUndo
import si.goat.mobile.features.threads.list.resolveCustomSnooze
import si.goat.mobile.features.threads.list.resolveDefaultSnoozePresets
import si.goat.mobile.features.threads.list.resolveThreadStatusWord
import si.goat.mobile.features.threads.list.resolveThreadTitleRename

class ThreadsRowActionsTest {

    private val allCalls = ThreadListActionCall.entries.toSet()
    private val samplePresets = listOf(
        ResolvedSnoozePreset("after:60", "In 1 hour", "10:00 AM", 1_800_003_600_000L),
        ResolvedSnoozePreset("at:tomorrow:09:00", "Tomorrow", "9:00 AM", 1_800_086_400_000L),
    )

    @Test
    fun swipePrimaryMatchesEveryLocalAndRemoteRowState() {
        // Local active card -> Settle + Snooze secondary
        val activeSwipe = ThreadRowActionResolver.resolveSwipe(
            contextFor(variant = ThreadListV2RowVariant.CARD),
        )
        assertEquals(ThreadRowAction.Settle, activeSwipe.primary?.action)
        assertEquals("Settle", activeSwipe.primary?.label)
        assertFalse(activeSwipe.primary?.destructive ?: true)
        assertNotNull(activeSwipe.snoozeMenuEntries)
        assertEquals(listOf("In 1 hour", "Tomorrow", "Custom…"), activeSwipe.snoozeMenuEntries?.map { it.title })

        // Local active card with pending approval (canSnooze=false) -> Settle, no Snooze secondary
        val unSnoozableSwipe = ThreadRowActionResolver.resolveSwipe(
            contextFor(
                metadata = ThreadListItemMetadata("t1", "env-1", canSnooze = false),
            ),
        )
        assertEquals(ThreadRowAction.Settle, unSnoozableSwipe.primary?.action)
        assertNull(unSnoozableSwipe.snoozeMenuEntries)

        // Local settled slim row -> Un-settle
        val settledSlimSwipe = ThreadRowActionResolver.resolveSwipe(
            contextFor(
                variant = ThreadListV2RowVariant.SLIM,
                metadata = ThreadListItemMetadata("t1", "env-1", isSettled = true),
            ),
        )
        assertEquals(ThreadRowAction.Unsettle, settledSlimSwipe.primary?.action)
        assertEquals("Un-settle", settledSlimSwipe.primary?.label)

        // Local settled lifted into Priority (card variant, isSettled=true) -> Un-settle
        val settledPrioritySwipe = ThreadRowActionResolver.resolveSwipe(
            contextFor(
                variant = ThreadListV2RowVariant.CARD,
                metadata = ThreadListItemMetadata("t1", "env-1", isSettled = true),
            ),
        )
        assertEquals(ThreadRowAction.Unsettle, settledPrioritySwipe.primary?.action)

        // Local snoozed -> Wake, no Snooze secondary
        val snoozedSwipe = ThreadRowActionResolver.resolveSwipe(
            contextFor(
                variant = ThreadListV2RowVariant.SLIM,
                isSnoozed = true,
                metadata = ThreadListItemMetadata("t1", "env-1", snoozedUntilEpochMs = 1_900_000_000_000L),
            ),
        )
        assertEquals(ThreadRowAction.Unsnooze, snoozedSwipe.primary?.action)
        assertEquals("Wake", snoozedSwipe.primary?.label)
        assertNull(snoozedSwipe.snoozeMenuEntries)

        // Local legacy (settlementSupported=false) -> Archive
        val legacySwipe = ThreadRowActionResolver.resolveSwipe(
            contextFor(
                metadata = ThreadListItemMetadata("t1", "env-1", settlementSupported = false),
            ),
        )
        assertEquals(ThreadRowAction.Archive, legacySwipe.primary?.action)
        assertEquals("Archive", legacySwipe.primary?.label)

        // Remote active running -> Stop (destructive), no Snooze secondary
        val remoteRunningSwipe = ThreadRowActionResolver.resolveSwipe(
            contextFor(
                status = ThreadListStatus.WORKING,
                isRunning = true,
                metadata = ThreadListItemMetadata("t1", "env-1", isRemoteMachine = true, status = ThreadListStatus.WORKING),
            ),
        )
        assertEquals(ThreadRowAction.Stop, remoteRunningSwipe.primary?.action)
        assertEquals("Stop", remoteRunningSwipe.primary?.label)
        assertTrue(remoteRunningSwipe.primary?.destructive == true)
        assertNull(remoteRunningSwipe.snoozeMenuEntries)

        // Remote unread/woke idle -> Read
        val remoteUnreadSwipe = ThreadRowActionResolver.resolveSwipe(
            contextFor(
                isUnread = true,
                metadata = ThreadListItemMetadata("t1", "env-1", isRemoteMachine = true, hasUnseenCompletion = true),
            ),
        )
        assertEquals(ThreadRowAction.MarkRead, remoteUnreadSwipe.primary?.action)
        assertEquals("Read", remoteUnreadSwipe.primary?.label)

        // Remote idle and already read -> no swipe
        val remoteIdleSwipe = ThreadRowActionResolver.resolveSwipe(
            contextFor(
                isUnread = false,
                metadata = ThreadListItemMetadata("t1", "env-1", isRemoteMachine = true),
            ),
        )
        assertTrue(remoteIdleSwipe.isEmpty)

        // Unbound (no calls) -> no swipe
        val unboundSwipe = ThreadRowActionResolver.resolveSwipe(
            contextFor(calls = emptySet()),
        )
        assertTrue(unboundSwipe.isEmpty)
    }

    @Test
    fun longPressMenuOrderAndCapabilityGatesMatchRnAcrossRowKinds() {
        // 1. Local active card with full capabilities
        val activeMenu = ThreadRowActionResolver.resolveMenu(
            contextFor(
                canMoveUp = false,
                canMoveDown = true,
                canStartThreadOnBranch = true,
                workingShelfEnabled = false,
                metadata = ThreadListItemMetadata(
                    threadId = "t1",
                    environmentId = "env-1",
                    branchName = "feat/threads",
                    canFork = true,
                    canForkIntoWorktree = true,
                    canMarkUnread = true,
                    canTurnIntoProject = true,
                    titleRegenerationSupported = true,
                    autoSettleOptOutSupported = true,
                    autoSettleDisabled = false,
                ),
            ),
        )
        assertEquals(
            listOf(
                "Copy thread",
                "New thread on branch",
                "Fork thread",
                "Copy thread ID",
                "Settle",
                "Snooze",
                "Move up",
                "Move down",
                "Pin",
                "Rename",
                "Regenerate title",
                "Mark unread",
                "Turn into project",
                "Auto-settle behavior",
                "Archive",
                "Delete",
            ),
            activeMenu.map { it.title },
        )
        assertTrue(activeMenu.first { it.title == "Move up" }.disabled)
        assertFalse(activeMenu.first { it.title == "Move down" }.disabled)
        assertTrue(activeMenu.last().destructive)
        val autoSettle = activeMenu.first { it.title == "Auto-settle behavior" }
        assertEquals(listOf("Follow settings", "Never"), autoSettle.children.map { it.title })
        assertTrue(autoSettle.children[0].checked)
        assertFalse(autoSettle.children[1].checked)
        val forkSub = activeMenu.first { it.title == "Fork thread" }
        assertEquals(listOf("Fork thread", "Fork thread in new worktree"), forkSub.children.map { it.title })

        // 2. Local settled slim row -> Un-settle, Pin (NO Move up / Move down, NO Snooze)
        val settledMenu = ThreadRowActionResolver.resolveMenu(
            contextFor(
                variant = ThreadListV2RowVariant.SLIM,
                workingShelfEnabled = false,
                metadata = ThreadListItemMetadata(
                    threadId = "t1",
                    environmentId = "env-1",
                    isSettled = true,
                    autoSettleOptOutSupported = true,
                    autoSettleDisabled = true,
                ),
            ),
        )
        assertEquals(
            listOf(
                "Copy thread",
                "Copy thread ID",
                "Un-settle",
                "Pin",
                "Rename",
                "Auto-settle behavior",
                "Archive",
                "Delete",
            ),
            settledMenu.map { it.title },
        )
        assertTrue(settledMenu.first { it.title == "Auto-settle behavior" }.children[1].checked)

        // 3. Local snoozed row -> Wake thread (NO Pin, NO Move, NO Snooze)
        val snoozedMenu = ThreadRowActionResolver.resolveMenu(
            contextFor(
                variant = ThreadListV2RowVariant.SLIM,
                isSnoozed = true,
                metadata = ThreadListItemMetadata(
                    threadId = "t1",
                    environmentId = "env-1",
                    snoozedUntilEpochMs = 1_900_000_000_000L,
                ),
            ),
        )
        assertEquals(
            listOf(
                "Copy thread",
                "Copy thread ID",
                "Wake thread",
                "Rename",
                "Auto-settle behavior",
                "Archive",
                "Delete",
            ),
            snoozedMenu.map { it.title },
        )

        // 4. Remote WITH remoteThreadCommands capability
        val remoteForwardMenu = ThreadRowActionResolver.resolveMenu(
            contextFor(
                isUnread = true,
                metadata = ThreadListItemMetadata(
                    threadId = "t1",
                    environmentId = "env-1",
                    isRemoteMachine = true,
                    canOperate = true,
                    remoteThreadCommandsSupported = true,
                    hasUnseenCompletion = true,
                ),
            ),
        )
        assertEquals(
            listOf(
                "Copy thread",
                "Mark as read",
                "Pin",
                "Settle",
                "Snooze",
                "Rename",
                "Auto-settle behavior",
                "Copy thread ID",
            ),
            remoteForwardMenu.map { it.title },
        )

        // 5. Remote WITHOUT remoteThreadCommands capability (running)
        val remoteLimitedMenu = ThreadRowActionResolver.resolveMenu(
            contextFor(
                status = ThreadListStatus.WORKING,
                isRunning = true,
                metadata = ThreadListItemMetadata(
                    threadId = "t1",
                    environmentId = "env-1",
                    isRemoteMachine = true,
                    canOperate = true,
                    remoteThreadCommandsSupported = false,
                    status = ThreadListStatus.WORKING,
                ),
            ),
        )
        assertEquals(listOf("Copy thread", "Stop", "Copy thread ID"), remoteLimitedMenu.map { it.title })

        // 6. Remote without operate scope -> copy actions only
        val remoteNoOperate = ThreadRowActionResolver.resolveMenu(
            contextFor(
                isUnread = true,
                metadata = ThreadListItemMetadata(
                    threadId = "t1",
                    environmentId = "env-1",
                    isRemoteMachine = true,
                    canOperate = false,
                    remoteThreadCommandsSupported = true,
                ),
            ),
        )
        assertEquals(listOf("Copy thread", "Copy thread ID"), remoteNoOperate.map { it.title })

        // 7. Unbound client (no host calls) -> hides all host-RPC actions
        val unboundMenu = ThreadRowActionResolver.resolveMenu(contextFor(calls = emptySet()))
        assertEquals(listOf("Copy thread", "Copy thread ID"), unboundMenu.map { it.title })
    }

    @Test
    fun renameRejectsEmptyAndIgnoresUnchangedTitle() {
        assertEquals(ThreadTitleRenameResolution.RejectEmpty, resolveThreadTitleRename("", "Original"))
        assertEquals(ThreadTitleRenameResolution.RejectEmpty, resolveThreadTitleRename("   \n\t ", "Original"))
        assertEquals(ThreadTitleRenameResolution.Noop, resolveThreadTitleRename("  Original  ", "Original"))
        assertEquals(
            ThreadTitleRenameResolution.Rename("Updated title"),
            resolveThreadTitleRename("  Updated title  ", "Original"),
        )
    }

    @Test
    fun deleteConfirmationCopyMatchesHostSoftDeleteAndRemoteState() {
        val soft = formatThreadDeletionMessage("Fix sync", isRemoteMachine = false, remoteMachineName = null, softDeleteReceipts = true)
        assertTrue(soft.contains("Recently deleted"))
        assertTrue(soft.contains("7 days"))

        val permanent = formatThreadDeletionMessage("Fix sync", isRemoteMachine = false, remoteMachineName = null, softDeleteReceipts = false)
        assertTrue(permanent.contains("deleted permanently"))

        val unknown = formatThreadDeletionMessage("Fix sync", isRemoteMachine = false, remoteMachineName = null, softDeleteReceipts = null)
        assertTrue(unknown.contains("may be deleted permanently"))

        val remote = formatThreadDeletionMessage("Fix sync", isRemoteMachine = true, remoteMachineName = "cc-03", softDeleteReceipts = true)
        assertTrue(remote.contains("deleted on cc-03"))
    }

    @Test
    fun customSnoozeValidatesFutureDatesAndPositiveDurations() {
        val zone = ZoneId.of("UTC")
        val now = ZonedDateTime.of(2026, 12, 19, 10, 0, 0, 0, zone).toInstant().toEpochMilli()

        // Past date/time rejected
        val past = resolveCustomSnooze(CustomSnoozeInput.DateTime("2026-12-19", "09:30"), now, zone)
        assertNull(past.wakeEpochMs)
        assertEquals("Choose a date and time in the future.", past.errorMessage)

        // Exact now rejected
        val same = resolveCustomSnooze(CustomSnoozeInput.DateTime("2026-12-19", "10:00"), now, zone)
        assertNull(same.wakeEpochMs)
        assertEquals("Choose a date and time in the future.", same.errorMessage)

        // Rolled-over invalid date rejected
        val rolled = resolveCustomSnooze(CustomSnoozeInput.DateTime("2026-02-31", "12:00"), now, zone)
        assertNull(rolled.wakeEpochMs)
        assertEquals("Choose a date and time in the future.", rolled.errorMessage)

        // Valid future date/time accepted
        val future = resolveCustomSnooze(CustomSnoozeInput.DateTime("2026-12-19", "12:30"), now, zone)
        assertEquals(
            ZonedDateTime.of(2026, 12, 19, 12, 30, 0, 0, zone).toInstant().toEpochMilli(),
            future.wakeEpochMs,
        )
        assertNull(future.errorMessage)

        // Zero / negative / invalid duration rejected
        val zeroDur = resolveCustomSnooze(CustomSnoozeInput.Duration("0", SnoozeDurationUnit.HOURS), now, zone)
        assertNull(zeroDur.wakeEpochMs)
        assertEquals("Enter a positive duration.", zeroDur.errorMessage)

        // Positive duration accepted (days = 24h absolute)
        val twoHours = resolveCustomSnooze(CustomSnoozeInput.Duration("2", SnoozeDurationUnit.HOURS), now, zone)
        assertEquals(now + 2 * 3_600_000L, twoHours.wakeEpochMs)
        val oneDay = resolveCustomSnooze(CustomSnoozeInput.Duration("1", SnoozeDurationUnit.DAYS), now, zone)
        assertEquals(now + 24 * 3_600_000L, oneDay.wakeEpochMs)

        // Default presets return sorted future presets
        val presets = resolveDefaultSnoozePresets(now, zone, Locale.US, is24Hour = false)
        assertTrue(presets.size >= 4)
        assertTrue(presets.all { it.snoozedUntilEpochMs > now })
        assertEquals("In 1 hour", presets.first().label)
    }

    @Test
    fun undoPlanCapturesAllRestoreStepsForSettleSnoozeAndUnpin() {
        assertEquals(
            listOf(
                ThreadUndoStep.Unsettle,
                ThreadUndoStep.Pin("000001"),
                ThreadUndoStep.Snooze(1_900_000_000_000L),
            ),
            planThreadUndo(
                kind = ThreadUndoActionKind.SETTLED,
                wasPinned = true,
                pinOrderKey = "000001",
                snoozedUntilEpochMs = 1_900_000_000_000L,
            ),
        )
        assertEquals(
            listOf(ThreadUndoStep.Unsnooze),
            planThreadUndo(kind = ThreadUndoActionKind.SNOOZED),
        )
        assertEquals(
            listOf(ThreadUndoStep.Pin("000002")),
            planThreadUndo(kind = ThreadUndoActionKind.UNPINNED, wasPinned = true, pinOrderKey = "000002"),
        )
        assertEquals("Settled thread", ThreadUndoActionKind.SETTLED.message)
        assertEquals("Snoozed thread", ThreadUndoActionKind.SNOOZED.message)
        assertEquals("Unpinned thread", ThreadUndoActionKind.UNPINNED.message)
        assertEquals(5_000L, THREAD_UNDO_NOTICE_DURATION_MS)
    }

    private fun contextFor(
        variant: ThreadListV2RowVariant = ThreadListV2RowVariant.CARD,
        status: ThreadListStatus = ThreadListStatus.READY,
        isRunning: Boolean = false,
        isUnread: Boolean = false,
        isWoke: Boolean = false,
        isPinned: Boolean = false,
        isSnoozed: Boolean = false,
        metadata: ThreadListItemMetadata = ThreadListItemMetadata("t1", "env-1"),
        calls: Set<ThreadListActionCall> = allCalls,
        workingShelfEnabled: Boolean = true,
        canMoveUp: Boolean = false,
        canMoveDown: Boolean = false,
        canStartThreadOnBranch: Boolean = false,
    ): ThreadRowActionContext {
        val thread = ThreadSummary(
            id = "t1",
            title = "Ship Android B2",
            projectName = "goat",
            environmentName = "Mac Studio",
            updatedRelativeLabel = "5m",
            isRunning = isRunning,
            isPinned = isPinned,
            unreadCount = if (isUnread) 1 else 0,
            environmentId = "env-1",
            updatedEpochMs = 1_700_000_000_000L,
        )
        val row = ThreadListV2Entry.ThreadRow(
            thread = thread,
            variant = variant,
            status = status,
            statusWord = resolveThreadStatusWord(status),
            workingDurationLabel = null,
            isUnread = isUnread,
            isWoke = isWoke,
            isPinned = isPinned,
            isSnoozed = isSnoozed,
            snoozeWakeLabel = if (isSnoozed) "2h" else null,
            timeLabel = "5m",
            depth = 0,
            providerId = "claude",
            providerHistory = emptyList(),
            folderAndOriginLabel = "goat",
            hasProject = true,
            lastError = null,
            searchExcerpt = null,
            showWorktreeGlyph = false,
            prControl = null,
            machineLabel = null,
            hasQueuedMessages = false,
            showTrailingDivider = false,
        )
        return ThreadRowActionContext(
            entry = row,
            metadata = metadata,
            availableCalls = calls,
            snoozePresets = samplePresets,
            workingShelfEnabled = workingShelfEnabled,
            canMoveUp = canMoveUp,
            canMoveDown = canMoveDown,
            canStartThreadOnBranch = canStartThreadOnBranch,
        )
    }
}
