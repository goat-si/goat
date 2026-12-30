package si.goat.mobile

import android.content.Context
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ApplicationProvider
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.media.studio.MEDIA_MASK_CANVAS_TAG
import si.goat.mobile.features.media.studio.MediaMaskCanvasOverlay
import si.goat.mobile.features.media.studio.MediaMaskCanvasState
import si.goat.mobile.features.media.studio.MediaMaskStrings
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ComposerCopy
import si.goat.mobile.features.threads.detail.ThreadQueueStrip
import si.goat.mobile.features.threads.detail.ThreadUserMessageFooter
import si.goat.mobile.features.threads.detail.ThreadUserMessageRow
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2PendingRow
import si.goat.mobile.features.threads.list.ThreadRowAction
import si.goat.mobile.features.threads.list.ThreadRowActionIcon
import si.goat.mobile.features.threads.list.ThreadRowActionResolver
import si.goat.mobile.features.threads.list.ThreadRowSwipeAction
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator

/** Controls that destroy a queued message, a draft or a painted mask ask first, and so does a full swipe that stops a thread. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], application = android.app.Application::class, qualifiers = "w411dp-h891dp-mdpi")
class AndroidHitboxSafetyTest {
    private val context: Context get() = ApplicationProvider.getApplicationContext()
    private fun string(id: Int) = context.getString(id)

    private fun show(content: @androidx.compose.runtime.Composable () -> Unit, check: Beta22TestScreen.() -> Unit) {
        val screen = Beta22TestScreen {
            GoatNativeTheme(darkTheme = false) {
                CompositionLocalProvider(LocalGoatNavigator provides GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())) { content() }
            }
        }
        try {
            screen.settle()
            screen.check()
        } finally {
            screen.close()
        }
    }

    // ---- Queue delete asks first ----

    private val queued = listOf(
        OutboxMessageItem(id = "q1", threadId = "e::t", text = "first", status = OutboxStatus.QUEUED),
        OutboxMessageItem(id = "q2", threadId = "e::t", text = "second", status = OutboxStatus.QUEUED),
    )

    @Test
    fun theQueueStripsCrossAsksBeforeItRemovesAMessage() {
        val removed = mutableListOf<String>()
        show({
            ThreadQueueStrip(
                queuedItems = queued, initialExpanded = true,
                onEdit = { _, _ -> }, onMoveUp = {}, onMoveDown = {}, onPromoteToSteer = {}, onCancel = { removed += it },
            )
        }) {
            click(ComposerCopy.removeQueuedA11y(ko = false))
            assertTrue("one tap removes nothing", removed.isEmpty())
            assertTrue(texts().toString(), has(string(R.string.hb_queue_remove_title)))
            click(string(R.string.action_cancel))
            assertFalse(has(string(R.string.hb_queue_remove_title)))
            assertTrue(removed.isEmpty())
            click(ComposerCopy.removeQueuedA11y(ko = false))
            click(string(R.string.hb_queue_remove))
            assertEquals(listOf("q1"), removed)
        }
    }

    @Test
    fun aQueuedMessageInTheFeedAsksBeforeItIsRemoved() {
        var removed = 0
        val footer = ThreadUserMessageFooter(null, pending = true, onEditPending = {}, onCancelQueued = { removed++ })
        show({ ThreadUserMessageRow(ThreadFeedItem("m1", ThreadMessageKind.USER, "", "hello", "9:41", createdAtEpochMs = 1), footer, onCopy = {}, onOpenThreadLink = {}) }) {
            val edit = touchAreaOf(string(R.string.b23t_edit_message))
            val remove = touchAreaOf(string(R.string.b23t_cancel_queued))
            val gapDp = (remove.left - edit.right) / context.resources.displayMetrics.density
            assertTrue("touch areas ${gapDp}dp apart", gapDp >= 8f)
            click(string(R.string.b23t_cancel_queued))
            assertEquals(0, removed)
            assertTrue(texts().toString(), has(string(R.string.hb_queue_remove_title)))
            click(string(R.string.hb_queue_remove))
            assertEquals(1, removed)
        }
    }

    // ---- Full swipes that lose something ask first ----

    @Test
    fun onlyAFullSwipeThatStopsAThreadAsksFirst() {
        fun swipe(action: ThreadRowAction, destructive: Boolean) = ThreadRowSwipeAction(action, "x", ThreadRowActionIcon.CHECK, destructive, "x")
        assertTrue(ThreadRowActionResolver.fullSwipeNeedsConfirmation(swipe(ThreadRowAction.Stop, destructive = true)))
        assertFalse(ThreadRowActionResolver.fullSwipeNeedsConfirmation(swipe(ThreadRowAction.Settle, destructive = false)))
        assertFalse(ThreadRowActionResolver.fullSwipeNeedsConfirmation(swipe(ThreadRowAction.Archive, destructive = false)))
        assertFalse(ThreadRowActionResolver.fullSwipeNeedsConfirmation(swipe(ThreadRowAction.MarkRead, destructive = false)))
        assertFalse(ThreadRowActionResolver.fullSwipeNeedsConfirmation(swipe(ThreadRowAction.Unsnooze, destructive = false)))
    }

    @Test
    fun aFullSwipeAsksBeforeItDiscardsADraft() {
        var discarded = 0
        val entry = ThreadListV2Entry.PendingRow(PendingThreadDraft("d1", "Plan the trip", "host-1"), showPendingDivider = false, showTrailingDivider = false)
        show({
            Column {
                Box(Modifier.width(411.dp).testTag("pending-row")) {
                    ThreadListV2PendingRow(entry, onSelectDraft = {}, onDiscardDraft = { discarded++ })
                }
            }
        }) {
            dragAcrossTag("pending-row", -380f)
            assertEquals("a fling alone discards nothing", 0, discarded)
            assertTrue(texts().toString(), has(string(R.string.hb_swipe_discard_draft_title)))
            click(string(R.string.hb_swipe_discard))
            assertEquals(1, discarded)
        }
    }

    // ---- Mask: Clear can be undone, and leaving asks ----

    @Test
    fun clearIsOneMoreStepUndoReverses() {
        var state = MediaMaskCanvasState().beginStroke(0.1f, 0.1f).appendPoint(0.2f, 0.2f).finishStroke()
            .beginStroke(0.5f, 0.5f).finishStroke()
        val painted = state.strokes
        state = state.clear()
        assertTrue(state.strokes.isEmpty())
        assertTrue("a cleared mask can be brought back", state.canUndo)
        assertTrue("closing now would lose it", state.hasUnsavedStrokes)
        state = state.beginStroke(0.9f, 0.9f).finishStroke()
        state = state.undo()
        assertTrue("the stroke after Clear goes first", state.strokes.isEmpty())
        state = state.undo()
        assertEquals(painted, state.strokes)
        state = state.undo().undo()
        assertFalse(state.canUndo)
        assertFalse(state.hasUnsavedStrokes)
    }

    private val picture = ImageBitmap(200, 200)

    @Test
    fun theMasksCrossAsksBeforePaintedStrokesAreLost() {
        var cancels = 0
        show({ Box(Modifier.fillMaxSize()) { MediaMaskCanvasOverlay("/a.png", loadBitmap = { picture }, onCancel = { cancels++ }, onExportMask = { true }) } }) {
            settleUntil { hasTag(MEDIA_MASK_CANVAS_TAG) }
            click(MediaMaskStrings.cancel(Locale.US))
            assertEquals("nothing painted: it closes at once", 1, cancels)
            dragAcrossTag(MEDIA_MASK_CANVAS_TAG, 60f)
            click(MediaMaskStrings.cancel(Locale.US))
            assertEquals("painted: it asks", 1, cancels)
            assertTrue(texts().toString(), has(MediaMaskStrings.discardTitle(Locale.US)))
            click(MediaMaskStrings.keepEditing(Locale.US))
            assertEquals(1, cancels)
            click(MediaMaskStrings.clear(Locale.US))
            click(MediaMaskStrings.undo(Locale.US))
            click(MediaMaskStrings.cancel(Locale.US))
            assertTrue("Undo brought the cleared strokes back, so leaving still asks", has(MediaMaskStrings.discardTitle(Locale.US)))
            click(MediaMaskStrings.discard(Locale.US))
            assertEquals(2, cancels)
        }
    }
}

