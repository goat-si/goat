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
import si.goat.mobile.features.threads.list.ThreadUndoActionKind
import si.goat.mobile.features.threads.list.ThreadUndoStep
import si.goat.mobile.features.threads.list.planThreadUndo
import si.goat.mobile.features.threads.list.resolveCustomSnooze
import si.goat.mobile.features.threads.list.resolveDefaultSnoozePresets
import si.goat.mobile.features.threads.list.resolveThreadPrControl
import si.goat.mobile.features.threads.list.resolveThreadStatusWord

class ThreadsRowActionsTest {

    private val allCalls = ThreadListActionCall.entries.toSet()
    private val samplePresets = listOf(
        ResolvedSnoozePreset("after:60", "In 1 hour", "10:00 AM", 1_800_003_600_000L),
        ResolvedSnoozePreset("at:tomorrow:09:00", "Tomorrow", "9:00 AM", 1_800_086_400_000L),
    )

    @Test
    fun singlePullRequestRequiresRealProjectAndRepositoryIdentifiers() {
        val item = ThreadSummary("t1", "Thread t1", "Display name", "Mac Studio", "5m", environmentId = "host-1", pullRequestNumber = 42)
        assertNull(resolveThreadPrControl(item, null))
        assertNull(resolveThreadPrControl(item, ThreadListItemMetadata("t1", "host-1", projectId = "project")))
        assertNull(resolveThreadPrControl(item, ThreadListItemMetadata("t1", "host-1", prRepository = "owner/repo")))
    }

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
